use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use crate::error::{Error, Result};
use crate::files::{Files, validate_archive_path};
use crate::random_id;

mod output;
use output::{Quota, Stage, build};

pub(crate) const REQUEST_LIMIT: usize = 1024 * 1024;
const MAX_PATHS: usize = 256;
const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Limits {
    preparing: usize,
    downloads: usize,
    jobs: usize,
    session_jobs: usize,
    failed_jobs: usize,
    entries: usize,
    source_bytes: u64,
    archive_bytes: u64,
    disk_bytes: u64,
    ttl: Duration,
    sweep: Duration,
    prepare_time: Duration,
    download_time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            preparing: 2,
            downloads: 4,
            jobs: 32,
            session_jobs: 4,
            failed_jobs: 64,
            entries: 10_000,
            source_bytes: 16 * GIB,
            archive_bytes: 6 * GIB,
            disk_bytes: 8 * GIB,
            ttl: Duration::from_secs(15 * 60),
            sweep: Duration::from_secs(15),
            prepare_time: Duration::from_secs(30 * 60),
            download_time: Duration::from_secs(30 * 60),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Archives(Arc<Store>);

struct Store {
    jobs: Mutex<HashMap<String, Job>>,
    sweep_started: Once,
    quota: Arc<Quota>,
    preparing: Arc<Semaphore>,
    downloads: Arc<Semaphore>,
    limits: Limits,
}

struct Job {
    owner: String,
    paths: Arc<[String]>,
    format: Format,
    filename: String,
    expires: Option<Instant>,
    expires_at: Option<u64>,
    outcome: Outcome,
}

enum Outcome {
    Preparing,
    Ready(Stage),
    Failed(&'static str),
}

fn active(outcome: &Outcome) -> bool {
    !matches!(outcome, Outcome::Failed(_))
}

#[derive(Deserialize)]
pub(crate) struct Create {
    paths: Vec<String>,
    format: Format,
    #[serde(default, rename = "requestId", alias = "request_id")]
    request_id: Option<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
pub(crate) enum Format {
    #[serde(rename = "zip")]
    Zip,
    #[serde(rename = "tar.gz")]
    TarGz,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::TarGz => "tar.gz",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Zip => "application/zip",
            Self::TarGz => "application/gzip",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Created {
    id: String,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub(crate) enum Status {
    Preparing,
    Ready {
        filename: String,
        #[serde(rename = "expiresAt")]
        expires_at: u64,
    },
    Failed {
        error: &'static str,
    },
}

pub(crate) struct Download {
    pub format: Format,
    pub filename: String,
    pub length: u64,
    pub body: Body,
}

impl Default for Archives {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Archives {
    fn new(limits: Limits) -> Self {
        Self(Arc::new(Store {
            jobs: Mutex::default(),
            sweep_started: Once::new(),
            quota: Arc::new(Quota::new(limits.disk_bytes)),
            preparing: Arc::new(Semaphore::new(limits.preparing)),
            downloads: Arc::new(Semaphore::new(limits.downloads)),
            limits,
        }))
    }

    pub fn submit(&self, owner: String, files: Arc<Files>, request: Create) -> Result<Created> {
        let Create {
            paths,
            format,
            request_id,
        } = request;
        if paths.is_empty() {
            return Err(Error::new(
                StatusCode::BAD_REQUEST,
                "请选择需要归档的文件或目录",
            ));
        }
        if paths.len() > MAX_PATHS {
            return Err(Error::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "一次最多选择 256 个归档路径",
            ));
        }
        for path in &paths {
            validate_archive_path(path)?;
        }
        let stem = if paths.len() == 1 {
            paths[0].rsplit('/').next().unwrap_or("archive")
        } else {
            "archive"
        };
        let mut end = stem.len().min(240);
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        let filename = format!("{}.{}", &stem[..end], format.extension());
        let id = match request_id {
            Some(id) => id,
            None => random_id()?,
        };
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(Error::new(StatusCode::BAD_REQUEST, "归档请求编号无效"));
        }
        let store = &self.0;
        let limits = store.limits;
        store.sweep();
        let paths: Arc<[String]> = paths.into();
        let prepare_permit = {
            let mut jobs = store.jobs.lock().map_err(|_| Error::internal())?;
            if let Some(job) = jobs.get(&id) {
                if job.owner == owner {
                    if job.format != format || job.paths != paths {
                        return Err(Error::conflict("归档请求编号已用于其他任务"));
                    }
                    return Ok(Created { id });
                }
                return Err(Error::new(
                    StatusCode::NOT_FOUND,
                    "归档任务不存在、已过期或已下载",
                ));
            }
            if jobs.values().filter(|job| active(&job.outcome)).count() >= limits.jobs
                || jobs
                    .values()
                    .filter(|job| job.owner == owner && active(&job.outcome))
                    .count()
                    >= limits.session_jobs
            {
                return Err(Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "归档任务已达上限，请稍后重试",
                ));
            }
            let permit = store.preparing.clone().try_acquire_owned().map_err(|_| {
                Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "归档准备任务已达并发上限，请稍后重试",
                )
            })?;
            jobs.insert(
                id.clone(),
                Job {
                    owner,
                    paths: paths.clone(),
                    format,
                    filename,
                    expires: Some(Instant::now() + limits.prepare_time + limits.sweep),
                    expires_at: Some(
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis()
                            .saturating_add((limits.prepare_time + limits.sweep).as_millis())
                            as u64,
                    ),
                    outcome: Outcome::Preparing,
                },
            );
            permit
        };
        self.start_sweeper();
        let store = Arc::clone(store);
        let job_id = id.clone();
        tokio::spawn(async move {
            let _prepare_permit = prepare_permit;
            let quota = Arc::clone(&store.quota);
            let deadline = Instant::now() + limits.prepare_time;
            let job_paths = paths.clone();
            let result = tokio::task::spawn_blocking(move || {
                build(&files, &paths, format, quota, limits, deadline)
            })
            .await
            .unwrap_or_else(|_| Err(Error::internal()));
            if let Ok(mut jobs) = store.jobs.lock()
                && let Some(job) = jobs.get_mut(&job_id)
                // A timed-out job's ID may already have been reused.
                && Arc::ptr_eq(&job.paths, &job_paths)
            {
                job.expires = Some(Instant::now() + limits.ttl);
                job.expires_at = Some(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis()
                        .saturating_add(limits.ttl.as_millis()) as u64,
                );
                job.outcome = match result {
                    Ok(stage) => Outcome::Ready(stage),
                    Err(error) => Outcome::Failed(error.1),
                };
                let failed = store.limits.failed_jobs;
                let mut failures: Vec<_> = jobs
                    .iter()
                    .filter_map(|(id, job)| {
                        matches!(job.outcome, Outcome::Failed(_)).then(|| (id.clone(), job.expires))
                    })
                    .collect();
                failures.sort_by_key(|(_, expires)| *expires);
                while failures.len() > failed {
                    if let Some((id, _)) = failures.first().cloned() {
                        jobs.remove(&id);
                        failures.remove(0);
                    }
                }
            }
        });
        Ok(Created { id })
    }

    fn start_sweeper(&self) {
        self.0.sweep_started.call_once(|| {
            let weak = Arc::downgrade(&self.0);
            let interval = self.0.limits.sweep;
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    let Some(store) = weak.upgrade() else { break };
                    store.sweep();
                }
            });
        });
    }

    pub fn status(&self, owner: &str, id: &str) -> Result<Status> {
        let jobs = self.0.jobs.lock().map_err(|_| Error::internal())?;
        let job = find_job(&jobs, owner, id)?;
        Ok(match &job.outcome {
            Outcome::Preparing => Status::Preparing,
            Outcome::Ready(_) => Status::Ready {
                filename: job.filename.clone(),
                expires_at: job.expires_at.unwrap_or_default(),
            },
            Outcome::Failed(error) => Status::Failed { error },
        })
    }

    pub fn download(&self, owner: &str, id: &str, head_only: bool) -> Result<Download> {
        let mut jobs = self.0.jobs.lock().map_err(|_| Error::internal())?;
        let job = find_job(&jobs, owner, id)?;
        let length = match &job.outcome {
            Outcome::Preparing => return Err(Error::conflict("归档尚未就绪")),
            Outcome::Failed(error) => return Err(Error::conflict(error)),
            Outcome::Ready(stage) => stage.size(),
        };
        let format = job.format;
        let filename = job.filename.clone();
        let body = if head_only {
            let _permit = self.0.downloads.clone().try_acquire_owned().map_err(|_| {
                Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "归档下载并发数已达上限，请稍后重试",
                )
            })?;
            Body::empty()
        } else {
            let permit = self.0.downloads.clone().try_acquire_owned().map_err(|_| {
                Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "归档下载并发数已达上限，请稍后重试",
                )
            })?;
            let Some(Job {
                outcome: Outcome::Ready(stage),
                ..
            }) = jobs.remove(id)
            else {
                return Err(Error::internal());
            };
            drop(jobs);
            download_body(stage, permit, self.0.limits.download_time)
        };
        Ok(Download {
            format,
            filename,
            length,
            body,
        })
    }
}

