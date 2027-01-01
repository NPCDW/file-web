use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rustix::io::Errno;
use serde::Serialize;

pub(crate) type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub(crate) struct Error(pub StatusCode, pub &'static str, Detail);

#[derive(Debug)]
struct Detail {
    code: &'static str,
    outcome: Option<WriteOutcome>,
    paths: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WriteOutcome {
    NotApplied,
    Published,
    Partial,
    Unknown,
}

impl Error {
    pub fn new(status: StatusCode, message: &'static str) -> Self {
        let code = match status {
            StatusCode::BAD_REQUEST => "invalidRequest",
            StatusCode::UNAUTHORIZED => "unauthorized",
            StatusCode::FORBIDDEN => "forbidden",
            StatusCode::NOT_FOUND => "notFound",
            StatusCode::CONFLICT => "conflict",
            StatusCode::PAYLOAD_TOO_LARGE => "tooLarge",
            StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported",
            StatusCode::INSUFFICIENT_STORAGE => "noSpace",
            _ => "operationFailed",
        };
        Self(
            status,
            message,
            Detail {
                code,
                outcome: None,
                paths: Vec::new(),
            },
        )
    }

    pub fn code(mut self, code: &'static str) -> Self {
        self.2.code = code;
        self
    }

    pub fn write(mut self, outcome: WriteOutcome, paths: impl IntoIterator<Item = String>) -> Self {
        self.2.outcome = Some(outcome);
        self.2.paths.extend(paths);
        self
    }

    pub fn before_write(mut self) -> Self {
        self.2.outcome.get_or_insert(WriteOutcome::NotApplied);
        self
    }

    pub fn attach_write_path(mut self, path: &str) -> Self {
        if self.2.outcome.is_some() && !self.2.paths.iter().any(|known| known == path) {
            self.2.paths.push(path.to_owned());
        }
        self
    }

    pub fn published(self, path: &str) -> Self {
        self.code("postCommitCheckFailed")
            .write(WriteOutcome::Published, [path.to_owned()])
    }

    pub fn confirm_published(self, path: &str) -> Self {
        if self.2.outcome.is_some() {
            self.attach_write_path(path)
        } else {
            self.published(path)
        }
    }

    #[cfg(test)]
    pub fn outcome(&self) -> Option<WriteOutcome> {
        self.2.outcome
    }

    #[cfg(test)]
    pub fn detail(&self) -> (&'static str, &[String]) {
        (self.2.code, &self.2.paths)
    }

    pub fn bad_path() -> Self {
        Self::new(StatusCode::BAD_REQUEST, "无效的文件路径")
    }

    pub fn listing_query() -> Self {
        Self::new(StatusCode::BAD_REQUEST, "无效的目录列表查询或游标")
    }

    pub fn conflict(message: &'static str) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    pub fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "服务器无法完成文件操作")
    }

    pub fn unsupported(message: &'static str) -> Self {
        Self::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, message)
    }
}

impl From<Errno> for Error {
    fn from(error: Errno) -> Self {
        match error {
            Errno::NOENT => Self::new(StatusCode::NOT_FOUND, "文件或目录不存在"),
            Errno::ACCESS | Errno::PERM | Errno::ROFS | Errno::LOOP => {
                Self::new(StatusCode::FORBIDDEN, "无权访问该路径或路径包含符号链接")
            }
            Errno::NOTDIR => Self::new(StatusCode::BAD_REQUEST, "路径包含非目录项目"),
            Errno::EXIST => Self::conflict("目标已存在").code("targetExists"),
            Errno::NOTEMPTY | Errno::BUSY => Self::conflict("目录正被使用或内容已变化"),
            Errno::XDEV => Self::conflict("文件系统不允许此操作跨越挂载点"),
            Errno::INVAL | Errno::NAMETOOLONG => Self::bad_path(),
            Errno::NOSPC => Self::new(StatusCode::INSUFFICIENT_STORAGE, "服务器存储空间不足"),
            _ => Self::internal(),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        error.raw_os_error().map_or_else(Self::internal, |code| {
            Self::from(Errno::from_raw_os_error(code))
        })
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: &'static str,
            code: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            outcome: Option<WriteOutcome>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            paths: Vec<String>,
        }
        let mut response = (
            self.0,
            Json(Body {
                error: self.1,
                code: self.2.code,
                outcome: self.2.outcome,
                paths: self.2.paths,
            }),
        )
            .into_response();
        if self.0 == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                axum::http::header::WWW_AUTHENTICATE,
                axum::http::HeaderValue::from_static("Bearer"),
            );
        }
        response
    }
}
