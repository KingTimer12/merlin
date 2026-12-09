//! Minimal server-side adapter for the Inertia.js protocol
//! (https://inertiajs.com/the-protocol), implemented for ntex.
//!
//! - First visit: full HTML document with the page object in `data-page`.
//! - `X-Inertia: true` visits: the page object as JSON.
//! - Asset version mismatch on GET: `409` + `X-Inertia-Location` to force a reload.
//! - Partial reloads: `X-Inertia-Partial-Data` / `X-Inertia-Partial-Component`.

use ntex::http::{StatusCode, header};
use ntex::web::{HttpRequest, HttpResponse};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Serialize)]
struct Page<'a> {
    component: &'a str,
    props: Value,
    url: &'a str,
    version: &'a str,
    #[serde(rename = "encryptHistory")]
    encrypt_history: bool,
    #[serde(rename = "clearHistory")]
    clear_history: bool,
}

#[derive(Clone)]
pub struct Inertia {
    version: std::sync::Arc<str>,
    /// HTML shell split around the page payload: `head` + escaped JSON + `tail`.
    head: std::sync::Arc<str>,
    tail: std::sync::Arc<str>,
}

impl Inertia {
    pub fn new(version: &str, title: &str) -> Self {
        let head = format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
             <title>{title}</title><link rel=\"stylesheet\" href=\"/assets/app.css?v={version}\">\
             <script type=\"module\" src=\"/assets/app.js?v={version}\" defer></script>\
             </head><body><div id=\"app\" data-page=\""
        );
        Self {
            version: version.into(),
            head: head.into(),
            tail: "\"></div></body></html>".into(),
        }
    }

    pub fn render(&self, req: &HttpRequest, component: &str, props: Value) -> HttpResponse {
        let h = req.headers();
        let is_inertia = h.get("x-inertia").is_some_and(|v| v == "true");
        let url = req.uri().path_and_query().as_str();

        if is_inertia
            && req.method() == ntex::http::Method::GET
            && h.get("x-inertia-version").and_then(|v| v.to_str().ok()) != Some(&*self.version)
        {
            return HttpResponse::builder(StatusCode::CONFLICT)
                .header("x-inertia-location", url)
                .build();
        }

        let props = partial(h, component, props);
        let page = Page {
            component,
            props,
            url,
            version: &self.version,
            encrypt_history: false,
            clear_history: false,
        };
        let json = serde_json::to_string(&page).unwrap_or_else(|_| "{}".into());

        if is_inertia {
            return HttpResponse::Ok()
                .header("x-inertia", "true")
                .header(header::VARY, "X-Inertia")
                .content_type("application/json")
                .body(json);
        }

        let mut html = String::with_capacity(self.head.len() + json.len() + 64 + self.tail.len());
        html.push_str(&self.head);
        escape_attr(&json, &mut html);
        html.push_str(&self.tail);
        HttpResponse::Ok()
            .header(header::VARY, "X-Inertia")
            .content_type("text/html; charset=utf-8")
            .body(html)
    }

    /// Inertia redirect: 303 so PUT/PATCH/DELETE turn into GET.
    pub fn redirect(to: &str) -> HttpResponse {
        HttpResponse::builder(StatusCode::SEE_OTHER)
            .header(header::LOCATION, to)
            .build()
    }
}

fn partial(h: &ntex::http::HeaderMap, component: &str, props: Value) -> Value {
    let same = h
        .get("x-inertia-partial-component")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c == component);
    let Some(only) = h
        .get("x-inertia-partial-data")
        .and_then(|v| v.to_str().ok())
    else {
        return props;
    };
    if !same {
        return props;
    }
    match props {
        Value::Object(map) => {
            let keys: Vec<&str> = only.split(',').map(str::trim).collect();
            Value::Object(
                map.into_iter()
                    .filter(|(k, _)| keys.contains(&k.as_str()))
                    .collect::<Map<_, _>>(),
            )
        }
        other => other,
    }
}

fn escape_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}
