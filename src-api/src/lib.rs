mod archives;
mod auth;
mod config;
mod error;
mod files;
mod routes;

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::sync::Mutex;
use tower_http::services::ServeDir;

use archives::Archives;
use auth::Auth;
use config::{ConfigStore, Overrides};
use error::{Error, Result, WriteOutcome};
use files::{CopyProgress, Files};

pub struct Settings {
    pub root: PathBuf,
    pub web_root: PathBuf,
    pub token: String,
    pub secure_cookies: bool,
    pub upload_limit: u64,
}

pub struct App {
    files: Arc<Files>,
    archives: Archives,
    web_root: Option<PathBuf>,
    auth: Auth,
    upload_limit: u64,
    upload_staging_bytes: Arc<AtomicU64>,
    upload_staging_limit: u64,
    writes: Arc<Mutex<()>>,
    config: Option<ConfigStore>,
    copy_progress: std::sync::Mutex<HashMap<String, Arc<CopyProgress>>>,
}

impl App {
    pub fn from_config(directory: &Path) -> io::Result<(Self, SocketAddr)> {
        Self::with_config(directory, Overrides::from_env()?)
    }

    fn with_config(directory: &Path, env: Overrides) -> io::Result<(Self, SocketAddr)> {
        let (config, settings, address) = ConfigStore::open(directory, env)?;
        let mut app = Self::new_with_cookie(settings, config.cookie_name().to_owned())?;
        // Only configured instances have a persistent identity for startup cleanup.
        app.files.cleanup_temps();
        app.config = Some(config);
        Ok((app, address))
    }

    pub fn new(settings: Settings) -> io::Result<Self> {
        Self::new_with_cookie(settings, "file_web_session_standalone".to_owned())
    }

    fn new_with_cookie(settings: Settings, cookie_name: String) -> io::Result<Self> {
        let (root, web_root) = canonical_paths(&settings.root, &settings.web_root)?;
        if settings.upload_limit == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "FILE_WEB_UPLOAD_LIMIT 必须大于 0",
            ));
        }
        let files = Files::for_instance(&root, &cookie_name)?;
        Ok(Self {
            files: Arc::new(files),
            archives: Archives::default(),
            web_root,
            auth: Auth::new(&settings.token, settings.secure_cookies, &cookie_name)?,
            upload_limit: settings.upload_limit,
            upload_staging_bytes: Arc::default(),
            upload_staging_limit: settings.upload_limit.saturating_mul(4),
            writes: Arc::default(),
            config: None,
            copy_progress: std::sync::Mutex::default(),
        })
    }

    async fn access_config<T: Send + 'static>(
        self: Arc<Self>,
        action: impl FnOnce(&ConfigStore) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        tokio::task::spawn_blocking(move || {
            let config = self
                .config
                .as_ref()
                .ok_or(Error::new(StatusCode::NOT_FOUND, "未启用配置文件"))?;
            action(config)
        })
        .await
        .map_err(|_| Error::internal())?
    }

    async fn read<T: Send + 'static>(
        self: Arc<Self>,
        action: impl FnOnce(&Files) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        tokio::task::spawn_blocking(move || action(&self.files))
            .await
            .map_err(|_| Error::internal())?
    }

    async fn write<T: Send + 'static>(
        self: Arc<Self>,
        action: impl FnOnce(&Files) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let guard = self.writes.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            action(&self.files).map_err(Error::before_write)
        })
        .await
        .map_err(|_| {
            Error::internal()
                .code("writeResultUnknown")
                .write(WriteOutcome::Unknown, [])
        })?
    }
}

fn canonical_paths(root: &Path, web_root: &Path) -> io::Result<(PathBuf, Option<PathBuf>)> {
    if !root.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "FILE_WEB_ROOT 必须是绝对路径",
        ));
    }
    let root = root
        .canonicalize()
        .map_err(|err| io::Error::new(err.kind(), format!("无法打开 FILE_WEB_ROOT: {err}")))?;
    if !root.is_dir() || root.parent().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "管理目录必须是文件系统根目录以外的目录",
        ));
    }
    let web_root = match web_root.canonicalize() {
        Ok(web_root)
            if !web_root.is_dir() || web_root.starts_with(&root) || root.starts_with(&web_root) =>
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "管理目录必须与前端资源目录互相独立",
            ));
        }
        Ok(web_root) => Some(web_root),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    Ok((root, web_root))
}

pub fn router(app: Arc<App>) -> Router {
    let api = routes::router()
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            auth::require_auth,
        ))
        .route("/login", axum::routing::post(auth::login))
        .fallback(|| async { Error::new(StatusCode::NOT_FOUND, "接口不存在") })
        .layer(middleware::from_fn(auth::allow_mutation))
        .layer(middleware::from_fn(api_headers))
        .with_state(app.clone());
    let router = Router::new().nest("/api", api);
    let router = if let Some(web_root) = &app.web_root {
        router.fallback_service(ServeDir::new(web_root))
    } else {
        router
    };
    router.layer(middleware::from_fn(security_headers))
}

async fn api_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'; sandbox"),
    );
    response
}

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(HeaderValue::from_static(
        "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; worker-src 'self' blob:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
    ));
    response
}

fn random_id() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::internal())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
