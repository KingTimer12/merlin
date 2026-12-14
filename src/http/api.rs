//! Evolution-API compatible REST surface.

use super::error;
use ntex::http::StatusCode;
use ntex::web::{
    self, HttpRequest, HttpResponse,
    types::{Json, Path},
};
use serde::Deserialize;
use serde_json::json;

macro_rules! guard {
    ($req:expr, $st:expr, $inst:expr) => {
        if let Err(res) = super::gate(&$req, $st, $inst) {
            return res;
        }
    };
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateInstance {
    instance_name: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    number: Option<String>,
    #[serde(default)]
    qrcode: bool,
    #[serde(default)]
    webhook: Option<WebhookCfg>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum WebhookCfg {
    Url(String),
    Obj {
        url: String,
        /// HMAC key; generated when omitted and no global key is set.
        #[serde(default)]
        secret: Option<String>,
    },
}

#[web::post("/instance/create")]
pub async fn create(req: HttpRequest, body: Json<CreateInstance>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    let b = body.into_inner();
    let (webhook, secret) = match b.webhook {
        Some(WebhookCfg::Url(u)) => (Some(u), None),
        Some(WebhookCfg::Obj { url, secret }) => (Some(url), secret),
        None => (None, None),
    };
    let inst = match st
        .manager
        .create(b.instance_name, b.number.clone(), webhook, secret, b.token)
        .await
    {
        Ok(i) => i,
        Err(e) => return e.into(),
    };
    if (b.qrcode || b.number.is_some())
        && let Err(e) = st.manager.connect(&inst, b.number).await
    {
        return e.into();
    }
    HttpResponse::Created().json(&json!({
        "instance": inst.view(),
        "hash": inst.meta.token,
        // shown only here: use it to verify X-Merlin-Signature on your endpoint
        "webhookSecret": inst.meta.webhook_secret,
    }))
}

#[web::get("/instance/fetchInstances")]
pub async fn fetch(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    let list = st.manager.list();
    let out: Vec<_> = list.iter().map(|i| i.view()).collect();
    HttpResponse::Ok().json(&out)
}

#[derive(Deserialize)]
pub struct ConnectQuery {
    number: Option<String>,
}

#[web::get("/instance/connect/{name}")]
pub async fn connect(
    req: HttpRequest,
    name: Path<String>,
    q: web::types::Query<ConnectQuery>,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let inst = match st.manager.get(&name) {
        Ok(i) => i,
        Err(e) => return e.into(),
    };
    if let Err(e) = st.manager.connect(&inst, q.into_inner().number).await {
        return e.into();
    }
    // QR arrives asynchronously from the WA socket; give it a short window.
    for _ in 0..30 {
        if inst.qr().is_some()
            || inst.pair_code().is_some()
            || inst.state() == crate::wa::ConnState::Open
        {
            break;
        }
        ntex::time::sleep(ntex::time::Millis(100)).await;
    }
    HttpResponse::Ok().json(&json!({
        "code": inst.qr(),
        "pairingCode": inst.pair_code(),
        "state": inst.state(),
    }))
}

#[web::get("/instance/connectionState/{name}")]
pub async fn connection_state(req: HttpRequest, name: Path<String>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    match st.manager.get(&name) {
        Ok(i) => HttpResponse::Ok().json(&json!({
            "instance": { "instanceName": &*name, "state": i.state() }
        })),
        Err(e) => e.into(),
    }
}

#[web::post("/instance/restart/{name}")]
pub async fn restart(req: HttpRequest, name: Path<String>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    match st.manager.restart(&name).await {
        Ok(()) => HttpResponse::Ok().json(&json!({ "status": "SUCCESS" })),
        Err(e) => e.into(),
    }
}

#[web::delete("/instance/logout/{name}")]
pub async fn instance_logout(req: HttpRequest, name: Path<String>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    match st.manager.logout(&name).await {
        Ok(()) => HttpResponse::Ok().json(&json!({ "status": "SUCCESS", "error": false })),
        Err(e) => e.into(),
    }
}

#[web::delete("/instance/delete/{name}")]
pub async fn instance_delete(req: HttpRequest, name: Path<String>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    match st.manager.delete(&name).await {
        Ok(()) => HttpResponse::Ok().json(&json!({ "status": "SUCCESS", "error": false })),
        Err(e) => e.into(),
    }
}

#[derive(Deserialize)]
pub struct SendText {
    number: String,
    text: String,
}

#[web::post("/message/sendText/{name}")]
pub async fn send_text(req: HttpRequest, name: Path<String>, body: Json<SendText>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if b.text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "text is required");
    }
    match st.manager.send_text(&name, &b.number, b.text).await {
        Ok(v) => HttpResponse::Created().json(&v),
        Err(e) => e.into(),
    }
}

