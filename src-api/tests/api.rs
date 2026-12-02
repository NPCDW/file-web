use std::fs;
use std::io::Cursor;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::net::UnixListener;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use file_web::{App, Settings, router};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const TOKEN: &str = "file-web-integration-test-not-a-secret";

struct Fixture {
    root: TempDir,
    router: Router,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let app = App::new(Settings {
            root: root.path().into(),
            web_root: root.path().join("not-built"),
            secure_cookies: true,
            token: TOKEN.into(),
            upload_limit: 2 * 1024 * 1024,
        })
        .unwrap();
        Self {
            root,
            router: router(Arc::new(app)),
        }
    }

    async fn send(&self, request: Request<Body>) -> axum::response::Response {
        self.router.clone().oneshot(request).await.unwrap()
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> axum::response::Response {
        self.send(
            request(method, uri)
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
                .unwrap(),
        )
        .await
    }

    async fn login_cookie(&self) -> String {
        let login = self.call("POST", "/api/login", None).await;
        assert_eq!(login.status(), StatusCode::NO_CONTENT);
        login.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }

    async fn session_call(
        &self,
        session: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> axum::response::Response {
        self.send(
            request(method, uri)
                .header(header::COOKIE, session)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
                .unwrap(),
        )
        .await
    }

    fn fixture(&self, path: &str, data: impl AsRef<[u8]>) {
        fs::write(self.root.path().join(path), data).unwrap();
    }

    // A rejected GET does not expose the version. Reproduce it for PUT validation tests.
    fn version(&self, path: &str) -> String {
        let stat = fs::metadata(self.root.path().join(path)).unwrap();
        format!(
            "{:x}-{:x}-{:x}-{:x}-{:x}-{:x}-{:x}",
            stat.dev(),
            stat.ino(),
            stat.size(),
            stat.mtime(),
            stat.mtime_nsec(),
            stat.ctime(),
            stat.ctime_nsec()
        )
    }
}

fn request(method: &str, uri: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("x-file-web", "1")
}

async fn json_body(response: axum::response::Response) -> Value {
    serde_json::from_slice(
        &to_bytes(response.into_body(), 24 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap()
}

async fn start_archive(fixture: &Fixture, cookie: &str, paths: &[&str], format: &str) -> String {
    let response = fixture
        .session_call(
            cookie,
            "POST",
            "/api/archives",
            Some(json!({"paths": paths, "format": format})),
        )
        .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let id = json_body(response).await["id"].as_str().unwrap().to_owned();
    assert!(
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    format!("/api/archives/{id}")
}

async fn archive_outcome(fixture: &Fixture, cookie: &str, uri: &str) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let response = fixture.session_call(cookie, "GET", uri, None).await;
            assert_eq!(response.status(), StatusCode::OK);
            let status = json_body(response).await;
            if status["state"] != "preparing" {
                return status;
            }
            assert_eq!(status, json!({"state":"preparing"}));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn archive_downloads_extract_relative_paths_and_empty_directories() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.path().join("资料/空目录")).unwrap();
    fs::create_dir_all(fixture.root.path().join("资料/子目录")).unwrap();
    fs::create_dir_all(fixture.root.path().join("其他")).unwrap();
    fixture.fixture("资料/子目录/你好.txt", "你好，世界！\n");
    fixture.fixture("其他/你好.txt", [0, 12, 255]);
    symlink(
        "/does-not-exist",
        fixture.root.path().join("资料/.file-web-tmp-skip"),
    )
    .unwrap();
    let cookie = fixture.login_cookie().await;
    for (format, mime) in [("zip", "application/zip"), ("tar.gz", "application/gzip")] {
        let uri = start_archive(
            &fixture,
            &cookie,
            &["资料", "资料/子目录/你好.txt", "其他/你好.txt"],
            format,
        )
        .await;
        assert_eq!(
            archive_outcome(&fixture, &cookie, &uri).await,
            json!({"state":"ready", "filename":format!("archive.{format}")})
        );
        let download_uri = format!("{uri}/download");
        let head = fixture
            .session_call(&cookie, "HEAD", &download_uri, None)
            .await;
        assert_eq!(head.status(), StatusCode::OK);
        let length: usize = head.headers()[header::CONTENT_LENGTH]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(head.headers()[header::ACCEPT_RANGES], "none");
        assert!(to_bytes(head.into_body(), 1024).await.unwrap().is_empty());
        let response = fixture
            .send(
                request("GET", &download_uri)
                    .header(header::COOKIE, &cookie)
                    .header(header::RANGE, "bytes=0-5")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
        assert_eq!(response.headers()[header::ACCEPT_RANGES], "none");
        assert!(!response.headers().contains_key(header::CONTENT_RANGE));
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let disposition = response.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap();
        assert!(disposition.starts_with("attachment;"));
        assert!(disposition.ends_with(&format!("archive.{format}")));
        let data = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert_eq!(data.len(), length);
        let extraction = tempfile::tempdir().unwrap();
        if format == "zip" {
            let mut zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
            assert_eq!(zip.len(), 5);
            zip.extract(extraction.path()).unwrap();
        } else {
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(data.as_ref()));
            tar.unpack(extraction.path()).unwrap();
        }
        assert_eq!(
            fs::read_to_string(extraction.path().join("资料/子目录/你好.txt")).unwrap(),
            "你好，世界！\n"
        );
        assert_eq!(
            fs::read(extraction.path().join("其他/你好.txt")).unwrap(),
            [0, 12, 255]
        );
        assert!(extraction.path().join("资料/空目录").is_dir());
        assert_eq!(
            fs::read_dir(extraction.path().join("资料/空目录"))
                .unwrap()
                .count(),
            0
        );
        assert!(
            !extraction
                .path()
                .join("资料/.file-web-tmp-skip")
                .is_symlink()
        );
        for url in [&uri, &download_uri] {
            assert_eq!(
                fixture
                    .session_call(&cookie, "GET", url, None)
                    .await
                    .status(),
                StatusCode::NOT_FOUND
            );
        }
    }

    let uri = start_archive(&fixture, &cookie, &["资料"], "zip").await;
    assert_eq!(
        archive_outcome(&fixture, &cookie, &uri).await["filename"],
        "资料.zip"
    );
    let head = fixture
        .session_call(&cookie, "HEAD", &format!("{uri}/download"), None)
        .await;
    assert!(
        head.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .ends_with("filename*=UTF-8''%E8%B5%84%E6%96%99.zip")
    );
}

#[tokio::test]
async fn archive_requires_own_current_cookie_session() {
    let fixture = Fixture::new();
    fixture.fixture("example", "private");
    let selection = json!({"paths":["example"], "format":"zip"});
    assert_eq!(
        fixture
            .call("POST", "/api/archives", Some(selection))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let owner = fixture.login_cookie().await;
    let other = fixture.login_cookie().await;
    let uri = start_archive(&fixture, &owner, &["example"], "zip").await;
    assert_eq!(
        archive_outcome(&fixture, &owner, &uri).await["state"],
        "ready"
    );
    for url in [&uri, &format!("{uri}/download")] {
        assert_eq!(
            fixture.call("GET", url, None).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            fixture
                .session_call(&other, "GET", url, None)
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            fixture
                .send(request("GET", url).body(Body::empty()).unwrap())
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        fixture
            .session_call(&owner, "POST", "/api/logout", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let replacement = fixture.login_cookie().await;
    assert_eq!(
        fixture
            .session_call(&owner, "GET", &uri, None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fixture
            .session_call(&replacement, "GET", &uri, None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn archive_rejects_unsafe_paths_links_and_special_entries() {
    use rustix::fs::{CWD, Mode, mkfifoat};
    use std::ffi::OsStr;

    let fixture = Fixture::new();
    let root = fixture.root.path();
    let cookie = fixture.login_cookie().await;
    fixture.fixture("regular", "ordinary");
    fs::hard_link(root.join("regular"), root.join("hard-link")).unwrap();
    fs::create_dir(root.join("linked-dir")).unwrap();
    fs::create_dir(root.join("special-dir")).unwrap();
    fs::create_dir(root.join("invalid-dir")).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("outside.txt"), b"not part of archive").unwrap();
    symlink(outside.path(), root.join("redirect")).unwrap();
    symlink(
        outside.path().join("outside.txt"),
        root.join("linked-dir/entry"),
    )
    .unwrap();
    mkfifoat(CWD, root.join("special-dir/fifo"), Mode::RUSR | Mode::WUSR).unwrap();
    fs::write(
        root.join("invalid-dir")
            .join(OsStr::from_bytes(b"invalid-\xff")),
        b"invalid name",
    )
    .unwrap();
    let _socket = UnixListener::bind(root.join("socket")).unwrap();
    for path in [
        "",
        "/etc/passwd",
        "../x",
        "dir/../x",
        "dir\\x",
        "C:/Windows",
        ".. /target",
        "x/.file-web-tmp-hidden",
    ] {
        let response = fixture
            .session_call(
                &cookie,
                "POST",
                "/api/archives",
                Some(json!({"paths":[path], "format":"zip"})),
            )
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path:?}");
    }
    for (paths, status) in [
        (json!([]), StatusCode::BAD_REQUEST),
        (json!(vec!["regular"; 257]), StatusCode::PAYLOAD_TOO_LARGE),
        (
            json!(["a".repeat(1024 * 1024)]),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let response = fixture
            .session_call(
                &cookie,
                "POST",
                "/api/archives",
                Some(json!({"paths":paths, "format":"zip"})),
            )
            .await;
        assert_eq!(response.status(), status);
    }
    for (format, paths) in [
        (
            "zip",
            vec![
                "redirect",
                "redirect/outside.txt",
                "linked-dir",
                "hard-link",
            ],
        ),
        (
            "tar.gz",
            vec!["special-dir/fifo", "special-dir", "socket", "invalid-dir"],
        ),
    ] {
        let cookie = fixture.login_cookie().await;
        for path in paths {
            let uri = start_archive(&fixture, &cookie, &[path], format).await;
            let status = archive_outcome(&fixture, &cookie, &uri).await;
            assert_eq!(status["state"], "failed", "{path}: {status}");
            assert!(!status["error"].as_str().unwrap().is_empty());
            assert_eq!(
                fixture
                    .session_call(&cookie, "GET", &format!("{uri}/download"), None)
                    .await
                    .status(),
                StatusCode::CONFLICT
            );
        }
    }
}

#[tokio::test]
async fn authentication_cookie_logout_and_mutation_header() {
    let fixture = Fixture::new();
    let unauthed = fixture
        .send(request("GET", "/api/list").body(Body::empty()).unwrap())
        .await;
    assert_eq!(unauthed.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(unauthed.headers()[header::CACHE_CONTROL], "no-store");
    for uri in [
        "/api/download?path=foo.txt",
        "/api/media?path=foo.png",
        "/api/text?path=foo.txt",
    ] {
        assert_eq!(
            fixture
                .send(request("GET", uri).body(Body::empty()).unwrap())
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let wrong_login = fixture
        .send(
            request("POST", "/api/login")
                .header(header::AUTHORIZATION, "Bearer invalid")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(wrong_login.status(), StatusCode::UNAUTHORIZED);
    let login = fixture.call("POST", "/api/login", None).await;
    assert_eq!(login.status(), StatusCode::NO_CONTENT);
    let cookie = login.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("HttpOnly; SameSite=Strict; Max-Age=43200; Secure"));
    let session = cookie.split(';').next().unwrap();
    let status = fixture
        .send(
            request("GET", "/api/session")
                .header(header::COOKIE, session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status.status(), StatusCode::NO_CONTENT);
    let forbidden = fixture
        .send(
            Request::post("/api/create")
                .header(header::COOKIE, session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    let logout = fixture
        .send(
            request("POST", "/api/logout")
                .header(header::COOKIE, session)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    assert!(
        logout.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        fixture
            .send(
                request("GET", "/api/session")
                    .header(header::COOKIE, session)
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn create_save_copy_move_and_delete_without_overwriting() {
    let fixture = Fixture::new();
    let create = |path, kind| {
        fixture.call(
            "POST",
            "/api/create",
            Some(json!({"path": path, "kind": kind})),
        )
    };
    assert_eq!(
        create("documents", "directory").await.status(),
        StatusCode::CREATED
    );
    assert_eq!(
        create("documents/hello world.md", "file").await.status(),
        StatusCode::CREATED
    );
    let endpoint = "/api/text?path=documents%2Fhello%20world.md";
    let current = json_body(fixture.call("GET", endpoint, None).await).await;
    let saved = json!({"path": "documents/hello world.md", "text": "你好\n", "version": current["version"]});
    let response = fixture.call("PUT", "/api/text", Some(saved.clone())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let new_version = json_body(response).await["version"].clone();
    assert!(new_version.is_string());
    assert_ne!(new_version, current["version"]);
    assert_eq!(
        fixture.call("PUT", "/api/text", Some(saved)).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        json_body(fixture.call("GET", endpoint, None).await).await["text"],
        "你好\n"
    );
    let transfer = |action, source, destination| {
        fixture.call(
            "POST",
            action,
            Some(json!({"source": source, "destination": destination})),
        )
    };
    assert_eq!(
        transfer("/api/copy", "documents", "documents/subfolder")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        transfer("/api/copy", "documents", "backup").await.status(),
        StatusCode::CREATED
    );
    assert_eq!(
        transfer(
            "/api/move",
            "backup/hello world.md",
            "documents/hello world.md"
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        transfer("/api/move", "backup/hello world.md", "renamed.md")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        fs::read_to_string(fixture.root.path().join("renamed.md")).unwrap(),
        "你好\n"
    );
    assert_eq!(
        fixture
            .call("DELETE", "/api/entry?path=documents", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let listing = json_body(fixture.call("GET", "/api/list", None).await).await;
    assert_eq!(listing["directory"]["path"], "");
    assert_eq!(
        listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["backup", "renamed.md"]
    );
}

#[tokio::test]
async fn nearest_listing_resolves_longest_directory_prefix() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.path().join("资料/inner")).unwrap();
    fixture.fixture("资料/inner/report.txt", "report");
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(outside.path().join("private")).unwrap();
    symlink(outside.path(), fixture.root.path().join("资料/link")).unwrap();

    for (input, expected) in [
        ("%E8%B5%84%E6%96%99/inner", "资料/inner"),
        ("%E8%B5%84%E6%96%99/inner/missing/child", "资料/inner"),
        ("%E8%B5%84%E6%96%99/inner/report.txt", "资料/inner"),
        ("%E8%B5%84%E6%96%99/link/private", "资料"),
        ("missing/child", ""),
        ("", ""),
    ] {
        let uri = format!("/api/list?path={input}&nearest=true");
        let response = fixture.call("GET", &uri, None).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let listing = json_body(response).await;
        assert_eq!(listing["directory"]["path"], expected, "{uri}");
        if expected == "资料/inner" {
            assert_eq!(listing["entries"][0]["path"], "资料/inner/report.txt");
        }
    }

    for (uri, expected) in [
        ("/api/list?path=missing/child", StatusCode::NOT_FOUND),
        (
            "/api/list?path=%E8%B5%84%E6%96%99/inner/report.txt&nearest=false",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/list?path=missing/%2e%2e&nearest=true",
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(
            fixture.call("GET", uri, None).await.status(),
            expected,
            "{uri}"
        );
    }
}

#[tokio::test]
async fn paths_and_symlinks_stay_within_managed_directory() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("watch.txt"), "outside").unwrap();
    symlink(outside.path(), fixture.root.path().join("link")).unwrap();
    symlink(
        outside.path().join("watch.txt"),
        fixture.root.path().join("alias.txt"),
    )
    .unwrap();
    fs::create_dir(fixture.root.path().join("folder")).unwrap();
    symlink(outside.path(), fixture.root.path().join("folder/link")).unwrap();
    let info = json_body(fixture.call("GET", "/api/info?path=alias.txt", None).await).await;
    assert_eq!(info["kind"], "symlink");
    assert_eq!(info["editable"], false);
    assert_eq!(
        fixture
            .call("GET", "/api/text?path=alias.txt", None)
            .await
            .status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    for uri in [
        "/api/list?path=%2f",
        "/api/info?path=a%2f%2e%2e",
        "/api/info?path=%2e%2e",
        "/api/info?path=a%5cb",
        "/api/entry?path=",
        "/api/info?path=link%2fwatch.txt",
    ] {
        let method = if uri.contains("/entry") {
            "DELETE"
        } else {
            "GET"
        };
        let status = fixture.call(method, uri, None).await.status();
        assert!(
            matches!(status, StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN),
            "{uri}: {status}"
        );
    }
    assert_eq!(
        fixture
            .call(
                "POST",
                "/api/copy",
                Some(json!({"source":"folder","destination":"leaked"}))
            )
            .await
            .status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert!(!fixture.root.path().join("leaked").exists());
    assert!(!fs::read_dir(fixture.root.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .as_encoded_bytes()
            .starts_with(b".file-web-tmp-")
    }));
    assert_eq!(
        fixture
            .call(
                "POST",
                "/api/move",
                Some(json!({"source":"alias.txt","destination":"link/other.txt"}))
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fixture
            .call("DELETE", "/api/entry?path=folder", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        fixture
            .call("DELETE", "/api/entry?path=alias.txt", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("watch.txt")).unwrap(),
        "outside"
    );
}

#[tokio::test]
async fn text_capabilities_and_media_ranges() {
    let fixture = Fixture::new();
    fixture.fixture("active.svg", "<svg/>");
    fixture.fixture("video.mp4", "0123456789");
    fixture.fixture("large.txt", vec![b'a'; 1024 * 1024 + 1]);
    fixture.fixture("too-large.md", vec![b'a'; 16 * 1024 * 1024 + 1]);
    fixture.fixture("invalid.txt", [0xff, 0xfe]);
    let large = json_body(fixture.call("GET", "/api/info?path=large.txt", None).await).await;
    assert_eq!(large["size"], 1_048_577);
    assert_eq!(large["preview"], "text");
    assert_eq!(large["editable"], true);
    assert_eq!(
        fixture
            .call("GET", "/api/text?path=large.txt", None)
            .await
            .status(),
        StatusCode::OK
    );
    let huge = json_body(
        fixture
            .call("GET", "/api/info?path=too-large.md", None)
            .await,
    )
    .await;
    assert!(huge["preview"].is_null());
    assert_eq!(huge["editable"], false);
    assert_eq!(
        fixture
            .call("GET", "/api/text?path=too-large.md", None)
            .await
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        fixture
            .call("GET", "/api/text?path=invalid.txt", None)
            .await
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        fixture
            .call("GET", "/api/media?path=active.svg", None)
            .await
            .status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let download = fixture
        .call("GET", "/api/download?path=active.svg", None)
        .await;
    assert_eq!(
        download.headers()[header::CONTENT_TYPE],
        "application/octet-stream"
    );
    assert!(
        download.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );
    let ranged = |range: &'static str| {
        fixture.send(
            request("GET", "/api/media?path=video.mp4")
                .header(header::RANGE, range)
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
    };
    let part = ranged("bytes=3-5").await;
    assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.headers()[header::CONTENT_RANGE], "bytes 3-5/10");
    assert_eq!(part.headers()[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(to_bytes(part.into_body(), 1024).await.unwrap(), "345");
    assert_eq!(
        to_bytes(ranged("bytes=-2").await.into_body(), 1024)
            .await
            .unwrap(),
        "89"
    );
    assert_eq!(
        ranged("bytes=12-").await.status(),
        StatusCode::RANGE_NOT_SATISFIABLE
    );
}

#[tokio::test]
async fn opt_in_text_reads_and_saves_unclassified_files_without_reclassifying() {
    let fixture = Fixture::new();
    let path = "config.custom";
    let endpoint = "/api/text?path=config.custom&asText=true";
    fixture.fixture(path, "initial\n");
    for uri in [
        "/api/text?path=config.custom",
        "/api/text?path=config.custom&asText=false",
    ] {
        assert_eq!(
            fixture.call("GET", uri, None).await.status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }
    let response = fixture.call("GET", endpoint, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let current = json_body(response).await;
    assert_eq!(current["text"], "initial\n");
    assert!(current["version"].is_string());

    let mut save = json!({"path": path, "text": "新文本\n", "version": current["version"]});
    for flag in [None, Some(false)] {
        if let Some(flag) = flag {
            save["asText"] = json!(flag);
        }
        assert_eq!(
            fixture
                .call("PUT", "/api/text", Some(save.clone()))
                .await
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
    }
    save["asText"] = json!(true);
    let response = fixture.call("PUT", "/api/text", Some(save)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let saved = json_body(response).await;
    assert_ne!(saved["version"], current["version"]);
    let info = json_body(
        fixture
            .call("GET", "/api/info?path=config.custom", None)
            .await,
    )
    .await;
    for entry in [&saved, &info] {
        assert_eq!(entry["kind"], "file");
        assert_eq!(entry["preview"], Value::Null);
        assert_eq!(entry["mime"], Value::Null);
        assert_eq!(entry["editable"], false);
    }
    let reread = json_body(fixture.call("GET", endpoint, None).await).await;
    assert_eq!(reread["text"], "新文本\n");
    assert_eq!(reread["version"], saved["version"]);
    assert_eq!(
        fs::read_to_string(fixture.root.path().join(path)).unwrap(),
        "新文本\n"
    );

    fixture.fixture("replacement.custom", "新文本\n");
    fs::rename(
        fixture.root.path().join("replacement.custom"),
        fixture.root.path().join(path),
    )
    .unwrap();
    let stale =
        json!({"path": path, "text": "stale", "version": reread["version"], "asText": true});
    assert_eq!(
        fixture.call("PUT", "/api/text", Some(stale)).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        fs::read_to_string(fixture.root.path().join(path)).unwrap(),
        "新文本\n"
    );
}

#[tokio::test]
async fn opt_in_text_rejects_invalid_utf8_and_nul_on_read_and_save() {
    let fixture = Fixture::new();
    for (path, bytes) in [
        ("invalid.custom", &[0xff, 0xfe][..]),
        ("nul.custom", &b"has\0nul"[..]),
    ] {
        fixture.fixture(path, bytes);
        assert_eq!(
            fixture
                .call("GET", &format!("/api/text?path={path}&asText=true"), None)
                .await
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let save = json!({"path": path, "text": "valid replacement", "version": fixture.version(path), "asText": true});
        assert_eq!(
            fixture.call("PUT", "/api/text", Some(save)).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(fs::read(fixture.root.path().join(path)).unwrap(), bytes);
    }
}

#[tokio::test]
async fn opt_in_text_rejects_classified_files_and_non_regular_entries() {
    let fixture = Fixture::new();
    let media_and_text = ["image.PNG", "audio.mp3", "video.mp4", "notes.txt"];
    for path in media_and_text {
        fixture.fixture(path, "valid UTF-8\n");
    }
    fixture.fixture("target.custom", "target\n");
    symlink("target.custom", fixture.root.path().join("link.custom")).unwrap();
    fs::create_dir(fixture.root.path().join("directory.custom")).unwrap();
    let _socket = UnixListener::bind(fixture.root.path().join("socket.custom")).unwrap();
    for path in
        media_and_text
            .into_iter()
            .chain(["link.custom", "directory.custom", "socket.custom"])
    {
        assert_eq!(
            fixture
                .call("GET", &format!("/api/text?path={path}&asText=true"), None)
                .await
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "GET {path}"
        );
        let save = json!({"path": path, "text": "changed", "version": fixture.version(path), "asText": true});
        assert_eq!(
            fixture.call("PUT", "/api/text", Some(save)).await.status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "PUT {path}"
        );
    }
}

#[tokio::test]
async fn opt_in_text_keeps_the_16_mib_limit() {
    const MAX_TEXT: usize = 16 * 1024 * 1024;
    let fixture = Fixture::new();
    let path = "large.custom";
    let endpoint = "/api/text?path=large.custom&asText=true";
    let oversized = "x".repeat(MAX_TEXT + 1);
    fixture.fixture(path, &oversized);
    assert_eq!(
        fixture.call("GET", endpoint, None).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let save =
        json!({"path": path, "text": "small", "version": fixture.version(path), "asText": true});
    assert_eq!(
        fixture.call("PUT", "/api/text", Some(save)).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );

    let file = fs::OpenOptions::new()
        .write(true)
        .open(fixture.root.path().join(path))
        .unwrap();
    file.set_len(MAX_TEXT as u64).unwrap();
    assert_eq!(
        fixture.call("GET", endpoint, None).await.status(),
        StatusCode::OK
    );
    let save =
        json!({"path": path, "text": oversized, "version": fixture.version(path), "asText": true});
    assert_eq!(
        fixture.call("PUT", "/api/text", Some(save)).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        fs::metadata(fixture.root.path().join(path)).unwrap().len(),
        MAX_TEXT as u64
    );
}

#[tokio::test]
async fn uploads_are_streamed_bounded_and_non_overwriting() {
    let fixture = Fixture::new();
    let send = |data: Vec<u8>| {
        fixture.send(
            request("POST", "/api/upload?path=hello.txt")
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::from(data))
                .unwrap(),
        )
    };
    assert_eq!(
        send(vec![b'x'; 2 * 1024 * 1024 + 1]).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert!(!fixture.root.path().join("hello.txt").exists());
    assert_eq!(send(b"first".to_vec()).await.status(), StatusCode::CREATED);
    assert_eq!(
        send(b"overwrite".to_vec()).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        fs::read_to_string(fixture.root.path().join("hello.txt")).unwrap(),
        "first"
    );
}

#[test]
fn refuses_invalid_or_overlapping_settings() {
    let root = tempfile::tempdir().unwrap();
    let settings = |root, web_root, token: &str| Settings {
        root,
        web_root,
        token: token.into(),
        secure_cookies: true,
        upload_limit: 1,
    };
    assert!(App::new(settings("/".into(), "dist".into(), TOKEN)).is_err());
    assert!(App::new(settings("relative".into(), "dist".into(), TOKEN)).is_err());
    assert!(App::new(settings(root.path().into(), root.path().into(), TOKEN)).is_err());
    assert!(
        App::new(settings(
            root.path().into(),
            root.path().join("absent"),
            "short"
        ))
        .is_err()
    );
}
