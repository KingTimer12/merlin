pub mod api;
pub mod dashboard;
pub mod inertia;

use crate::wa::WaError;
use ntex::http::StatusCode;
use ntex::web::{HttpRequest, HttpResponse};
use subtle_eq::ct_eq;

pub fn subtle_ct(a: &str, b: &str) -> bool {
    ct_eq(a.as_bytes(), b.as_bytes())
}

pub struct AppState {
    pub api_key: String,
    pub manager: crate::wa::Manager,
    pub inertia: inertia::Inertia,
    pub assets: dashboard::Assets,
}

static STATE: std::sync::OnceLock<AppState> = std::sync::OnceLock::new();

pub fn init(state: AppState) {
    assert!(STATE.set(state).is_ok(), "state already initialised");
}

#[inline]
pub fn st() -> &'static AppState {
    STATE.get().expect("state not initialised")
}

pub fn error(status: StatusCode, msg: impl std::fmt::Display) -> HttpResponse {
    HttpResponse::builder(status).json(&serde_json::json!({
        "status": status.as_u16(),
        "error": status.canonical_reason().unwrap_or("error"),
        "response": { "message": [msg.to_string()] },
    }))
}

impl From<WaError> for HttpResponse {
    fn from(e: WaError) -> Self {
        let status = match e {
            WaError::NotFound => StatusCode::NOT_FOUND,
            WaError::AlreadyExists => StatusCode::CONFLICT,
            WaError::NotConnected => StatusCode::BAD_REQUEST,
            WaError::BadRequest(_) => StatusCode::BAD_REQUEST,
            WaError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        error(status, e)
    }
}

/// Global key via `apikey` header, or the per-instance token for routes
/// scoped to that instance (same rule as Evolution API).
pub fn authorized(req: &HttpRequest, st: &AppState, instance: Option<&str>) -> bool {
    let Some(key) = req
        .headers()
        .get("apikey")
        .and_then(|v| v.to_str().ok())
        .or_else(|| cookie(req, "merlin_key"))
    else {
        return false;
    };
    if key.is_empty() {
        return false;
    }
    if ct_eq(key.as_bytes(), st.api_key.as_bytes()) {
        return true;
    }
    instance
        .and_then(|n| st.manager.get(n).ok())
        .is_some_and(|i| ct_eq(key.as_bytes(), i.meta.token.as_bytes()))
}

pub fn cookie<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    req.headers()
        .get(ntex::http::header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

mod subtle_eq {
    /// Constant-time comparison so key checks don't leak timing.
    pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}