#[web::get("/merlin/metrics")]
pub async fn metrics(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    HttpResponse::Ok().json(&st.manager.telemetry().snapshot())
}

#[derive(Deserialize)]
pub struct LogsQuery {
    instance: Option<String>,
    limit: Option<usize>,
}

#[web::get("/merlin/logs")]
pub async fn logs(req: HttpRequest, q: web::types::Query<LogsQuery>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, q.instance.as_deref());
    let limit = q.limit.unwrap_or(100).min(500);
    HttpResponse::Ok().json(&st.manager.telemetry().logs(limit, q.instance.as_deref()))
}

// ---------- rich messages (Evolution v2 compatible bodies) ----------

use crate::wa::{ReactionTarget, messages as build};

fn sent(r: Result<serde_json::Value, crate::wa::WaError>) -> HttpResponse {
    match r {
        Ok(v) => HttpResponse::Created().json(&v),
        Err(e) => e.into(),
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BtnIn {
    #[serde(default)]
    r#type: String,
    display_text: String,
    #[serde(default)]
    id: String,
}
#[derive(Deserialize, serde::Serialize)]
pub struct SendButtons {
    number: String,
    #[serde(default)]
    title: String,
    description: String,
    #[serde(default)]
    footer: String,
    buttons: Vec<BtnIn>,
}

#[web::post("/message/sendButtons/{name}")]
pub async fn send_buttons(
    req: HttpRequest,
    name: Path<String>,
    body: Json<SendButtons>,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if b.description.is_empty() || b.buttons.is_empty() || b.buttons.len() > 3 {
        return error(
            StatusCode::BAD_REQUEST,
            "description and 1-3 buttons are required",
        );
    }
    let request = serde_json::to_value(&b).unwrap_or_default();
    let items = b
        .buttons
        .into_iter()
        .enumerate()
        .map(|(i, x)| build::ButtonSpec {
            id: if x.id.is_empty() {
                format!("btn-{i}")
            } else {
                x.id
            },
            text: x.display_text,
        })
        .collect();
    let msg = build::buttons(&b.title, &b.description, &b.footer, items);
    sent(
        st.manager
            .send_message(&name, &b.number, "buttons", request, msg)
            .await,
    )
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowIn {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    row_id: String,
}
#[derive(Deserialize, serde::Serialize)]
pub struct SectionIn {
    #[serde(default)]
    title: String,
    rows: Vec<RowIn>,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendList {
    number: String,
    title: String,
    description: String,
    button_text: String,
    #[serde(default)]
    footer_text: String,
    sections: Vec<SectionIn>,
}

#[web::post("/message/sendList/{name}")]
pub async fn send_list(req: HttpRequest, name: Path<String>, body: Json<SendList>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if b.button_text.is_empty() || b.sections.iter().all(|s| s.rows.is_empty()) {
        return error(
            StatusCode::BAD_REQUEST,
            "buttonText and at least one row are required",
        );
    }
    let request = serde_json::to_value(&b).unwrap_or_default();
    let mut n = 0;
    let sections = b
        .sections
        .into_iter()
        .map(|s| build::SectionSpec {
            title: s.title,
            rows: s
                .rows
                .into_iter()
                .map(|r| {
                    n += 1;
                    build::RowSpec {
                        id: if r.row_id.is_empty() {
                            format!("row-{n}")
                        } else {
                            r.row_id
                        },
                        title: r.title,
                        description: r.description,
                    }
                })
                .collect(),
        })
        .collect();
    let msg = build::list(
        &b.title,
        &b.description,
        &b.button_text,
        &b.footer_text,
        sections,
    );
    sent(
        st.manager
            .send_message(&name, &b.number, "list", request, msg)
            .await,
    )
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendPoll {
    number: String,
    name: String,
    #[serde(default = "one")]
    selectable_count: u32,
    values: Vec<String>,
}
fn one() -> u32 {
    1
}

#[web::post("/message/sendPoll/{name}")]
pub async fn send_poll(req: HttpRequest, name: Path<String>, body: Json<SendPoll>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if b.name.is_empty() || b.values.len() < 2 || b.values.len() > 12 {
        return error(StatusCode::BAD_REQUEST, "name and 2-12 values are required");
    }
    let request = serde_json::to_value(&b).unwrap_or_default();
    let count = b.selectable_count.clamp(0, b.values.len() as u32);
    sent(
        st.manager
            .send_poll(&name, &b.number, request, b.name, b.values, count)
            .await,
    )
}

#[derive(Deserialize, serde::Serialize)]
pub struct SendLocation {
    number: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    address: String,
    latitude: f64,
    longitude: f64,
}

#[web::post("/message/sendLocation/{name}")]
pub async fn send_location(
    req: HttpRequest,
    name: Path<String>,
    body: Json<SendLocation>,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if !(-90.0..=90.0).contains(&b.latitude) || !(-180.0..=180.0).contains(&b.longitude) {
        return error(StatusCode::BAD_REQUEST, "invalid latitude/longitude");
    }
    let request = serde_json::to_value(&b).unwrap_or_default();
    let msg = build::location(b.latitude, b.longitude, &b.name, &b.address);
    sent(
        st.manager
            .send_message(&name, &b.number, "location", request, msg)
            .await,
    )
}

/// Read a JSON body larger than the default extractor limit (media can be
/// base64 inline), capped just above what the media size limit allows.
async fn big_json<T: serde::de::DeserializeOwned>(
    payload: &mut web::types::Payload,
) -> Result<T, HttpResponse> {
    let cap = crate::wa::media_body_limit();
    let mut buf = Vec::new();
    while let Some(chunk) = payload.recv().await {
        let chunk = chunk.map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
        if buf.len() + chunk.len() > cap {
            return Err(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "body too large (raise MERLIN_MEDIA_MAX_MB, or send a URL instead of base64)",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf)
        .map_err(|e| error(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMedia {
    number: String,
    mediatype: String,
    media: String,
    #[serde(default)]
    mimetype: Option<String>,
    #[serde(default)]
    caption: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
}

/// Logged request: never the media itself (could be megabytes of base64).
fn media_log(
    number: &str,
    kind: &str,
    media: &str,
    caption: Option<&str>,
    file_name: Option<&str>,
) -> serde_json::Value {
    let m = media.trim();
    let shown = if m.starts_with("http://") || m.starts_with("https://") {
        match m.split_once('?') {
            Some((base, _)) => format!("{base}?…"),
            None => m.to_owned(),
        }
    } else {
        format!("<base64, {} chars>", m.len())
    };
    json!({ "number": number, "mediatype": kind, "media": shown, "caption": caption, "fileName": file_name })
}

#[web::post("/message/sendMedia/{name}")]
pub async fn send_media(
    req: HttpRequest,
    name: Path<String>,
    mut payload: web::types::Payload,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b: SendMedia = match big_json(&mut payload).await {
        Ok(b) => b,
        Err(res) => return res,
    };
    let Some(kind) = crate::wa::MediaKind::parse(&b.mediatype) else {
        return error(
            StatusCode::BAD_REQUEST,
            "mediatype must be image, video, audio, ptt or document",
        );
    };
    let request = media_log(
        &b.number,
        &b.mediatype,
        &b.media,
        b.caption.as_deref(),
        b.file_name.as_deref(),
    );
    let spec = crate::wa::MediaSpec {
        kind,
        source: b.media,
        mimetype: b.mimetype,
        caption: b.caption,
        file_name: b.file_name,
    };
    sent(st.manager.send_media(&name, &b.number, request, spec).await)
}

#[derive(Deserialize)]
pub struct SendAudio {
    number: String,
    audio: String,
}

/// Voice note (Evolution `sendWhatsAppAudio`). The audio must be OGG/Opus:
/// it is sent as is, not transcoded.
#[web::post("/message/sendWhatsAppAudio/{name}")]
pub async fn send_audio(
    req: HttpRequest,
    name: Path<String>,
    mut payload: web::types::Payload,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b: SendAudio = match big_json(&mut payload).await {
        Ok(b) => b,
        Err(res) => return res,
    };
    let request = media_log(&b.number, "ptt", &b.audio, None, None);
    let spec = crate::wa::MediaSpec {
        kind: crate::wa::MediaKind::Ptt,
        source: b.audio,
        mimetype: None,
        caption: None,
        file_name: None,
    };
    sent(st.manager.send_media(&name, &b.number, request, spec).await)
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactIn {
    full_name: String,
    #[serde(default)]
    wuid: String,
    #[serde(default)]
    phone_number: String,
    #[serde(default)]
    organization: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    url: String,
}
#[derive(Deserialize, serde::Serialize)]
pub struct SendContact {
    number: String,
    contact: Vec<ContactIn>,
}

#[web::post("/message/sendContact/{name}")]
pub async fn send_contact(
    req: HttpRequest,
    name: Path<String>,
    body: Json<SendContact>,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if b.contact.is_empty() || b.contact.iter().any(|c| c.full_name.is_empty()) {
        return error(
            StatusCode::BAD_REQUEST,
            "at least one contact with fullName is required",
        );
    }
    let request = serde_json::to_value(&b).unwrap_or_default();
    let list = b
        .contact
        .into_iter()
        .map(|c| build::ContactSpec {
            phone: if c.phone_number.is_empty() {
                c.wuid
            } else {
                c.phone_number
            },
            full_name: c.full_name,
            organization: c.organization,
            email: c.email,
            url: c.url,
        })
        .collect();
    sent(
        st.manager
            .send_message(&name, &b.number, "contact", request, build::contacts(list))
            .await,
    )
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyIn {
    remote_jid: String,
    #[serde(default)]
    from_me: bool,
    id: String,
    #[serde(default)]
    participant: Option<String>,
}
#[derive(Deserialize, serde::Serialize)]
pub struct SendReaction {
    key: KeyIn,
    reaction: String,
}

#[web::post("/message/sendReaction/{name}")]
pub async fn send_reaction(
    req: HttpRequest,
    name: Path<String>,
    body: Json<SendReaction>,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if b.key.id.is_empty() || b.key.remote_jid.is_empty() {
        return error(
            StatusCode::BAD_REQUEST,
            "key.remoteJid and key.id are required",
        );
    }
    let request = serde_json::to_value(&b).unwrap_or_default();
    let k = b.key;
    let target = ReactionTarget {
        remote_jid: k.remote_jid,
        from_me: k.from_me,
        id: k.id,
        participant: k.participant,
    };
    sent(
        st.manager
            .send_reaction(&name, request, target, b.reaction)
            .await,
    )
}

// ---------- batch sending + opt-out ----------

use crate::wa::{BatchOptions, NewRecipient};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(untagged)]
pub enum RecipientIn {
    Number(String),
    Detailed {
        number: String,
        #[serde(default)]
        vars: HashMap<String, String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendBatch {
    /// Must be true: the caller confirms every recipient agreed to receive
    /// these messages.
    #[serde(default)]
    consent: bool,
    /// Template; `{{var}}` placeholders are filled from each recipient's `vars`.
    text: String,
    recipients: Vec<RecipientIn>,
    /// Pacing, caps and the failure circuit-breaker. On unless set to false,
    /// which also requires `acknowledgeRisk: true`.
    #[serde(default = "yes")]
    safeguards: bool,
    #[serde(default)]
    acknowledge_risk: bool,
    /// Fixed pause between messages when safeguards are off (ms, default 0).
    #[serde(default)]
    delay_ms: u64,
}

fn yes() -> bool {
    true
}

#[web::post("/message/sendBatch/{name}")]
pub async fn send_batch(
    req: HttpRequest,
    name: Path<String>,
    body: Json<SendBatch>,
) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    let b = body.into_inner();
    if !b.consent {
        return error(
            StatusCode::BAD_REQUEST,
            "consent must be true: confirm every recipient opted in to receive these messages",
        );
    }
    let recipients = b
        .recipients
        .into_iter()
        .map(|r| match r {
            RecipientIn::Number(number) => NewRecipient {
                number,
                vars: HashMap::new(),
            },
            RecipientIn::Detailed { number, vars } => NewRecipient { number, vars },
        })
        .collect();
    if !b.safeguards {
        if !b.acknowledge_risk {
            return error(
                StatusCode::BAD_REQUEST,
                "safeguards: false requires acknowledgeRisk: true (the sender takes responsibility for any restriction or ban)",
            );
        }
        log::warn!("batch on instance {name}: safeguards disabled by the caller");
    }
    let opts = BatchOptions {
        safeguards: b.safeguards,
        delay_ms: b.delay_ms.min(60_000),
    };
    match st.manager.start_batch(&name, &b.text, recipients, opts) {
        Ok(v) => HttpResponse::Accepted().json(&v),
        Err(e) => e.into(),
    }
}

#[web::get("/message/batch/{name}")]
pub async fn batch_list(req: HttpRequest, name: Path<String>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, Some(&name));
    HttpResponse::Ok().json(&st.manager.list_batches(&name))
}

#[web::get("/message/batch/{name}/{id}")]
pub async fn batch_get(req: HttpRequest, path: Path<(String, String)>) -> HttpResponse {
    let st = super::st();
    let (name, id) = path.into_inner();
    guard!(req, st, Some(&name));
    match st.manager.batch_view(&name, &id) {
        Ok(v) => HttpResponse::Ok().json(&v),
        Err(e) => e.into(),
    }
}

#[web::delete("/message/batch/{name}/{id}")]
pub async fn batch_cancel(req: HttpRequest, path: Path<(String, String)>) -> HttpResponse {
    let st = super::st();
    let (name, id) = path.into_inner();
    guard!(req, st, Some(&name));
    match st.manager.cancel_batch(&name, &id) {
        Ok(v) => HttpResponse::Ok().json(&v),
        Err(e) => e.into(),
    }
}

// Opt-out list is shared across instances: global key only.

#[web::get("/contacts/optout")]
pub async fn optout_list(req: HttpRequest) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    HttpResponse::Ok().json(&st.manager.optout_list())
}

#[derive(Deserialize)]
pub struct OptOutAdd {
    numbers: Vec<String>,
}

#[web::post("/contacts/optout")]
pub async fn optout_add(req: HttpRequest, body: Json<OptOutAdd>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    let (added, invalid) = st.manager.optout_add(&body.numbers);
    HttpResponse::Ok().json(&json!({ "added": added, "invalid": invalid }))
}

#[web::delete("/contacts/optout/{number}")]
pub async fn optout_remove(req: HttpRequest, number: Path<String>) -> HttpResponse {
    let st = super::st();
    guard!(req, st, None);
    if st.manager.optout_remove(&number) {
        HttpResponse::Ok().json(&json!({ "removed": true }))
    } else {
        error(StatusCode::NOT_FOUND, "number not in opt-out list")
    }
}
