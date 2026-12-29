use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rustix::io::Errno;
use serde::Serialize;

pub(crate) type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub(crate) struct Error(pub StatusCode, pub &'static str);

impl Error {
    pub fn bad_path() -> Self {
        Self(StatusCode::BAD_REQUEST, "无效的文件路径")
    }

    pub fn listing_query() -> Self {
        Self(StatusCode::BAD_REQUEST, "无效的目录列表查询或游标")
    }

    pub fn conflict(message: &'static str) -> Self {
        Self(StatusCode::CONFLICT, message)
    }

    pub fn internal() -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, "服务器无法完成文件操作")
    }

    pub fn unsupported(message: &'static str) -> Self {
        Self(StatusCode::UNSUPPORTED_MEDIA_TYPE, message)
    }
}

impl From<Errno> for Error {
    fn from(error: Errno) -> Self {
        match error {
            Errno::NOENT => Self(StatusCode::NOT_FOUND, "文件或目录不存在"),
            Errno::ACCESS | Errno::PERM | Errno::ROFS | Errno::LOOP => {
                Self(StatusCode::FORBIDDEN, "无权访问该路径或路径包含符号链接")
            }
            Errno::NOTDIR => Self(StatusCode::BAD_REQUEST, "路径包含非目录项目"),
            Errno::EXIST => Self::conflict("目标已存在"),
            Errno::NOTEMPTY | Errno::BUSY => Self::conflict("目录正被使用或内容已变化"),
            Errno::XDEV => Self::conflict("文件系统不允许此操作跨越挂载点"),
            Errno::INVAL | Errno::NAMETOOLONG => Self::bad_path(),
            Errno::NOSPC => Self(StatusCode::INSUFFICIENT_STORAGE, "服务器存储空间不足"),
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
        }
        let mut response = (self.0, Json(Body { error: self.1 })).into_response();
        if self.0 == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                axum::http::header::WWW_AUTHENTICATE,
                axum::http::HeaderValue::from_static("Bearer"),
            );
        }
        response
    }
}
