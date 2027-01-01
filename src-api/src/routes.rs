use std::io::SeekFrom;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use axum::body::{Body, HttpBody};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use crate::config::{SettingsPatch, SettingsView};
use crate::error::{Error, Result};
use crate::files::{
    ConflictPolicy, CopyProgress, CopyResult, Entry, Kind, ListQuery, Listing, MAX_TEXT, Preview,
    SavedText, Storage, Text, TransferCheck, TransferMode,
};
use crate::{App, archives, auth};

pub(crate) fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/session", get(|| async { StatusCode::NO_CONTENT }))
        .route("/logout", post(auth::logout))
        .route("/settings", get(read_settings).patch(save_settings))
        .route("/list", get(list))
        .route("/info", get(info))
        .route("/storage", get(storage))
        .route(
            "/text",
            get(read_text)
                .put(save_text)
                .layer(DefaultBodyLimit::max(MAX_TEXT * 6 + 32 * 1024)),
        )
        .route("/create", post(create))
        .route("/transfer/check", post(check_transfer))
        .route("/transfer/progress", get(copy_progress))
        .route("/move", post(move_entry))
        .route("/copy", post(copy))
        .route("/entry", delete(delete_entry))
        .route("/upload", post(upload))
        .route(
            "/archives",
            post(create_archive).layer(DefaultBodyLimit::max(archives::REQUEST_LIMIT)),
        )
        .route("/archives/{id}", get(archive_status))
        .route(
            "/archives/{id}/download",
            get(download_archive).head(download_archive),
        )
        .route("/download", get(download))
        .route("/media", get(media))
}

#[derive(Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

type QueryInput = std::result::Result<Query<PathQuery>, QueryRejection>;
type JsonInput<T> = std::result::Result<Json<T>, JsonRejection>;

fn path(input: QueryInput) -> Result<String> {
    input
        .map(|Query(query)| query.path)
        .map_err(|_| Error::bad_path())
}

fn payload<T>(input: JsonInput<T>) -> Result<T> {
    input.map(|Json(payload)| payload).map_err(|err| {
        if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Error::new(err.status(), "请求内容超过大小限制")
        } else {
            Error::new(err.status(), "请求内容格式有误")
        }
    })
}

async fn read_settings(State(app): State<Arc<App>>) -> Result<Json<SettingsView>> {
    Ok(Json(app.access_config(|config| config.view()).await?))
}

async fn save_settings(
    State(app): State<Arc<App>>,
    body: JsonInput<SettingsPatch>,
) -> Result<Json<SettingsView>> {
    let patch = payload(body)?;
    patch.validate_writable()?;
    Ok(Json(
        app.access_config(move |config| config.update(patch))
            .await?,
    ))
}

