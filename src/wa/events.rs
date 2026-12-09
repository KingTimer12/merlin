//! Outbound events: webhooks and incoming-message logging.

use super::Manager;
use super::instance::Instance;
use super::safety::{is_optout_keyword, normalize_number};
use crate::telemetry::LogEntry;
use crate::webhook::{WebhookEvent, now_ms};
use serde_json::{Value, json};
use std::sync::atomic::Ordering::Relaxed;
use whatsapp_rust::prelude::*;

impl Manager {
    pub(super) fn emit(&self, inst: &Instance, event: &'static str, data: Value) {
        if let Some(url) = &inst.webhook {
            self.inner.webhooks.emit(WebhookEvent {
                event,
                instance: inst.name.clone(),
                date_time: now_ms(),
                data,
                url: url.clone(),
                secret: inst.webhook_secret.clone(),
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
        self.auto_optout(ctx);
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

    /// A direct-chat reply such as "parar" or "sair" adds the sender to the
    /// opt-out list so later batches skip them.
    fn auto_optout(&self, ctx: &MessageContext) {
        let src = &ctx.info.source;
        if src.is_from_me || src.is_group {
            return;
        }
        let Some(text) = ctx.message.text_content() else {
            return;
        };
        if !is_optout_keyword(text) {
            return;
        }
        let chat = src.chat.to_string();
        let user = chat.split('@').next().unwrap_or_default();
        if let Some(number) = normalize_number(user)
            && self.inner.optout.add(number)
        {
            log::info!("opt-out registered from an incoming reply");
        }
    }
}
