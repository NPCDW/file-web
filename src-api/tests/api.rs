use std::fs;
use std::io::{Cursor, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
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
async fn archive_request_id_is_idempotent_for_the_same_session_and_selection() {
    let fixture = Fixture::new();
    fixture.fixture("example", "text");
    let cookie = fixture.login_cookie().await;
    for format in ["zip", "tar.gz"] {
        let id = format.replace('.', "-");
        for field in ["requestId", "request_id"] {
            let body = json!({"paths": ["example"], "format": format, (field): id});
            let response = fixture
                .session_call(&cookie, "POST", "/api/archives", Some(body))
                .await;
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            assert_eq!(json_body(response).await["id"], id);
        }
        let changed = json!({"paths": ["other"], "format": format, "requestId": id});
        assert_eq!(
            fixture
                .session_call(&cookie, "POST", "/api/archives", Some(changed))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        let uri = format!("/api/archives/{id}");
        assert_eq!(
            archive_outcome(&fixture, &cookie, &uri).await["state"],
            "ready"
        );
    }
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
        let ready = archive_outcome(&fixture, &cookie, &uri).await;
        assert_eq!(ready["state"], "ready");
        assert_eq!(ready["filename"], format!("archive.{format}"));
        assert!(
            ready["expiresAt"]
                .as_u64()
                .is_some_and(|expires| expires > 0)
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
            let ready = archive_outcome(&fixture, &cookie, &uri).await;
            assert_eq!(ready["state"], "ready");
            assert_eq!(ready["filename"], format!("{stem}.{format}"));
            assert!(
                ready["expiresAt"]
                    .as_u64()
                    .is_some_and(|expires| expires > 0)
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
    let stale = fixture.call("PUT", "/api/text", Some(saved)).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let stale = json_body(stale).await;
    assert_eq!(stale["code"], "versionConflict");
    assert_eq!(stale["outcome"], "notApplied");
    assert_eq!(stale["paths"], json!(["documents/hello world.md"]));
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
    let copy = transfer("/api/copy", "documents", "backup").await;
    assert_eq!(copy.status(), StatusCode::CREATED);
    let copy = json_body(copy).await;
    assert_eq!(copy["path"], "backup");
    assert_eq!(copy["kind"], "directory");
    assert_eq!(copy["itemCount"], 2);
    assert_eq!(copy["changedPaths"], json!([]));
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
async fn copies_reserve_path_bytes_for_descendants_even_when_renamed() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    fs::create_dir(root.join("tree")).unwrap();
    let child = "文".repeat(78);
    fixture.fixture(&format!("tree/{child}"), "text");
    let prefix = format!("{}/", "x".repeat(255)).repeat(15);
    fs::create_dir_all(root.join(&prefix)).unwrap();
    let target = format!("{prefix}{}", "t".repeat(20));
    assert_eq!(target.len() + 1 + child.len(), 4095);
    let too_long = format!("{target}t");
    assert_api_error(
        fixture.transfer("copy", "tree", &too_long, None).await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(!root.join(&too_long).exists());
    for policy in [None, Some("rename")] {
        let response = fixture.transfer("copy", "tree", &target, policy).await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let result = json_body(response).await;
        let path = result["path"].as_str().unwrap();
        assert_eq!(path == target, policy.is_none());
        assert!(path.len() + 1 + child.len() <= 4095);
        assert_eq!(fs::read_dir(root.join(path)).unwrap().count(), 1);
    }
}

#[tokio::test]
async fn nested_paths_are_checked_for_copies_and_reported_after_a_move() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    fs::create_dir(root.join("reports")).unwrap();
    fixture.fixture("reports/note.txt", "text");
    let parent = "d/".repeat(127);
    fs::create_dir_all(root.join(&parent)).unwrap();
    let target = format!("{parent}reports");
    let check = fixture
        .call(
            "POST",
            "/api/transfer/check",
            Some(json!({
                "mode": "copy", "source": "reports", "destination": target, "includeCount": true
            })),
        )
        .await;
    assert_api_error(check, StatusCode::BAD_REQUEST).await;
    assert_api_error(
        fixture.transfer("copy", "reports", &target, None).await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(!root.join(&target).exists());
    let valid = format!("{}copy", "d/".repeat(126));
    assert_eq!(
        fixture
            .transfer("copy", "reports", &valid, None)
            .await
            .status(),
        StatusCode::CREATED
    );
    assert!(root.join(valid).join("note.txt").is_file());

    assert_eq!(
        fixture
            .transfer("move", "reports", &target, None)
            .await
            .status(),
        StatusCode::OK
    );
    let page = json_body(
        fixture
            .call("GET", &format!("/api/list?path={target}"), None)
            .await,
    )
    .await;
    assert_eq!(page["total"], 0);
    assert_eq!(page["skippedPaths"], 1);
    assert_eq!(
        fs::read(root.join(target).join("note.txt")).unwrap(),
        b"text"
    );
}

#[tokio::test]
async fn cursor_listing_is_stable_bounded_and_scoped_to_the_session_and_query() {
    let fixture = Fixture::new();
    fixture.fixture(r"unsupported\name", "hidden");
    fixture.fixture(".file-web-tmp-skip", "reserved");
    for index in 0..7 {
        fixture.fixture(&format!("file-{index}.txt"), "text\n");
    }
    fs::create_dir(fixture.root.path().join("directory")).unwrap();
    let cookie = fixture.login_cookie().await;
    let first = json_body(
        fixture
            .session_call(&cookie, "GET", "/api/list?limit=3", None)
            .await,
    )
    .await;
    assert_eq!(first["total"], 8);
    assert_eq!(first["skippedPaths"], 1);
    let cursor = first["nextCursor"].as_str().unwrap();
    let cursor_query = format!("/api/list?limit=3&cursor={cursor}");
    let second = json_body(
        fixture
            .session_call(&cookie, "GET", &cursor_query, None)
            .await,
    )
    .await;
    assert_eq!(second["skippedPaths"], 1);
    assert_eq!(second["entries"][0]["name"], "file-2.txt");
    assert_eq!(second["entries"][1]["name"], "file-3.txt");
    let replay = fixture
        .session_call(&cookie, "GET", &cursor_query, None)
        .await;
    assert_eq!(json_body(replay).await, second);
    let last_query = format!(
        "/api/list?limit=3&cursor={}",
        second["nextCursor"].as_str().unwrap()
    );
    for _ in 0..2 {
        let last = json_body(
            fixture
                .session_call(&cookie, "GET", &last_query, None)
                .await,
        )
        .await;
        assert_eq!(last["entries"][1]["name"], "file-6.txt");
        assert_eq!(last["nextCursor"], Value::Null);
    }
    assert_eq!(
        fixture.call("GET", &cursor_query, None).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        fixture
            .session_call(
                &cookie,
                "GET",
                "/api/list?limit=3&sort=size&cursor=bogus",
                None
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fixture
            .session_call(
                &cookie,
                "GET",
                &format!("/api/list?limit=3&filter=file&cursor={cursor}"),
                None
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fixture
            .session_call(&cookie, "GET", "/api/list?limit=0", None)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fixture
            .session_call(&cookie, "GET", "/api/list?limit=201", None)
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn list_cursors_reject_directory_replacement_and_directory_picker_filters_files_server_side()
{
    let fixture = Fixture::new();
    for index in 0..4 {
        fixture.fixture(&format!("item-{index}.txt"), "text\n");
    }
    fs::create_dir(fixture.root.path().join("folder")).unwrap();
    let cookie = fixture.login_cookie().await;
    let directories = json_body(
        fixture
            .session_call(
                &cookie,
                "GET",
                "/api/list?limit=2&directoriesOnly=true",
                None,
            )
            .await,
    )
    .await;
    assert_eq!(directories["total"], 1);
    assert_eq!(directories["entries"][0]["name"], "folder");

    let first = json_body(
        fixture
            .session_call(&cookie, "GET", "/api/list?limit=2", None)
            .await,
    )
    .await;
    let cursor = first["nextCursor"].as_str().unwrap();
    fs::rename(
        fixture.root.path().join("folder"),
        fixture.root.path().join("moved-folder"),
    )
    .unwrap();
    let response = fixture
        .session_call(
            &cookie,
            "GET",
            &format!("/api/list?limit=2&cursor={cursor}"),
            None,
        )
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn saving_a_hard_linked_text_file_updates_every_link_without_replacing_its_inode() {
    let fixture = Fixture::new();
    fixture.fixture("shared.txt", "before\n");
    fs::hard_link(
        fixture.root.path().join("shared.txt"),
        fixture.root.path().join("alias.txt"),
    )
    .unwrap();
    let original_inode = fs::metadata(fixture.root.path().join("shared.txt"))
        .unwrap()
        .ino();
    let opened = json_body(fixture.call("GET", "/api/text?path=shared.txt", None).await).await;
    let saved = fixture
        .call(
            "PUT",
            "/api/text",
            Some(json!({
                "path":"shared.txt",
                "text":"after\n",
                "version":opened["version"]
            })),
        )
        .await;
    assert_eq!(saved.status(), StatusCode::OK);
    assert_eq!(
        fs::read(fixture.root.path().join("shared.txt")).unwrap(),
        b"after\n"
    );
    assert_eq!(
        fs::read(fixture.root.path().join("alias.txt")).unwrap(),
        b"after\n"
    );
    assert_eq!(
        fs::metadata(fixture.root.path().join("shared.txt"))
            .unwrap()
            .ino(),
        original_inode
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
    fs::create_dir(root.join("tree")).unwrap();
    fs::write(root.join("tree/one.txt"), "one").unwrap();
    fs::create_dir(root.join("tree/nested")).unwrap();
    fs::write(root.join("tree/nested/two.txt"), "two").unwrap();
    let counted = fixture
        .session_call(
            &cookie,
            "POST",
            url,
            Some(json!({
                "mode": "copy",
                "source": "tree",
                "destination": "free-tree",
                "includeCount": true
            })),
        )
        .await;
    assert_eq!(counted.status(), StatusCode::OK);
    assert_eq!(
        json_body(counted).await,
        json!({"conflict": null, "itemCount": 4})
    );
    for response in [
        fixture
            .session_call(&cookie, "POST", url, Some(request_body))
            .await,
        fixture.check_transfer("copy", "link", "free.txt").await,
        fixture.check_transfer("copy", "socket", "free.txt").await,
    ] {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(json_body(response).await, json!({"conflict": null}));
    }

    for (mode, source, destination, conflict) in [
        ("copy", "source.txt", "target.txt", "file"),
        ("move", "left", "right", "directory"),
        ("move", "source.txt", "source.txt", "self"),
        ("copy", "source.txt", "hard.txt", "self"),
        ("copy", "left", "left", "self"),
        ("move", "link", "link", "self"),
        ("copy", "link", "link", "self"),
        ("copy", "source.txt", "right", "other"),
        ("move", "left", "target.txt", "other"),
        ("copy", "source.txt", "link", "other"),
        ("copy", "link", "target.txt", "other"),
        ("copy", "link", "directory-link", "other"),
        ("copy", "directory-link", "right", "other"),
        ("move", "source.txt", "socket", "other"),
        ("copy", "socket", "target.txt", "other"),
        ("copy", "socket", "socket", "self"),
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
    assert_eq!(fs::read_dir(root).unwrap().count(), 9);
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
        for policy in ["overwrite", "rename"] {
            assert_api_error(
                fixture
                    .transfer(mode, "source.txt", "vacant.txt", Some(policy))
                    .await,
                StatusCode::CONFLICT,
            )
            .await;
            assert!(!root.join("vacant.txt").exists());
        }
        for invalid in [
            json!("skip"),
            json!("merge-overwrite"),
            json!("merge-rename"),
            Value::Null,
        ] {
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
        symlink("./child", root.join("folder.txt/link")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("safe.txt");
        fs::write(&outside_file, "outside").unwrap();
        symlink(&outside_file, root.join("out.txt")).unwrap();
        fixture.fixture("safe-source.txt", "inside");
        for (source, destination) in [
            ("file.txt", "alias.txt"),
            ("file.txt", "file.txt"),
            ("folder.txt", "folder.txt"),
            ("safe-source.txt", "out.txt"),
            ("out.txt", "safe-source.txt"),
            ("out.txt", "folder.txt/link"),
            ("out.txt", "out.txt"),
        ] {
            assert_api_error(
                fixture
                    .transfer(mode, source, destination, Some("overwrite"))
                    .await,
                StatusCode::CONFLICT,
            )
            .await;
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
        assert_eq!(
            fs::read_link(root.join(renamed).join("link"))
                .unwrap()
                .as_os_str(),
            "./child"
        );
        assert_eq!(root.join("folder.txt").exists(), mode == "copy");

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
        let response = fixture
            .transfer(mode, "out.txt", "out.txt", Some("rename"))
            .await;
        assert_eq!(response.status(), success);
        let entry = json_body(response).await;
        assert_eq!(entry["kind"], "symlink");
        let renamed = entry["path"].as_str().unwrap();
        assert_ne!(renamed, "out.txt");
        assert_eq!(fs::read_link(root.join(renamed)).unwrap(), outside_file);

        let response = fixture.transfer(mode, renamed, "legacy-link", None).await;
        assert_eq!(response.status(), success);
        let legacy_entry = json_body(response).await;
        assert_eq!(legacy_entry["path"], "legacy-link");
        assert_eq!(legacy_entry["kind"], "symlink");
        assert_eq!(
            fs::read_link(root.join("legacy-link")).unwrap(),
            outside_file
        );
        for source in ["out.txt", renamed] {
            if mode == "copy" {
                assert_eq!(fs::read_link(root.join(source)).unwrap(), outside_file);
            } else {
                assert_eq!(
                    fs::symlink_metadata(root.join(source)).unwrap_err().kind(),
                    std::io::ErrorKind::NotFound
                );
            }
        }
        assert_eq!(fs::read(&outside_file).unwrap(), b"outside");
    }
}

#[tokio::test]
async fn transfer_directory_conflicts_only_allow_rename_and_do_not_merge_or_traverse_on_move() {
    use rustix::fs::{CWD, Mode, mkfifoat};

    let fixture = Fixture::new();
    let root = fixture.root.path();
    fs::create_dir_all(root.join("source/nested")).unwrap();
    fs::create_dir_all(root.join("clean/nested")).unwrap();
    fs::create_dir_all(root.join("target/nested")).unwrap();
    fixture.fixture("source/nested/shared.txt", "from-move");
    symlink("missing", root.join("source/nested/source-link")).unwrap();
    mkfifoat(
        CWD,
        root.join("source/nested/source-fifo"),
        Mode::RUSR | Mode::WUSR,
    )
    .unwrap();
    fixture.fixture("clean/nested/shared.txt", "from-copy");
    fixture.fixture("target/nested/shared.txt", "keep");
    symlink("missing", root.join("target/nested/target-link")).unwrap();
    let target_inode = fs::metadata(root.join("target")).unwrap().ino();

    for mode in ["copy", "move"] {
        let check = fixture.check_transfer(mode, "source", "target").await;
        assert_eq!(check.status(), StatusCode::OK);
        assert_eq!(json_body(check).await, json!({"conflict": "directory"}));
        for policy in [None, Some("overwrite")] {
            assert_api_error(
                fixture.transfer(mode, "source", "target", policy).await,
                StatusCode::CONFLICT,
            )
            .await;
        }
        for removed_policy in ["merge-overwrite", "merge-rename"] {
            assert_api_error(
                fixture
                    .transfer(mode, "source", "target", Some(removed_policy))
                    .await,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
        }
    }

    let moved = fixture
        .transfer("move", "source", "target", Some("rename"))
        .await;
    assert_eq!(moved.status(), StatusCode::OK);
    let moved_entry = json_body(moved).await;
    let moved_path = moved_entry["path"].as_str().unwrap();
    assert_eq!(moved_entry["kind"], "directory");
    assert_ne!(moved_path, "target");
    assert!(moved_path.starts_with("target ("));
    assert!(!root.join("source").exists());
    assert_eq!(
        fs::read(root.join(moved_path).join("nested/shared.txt")).unwrap(),
        b"from-move"
    );
    assert!(
        root.join(moved_path)
            .join("nested/source-link")
            .is_symlink()
    );

    let copied = fixture
        .transfer("copy", "clean", "target", Some("rename"))
        .await;
    assert_eq!(copied.status(), StatusCode::CREATED);
    let copied_entry = json_body(copied).await;
    let copied_path = copied_entry["path"].as_str().unwrap();
    assert_eq!(copied_entry["kind"], "directory");
    assert_ne!(copied_path, "target");
    assert_ne!(copied_path, moved_path);
    assert!(copied_path.starts_with("target ("));
    assert!(root.join("clean").exists());
    assert_eq!(
        fs::read(root.join(copied_path).join("nested/shared.txt")).unwrap(),
        b"from-copy"
    );

    assert_eq!(
        fs::metadata(root.join("target")).unwrap().ino(),
        target_inode
    );
    assert_eq!(
        fs::read(root.join("target/nested/shared.txt")).unwrap(),
        b"keep"
    );
    assert!(root.join("target/nested/target-link").is_symlink());
}

fn create_special_nodes(dir: &Path) -> (UnixListener, Vec<&'static str>) {
    use rustix::fs::{CWD, FileType, Mode, makedev, mkfifoat, mknodat};
    use rustix::io::Errno;

    let mode = Mode::RUSR | Mode::WUSR;
    mkfifoat(CWD, dir.join("fifo"), mode).unwrap();
    let listener = UnixListener::bind(dir.join("socket")).unwrap();
    listener.set_nonblocking(true).unwrap();
    symlink("./missing", dir.join("link")).unwrap();
    let mut names = vec!["fifo", "socket", "link"];
    // Only create device nodes in this fixture; never open them or require privileges.
    for (name, kind, dev) in [
        ("char", FileType::CharacterDevice, makedev(1, 3)),
        ("block", FileType::BlockDevice, makedev(0, 42)),
    ] {
        match mknodat(CWD, dir.join(name), kind, mode, dev) {
            Ok(()) => names.push(name),
            Err(err @ (Errno::PERM | Errno::ACCESS | Errno::OPNOTSUPP)) => {
                eprintln!("skipping {name} device fixture: {err}");
            }
            Err(err) => panic!("could not create {name} device fixture: {err}"),
        }
    }
    (listener, names)
}

fn assert_copied_node(source: &Path, destination: &Path) {
    let original = fs::symlink_metadata(source).unwrap();
    let copy = fs::symlink_metadata(destination).unwrap();
    let kind = original.file_type();
    assert_eq!(copy.file_type(), kind, "{destination:?}");
    assert_ne!(copy.ino(), original.ino(), "{destination:?}");
    if kind.is_char_device() || kind.is_block_device() {
        assert_eq!(copy.rdev(), original.rdev(), "{destination:?}");
    } else if kind.is_symlink() {
        assert_eq!(
            fs::read_link(destination).unwrap().as_os_str(),
            fs::read_link(source).unwrap().as_os_str(),
        );
    } else if kind.is_socket() {
        assert_eq!(
            UnixStream::connect(destination).unwrap_err().kind(),
            ErrorKind::ConnectionRefused,
        );
    }
}

fn assert_listener_at(listener: &UnixListener, path: &Path) {
    let _client = UnixStream::connect(path).unwrap();
    listener.accept().unwrap();
}

fn without_fifo_peer(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime
        .block_on(async { tokio::time::timeout(std::time::Duration::from_secs(5), test).await });
    // An accidental blocking FIFO open cannot be cancelled; don't hang in runtime drop.
    runtime.shutdown_background();
    result.expect("transfer waited for a FIFO peer");
}

async fn check_special_node_transfers(mode: &str, success: StatusCode) {
    for policy in [None, Some("rename")] {
        let fixture = Fixture::new();
        let root = fixture.root.path();
        fs::create_dir(root.join("to")).unwrap();
        let (listener, names) = create_special_nodes(root);
        for name in names {
            let source = root.join(name);
            let original = fs::symlink_metadata(&source).unwrap();
            let destination = format!("to/{name}");
            let occupied_inode = policy.map(|_| {
                fixture.fixture(&destination, "keep");
                fs::metadata(root.join(&destination)).unwrap().ino()
            });
            let check = fixture.check_transfer(mode, name, &destination).await;
            assert_eq!(check.status(), StatusCode::OK, "check {mode} {name}");
            assert_eq!(
                json_body(check).await,
                json!({"conflict": policy.map(|_| "other")})
            );
            if policy.is_some() {
                for (from, to, conflict) in [
                    (name, destination.as_str(), None),
                    (name, destination.as_str(), Some("overwrite")),
                    (destination.as_str(), name, Some("overwrite")),
                ] {
                    assert_api_error(
                        fixture.transfer(mode, from, to, conflict).await,
                        StatusCode::CONFLICT,
                    )
                    .await;
                }
            }

            let response = fixture.transfer(mode, name, &destination, policy).await;
            assert_eq!(response.status(), success, "{mode} {name} ({policy:?})");
            let entry = json_body(response).await;
            assert_eq!(
                entry["kind"],
                if original.is_symlink() {
                    "symlink"
                } else {
                    "other"
                }
            );
            let path = entry["path"].as_str().unwrap();
            assert_eq!(Path::new(path).parent(), Some(Path::new("to")));
            assert_eq!(path == destination, policy.is_none());
            let result = root.join(path);
            let live_path = if mode == "copy" {
                // The new copy is a distinct, same-type target, not an overwriteable file.
                let copy_inode = fs::symlink_metadata(&result).unwrap().ino();
                for action in ["copy", "move"] {
                    assert_api_error(
                        fixture
                            .transfer(action, name, path, Some("overwrite"))
                            .await,
                        StatusCode::CONFLICT,
                    )
                    .await;
                }
                assert_eq!(fs::symlink_metadata(&result).unwrap().ino(), copy_inode);
                assert_eq!(fs::symlink_metadata(&source).unwrap().ino(), original.ino());
                assert_copied_node(&source, &result);
                &source
            } else {
                let moved = fs::symlink_metadata(&result).unwrap();
                assert_eq!(moved.ino(), original.ino(), "move {name}");
                assert_eq!(moved.file_type(), original.file_type());
                assert_eq!(
                    fs::symlink_metadata(&source).unwrap_err().kind(),
                    ErrorKind::NotFound
                );
                &result
            };
            if original.file_type().is_socket() {
                assert_listener_at(&listener, live_path);
            }
            if let Some(inode) = occupied_inode {
                let target = root.join(&destination);
                let retained = fs::symlink_metadata(&target).unwrap();
                assert!(retained.is_file());
                assert_eq!(retained.ino(), inode);
                assert_eq!(fs::read(target).unwrap(), b"keep");
            }
        }
    }
}

#[test]
fn transfer_copies_independent_special_nodes_without_a_fifo_peer() {
    without_fifo_peer(check_special_node_transfers("copy", StatusCode::CREATED));
}

#[test]
fn transfer_moves_special_nodes_with_their_inode_and_live_listener() {
    without_fifo_peer(check_special_node_transfers("move", StatusCode::OK));
}

#[test]
fn transfer_copies_nested_special_nodes_without_a_fifo_peer() {
    without_fifo_peer(async {
        let fixture = Fixture::new();
        let root = fixture.root.path();
        let nested = root.join("tree/nested");
        fs::create_dir_all(&nested).unwrap();
        let (listener, names) = create_special_nodes(&nested);
        for policy in [None, Some("rename")] {
            let response = fixture.transfer("copy", "tree", "copy", policy).await;
            assert_eq!(response.status(), StatusCode::CREATED);
            let entry = json_body(response).await;
            assert_eq!(entry["kind"], "directory");
            let path = entry["path"].as_str().unwrap();
            assert_eq!(path == "copy", policy.is_none());
            let copied = root.join(path).join("nested");
            for name in &names {
                assert_copied_node(&nested.join(name), &copied.join(name));
            }
            assert_listener_at(&listener, &nested.join("socket"));
        }
    });
}

#[tokio::test]
async fn transfer_rejects_directory_overlap_and_cleans_up_a_failed_copy() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    // The requested paths are short; recursive copying fails only after staging directories.
    let too_deep = root.join("parent/source").join("nested/".repeat(128));
    fs::create_dir_all(&too_deep).unwrap();
    fixture.fixture("parent/source/file", "source");
    fixture.fixture("occupied", "original");
    let root_entries = || {
        fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let before = root_entries();
    for mode in ["copy", "move"] {
        let check = fixture
            .check_transfer(mode, "parent/source", "parent")
            .await;
        assert_eq!(check.status(), StatusCode::OK);
        assert_eq!(json_body(check).await, json!({"conflict": "directory"}));
        assert_api_error(
            fixture
                .transfer(mode, "parent/source", "parent", Some("overwrite"))
                .await,
            StatusCode::CONFLICT,
        )
        .await;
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
    for (destination, policy) in [("vacant", None), ("occupied", Some("rename"))] {
        assert_api_error(
            fixture
                .transfer("copy", "parent/source", destination, policy)
                .await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        assert_eq!(root_entries(), before, "copy to {destination}");
    }
    assert!(too_deep.is_dir());
    assert_eq!(fs::read(root.join("occupied")).unwrap(), b"original");
    assert_eq!(
        fs::read(root.join("parent/source/file")).unwrap(),
        b"source"
    );
    assert!(!root.join("parent/file").exists());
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
    let root = fixture.root.path();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("watch.txt"), "outside").unwrap();
    symlink(outside.path(), root.join("link")).unwrap();
    symlink(outside.path().join("watch.txt"), root.join("alias.txt")).unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    symlink(outside.path(), root.join("folder/link")).unwrap();
    let target = std::ffi::OsStr::from_bytes(b"./missing-\xff");
    symlink(target, root.join("dangling")).unwrap();

    // The second copy encounters the dangling link created by the first.
    let destination = "folder/dangling";
    for policy in [None, Some("rename")] {
        let response = fixture
            .transfer("copy", "dangling", destination, policy)
            .await;
        assert_eq!(response.status(), StatusCode::CREATED);
        let entry = json_body(response).await;
        let path = entry["path"].as_str().unwrap();
        assert_eq!(entry["kind"], "symlink");
        assert!(path.starts_with("folder/"));
        assert_eq!(path == destination, policy.is_none());
        assert_eq!(fs::read_link(root.join(path)).unwrap().as_os_str(), target);
    }
    assert_api_error(
        fixture
            .transfer("copy", "alias.txt", destination, None)
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    let response = fixture.transfer("copy", "folder", "copied", None).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let entry = json_body(response).await;
    assert_eq!(entry["path"], "copied");
    assert_eq!(entry["kind"], "directory");
    assert_eq!(
        fs::read_link(root.join("copied/link")).unwrap(),
        outside.path()
    );
    for link in ["dangling", "copied/dangling"] {
        assert_eq!(fs::read_link(root.join(link)).unwrap().as_os_str(), target);
    }

    let info = json_body(fixture.call("GET", "/api/info?path=alias.txt", None).await).await;
    assert_eq!(info["kind"], "symlink");
    assert_eq!(info["editable"], false);
    for uri in [
        "/api/text?path=alias.txt",
        "/api/download?path=alias.txt",
        "/api/download?path=copied/dangling",
    ] {
        assert_api_error(
            fixture.call("GET", uri, None).await,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        )
        .await;
    }
    for uri in [
        "/api/list?path=%2f",
        "/api/info?path=a%2f%2e%2e",
        "/api/info?path=%2e%2e",
        "/api/info?path=a%5cb",
        "/api/entry?path=",
        "/api/info?path=link%2fwatch.txt",
        "/api/download?path=copied/link/watch.txt",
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
    for (mode, source, destination, policy) in [
        ("move", "alias.txt", "link/other.txt", None),
        ("copy", "alias.txt", "copied/link/other.txt", None),
        ("copy", "copied/link/watch.txt", "alias.txt", Some("rename")),
    ] {
        assert_api_error(
            fixture.transfer(mode, source, destination, policy).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let stage = root.join(".file-web-tmp-file_web_session_standalone");
    assert_eq!(fs::read_dir(stage).unwrap().count(), 0);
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
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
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
    let etag = part.headers()[header::ETAG].clone();
    assert_eq!(to_bytes(part.into_body(), 1024).await.unwrap(), "345");
    let matching = fixture
        .send(
            request("GET", "/api/media?path=video.mp4")
                .header(header::RANGE, "bytes=3-5")
                .header(header::IF_RANGE, etag)
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(matching.status(), StatusCode::PARTIAL_CONTENT);
    let stale = fixture
        .send(
            request("GET", "/api/media?path=video.mp4")
                .header(header::RANGE, "bytes=3-5")
                .header(header::IF_RANGE, "\"stale-version\"")
                .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(stale.status(), StatusCode::OK);
    assert_eq!(stale.headers()[header::CONTENT_LENGTH], "10");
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

#[tokio::test]
async fn reports_storage_capacity_for_authenticated_requests() {
    let fixture = Fixture::new();

    let unauthorized = fixture
        .send(request("GET", "/api/storage").body(Body::empty()).unwrap())
        .await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let bearer = fixture.call("GET", "/api/storage", None).await;
    assert_eq!(bearer.status(), StatusCode::OK);
    let body = json_body(bearer).await;
    let total = body["total"].as_u64().unwrap();
    let used = body["used"].as_u64().unwrap();
    let available = body["available"].as_u64().unwrap();
    assert!(total > 0);
    assert!(used <= total);
    assert!(available <= total);
    let volumes = body["volumes"].as_array().unwrap();
    assert_eq!(volumes.len(), 1);
    assert_eq!(volumes[0]["path"], "");
    assert_eq!(volumes[0]["total"], total);
    assert_eq!(volumes[0]["used"], used);
    assert_eq!(volumes[0]["available"], available);

    let cookie = fixture.login_cookie().await;
    let session = fixture
        .session_call(&cookie, "GET", "/api/storage", None)
        .await;
    assert_eq!(session.status(), StatusCode::OK);
    let session_body = json_body(session).await;
    assert_eq!(session_body["total"].as_u64().unwrap(), total);
    assert_eq!(session_body["volumes"][0]["path"], "");
}