async fn list(
    State(app): State<Arc<App>>,
    session: Option<Extension<auth::Session>>,
    query: std::result::Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Listing>> {
    let Query(query) = query.map_err(|_| Error::listing_query())?;
    let owner = session.map(|Extension(session)| session.0);
    let cancelled = Arc::new(AtomicBool::new(false));
    let _guard = CancelListing(cancelled.clone());
    Ok(Json(
        app.read(move |files| files.list_page_cancellable(query, owner, Some(&cancelled)))
            .await?,
    ))
}

struct CancelListing(Arc<AtomicBool>);

impl Drop for CancelListing {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

async fn info(State(app): State<Arc<App>>, query: QueryInput) -> Result<Json<Entry>> {
    let path = path(query)?;
    Ok(Json(app.read(move |files| files.info(&path)).await?))
}

async fn storage(State(app): State<Arc<App>>) -> Result<Json<Storage>> {
    Ok(Json(app.read(|files| files.storage()).await?))
}

#[derive(Deserialize)]
struct TextQuery {
    #[serde(default)]
    path: String,
    #[serde(default, rename = "asText")]
    as_text: bool,
}

async fn read_text(
    State(app): State<Arc<App>>,
    query: std::result::Result<Query<TextQuery>, QueryRejection>,
) -> Result<Json<Text>> {
    let Query(TextQuery { path, as_text }) = query.map_err(|_| Error::bad_path())?;
    Ok(Json(
        app.read(move |files| files.read_text(&path, as_text))
            .await?,
    ))
}

#[derive(Deserialize)]
struct Save {
    path: String,
    text: String,
    version: String,
    #[serde(default, rename = "asText")]
    as_text: bool,
}

async fn save_text(State(app): State<Arc<App>>, body: JsonInput<Save>) -> Result<Json<SavedText>> {
    let Save {
        path,
        text,
        version,
        as_text,
    } = payload(body).map_err(Error::before_write)?;
    let result_path = path.clone();
    Ok(Json(
        app.write(move |files| files.save(&path, &text, &version, as_text))
            .await
            .map_err(|error| error.attach_write_path(&result_path))?,
    ))
}

#[derive(Deserialize)]
struct Create {
    path: String,
    kind: Kind,
}

async fn create(
    State(app): State<Arc<App>>,
    body: JsonInput<Create>,
) -> Result<(StatusCode, Json<Entry>)> {
    let Create { path, kind } = payload(body).map_err(Error::before_write)?;
    let result_path = path.clone();
    Ok((
        StatusCode::CREATED,
        Json(
            app.write(move |files| files.create(&path, kind))
                .await
                .map_err(|error| error.attach_write_path(&result_path))?,
        ),
    ))
}

#[derive(Deserialize)]
struct CheckTransfer {
    mode: TransferMode,
    source: String,
    destination: String,
    #[serde(default, rename = "includeCount")]
    include_count: bool,
}

async fn check_transfer(
    State(app): State<Arc<App>>,
    body: JsonInput<CheckTransfer>,
) -> Result<Json<TransferCheck>> {
    let request = payload(body)?;
    Ok(Json(
        app.read(move |files| {
            files.check_transfer(
                request.mode,
                &request.source,
                &request.destination,
                request.include_count,
            )
        })
        .await?,
    ))
}

#[derive(Deserialize)]
struct CopyProgressQuery {
    id: String,
}

#[derive(Serialize)]
struct CopyProgressView {
    copied: u64,
    total: u64,
}

async fn copy_progress(
    State(app): State<Arc<App>>,
    query: std::result::Result<Query<CopyProgressQuery>, QueryRejection>,
) -> Result<Json<CopyProgressView>> {
    let Query(query) = query.map_err(|_| Error::bad_path())?;
    let progress = app
        .copy_progress
        .lock()
        .map_err(|_| Error::internal())?
        .get(&query.id)
        .cloned()
        .ok_or(Error::new(StatusCode::NOT_FOUND, "复制任务不存在"))?;
    let (copied, total) = progress.snapshot();
    Ok(Json(CopyProgressView { copied, total }))
}

#[derive(Deserialize)]
struct Transfer {
    source: String,
    destination: String,
    #[serde(default, deserialize_with = "present_policy")]
    conflict: Option<ConflictPolicy>,
    #[serde(default, rename = "progressId")]
    progress_id: Option<String>,
}

fn present_policy<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<ConflictPolicy>, D::Error> {
    Option::<ConflictPolicy>::deserialize(deserializer)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("conflict must be a transfer policy"))
}

async fn move_entry(State(app): State<Arc<App>>, body: JsonInput<Transfer>) -> Result<Json<Entry>> {
    let request = payload(body).map_err(Error::before_write)?;
    let source_path = request.source.clone();
    let destination_path = request.destination.clone();
    let prepared = app
        .clone()
        .read(move |files| {
            files.prepare_transfer(
                TransferMode::Move,
                &request.source,
                &request.destination,
                request.conflict,
                None,
            )
        })
        .await
        .map_err(Error::before_write)?;
    let entry = app
        .write(move |files| files.publish_transfer(prepared)?.finish())
        .await
        .map_err(|error| {
            error
                .attach_write_path(&destination_path)
                .attach_write_path(&source_path)
        })?
        .entry;
    Ok(Json(entry))
}

struct CopyRegistration<'a> {
    app: &'a App,
    id: String,
    progress: Arc<CopyProgress>,
}

