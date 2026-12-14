//! Outgoing messages. Every send goes through [`Manager::send_with`], which
//! resolves the instance, runs the send on the WA runtime, and records one
//! log entry + counter for success or failure.

use super::instance::ConnState;
use super::jid::to_jid;
use super::{Manager, WaError};
use crate::telemetry::LogEntry;
use crate::webhook::now_ms;
use serde_json::{Value, json};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;
use whatsapp_rust::waproto::whatsapp as wa;
use whatsapp_rust::{Jid, SendResult, prelude::Client};

/// Target of a reaction (Evolution `key`).
pub struct ReactionTarget {
    pub remote_jid: String,
    pub from_me: bool,
    pub id: String,
    pub participant: Option<String>,
}

impl Manager {
    pub async fn send_text(&self, name: &str, to: &str, text: String) -> Result<Value, WaError> {
        let request = json!({ "number": to, "text": &text });
        self.send_with(name, to, "text", request, |c, j| async move {
            c.send_text(j, text).await
        })
        .await
    }

    /// Send any prebuilt protobuf message (buttons, list, location, contact…).
    pub async fn send_message(
        &self,
        name: &str,
        to: &str,
        kind: &'static str,
        request: Value,
        msg: wa::Message,
    ) -> Result<Value, WaError> {
        self.send_with(name, to, kind, request, |c, j| async move {
            c.send_message(j, msg).await
        })
        .await
    }

    pub async fn send_poll(
        &self,
        name: &str,
        to: &str,
        request: Value,
        question: String,
        options: Vec<String>,
        selectable: u32,
    ) -> Result<Value, WaError> {
        self.send_with(name, to, "poll", request, move |c, j| async move {
            // Only keep the SendResult: the full CreatedPoll carries the poll secret.
            c.polls()
                .create(j, &question, &options, selectable)
                .await
                .map(|p| p.into_parts().0)
        })
        .await
    }

    pub async fn send_reaction(
        &self,
        name: &str,
        request: Value,
        target: ReactionTarget,
        emoji: String,
    ) -> Result<Value, WaError> {
        let to = target.remote_jid.clone();
        self.send_with(name, &to, "reaction", request, move |c, j| async move {
            let mut key = wa::MessageKey::default();
            key.remote_jid = Some(target.remote_jid);
            key.from_me = Some(target.from_me);
            key.id = Some(target.id);
            key.participant = target.participant;
            c.send_reaction_raw(j, key, &emoji).await
        })
        .await
    }

    /// Generic over the send future: monomorphized per message type, so there is
    /// no boxed `dyn Future` allocation per send.
    pub(super) async fn send_with<F, Fut, E>(
        &self,
        name: &str,
        to: &str,
        kind: &'static str,
        request: Value,
        f: F,
    ) -> Result<Value, WaError>
    where
        F: FnOnce(Arc<Client>, Jid) -> Fut,
        Fut: Future<Output = Result<SendResult, E>> + Send + 'static,
        E: std::fmt::Display,
    {
        let resolved = self.get(name).and_then(|inst| {
            if inst.state() != ConnState::Open {
                return Err(WaError::NotConnected);
            }
            let client = inst.client().ok_or(WaError::NotConnected)?;
            Ok((inst, client, to_jid(to)?))
        });
        let (inst, client, jid) = match resolved {
            Ok(v) => v,
            Err(e) => {
                self.record(name.into(), kind, to.to_owned(), None, request, Err(&e));
                return Err(e);
            }
        };

        let jid_s = jid.to_string();
        let started = Instant::now();
        let fut = f(client, jid);
        let res = self
            .inner
            .rt
            .spawn(async move { fut.await.map_err(|e| WaError::Internal(format!("send: {e}"))) })
            .await
            .map_err(|e| WaError::Internal(e.to_string()))
            .and_then(|r| r)
            .map(|r| {
                json!({
                    "key": { "id": r.message_id.to_string(), "remoteJid": r.to.to_string(), "fromMe": true },
                    "status": "PENDING",
                })
            });
        let latency = Some(started.elapsed().as_millis() as u64);
        if res.is_ok() {
            inst.window.note(now_ms());
        }
        self.record(
            inst.name().clone(),
            kind,
            jid_s,
            latency,
            request,
            res.as_ref(),
        );
        res
    }

    pub(super) fn record(
        &self,
        instance: Arc<str>,
        kind: &'static str,
        jid: String,
        latency_ms: Option<u64>,
        request: Value,
        res: Result<&Value, &WaError>,
    ) {
        let tel = &self.inner.tel;
        let ok = res.is_ok();
        if ok { &tel.c.sent } else { &tel.c.send_failed }.fetch_add(1, Relaxed);
        tel.log(LogEntry {
            id: 0,
            ts: now_ms(),
            instance,
            direction: "out",
            kind,
            jid,
            ok,
            latency_ms,
            request,
            response: match res {
                Ok(v) => v.clone(),
                Err(e) => json!({ "error": e.to_string() }),
            },
        });
    }
}
