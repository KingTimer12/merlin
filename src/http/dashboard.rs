//! Inertia-driven management dashboard + embedded static assets.

use super::{Access, inertia::Inertia, page_access};
use ntex::http::header;
use ntex::web::{self, HttpRequest, HttpResponse};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

/// Built frontend files (frontend/dist), loaded once into memory.
#[derive(Default)]
pub struct Assets(HashMap<String, (&'static str, Arc<[u8]>)>);

impl Assets {
    pub fn load(dir: &std::path::Path) -> Self {
        let mut map = HashMap::new();
        let Ok(rd) = std::fs::read_dir(dir) else {
            log::warn!(
                "frontend assets not found at {} (run `npm run build` in frontend/)",
                dir.display()
            );
            return Self(map);
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            let mime = match path.extension().and_then(|e| e.to_str()) {
                Some("js") => "application/javascript",
                Some("css") => "text/css",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("woff2") => "font/woff2",
                Some("woff") => "font/woff",
                _ => "application/octet-stream",
            };
            if let Ok(bytes) = std::fs::read(&path) {
                map.insert(name, (mime, bytes.into()));
            }
        }
        Self(map)
    }

    /// Content hash of all assets: changes on every frontend build, so the
    /// `?v=` cache-buster and the Inertia version both invalidate correctly.
    pub fn content_version(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut names: Vec<&String> = self.0.keys().collect();
        names.sort_unstable();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for n in names {
            n.hash(&mut h);
            self.0[n].1.hash(&mut h);
        }
        format!("{:016x}", h.finish())
    }
}

/// `frontend/dist/assets` relative to the working dir, falling back to the
/// crate root so `cargo run` works from any directory.
pub fn assets_dir() -> std::path::PathBuf {
    let local = std::path::PathBuf::from("frontend/dist/assets");
    if local.is_dir() {
        return local;
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("frontend/dist/assets")
}

#[web::get("/assets/{file}")]
pub async fn asset(file: web::types::Path<String>) -> HttpResponse {
    let st = super::st();
    match st.assets.0.get(file.as_str()) {
        Some((mime, bytes)) => HttpResponse::Ok()
            .content_type(*mime)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(ntex::util::Bytes::copy_from_slice(bytes)),
        None => HttpResponse::NotFound().build(),
    }
}

#[web::get("/")]
pub async fn dashboard_home(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    match page_access(&req, st) {
        Access::Granted => {}
        Access::Anonymous => return Inertia::redirect("/login"),
        Access::Denied(res) => return res,
    }
    let list = st.manager.list();
    let instances: Vec<_> = list
        .iter()
        .map(|i| {
            json!({
                "view": i.view(),
                "qrSvg": i.qr().and_then(|q| qr_svg(&q)),
                "pairingCode": i.pair_code(),
                "token": i.meta.token,
            })
        })
        .collect();
    let tel = st.manager.telemetry();
    st.inertia.render(
        &req,
        "Dashboard",
        json!({ "instances": instances, "metrics": tel.snapshot(), "logs": tel.logs(25, None) }),
    )
}

#[web::get("/login")]
pub async fn login_page(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    st.inertia.render(&req, "Login", json!({ "error": null }))
}

#[derive(Deserialize)]
pub struct LoginForm {
    apikey: String,
}

#[web::post("/login")]
pub async fn dashboard_login(req: HttpRequest, form: web::types::Json<LoginForm>) -> HttpResponse {
    let st = super::st();
    if let Some(res) = super::locked_out(&req, st) {
        return res;
    }
    if !super::subtle_ct(&form.apikey, &st.api_key) {
        super::auth_failed(&req, st);
        return st
            .inertia
            .render(&req, "Login", json!({ "error": "Invalid API key" }));
    }
    let mut res = Inertia::redirect("/");
    res.headers_mut().insert(
        header::SET_COOKIE,
        format!(
            "merlin_key={}; Path=/; HttpOnly; SameSite=Strict",
            form.apikey
        )
        .parse()
        .expect("cookie header"),
    );
    res
}

#[web::get("/docs")]
pub async fn docs(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    let authed = matches!(page_access(&req, st), Access::Granted);
    st.inertia.render(&req, "Docs", json!({ "authed": authed }))
}

#[web::get("/logs")]
pub async fn logs_page(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    match page_access(&req, st) {
        Access::Granted => {}
        Access::Anonymous => return Inertia::redirect("/login"),
        Access::Denied(res) => return res,
    }
    let names: Vec<String> = st
        .manager
        .list()
        .iter()
        .map(|i| i.meta.instance_name.clone())
        .collect();
    st.inertia.render(
        &req,
        "Logs",
        json!({ "logs": st.manager.telemetry().logs(500, None), "instances": names }),
    )
}

#[web::get("/batches")]
pub async fn batches_page(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    match page_access(&req, st) {
        Access::Granted => {}
        Access::Anonymous => return Inertia::redirect("/login"),
        Access::Denied(res) => return res,
    }
    let instances: Vec<_> = st
        .manager
        .list()
        .iter()
        .map(|i| json!({ "name": i.name(), "status": i.state() }))
        .collect();
    st.inertia.render(
        &req,
        "Batches",
        json!({
            "instances": instances,
            "batches": st.manager.list_all_batches(),
            "optout": st.manager.optout_list(),
            "policy": st.manager.policy(),
        }),
    )
}

#[web::post("/logout")]
pub async fn dashboard_logout() -> HttpResponse {
    let mut res = Inertia::redirect("/login");
    res.headers_mut().insert(
        header::SET_COOKIE,
        "merlin_key=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict"
            .parse()
            .expect("cookie header"),
    );
    res
}

/// Render the pairing QR locally: the payload is a login credential and must
/// never be sent to a third-party QR service.
fn qr_svg(data: &str) -> Option<String> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color<'_>>()
            .min_dimensions(240, 240)
            .quiet_zone(true)
            .build(),
    )
}
