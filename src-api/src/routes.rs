use std::io::SeekFrom;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, HttpBody};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

use crate::config::{SettingsPatch, SettingsView};
use crate::error::{Error, Result};
use crate::files::{
    ConflictPolicy, Entry, Kind, Listing, MAX_TEXT, Preview, SavedText, Text, TransferCheck,
    TransferMode,
};
use crate::{App, archives, auth};

pub(crate) fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/session", get(|| async { StatusCode::NO_CONTENT }))
        .route("/logout", post(auth::logout))
        .route("/settings", get(read_settings).patch(save_settings))
        .route("/list", get(list))
        .route("/info", get(info))
        .route(
            "/text",
            get(read_text)
                .put(save_text)
                .layer(DefaultBodyLimit::max(MAX_TEXT * 6 + 32 * 1024)),
        )
        .route("/create", post(create))
        .route("/transfer/check", post(check_transfer))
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
            Error(err.status(), "请求内容超过大小限制")
        } else {
            Error(err.status(), "请求内容格式有误")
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
    Ok(Json(
        app.access_config(move |config| config.update(patch))
            .await?,
    ))
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    nearest: bool,
}

async fn list(
    State(app): State<Arc<App>>,
    query: std::result::Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Listing>> {
    let Query(ListQuery { path, nearest }) = query.map_err(|_| Error::bad_path())?;
    Ok(Json(
        app.read(move |files| files.list(&path, nearest)).await?,
    ))
}

async fn info(State(app): State<Arc<App>>, query: QueryInput) -> Result<Json<Entry>> {
    let path = path(query)?;
    Ok(Json(app.read(move |files| files.info(&path)).await?))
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
    } = payload(body)?;
    Ok(Json(
        app.write(move |files| files.save(&path, &text, &version, as_text))
            .await?,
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
    let Create { path, kind } = payload(body)?;
    Ok((
        StatusCode::CREATED,
        Json(app.write(move |files| files.create(&path, kind)).await?),
    ))
}

#[derive(Deserialize)]
struct CheckTransfer {
    mode: TransferMode,
    source: String,
    destination: String,
}

async fn check_transfer(
    State(app): State<Arc<App>>,
    body: JsonInput<CheckTransfer>,
) -> Result<Json<TransferCheck>> {
    let request = payload(body)?;
    Ok(Json(
        app.read(move |files| {
            files.check_transfer(request.mode, &request.source, &request.destination)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
struct Transfer {
    source: String,
    destination: String,
    #[serde(default, deserialize_with = "present_policy")]
    conflict: Option<ConflictPolicy>,
}

fn present_policy<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<ConflictPolicy>, D::Error> {
    Option::<ConflictPolicy>::deserialize(deserializer)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("conflict must be a transfer policy"))
}

async fn move_entry(State(app): State<Arc<App>>, body: JsonInput<Transfer>) -> Result<Json<Entry>> {
    let request = payload(body)?;
    Ok(Json(
        app.write(move |files| request.apply(files, TransferMode::Move))
            .await?,
    ))
}

async fn copy(
    State(app): State<Arc<App>>,
    body: JsonInput<Transfer>,
) -> Result<(StatusCode, Json<Entry>)> {
    let request = payload(body)?;
    Ok((
        StatusCode::CREATED,
        Json(
            app.write(move |files| request.apply(files, TransferMode::Copy))
                .await?,
        ),
    ))
}

impl Transfer {
    fn apply(self, files: &crate::files::Files, mode: TransferMode) -> Result<Entry> {
        match (mode, self.conflict) {
            (_, Some(policy)) => {
                files.transfer_with_policy(mode, &self.source, &self.destination, policy)
            }
            (TransferMode::Move, None) => files.move_entry(&self.source, &self.destination),
            (TransferMode::Copy, None) => files.copy(&self.source, &self.destination),
        }
    }
}

async fn delete_entry(State(app): State<Arc<App>>, query: QueryInput) -> Result<StatusCode> {
    let path = path(query)?;
    app.write(move |files| files.delete(&path)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn upload(
    State(app): State<Arc<App>>,
    query: QueryInput,
    mut body: Body,
) -> Result<(StatusCode, Json<Entry>)> {
    let path = path(query)?;
    let limit = app.upload_limit;
    if body.size_hint().lower() > limit {
        return Err(upload_too_large());
    }
    let target = path.clone();
    let (temp, file) = app
        .clone()
        .write(move |files| files.start_upload(&target))
        .await?;
    let mut file = tokio::fs::File::from_std(file);
    tokio::time::timeout(Duration::from_secs(30 * 60), async {
        let mut written = 0_u64;
        loop {
            let Some(frame) =
                std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await
            else {
                break;
            };
            let frame = frame.map_err(|_| Error(StatusCode::BAD_REQUEST, "上传连接中断"))?;
            if let Ok(bytes) = frame.into_data() {
                written = written.saturating_add(bytes.len() as u64);
                if written > limit {
                    return Err(upload_too_large());
                }
                file.write_all(&bytes).await?;
            }
        }
        file.sync_all().await?;
        Ok::<_, Error>(())
    })
    .await
    .map_err(|_| Error(StatusCode::REQUEST_TIMEOUT, "上传超时"))??;
    Ok((
        StatusCode::CREATED,
        Json(
            app.write(move |files| files.finish_upload(&path, temp))
                .await?,
        ),
    ))
}

fn upload_too_large() -> Error {
    Error(StatusCode::PAYLOAD_TOO_LARGE, "文件超过服务器的上传上限")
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
    let (start, length, partial) = if let Some(value) = headers.get(header::RANGE) {
        match value
            .to_str()
            .ok()
            .and_then(|value| parse_range(value, size))
        {
            Some((start, end)) => (start, end - start + 1, true),
            None => {
                let mut response =
                    Error(StatusCode::RANGE_NOT_SATISFIABLE, "文件字节范围无效").into_response();
                response.headers_mut().insert(
                    header::CONTENT_RANGE,
                    header_value(&format!("bytes */{size}"))?,
                );
                return Ok(response);
            }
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
