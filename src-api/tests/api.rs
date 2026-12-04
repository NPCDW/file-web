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

    async fn check_transfer(
        &self,
        mode: &str,
        source: &str,
        destination: &str,
    ) -> axum::response::Response {
        self.call(
            "POST",
            "/api/transfer/check",
            Some(json!({"mode": mode, "source": source, "destination": destination})),
        )
        .await
    }

    async fn transfer(
        &self,
        mode: &str,
        source: &str,
        destination: &str,
        policy: Option<&str>,
    ) -> axum::response::Response {
        let mut body = json!({"source": source, "destination": destination});
        if let Some(policy) = policy {
            body["conflict"] = json!(policy);
        }
        self.call("POST", &format!("/api/{mode}"), Some(body)).await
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
async fn archive_downloads_keep_selected_directory_or_common_parent_as_top_level() {
    let fixture = Fixture::new();
    let team = fixture.root.path().join("project/team");
    for directory in ["docs/empty", "images", "other"] {
        fs::create_dir_all(team.join(directory)).unwrap();
    }
    fixture.fixture("project/team/docs/readme.txt", "hello");
    fixture.fixture("project/team/images/photo.png", [0, 12, 255]);
    fixture.fixture("project/team/other/notes.txt", "not selected");
    let cookie = fixture.login_cookie().await;
    let cases = [
        (
            ["project/team/docs"].as_slice(),
            "docs",
            [
                ("docs", true),
                ("docs/empty", true),
                ("docs/readme.txt", false),
            ]
            .as_slice(),
        ),
        (
            ["project/team/docs/empty"].as_slice(),
            "empty",
            [("empty", true)].as_slice(),
        ),
        (
            ["project/team/docs", "project/team/images"].as_slice(),
            "archive",
            [
                ("team/docs", true),
                ("team/docs/empty", true),
                ("team/docs/readme.txt", false),
                ("team/images", true),
                ("team/images/photo.png", false),
            ]
            .as_slice(),
        ),
        (
            ["project/team/docs/readme.txt", "project/team/docs"].as_slice(),
            "archive",
            [
                ("team/docs", true),
                ("team/docs/empty", true),
                ("team/docs/readme.txt", false),
            ]
            .as_slice(),
        ),
    ];
    for format in ["zip", "tar.gz"] {
        for (paths, stem, expected) in cases {
            let uri = start_archive(&fixture, &cookie, paths, format).await;
            assert_eq!(
                archive_outcome(&fixture, &cookie, &uri).await,
                json!({"state":"ready", "filename":format!("{stem}.{format}")})
            );
            let response = fixture
                .session_call(&cookie, "GET", &format!("{uri}/download"), None)
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            let data = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
            let mut members: Vec<_> = if format == "zip" {
                let mut zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
                (0..zip.len())
                    .map(|i| {
                        let member = zip.by_index(i).unwrap();
                        let name = member.name().unwrap();
                        (name.trim_end_matches('/').to_owned(), member.is_dir())
                    })
                    .collect()
            } else {
                let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(data.as_ref()));
                tar.entries()
                    .unwrap()
                    .map(|member| {
                        let member = member.unwrap();
                        let path = member.path().unwrap();
                        (
                            path.to_str().unwrap().trim_end_matches('/').to_owned(),
                            member.header().entry_type().is_dir(),
                        )
                    })
                    .collect()
            };
            members.sort_unstable();
            let actual: Vec<_> = members
                .iter()
                .map(|(name, dir)| (name.as_str(), *dir))
                .collect();
            assert_eq!(actual, expected, "{paths:?} ({format})");
        }
    }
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

async fn assert_api_error(response: axum::response::Response, status: StatusCode) {
    assert_eq!(response.status(), status);
    assert!(
        !json_body(response).await["error"]
            .as_str()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn transfer_check_is_authenticated_read_only_and_classifies_actual_entries() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    fixture.fixture("source.txt", "source");
    fixture.fixture("target.txt", "target");
    fs::hard_link(root.join("source.txt"), root.join("hard.txt")).unwrap();
    fs::create_dir(root.join("left")).unwrap();
    fs::create_dir(root.join("right")).unwrap();
    symlink("missing", root.join("link")).unwrap();
    symlink("right", root.join("directory-link")).unwrap();
    let _socket = UnixListener::bind(root.join("socket")).unwrap();

    let url = "/api/transfer/check";
    let request_body = json!({"mode": "copy", "source": "source.txt", "destination": "free.txt"});
    assert_api_error(
        fixture
            .send(
                request("POST", url)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(request_body.to_string()))
                    .unwrap(),
            )
            .await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let cookie = fixture.login_cookie().await;
    let response = fixture
        .session_call(&cookie, "POST", url, Some(request_body))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(json_body(response).await, json!({"conflict": null}));

    for (mode, source, destination, conflict) in [
        ("copy", "source.txt", "target.txt", "file"),
        ("move", "left", "right", "directory"),
        ("move", "source.txt", "source.txt", "self"),
        ("copy", "source.txt", "hard.txt", "self"),
        ("copy", "left", "left", "self"),
        ("move", "link", "link", "self"),
        ("copy", "source.txt", "right", "other"),
        ("move", "left", "target.txt", "other"),
        ("copy", "source.txt", "link", "other"),
        ("move", "source.txt", "socket", "other"),
        ("move", "link", "target.txt", "other"),
    ] {
        let response = fixture.check_transfer(mode, source, destination).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "{source} -> {destination}"
        );
        assert_eq!(json_body(response).await, json!({"conflict": conflict}));
    }
    for (mode, source, destination, status) in [
        ("copy", "missing", "missing", StatusCode::NOT_FOUND),
        ("move", "source.txt", "missing/child", StatusCode::NOT_FOUND),
        ("copy", "", "target.txt", StatusCode::BAD_REQUEST),
        (
            "move",
            "source.txt",
            "right/../target.txt",
            StatusCode::BAD_REQUEST,
        ),
        (
            "move",
            "source.txt",
            "directory-link/child",
            StatusCode::BAD_REQUEST,
        ),
        (
            "copy",
            "directory-link/child",
            "target.txt",
            StatusCode::BAD_REQUEST,
        ),
        ("copy", "left", "left/nested/child", StatusCode::CONFLICT),
        (
            "copy",
            "link",
            "target.txt",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            "copy",
            "socket",
            "target.txt",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            "invalid",
            "source.txt",
            "target.txt",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        assert_api_error(
            fixture.check_transfer(mode, source, destination).await,
            status,
        )
        .await;
    }
    assert!(!root.join("free.txt").exists());
    assert_eq!(fs::read(root.join("source.txt")).unwrap(), b"source");
    assert_eq!(fs::read(root.join("target.txt")).unwrap(), b"target");
    assert_eq!(fs::read_dir(root.join("left")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(root).unwrap().count(), 8);
}

#[tokio::test]
async fn transfer_file_policies_preserve_legacy_errors_and_reject_stale_confirmation() {
    for (mode, success) in [("copy", StatusCode::CREATED), ("move", StatusCode::OK)] {
        let fixture = Fixture::new();
        let root = fixture.root.path();
        fixture.fixture("source.txt", "source");
        fixture.fixture("target.txt", "target");
        fs::hard_link(root.join("target.txt"), root.join("target-alias.txt")).unwrap();
        for destination in ["source.txt", "target.txt"] {
            assert_api_error(
                fixture
                    .transfer(mode, "source.txt", destination, None)
                    .await,
                StatusCode::CONFLICT,
            )
            .await;
        }
        for policy in ["overwrite", "rename", "merge-overwrite", "merge-rename"] {
            assert_api_error(
                fixture
                    .transfer(mode, "source.txt", "vacant.txt", Some(policy))
                    .await,
                StatusCode::CONFLICT,
            )
            .await;
            assert!(!root.join("vacant.txt").exists());
        }
        for invalid in [json!("skip"), Value::Null] {
            let response = fixture
                .call(
                    "POST",
                    &format!("/api/{mode}"),
                    Some(json!({
                        "source": "source.txt", "destination": "target.txt", "conflict": invalid
                    })),
                )
                .await;
            assert_api_error(response, StatusCode::UNPROCESSABLE_ENTITY).await;
        }
        let response = fixture
            .transfer(mode, "source.txt", "target.txt", Some("overwrite"))
            .await;
        assert_eq!(response.status(), success);
        let entry = json_body(response).await;
        assert_eq!(entry["path"], "target.txt");
        assert_eq!(entry["kind"], "file");
        assert_eq!(fs::read(root.join("target.txt")).unwrap(), b"source");
        assert_eq!(fs::read(root.join("target-alias.txt")).unwrap(), b"target");
        assert_eq!(root.join("source.txt").exists(), mode == "copy");

        // Near-limit multibyte names must still produce a valid, distinct Entry path.
        let filename = format!("{}.txt", "测".repeat(83));
        fixture.fixture("new-source", "renamed");
        fixture.fixture(&filename, "original");
        let response = fixture
            .transfer(mode, "new-source", &filename, Some("rename"))
            .await;
        assert_eq!(response.status(), success);
        let entry = json_body(response).await;
        let renamed = entry["path"].as_str().unwrap();
        assert_ne!(renamed, filename);
        assert!(renamed.starts_with('测') && renamed.ends_with(".txt"));
        assert!(renamed.len() <= 255);
        assert_eq!(fs::read(root.join(renamed)).unwrap(), b"renamed");
        assert_eq!(fs::read(root.join(filename)).unwrap(), b"original");
        assert_eq!(root.join("new-source").exists(), mode == "copy");
    }
}

#[tokio::test]
async fn transfer_rename_handles_self_and_other_without_following_links() {
    for (mode, success) in [("copy", StatusCode::CREATED), ("move", StatusCode::OK)] {
        let fixture = Fixture::new();
        let root = fixture.root.path();
        fixture.fixture("file.txt", "data");
        fs::hard_link(root.join("file.txt"), root.join("alias.txt")).unwrap();
        fs::create_dir(root.join("folder.txt")).unwrap();
        fixture.fixture("folder.txt/child", "child");
        for (source, destination) in [
            ("file.txt", "alias.txt"),
            ("file.txt", "file.txt"),
            ("folder.txt", "folder.txt"),
        ] {
            for policy in ["overwrite", "merge-overwrite", "merge-rename"] {
                assert_api_error(
                    fixture
                        .transfer(mode, source, destination, Some(policy))
                        .await,
                    StatusCode::CONFLICT,
                )
                .await;
            }
        }
        let response = fixture
            .transfer(mode, "file.txt", "file.txt", Some("rename"))
            .await;
        assert_eq!(response.status(), success);
        let entry = json_body(response).await;
        let renamed = entry["path"].as_str().unwrap();
        assert_ne!(renamed, "file.txt");
        assert!(renamed.starts_with("file") && renamed.ends_with(".txt"));
        assert_eq!(fs::read(root.join(renamed)).unwrap(), b"data");
        assert_eq!(fs::read(root.join("alias.txt")).unwrap(), b"data");
        assert_eq!(root.join("file.txt").exists(), mode == "copy");

        let response = fixture
            .transfer(mode, "folder.txt", "folder.txt", Some("rename"))
            .await;
        assert_eq!(response.status(), success);
        let entry = json_body(response).await;
        let renamed = entry["path"].as_str().unwrap();
        assert_eq!(entry["kind"], "directory");
        assert_ne!(renamed, "folder.txt");
        assert!(renamed.starts_with("folder.txt"));
        assert_eq!(
            fs::read(root.join(renamed).join("child")).unwrap(),
            b"child"
        );
        assert_eq!(root.join("folder.txt").exists(), mode == "copy");

        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("safe.txt");
        fs::write(&outside_file, "outside").unwrap();
        symlink(&outside_file, root.join("out.txt")).unwrap();
        fixture.fixture("safe-source.txt", "inside");
        assert_api_error(
            fixture
                .transfer(mode, "safe-source.txt", "out.txt", Some("overwrite"))
                .await,
            StatusCode::CONFLICT,
        )
        .await;
        let response = fixture
            .transfer(mode, "safe-source.txt", "out.txt", Some("rename"))
            .await;
        assert_eq!(response.status(), success);
        let entry = json_body(response).await;
        assert_eq!(
            fs::read(root.join(entry["path"].as_str().unwrap())).unwrap(),
            b"inside"
        );
        assert_eq!(fs::read_link(root.join("out.txt")).unwrap(), outside_file);
        assert_eq!(fs::read(&outside_file).unwrap(), b"outside");
        if mode == "move" {
            let response = fixture
                .transfer(mode, "out.txt", "out.txt", Some("rename"))
                .await;
            assert_eq!(response.status(), success);
            let entry = json_body(response).await;
            assert_eq!(entry["kind"], "symlink");
            let renamed = entry["path"].as_str().unwrap();
            assert_eq!(fs::read_link(root.join(renamed)).unwrap(), outside_file);
            assert!(!root.join("out.txt").is_symlink());
            assert_eq!(
                fixture
                    .transfer(mode, renamed, "legacy-link", None)
                    .await
                    .status(),
                success
            );
            assert_eq!(
                fs::read_link(root.join("legacy-link")).unwrap(),
                outside_file
            );
        }
    }
}

#[tokio::test]
async fn transfer_merges_nested_directories_and_keeps_unrelated_target_entries() {
    for (mode, success) in [("copy", StatusCode::CREATED), ("move", StatusCode::OK)] {
        for policy in ["merge-overwrite", "merge-rename"] {
            let fixture = Fixture::new();
            let root = fixture.root.path();
            fs::create_dir_all(root.join("source/nested/empty")).unwrap();
            fs::create_dir_all(root.join("target/nested")).unwrap();
            fixture.fixture("source/nested/shared.txt", "new");
            fixture.fixture("source/nested/new.txt", "added");
            fixture.fixture("source/root.txt", "root item");
            fixture.fixture("target/nested/shared.txt", "old");
            fixture.fixture("target/nested/only-target", "keep");
            symlink("missing", root.join("target/nested/target-link")).unwrap();
            let inode = fs::metadata(root.join("target")).unwrap().ino();
            let response = fixture
                .transfer(mode, "source", "target", Some(policy))
                .await;
            assert_eq!(response.status(), success);
            let entry = json_body(response).await;
            assert_eq!(entry["path"], "target");
            assert_eq!(entry["kind"], "directory");
            assert_eq!(fs::metadata(root.join("target")).unwrap().ino(), inode);
            assert_eq!(
                fs::read(root.join("target/nested/new.txt")).unwrap(),
                b"added"
            );
            assert_eq!(
                fs::read(root.join("target/root.txt")).unwrap(),
                b"root item"
            );
            assert!(root.join("target/nested/empty").is_dir());
            assert_eq!(
                fs::read(root.join("target/nested/only-target")).unwrap(),
                b"keep"
            );
            assert!(root.join("target/nested/target-link").is_symlink());
            let target_nested = root.join("target/nested");
            if policy == "merge-overwrite" {
                assert_eq!(fs::read(target_nested.join("shared.txt")).unwrap(), b"new");
                assert_eq!(fs::read_dir(&target_nested).unwrap().count(), 5);
            } else {
                assert_eq!(fs::read(target_nested.join("shared.txt")).unwrap(), b"old");
                let renamed: Vec<_> = fs::read_dir(&target_nested)
                    .unwrap()
                    .map(|entry| entry.unwrap())
                    .filter(|entry| {
                        let name = entry.file_name();
                        let name = name.to_str().unwrap();
                        name.starts_with("shared") && name.ends_with(".txt") && name != "shared.txt"
                    })
                    .collect();
                assert_eq!(renamed.len(), 1);
                assert_eq!(fs::read(renamed[0].path()).unwrap(), b"new");
                assert_eq!(fs::read_dir(&target_nested).unwrap().count(), 6);
            }
            assert_eq!(root.join("source").exists(), mode == "copy");
        }
    }
}

#[tokio::test]
async fn transfer_merges_prevalidate_incompatible_and_hardlinked_children() {
    use rustix::fs::{CWD, Mode, mkfifoat};

    for mismatch in [
        "directory",
        "target-link",
        "source-link",
        "source-fifo",
        "hardlink",
    ] {
        let fixture = Fixture::new();
        let root = fixture.root.path();
        fs::create_dir_all(root.join("source/nested")).unwrap();
        fs::create_dir_all(root.join("target/nested")).unwrap();
        fixture.fixture("source/otherwise-movable", "first");
        fixture.fixture("target/keep", "original");
        let source = root.join("source/nested/collision");
        let target = root.join("target/nested/collision");
        match mismatch {
            "directory" => {
                fs::write(&source, "incoming file").unwrap();
                fs::create_dir(&target).unwrap();
            }
            "target-link" => {
                fs::write(&source, "incoming file").unwrap();
                symlink("missing", &target).unwrap();
            }
            "source-link" => {
                symlink("missing", &source).unwrap();
                fs::write(&target, "kept").unwrap();
            }
            "source-fifo" => {
                mkfifoat(CWD, &source, Mode::RUSR | Mode::WUSR).unwrap();
                fs::write(&target, "kept").unwrap();
            }
            "hardlink" => {
                fs::write(&source, "same inode").unwrap();
                fs::hard_link(&source, &target).unwrap();
            }
            _ => unreachable!(),
        }
        let original_source = fs::symlink_metadata(&source).unwrap().ino();
        let original_target = fs::symlink_metadata(&target).unwrap().ino();
        for mode in ["copy", "move"] {
            for policy in ["merge-overwrite", "merge-rename"] {
                if mismatch == "hardlink" && policy == "merge-rename" {
                    continue;
                }
                assert_api_error(
                    fixture
                        .transfer(mode, "source", "target", Some(policy))
                        .await,
                    StatusCode::CONFLICT,
                )
                .await;
                assert_eq!(
                    fs::symlink_metadata(&source).unwrap().ino(),
                    original_source
                );
                assert_eq!(
                    fs::symlink_metadata(&target).unwrap().ino(),
                    original_target
                );
                assert_eq!(fs::read(root.join("target/keep")).unwrap(), b"original");
                assert!(!root.join("target/otherwise-movable").exists());
                assert!(root.join("source/otherwise-movable").exists());
            }
        }
        if mismatch == "hardlink" {
            let response = fixture
                .transfer("move", "source", "target", Some("merge-rename"))
                .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(!root.join("source").exists());
            assert_eq!(fs::metadata(&target).unwrap().ino(), original_target);
            assert_eq!(fs::read_dir(root.join("target/nested")).unwrap().count(), 2);
        }
    }
}

#[tokio::test]
async fn transfer_rejects_directory_overlap_and_cleans_up_a_failed_copy() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    fs::create_dir_all(root.join("parent/source/nested")).unwrap();
    fixture.fixture("parent/source/file", "source");
    symlink("missing", root.join("parent/source/nested/link")).unwrap();
    for mode in ["copy", "move"] {
        let check = fixture
            .check_transfer(mode, "parent/source", "parent")
            .await;
        assert_eq!(check.status(), StatusCode::OK);
        assert_eq!(json_body(check).await, json!({"conflict": "directory"}));
        for policy in ["merge-overwrite", "merge-rename"] {
            assert_api_error(
                fixture
                    .transfer(mode, "parent/source", "parent", Some(policy))
                    .await,
                StatusCode::CONFLICT,
            )
            .await;
        }
        assert_api_error(
            fixture
                .transfer(
                    mode,
                    "parent/source",
                    "parent/source/nested",
                    Some("rename"),
                )
                .await,
            StatusCode::CONFLICT,
        )
        .await;
    }
    fixture.fixture("occupied", "original");
    assert_api_error(
        fixture
            .transfer("copy", "parent/source", "occupied", Some("rename"))
            .await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
    )
    .await;
    assert_eq!(fs::read(root.join("occupied")).unwrap(), b"original");
    assert_eq!(
        fs::read(root.join("parent/source/file")).unwrap(),
        b"source"
    );
    assert!(!root.join("parent/file").exists());
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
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