impl<'a> CopyRegistration<'a> {
    fn register(app: &'a App, id: String) -> Result<Self> {
        let mut tasks = app.copy_progress.lock().map_err(|_| Error::internal())?;
        if tasks.contains_key(&id) {
            return Err(Error::conflict("复制进度编号已在使用中"));
        }
        let progress = Arc::new(CopyProgress::new());
        tasks.insert(id.clone(), progress.clone());
        Ok(Self { app, id, progress })
    }
}

impl Drop for CopyRegistration<'_> {
    fn drop(&mut self) {
        if let Ok(mut tasks) = self.app.copy_progress.lock() {
            tasks.remove(&self.id);
        }
    }
}

async fn copy(
    State(app): State<Arc<App>>,
    body: JsonInput<Transfer>,
) -> Result<(StatusCode, Json<CopyResult>)> {
    let request = payload(body).map_err(Error::before_write)?;
    let source_path = request.source.clone();
    let destination_path = request.destination.clone();
    let registration = request
        .progress_id
        .map(|id| CopyRegistration::register(&app, id))
        .transpose()
        .map_err(Error::before_write)?;
    let progress = registration.as_ref().map(|task| task.progress.clone());
    let prepared = app
        .clone()
        .read(move |files| {
            files.prepare_transfer(
                TransferMode::Copy,
                &request.source,
                &request.destination,
                request.conflict,
                progress,
            )
        })
        .await
        .map_err(Error::before_write)?;
    let published = app
        .clone()
        .write(move |files| files.publish_transfer(prepared))
        .await
        .map_err(|error| {
            error
                .attach_write_path(&destination_path)
                .attach_write_path(&source_path)
        })?;
    let path = published.path().to_owned();
    let result = app
        .clone()
        .read(move |_| published.finish())
        .await
        .map_err(|error| error.confirm_published(&path))?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn delete_entry(State(app): State<Arc<App>>, query: QueryInput) -> Result<StatusCode> {
    let path = path(query).map_err(Error::before_write)?;
    let result_path = path.clone();
    app.write(move |files| files.delete(&path))
        .await
        .map_err(|error| error.attach_write_path(&result_path))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn upload(
    State(app): State<Arc<App>>,
    query: QueryInput,
    body: Body,
) -> Result<(StatusCode, Json<Entry>)> {
    let path = path(query).map_err(Error::before_write)?;
    receive_upload(app, path.clone(), body)
        .await
        .map_err(|error| error.before_write().attach_write_path(&path))
}

async fn receive_upload(
    app: Arc<App>,
    path: String,
    mut body: Body,
) -> Result<(StatusCode, Json<Entry>)> {
    let limit = app.upload_limit;
    if body.size_hint().lower() > limit {
        return Err(upload_too_large());
    }
    let target = path.clone();
    let (temp, file) = app
        .clone()
        .write(move |files| files.start_upload(&target))
        .await
        .map_err(|error| error.attach_write_path(&path))?;
    let mut file = tokio::fs::File::from_std(file);
    let mut reservation = UploadReservation {
        used: app.upload_staging_bytes.clone(),
        limit: app.upload_staging_limit,
        bytes: 0,
    };
    tokio::time::timeout(Duration::from_secs(30 * 60), async {
        let mut written = 0_u64;
        loop {
            let Some(frame) =
                std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
            else {
                break;
            };
            let frame = frame.map_err(|_| Error::new(StatusCode::BAD_REQUEST, "上传连接中断"))?;
            if let Ok(bytes) = frame.into_data() {
                reservation.reserve(bytes.len() as u64)?;
                written = written.saturating_add(bytes.len() as u64);
                if written > limit {
                    return Err(upload_too_large());
                }
                file.write_all(&bytes).await?;
            }
        }
        verify_upload(&mut file, written).await
    })
    .await
    .map_err(|_| Error::new(StatusCode::REQUEST_TIMEOUT, "上传超时"))??;
    let result_path = path.clone();
    Ok((
        StatusCode::CREATED,
        Json(
            app.write(move |files| files.finish_upload(&path, temp))
                .await
                .map_err(|error| error.attach_write_path(&result_path))?,
        ),
    ))
}

async fn verify_upload(file: &mut tokio::fs::File, written: u64) -> Result<()> {
    // Tokio may still have a pending write when write_all returns.
    file.flush().await?;
    file.sync_all().await?;
    if file.metadata().await?.len() != written {
        return Err(Error::internal());
    }
    Ok(())
}

struct UploadReservation {
    used: Arc<AtomicU64>,
    limit: u64,
    bytes: u64,
}

impl UploadReservation {
    fn reserve(&mut self, bytes: u64) -> Result<()> {
        loop {
            let current = self.used.load(Ordering::Acquire);
            let Some(total) = current
                .checked_add(bytes)
                .filter(|total| *total <= self.limit)
            else {
                return Err(Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "服务器上传暂存空间已满，请等待其他上传完成后重试",
                ));
            };
            if self
                .used
                .compare_exchange(current, total, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }
        self.bytes += bytes;
        Ok(())
    }
}

impl Drop for UploadReservation {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

fn upload_too_large() -> Error {
    Error::new(StatusCode::PAYLOAD_TOO_LARGE, "文件超过服务器的上传上限")
}

async fn create_archive(
    State(app): State<Arc<App>>,
    auth::Session(owner): auth::Session,
    body: JsonInput<archives::Create>,
) -> Result<(StatusCode, Json<archives::Created>)> {
    let request = payload(body)?;
    let created = app.archives.submit(owner, app.files.clone(), request)?;
    Ok((StatusCode::ACCEPTED, Json(created)))
}

async fn archive_status(
    State(app): State<Arc<App>>,
    auth::Session(owner): auth::Session,
    Path(id): Path<String>,
) -> Result<Json<archives::Status>> {
    Ok(Json(app.archives.status(&owner, &id)?))
}

async fn download_archive(
    State(app): State<Arc<App>>,
    auth::Session(owner): auth::Session,
    Path(id): Path<String>,
    method: Method,
) -> Result<Response> {
    let download = app.archives.download(&owner, &id, method == Method::HEAD)?;
    let mut response = download.body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(download.format.mime()),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        header_value(&download.length.to_string())?,
    );
    headers.insert(header::CONTENT_DISPOSITION, attachment(&download.filename)?);
    // A Range request receives the entire attachment and uses up the one-time download.
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("none"));
    Ok(response)
}

async fn download(
    State(app): State<Arc<App>>,
    query: QueryInput,
    headers: HeaderMap,
) -> Result<Response> {
    stream(app, path(query)?, &headers, true).await
}

async fn media(
    State(app): State<Arc<App>>,
    query: QueryInput,
    headers: HeaderMap,
) -> Result<Response> {
    stream(app, path(query)?, &headers, false).await
}

async fn stream(
    app: Arc<App>,
    path: String,
    headers: &HeaderMap,
    download: bool,
) -> Result<Response> {
    let target = path.clone();
    let opened = app.read(move |files| files.open_file(&target)).await?;
    let mime = if download {
        "application/octet-stream"
    } else if matches!(
        opened.entry.preview,
        Some(Preview::Image | Preview::Audio | Preview::Video)
    ) {
        opened.entry.mime.ok_or_else(Error::internal)?
    } else {
        return Err(Error::unsupported("此文件不支持媒体预览"));
    };
    let size = opened.size;
    let range_allowed = headers
        .get(header::IF_RANGE)
        .and_then(|value| value.to_str().ok())
        .is_none_or(|value| value == format!("\"{}\"", opened.version));
    let (start, length, partial) = if range_allowed {
        if let Some(value) = headers.get(header::RANGE) {
            match value
                .to_str()
                .ok()
                .and_then(|value| parse_range(value, size))
            {
                Some((start, end)) => (start, end - start + 1, true),
                None => {
                    let mut response =
                        Error::new(StatusCode::RANGE_NOT_SATISFIABLE, "文件字节范围无效")
                            .into_response();
                    response.headers_mut().insert(
                        header::CONTENT_RANGE,
                        header_value(&format!("bytes */{size}"))?,
                    );
                    return Ok(response);
                }
            }
        } else {
            (0, size, false)
        }
    } else {
        (0, size, false)
    };
    let mut file = tokio::fs::File::from_std(opened.file);
    if start != 0 {
        file.seek(SeekFrom::Start(start)).await?;
    }
    let status = if partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let mut response = (
        status,
        Body::from_stream(ReaderStream::new(file.take(length))),
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::ETAG,
        header_value(&format!("\"{}\"", opened.version))?,
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CONTENT_LENGTH, header_value(&length.to_string())?);
    if partial {
        headers.insert(
            header::CONTENT_RANGE,
            header_value(&format!("bytes {start}-{}/{size}", start + length - 1))?,
        );
    }
    if download {
        headers.insert(
            header::CONTENT_DISPOSITION,
            attachment(path.rsplit('/').next().unwrap_or("download"))?,
        );
    }
    Ok(response)
}

fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let length = end.parse::<u64>().ok()?;
        (length > 0).then_some((size.saturating_sub(length), size - 1))
    } else {
        let start = start.parse::<u64>().ok()?;
        let end = if end.is_empty() {
            size - 1
        } else {
            end.parse::<u64>().ok()?.min(size - 1)
        };
        (start <= end).then_some((start, end))
    }
}