impl Store {
    fn sweep(&self) {
        if let Ok(mut jobs) = self.jobs.lock() {
            let now = Instant::now();
            let expired: Vec<_> = jobs
                .extract_if(|_, job| job.expires.is_some_and(|expiry| expiry <= now))
                .collect();
            drop(jobs);
            drop(expired);
        }
    }
}

fn find_job<'a>(jobs: &'a HashMap<String, Job>, owner: &str, id: &str) -> Result<&'a Job> {
    let now = Instant::now();
    jobs.get(id)
        .filter(|job| job.owner == owner && job.expires.is_none_or(|expiry| expiry > now))
        .ok_or(Error::new(
            StatusCode::NOT_FOUND,
            "归档任务不存在、已过期或已下载",
        ))
}

const DOWNLOAD_CHUNK: u64 = 64 * 1024;

fn download_body(stage: Stage, permit: OwnedSemaphorePermit, timeout: Duration) -> Body {
    let (tx, mut rx) = mpsc::channel(1);
    tokio::spawn(async move {
        // The producer also times out when HTTP backpressure prevents the body being polled.
        if tokio::time::timeout(timeout, send_download((stage, permit), &tx))
            .await
            .is_err()
        {
            let _ = tx.try_send(Err(io::ErrorKind::TimedOut.into()));
        }
    });
    Body::from_stream(futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx)))
}

async fn send_download(
    mut active: (Stage, OwnedSemaphorePermit),
    tx: &mpsc::Sender<io::Result<Bytes>>,
) {
    let mut remaining = active.0.size();
    while remaining > 0 {
        let Ok(slot) = tx.reserve().await else { break };
        let len = remaining.min(DOWNLOAD_CHUNK);
        // The blocking read owns both the inode and its quota even if the async producer is cancelled.
        match tokio::task::spawn_blocking(move || {
            let mut data = vec![0; len as usize];
            let result = active
                .0
                .file
                .read_exact(&mut data)
                .map(|()| Bytes::from(data));
            (active, result)
        })
        .await
        {
            Ok((handle, Ok(bytes))) => {
                active = handle;
                remaining -= len;
                slot.send(Ok(bytes));
            }
            Ok((_, Err(error))) => {
                slot.send(Err(error));
                break;
            }
            Err(error) => {
                slot.send(Err(io::Error::other(error)));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests;
