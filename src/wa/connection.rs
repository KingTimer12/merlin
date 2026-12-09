//! Connection lifecycle: start the bot, wire its events, stop / logout.

use super::instance::{ConnState, Instance};
use super::{Manager, WaError, jid::digits};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;

impl Manager {
    /// Start the WA connection. With `pair_number`, request an 8-char pairing
    /// code instead of a QR. No-op if already running.
    pub async fn connect(
        &self,
        inst: &Arc<Instance>,
        pair_number: Option<String>,
    ) -> Result<(), WaError> {
        if inst.handle.lock().is_some() {
            return Ok(()); // QR / pair code are refreshed by events
        }
        inst.set_state(ConnState::Connecting);
        let this = self.clone();
        let inst2 = inst.clone();
        let db = self.session_path(&inst.meta.instance_name);
        let res = self
            .inner
            .rt
            .spawn(async move { this.start_bot(inst2, db, pair_number).await })
            .await
            .map_err(|e| WaError::Internal(e.to_string()))?;
        if res.is_err() {
            inst.set_state(ConnState::Close);
        }
        res
    }

    async fn start_bot(
        &self,
        inst: Arc<Instance>,
        db: PathBuf,
        pair_number: Option<String>,
    ) -> Result<(), WaError> {
        let store = SqliteStore::open(db.to_string_lossy().as_ref())
            .await
            .map_err(|e| WaError::Internal(format!("sqlite: {e}")))?;

        let (i_qr, m_qr) = (inst.clone(), self.clone());
        let (i_pc, m_pc) = (inst.clone(), self.clone());
        let (i_ok, m_ok) = (inst.clone(), self.clone());
        let (i_out, m_out) = (inst.clone(), self.clone());
        let (i_msg, m_msg) = (inst.clone(), self.clone());

        let mut builder = Bot::builder()
            .with_backend(store)
            .on_qr_code(move |code, _ttl| {
                *i_qr.qr.write() = Some(code.clone());
                m_qr.emit(&i_qr, "qrcode.updated", json!({ "qrcode": code }));
                async {}
            })
            .on_pair_code(move |code, _ttl| {
                *i_pc.pair_code.write() = Some(code.clone());
                m_pc.emit(&i_pc, "pairingcode.updated", json!({ "pairingCode": code }));
                async {}
            })
            .on_connected(move |_client| {
                i_ok.set_state(ConnState::Open);
                *i_ok.qr.write() = None;
                *i_ok.pair_code.write() = None;
                m_ok.emit(&i_ok, "connection.update", json!({ "state": "open" }));
                async {}
            })
            .on_logged_out(move |_ev| {
                i_out.set_state(ConnState::Close);
                m_out.emit(
                    &i_out,
                    "connection.update",
                    json!({ "state": "close", "reason": "logged_out" }),
                );
                async {}
            })
            .on_message(move |ctx| {
                m_msg.on_incoming(&i_msg, &ctx);
                async {}
            });

        if let Some(phone) = pair_number.map(|n| digits(&n)).filter(|n| !n.is_empty()) {
            builder = builder.with_pair_code(PairCodeOptions {
                phone_number: phone,
                ..Default::default()
            });
        }

        let bot = builder
            .build()
            .await
            .map_err(|e| WaError::Internal(format!("bot: {e}")))?;
        let handle = bot.spawn();
        *inst.client.write() = Some(handle.client());
        *inst.handle.lock() = Some(handle);
        Ok(())
    }

    async fn stop(&self, inst: &Arc<Instance>) {
        let handle = inst.handle.lock().take();
        *inst.client.write() = None;
        if let Some(h) = handle {
            let _ = self.inner.rt.spawn(async move { h.shutdown().await }).await;
        }
        inst.set_state(ConnState::Close);
    }

    pub async fn restart(&self, name: &str) -> Result<(), WaError> {
        let inst = self.get(name)?;
        self.stop(&inst).await;
        self.connect(&inst, None).await
    }

    pub async fn logout(&self, name: &str) -> Result<(), WaError> {
        let inst = self.get(name)?;
        if let Some(client) = inst.client() {
            let _ = self
                .inner
                .rt
                .spawn(async move { client.logout().await })
                .await;
        }
        self.stop(&inst).await;
        let _ = std::fs::remove_file(self.session_path(name));
        Ok(())
    }
}
