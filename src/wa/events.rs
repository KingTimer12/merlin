//! Outbound events: webhooks and incoming-message logging.

use super::Manager;
use super::instance::Instance;
use crate::telemetry::LogEntry;
use crate::webhook::{WebhookEvent, now_ms};
use serde_json::{Value, json};
use whatsapp_rust::prelude::*;
use std::sync::atomic::Ordering::Relaxed;

impl Manager {
    pub(super) fn emit(&self, inst: &Instance, event: &'static str, data: Value) {
        if let Some(url) = &inst.webhook {
            self.inner.webhooks.emit(WebhookEvent {
                event,
                instance: inst.name.clone(),
                date_time: now_ms(),
                data,
                url: url.clone(),
            });
        }
    }

    /// Hot path (every received message): count, log, forward to webhook.
    /// The payload is built once; it is only cloned when a webhook also needs it.
    pub(super) fn on_incoming(&self, inst: &Instance, ctx: &MessageContext) {
        let tel = &self.inner.tel;
        tel.c.received.fetch_add(1, Relaxed);
        let src = &ctx.info.source;
        let chat = src.chat.to_string();
        let data = json!({
            "key": {
                "id": ctx.info.id.to_string(),
                "remoteJid": &chat,
                "participant": src.sender.to_string(),
                "fromMe": src.is_from_me,
            },
            "isGroup": src.is_group,
            "text": ctx.message.text_content(),
        });
        let response = if inst.webhook.is_some() {
            let copy = data.clone();
            self.emit(inst, "messages.upsert", data);
            copy
        } else {
            data
        };
        tel.log(LogEntry {
            id: 0,
            ts: now_ms(),
            instance: inst.name.clone(),
            direction: "in",
            kind: "message",
            jid: chat,
            ok: true,
            latency_ms: None,
            request: Value::Null,
            response,
        });
    }
}