fn attachment(name: &str) -> Result<HeaderValue> {
    use std::fmt::Write;
    let mut value = String::from("attachment; filename=\"download\"; filename*=UTF-8''");
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_') {
            value.push(byte as char);
        } else {
            write!(value, "%{byte:02X}").map_err(|_| Error::internal())?;
        }
    }
    header_value(&value)
}

fn header_value(value: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(value).map_err(|_| Error::internal())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upload_checks_pending_write_errors_and_the_staged_length() {
        let mut full = tokio::fs::File::options()
            .write(true)
            .open("/dev/full")
            .await
            .unwrap();
        full.write_all(b"upload").await.unwrap();
        assert_eq!(
            verify_upload(&mut full, 6).await.unwrap_err().0,
            StatusCode::INSUFFICIENT_STORAGE
        );

        let mut short = tokio::fs::File::from_std(tempfile::tempfile().unwrap());
        short.write_all(b"up").await.unwrap();
        assert!(verify_upload(&mut short, 6).await.is_err());
    }

    #[tokio::test]
    async fn dropping_a_pending_copy_releases_its_exclusive_progress_id() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("source"), b"data").unwrap();
        let app = Arc::new(
            App::new(crate::Settings {
                root: root.path().to_owned(),
                web_root: root.path().join("missing"),
                token: crate::random_id().unwrap(),
                secure_cookies: false,
                upload_limit: 1024,
            })
            .unwrap(),
        );
        let request = || {
            copy(
                State(app.clone()),
                Ok(Json(Transfer {
                    source: "source".into(),
                    destination: "target".into(),
                    conflict: None,
                    progress_id: Some("test".into()),
                })),
            )
        };
        let guard = app.writes.lock().await;
        {
            let mut pending = std::pin::pin!(request());
            std::future::poll_fn(|cx| {
                assert!(pending.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            assert_eq!(request().await.err().unwrap().0, StatusCode::CONFLICT);
            assert!(app.copy_progress.lock().unwrap().contains_key("test"));
        }
        assert!(app.copy_progress.lock().unwrap().is_empty());
        drop(guard);
        assert_eq!(request().await.unwrap().0, StatusCode::CREATED);
        assert!(app.copy_progress.lock().unwrap().is_empty());
    }

    #[test]
    fn upload_reservations_enforce_the_shared_staging_limit_and_release_on_drop() {
        let used = Arc::new(AtomicU64::new(0));
        let mut first = UploadReservation {
            used: used.clone(),
            limit: 10,
            bytes: 0,
        };
        let mut second = UploadReservation {
            used: used.clone(),
            limit: 10,
            bytes: 0,
        };
        first.reserve(7).unwrap();
        assert_eq!(
            second.reserve(4).unwrap_err().0,
            StatusCode::TOO_MANY_REQUESTS
        );
        second.reserve(3).unwrap();
        assert_eq!(used.load(Ordering::Acquire), 10);
        drop(first);
        assert_eq!(used.load(Ordering::Acquire), 3);
        drop(second);
        assert_eq!(used.load(Ordering::Acquire), 0);
    }
}
