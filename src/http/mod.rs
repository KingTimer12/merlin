pub mod api;
pub mod dashboard;
pub mod inertia;
pub mod limiter;
pub mod proxy;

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
    /// Requests per API key (global key, or one instance token).
    pub limiter: limiter::Limiter,
    /// Failed authentications per client address (brute-force brake).
    pub auth_fail: limiter::Limiter,
    /// Reverse proxies whose `X-Forwarded-For` is believed.
    pub trusted_proxies: Vec<proxy::Cidr>,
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
            WaError::NotFound | WaError::Missing(_) => StatusCode::NOT_FOUND,
            WaError::AlreadyExists | WaError::Conflict(_) => StatusCode::CONFLICT,
            WaError::NotConnected => StatusCode::BAD_REQUEST,
            WaError::BadRequest(_) => StatusCode::BAD_REQUEST,
            WaError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        error(status, e)
    }
}

/// Who a request authenticated as. Each identity has its own rate-limit bucket.
pub enum Identity {
    Global,
    Instance(std::sync::Arc<str>),
}

impl Identity {
    fn key(&self) -> &str {
        match self {
            Self::Global => "*", // instance names cannot contain '*'
            Self::Instance(n) => n,
        }
    }
}

/// Global key via `apikey` header or cookie, or the per-instance token for
/// routes scoped to that instance (same rule as Evolution API).
pub fn identify(req: &HttpRequest, st: &AppState, instance: Option<&str>) -> Option<Identity> {
    let key = req
        .headers()
        .get("apikey")
        .and_then(|v| v.to_str().ok())
        .or_else(|| cookie(req, "merlin_key"))?;
    if key.is_empty() {
        return None;
    }
    if ct_eq(key.as_bytes(), st.api_key.as_bytes()) {
        return Some(Identity::Global);
    }
    let inst = st.manager.get(instance?).ok()?;
    ct_eq(key.as_bytes(), inst.meta.token.as_bytes())
        .then(|| Identity::Instance(inst.name().clone()))
}

/// Address the brute-force lockout is keyed on. Behind a reverse proxy, set
/// `MERLIN_TRUSTED_PROXIES` or every client shares the proxy's address.
fn client_ip(req: &HttpRequest) -> String {
    let Some(peer) = req.peer_addr() else {
        return "unknown".into();
    };
    let st = st();
    if st.trusted_proxies.is_empty() {
        return peer.ip().to_string();
    }
    let forwarded = req
        .headers()
        .get_all("x-forwarded-for")
        .filter_map(|v| v.to_str().ok());
    proxy::client_ip(peer.ip(), forwarded, &st.trusted_proxies).to_string()
}

fn too_many(retry_after_secs: u64, what: &str) -> HttpResponse {
    let mut res = error(
        StatusCode::TOO_MANY_REQUESTS,
        format!("{what}; retry in {retry_after_secs}s"),
    );
    if let Ok(v) = retry_after_secs.to_string().parse() {
        res.headers_mut().insert(ntex::http::header::RETRY_AFTER, v);
    }
    res
}

/// For a client address currently locked out by failed attempts.
pub fn locked_out(req: &HttpRequest, st: &AppState) -> Option<HttpResponse> {
    match st.auth_fail.peek(&client_ip(req)) {
        limiter::Verdict::Allowed => None,
        limiter::Verdict::Limited { retry_after_secs } => Some(too_many(
            retry_after_secs,
            "too many failed authentication attempts",
        )),
    }
}

/// Record a failed attempt; returns the response to send for it.
pub fn auth_failed(req: &HttpRequest, st: &AppState) -> HttpResponse {
    st.auth_fail.check(&client_ip(req));
    error(StatusCode::UNAUTHORIZED, "Unauthorized")
}

/// Outcome of checking a dashboard page request.
pub enum Access {
    Granted,
    /// No credentials sent (plain visitor).
    Anonymous,
    /// Refused (locked-out address); send this response as is.
    Denied(HttpResponse),
}

/// Page-level auth with the same brute-force brake as the API: a locked-out
/// address is refused before any key is compared, and a presented key that
/// does not match counts as a failed attempt. Visitors with no key are not
/// counted.
pub fn page_access(req: &HttpRequest, st: &AppState) -> Access {
    if let Some(res) = locked_out(req, st) {
        return Access::Denied(res);
    }
    if identify(req, st, None).is_some() {
        return Access::Granted;
    }
    let presented = req.headers().contains_key("apikey") || cookie(req, "merlin_key").is_some();
    if presented {
        auth_failed(req, st);
    }
    Access::Anonymous
}

/// Authenticate and rate-limit an API request.
///
/// A locked-out address is refused before the key is even looked at, so a
/// brute-force run cannot tell a correct guess from a wrong one.
pub fn gate(req: &HttpRequest, st: &AppState, instance: Option<&str>) -> Result<(), HttpResponse> {
    if let Some(res) = locked_out(req, st) {
        return Err(res);
    }
    let Some(id) = identify(req, st, instance) else {
        return Err(auth_failed(req, st));
    };
    match st.limiter.check(id.key()) {
        limiter::Verdict::Allowed => Ok(()),
        limiter::Verdict::Limited { retry_after_secs } => {
            Err(too_many(retry_after_secs, "rate limit exceeded"))
        }
    }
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
