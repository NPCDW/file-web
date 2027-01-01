use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::{Error, Result};
use crate::{App, random_id};

const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 1024;

#[derive(Clone)]
pub(crate) struct Session(pub String);

impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self> {
        parts.extensions.get::<Self>().cloned().ok_or(Error::new(
            StatusCode::UNAUTHORIZED,
            "此操作需要通过浏览器登录",
        ))
    }
}

pub(crate) struct Auth {
    token_hash: [u8; 32],
    secure: bool,
    session_name: String,
    sessions: Mutex<HashMap<String, Instant>>,
}

pub(crate) fn validate_token(token: &str) -> std::io::Result<()> {
    if !(32..=512).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "FILE_WEB_TOKEN 必须是 32–512 个可打印的非空格 ASCII 字符",
        ));
    }
    Ok(())
}

impl Auth {
    pub fn new(token: &str, secure: bool, session_name: &str) -> std::io::Result<Self> {
        validate_token(token)?;
        Ok(Self {
            token_hash: Sha256::digest(token).into(),
            secure,
            session_name: session_name.to_owned(),
            sessions: Mutex::default(),
        })
    }

    fn valid_bearer(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .is_some_and(|(_, token)| bool::from(self.token_hash.ct_eq(&Sha256::digest(token))))
    }

    fn valid_session<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        cookie(headers, &self.session_name).filter(|id| {
            self.sessions
                .lock()
                .ok()
                .and_then(|sessions| sessions.get(*id).copied())
                .is_some_and(|expiry| expiry > Instant::now())
        })
    }

    fn set_cookie(&self, id: &str, max_age: u64) -> Result<HeaderValue> {
        let secure = if self.secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{}={id}; Path=/api; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
            self.session_name
        ))
        .map_err(|_| Error::internal())
    }
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(&prefix))
}

pub(crate) async fn allow_mutation(request: Request, next: Next) -> Result<Response> {
    // Browsers cannot attach this header to a cross-origin request without a CORS preflight.
    if !request.method().is_safe()
        && request
            .headers()
            .get("x-file-web")
            .is_none_or(|value| value != "1")
    {
        return Err(Error::new(StatusCode::FORBIDDEN, "缺少文件管理请求标识"));
    }
    Ok(next.run(request).await)
}

pub(crate) async fn require_auth(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> Result<Response> {
    if let Some(id) = app.auth.valid_session(request.headers()).map(str::to_owned) {
        request.extensions_mut().insert(Session(id));
        Ok(next.run(request).await)
    } else if app.auth.valid_bearer(request.headers()) {
        Ok(next.run(request).await)
    } else {
        Err(Error::new(
            StatusCode::UNAUTHORIZED,
            if *request.method() == Method::GET {
                "请先登录或重新登录"
            } else {
                "登录状态已失效，请重新登录"
            },
        ))
    }
}

pub(crate) async fn login(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    if !app.auth.valid_bearer(&headers) {
        return Err(Error::new(StatusCode::UNAUTHORIZED, "访问令牌不正确"));
    }
    let id = random_id()?;
    let value = app.auth.set_cookie(&id, SESSION_TTL.as_secs())?;
    let mut sessions = app.auth.sessions.lock().map_err(|_| Error::internal())?;
    let now = Instant::now();
    sessions.retain(|_, expiry| *expiry > now);
    if let Some(previous) = cookie(&headers, &app.auth.session_name) {
        sessions.remove(previous);
    }
    if sessions.len() >= MAX_SESSIONS
        && let Some(oldest) = sessions
            .iter()
            .min_by_key(|(_, expiry)| *expiry)
            .map(|(id, _)| id.clone())
    {
        sessions.remove(&oldest);
    }
    sessions.insert(id, now + SESSION_TTL);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, value)]).into_response())
}

pub(crate) async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response> {
    if let Some(id) = cookie(&headers, &app.auth.session_name) {
        app.auth
            .sessions
            .lock()
            .map_err(|_| Error::internal())?
            .remove(id);
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, app.auth.set_cookie("", 0)?)],
    )
        .into_response())
}
