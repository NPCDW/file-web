use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, header};
use axum::response::Response;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::{App, router};

const ENV_TOKEN: &str = "temporary-environment-token-for-tests";
const NEW_TOKEN: &str = "temporary-replacement-token-for-tests";

#[test]
fn generates_private_defaults_once() {
    let base = tempfile::tempdir().unwrap();
    let (store, settings, address) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    let file = &store.path;
    let contents = fs::read(file).unwrap();
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        file.parent()
            .unwrap()
            .metadata()
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(address, "127.0.0.1:8080".parse().unwrap());
    assert_eq!(settings.root, base.path().join("data"));
    assert!(settings.root.is_dir());
    assert_eq!(settings.web_root, base.path().join("dist"));
    assert!(!settings.secure_cookies);
    let saved = read_config(file).unwrap();
    assert!(!saved.secure_cookies);
    assert!(saved.preferences.layout == Layout::Grid);
    assert_eq!(settings.upload_limit, 1024 * 1024 * 1024);
    assert!(settings.token.len() >= 32);

    let (_, restarted, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    assert_eq!(settings.token, restarted.token);
    assert_eq!(fs::read(file).unwrap(), contents);
}

#[test]
fn missing_fields_default_without_overriding_explicit_values() {
    let base = tempfile::tempdir().unwrap();
    let (store, settings, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    let token = settings.token;

    fs::write(&store.path, format!("token: {token}\npreferences: {{}}\n")).unwrap();
    let (missing, settings, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    assert!(!settings.secure_cookies);
    assert!(read_config(&missing.path).unwrap().preferences.layout == Layout::Grid);

    let explicit = format!("token: {token}\nsecure_cookies: true\npreferences:\n  layout: list\n");
    fs::write(&store.path, &explicit).unwrap();
    let (_, settings, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    assert!(settings.secure_cookies);
    assert!(read_config(&store.path).unwrap().preferences.layout == Layout::List);
    let migrated = fs::read(&store.path).unwrap();

    let env = Overrides {
        secure_cookies: Some(false),
        ..Overrides::default()
    };
    let (_, settings, _) = ConfigStore::open(base.path(), env).unwrap();
    assert!(!settings.secure_cookies);
    assert_eq!(fs::read(&store.path).unwrap(), migrated);
}

#[test]
fn legacy_compact_layout_loads_and_saves_as_grid() {
    let layout: Layout = serde_json::from_value(json!("compact")).unwrap();
    assert!(layout == Layout::Grid);
    assert_eq!(serde_json::to_value(layout).unwrap(), json!("grid"));
}

#[test]
fn invalid_config_can_be_repaired_and_config_links_are_not_followed() {
    let base = tempfile::tempdir().unwrap();
    let (store, _, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    let mut external = read_config(&store.path).unwrap();
    external.upload_limit = 12_000_000;
    write_config(&store.path, &external, false).unwrap();
    assert_eq!(store.view().unwrap().upload_limit, external.upload_limit);
    fs::write(&store.path, "preferences: [unclosed").unwrap();
    let fallback = store.view().unwrap();
    assert!(fallback.config_error.is_some());
    assert_eq!(fallback.upload_limit, external.upload_limit);
    assert!(ConfigStore::open(base.path(), Overrides::default()).is_err());
    let patch = serde_json::from_value(json!({"preferences":{"layout":"list"}})).unwrap();
    let view = store.update(patch).unwrap();
    assert_eq!(view.config_error, None);
    assert_eq!(
        read_config(&store.path).unwrap().upload_limit,
        external.upload_limit
    );
    let backup = fs::read_dir(store.path.parent().unwrap())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("config.invalid-")
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(backup.path()).unwrap(),
        "preferences: [unclosed"
    );
    assert!(matches!(
        read_config(&store.path).unwrap().preferences.layout,
        Layout::List
    ));

    let elsewhere = base.path().join("elsewhere.yml");
    fs::rename(&store.path, &elsewhere).unwrap();
    symlink(&elsewhere, &store.path).unwrap();
    let patch = serde_json::from_value(json!({"preferences":{"layout":"grid"}})).unwrap();
    assert!(store.update(patch).is_err());
    assert!(store.path.is_symlink());
    assert!(ConfigStore::open(base.path(), Overrides::default()).is_err());
    fs::rename(base.path().join("config"), base.path().join("original")).unwrap();
    symlink(base.path().join("original"), base.path().join("config")).unwrap();
    assert!(ConfigStore::open(base.path(), Overrides::default()).is_err());
}

#[test]
fn shortcut_operations_apply_to_the_latest_saved_list() {
    let base = tempfile::tempdir().unwrap();
    let (store, _, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    let add =
        |path: &str| serde_json::from_value(json!({"preferences":{"addShortcut":path}})).unwrap();
    store.update(add("one")).unwrap();
    store.update(add("two")).unwrap();
    assert_eq!(
        read_config(&store.path).unwrap().preferences.shortcuts,
        ["one", "two"]
    );
}

#[test]
fn instance_cookie_names_are_stable_and_separate() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let (first_store, _, _) = ConfigStore::open(first.path(), Overrides::default()).unwrap();
    let (second_store, _, _) = ConfigStore::open(second.path(), Overrides::default()).unwrap();
    let first_name = first_store.cookie_name().to_owned();
    assert_eq!(first_name, first_store.cookie_name());
    assert_ne!(first_name, second_store.cookie_name());
}

#[test]
fn invalid_pending_startup_paths_keep_the_running_settings_available() {
    let base = tempfile::tempdir().unwrap();
    let (store, settings, _) = ConfigStore::open(base.path(), Overrides::default()).unwrap();
    let mut saved = read_config(&store.path).unwrap();
    saved.root = base.path().join("missing-root");
    write_config(&store.path, &saved, false).unwrap();
    let view = store.view().unwrap();
    assert_eq!(view.root, settings.root);
    assert!(view.pending_restart);
    assert!(view.config_error.unwrap().contains("管理目录"));
}

#[test]
fn environment_wins_without_changing_yaml() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("mounted");
    let assets = base.path().join("assets");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&assets).unwrap();
    let env = Overrides {
        root: Some(root.clone()),
        web_root: Some(assets.clone()),
        bind: Some("0.0.0.0:9000".into()),
        token: Some(ENV_TOKEN.into()),
        secure_cookies: Some(true),
        upload_limit: Some(42),
    };
    let (store, settings, address) = ConfigStore::open(base.path(), env).unwrap();
    assert_eq!(settings.root, root);
    assert_eq!(settings.web_root, assets);
    assert_eq!(settings.token, ENV_TOKEN);
    assert!(settings.secure_cookies);
    assert_eq!(settings.upload_limit, 42);
    assert_eq!(address, "0.0.0.0:9000".parse().unwrap());
    assert!(!base.path().join("data").exists());
    let patch = serde_json::from_value(json!({"root":"data"})).unwrap();
    assert_eq!(
        store.update(patch).err().unwrap().0,
        StatusCode::BAD_REQUEST
    );
    let patch = serde_json::from_value(json!({"preferences":{"layout":"grid"}})).unwrap();
    let view = store.update(patch).unwrap();
    assert_eq!(view.overridden.len(), 6);
    assert!(!view.pending_restart);
    let saved = read_config(&store.path).unwrap();
    assert_eq!(saved.root, Path::new("data"));
    assert_eq!(saved.web_root, Path::new("dist"));
    assert_eq!(saved.bind, "127.0.0.1:8080");
    assert_ne!(saved.token.as_deref(), Some(ENV_TOKEN));
    assert!(!saved.secure_cookies);
    assert_eq!(saved.upload_limit, 1024 * 1024 * 1024);
    assert!(saved.preferences.layout == Layout::Grid);
}

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    mutation: bool,
    body: Value,
) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if mutation {
        request = request.header("x-file-web", "1");
    }
    app.clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

async fn body(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn default_session_cookie_keeps_attributes_except_secure() {
    let base = tempfile::tempdir().unwrap();
    let (app, _) = App::with_config(base.path(), Overrides::default()).unwrap();
    let token = read_config(&base.path().join("config/config.yml"))
        .unwrap()
        .token
        .unwrap();
    let app = router(Arc::new(app));
    let login = request(&app, "POST", "/api/login", Some(&token), true, Value::Null).await;
    assert_eq!(login.status(), StatusCode::NO_CONTENT);
    let (session, attributes) = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split_once("; ")
        .unwrap();
    assert_eq!(
        attributes,
        "Path=/api; HttpOnly; SameSite=Strict; Max-Age=43200"
    );

    let logout = app
        .oneshot(
            Request::post("/api/logout")
                .header("x-file-web", "1")
                .header(header::COOKIE, session)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        logout.headers()[header::SET_COOKIE],
        format!(
            "{}=; Path=/api; HttpOnly; SameSite=Strict; Max-Age=0",
            session.split('=').next().unwrap()
        )
    );
}

#[tokio::test]
async fn authenticated_web_settings_persist_and_running_parameters_wait_for_restart() {
    let base = tempfile::tempdir().unwrap();
    let (app, _) = App::with_config(base.path(), Overrides::default()).unwrap();
    let path = base.path().join("config/config.yml");
    let token = read_config(&path).unwrap().token.unwrap();
    let second_root = base.path().join("second");
    fs::create_dir(&second_root).unwrap();
    fs::write(second_root.join("new-root.txt"), "new root").unwrap();
    let app = router(Arc::new(app));
    let endpoint = "/api/settings";

    let response = request(&app, "GET", endpoint, None, false, Value::Null).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = request(&app, "PATCH", endpoint, Some(&token), false, json!({})).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = request(&app, "GET", endpoint, Some(&token), false, Value::Null).await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let initial = body(response).await;
    assert_eq!(initial["pendingRestart"], false);
    assert_eq!(initial["secureCookies"], false);
    assert_eq!(initial["preferences"]["layout"], "grid");
    assert_eq!(initial["preferences"]["maxBytes"], Value::Null);
    assert!(!initial.to_string().contains(&token));
    assert!(initial.get("token").is_none());

    let previous = fs::read(&path).unwrap();
    for patch in [
        json!({"root":"config"}),
        json!({"root":null}),
        json!({"webRoot":"."}),
        json!({"bind":null}),
        json!({"root":"config","preferences":{"layout":"list"}}),
        json!({"token":"short"}),
        json!({"preferences":{"shortcuts":["../no"]}}),
    ] {
        let description = patch.to_string();
        let response = request(&app, "PATCH", endpoint, Some(&token), true, patch).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{description}");
        assert_eq!(fs::read(&path).unwrap(), previous);
    }

    let response = request(
        &app,
        "PATCH",
        endpoint,
        Some(&token),
        true,
        json!({"preferences":{"layout":"grid","maxBytes":7,"shortcuts":["资料"]}}),
    )
    .await;
    let view = body(response).await;
    assert_eq!(view["pendingRestart"], false);
    assert_eq!(view["preferences"]["layout"], "grid");
    assert_eq!(view["preferences"]["maxBytes"], 7);

    let response = request(
        &app,
        "PATCH",
        endpoint,
        Some(&token),
        true,
        json!({"uploadLimit":42,"token":NEW_TOKEN,"preferences":{"maxBytes":null}}),
    )
    .await;
    let view = body(response).await;
    assert_eq!(view["pendingRestart"], true);
    assert_eq!(view["root"], json!(base.path().join("data")));
    assert_eq!(view["uploadLimit"], 42);
    assert!(view.get("token").is_none());
    assert!(!view.to_string().contains(NEW_TOKEN));
    assert_eq!(view["preferences"]["shortcuts"], json!(["资料"]));
    assert_eq!(view["preferences"]["maxBytes"], Value::Null);
    assert_eq!(
        read_config(&path).unwrap().token.as_deref(),
        Some(NEW_TOKEN)
    );

    let response = request(&app, "GET", "/api/list", Some(&token), false, Value::Null).await;
    assert_eq!(body(response).await["entries"], json!([]));
    assert_eq!(
        request(&app, "GET", endpoint, Some(NEW_TOKEN), false, Value::Null)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let (app, _) = App::with_config(base.path(), Overrides::default()).unwrap();
    let app = router(Arc::new(app));
    assert_eq!(
        request(&app, "GET", endpoint, Some(&token), false, Value::Null)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let view =
        body(request(&app, "GET", endpoint, Some(NEW_TOKEN), false, Value::Null).await).await;
    assert_eq!(view["pendingRestart"], false);
    assert_eq!(view["preferences"]["layout"], "grid");
    let list = body(
        request(
            &app,
            "GET",
            "/api/list",
            Some(NEW_TOKEN),
            false,
            Value::Null,
        )
        .await,
    )
    .await;
    assert!(list["entries"].is_array());
}
