//! One WhatsApp account: persisted metadata plus live connection state.

use super::manager::GlobalWebhook;
use super::safety::{DAY_MS, SendWindow};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use whatsapp_rust::prelude::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum ConnState {
    Close = 0,
    Connecting = 1,
    Open = 2,
}

impl ConnState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Connecting,
            2 => Self::Open,
            _ => Self::Close,
        }
    }
}

/// Persisted part of an instance (`instances.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceMeta {
    pub instance_name: String,
    pub token: String,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    pub webhook: Option<String>,
    /// HMAC key for this instance's webhooks; never returned by listing routes.
    #[serde(default)]
    pub webhook_secret: Option<String>,
    /// Creation time (ms since epoch); 0 for instances created before this
    /// was tracked. Drives the new-number warm-up ramp.
    #[serde(default)]
    pub created_at: u64,
}

pub struct Instance {
    pub meta: InstanceMeta,
    /// Shared name: cloned into every log entry and webhook as a refcount bump.
    pub(super) name: Arc<str>,
    /// Resolved webhook URL (instance or global), computed once at creation
    /// instead of on every emitted event.
    pub(super) webhook: Option<Arc<str>>,
    /// Resolved signing key (instance or global).
    pub(super) webhook_secret: Option<Arc<str>>,
    state: AtomicU8,
    pub(super) qr: RwLock<Option<String>>,
    pub(super) pair_code: RwLock<Option<String>>,
    pub(super) client: RwLock<Option<Arc<Client>>>,
    pub(super) handle: Mutex<Option<BotHandle>>,
    /// Rolling record of successful sends, used for hourly/daily caps.
    pub(super) window: SendWindow,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceView<'a> {
    pub instance_name: &'a str,
    pub number: Option<&'a str>,
    pub webhook: Option<&'a str>,
    pub connection_status: ConnState,
}

impl Instance {
    pub(super) fn new(meta: InstanceMeta, global: &GlobalWebhook) -> Self {
        Self {
            name: meta.instance_name.as_str().into(),
            webhook: meta
                .webhook
                .as_deref()
                .map(Arc::from)
                .or_else(|| global.url.clone()),
            webhook_secret: meta
                .webhook_secret
                .as_deref()
                .map(Arc::from)
                .or_else(|| global.secret.clone()),
            meta,
            state: AtomicU8::new(ConnState::Close as u8),
            qr: RwLock::new(None),
            pair_code: RwLock::new(None),
            client: RwLock::new(None),
            handle: Mutex::new(None),
            window: SendWindow::default(),
        }
    }

    /// Whole days since creation, or `None` if unknown.
    pub(super) fn age_days(&self, now: u64) -> Option<u64> {
        (self.meta.created_at > 0).then(|| now.saturating_sub(self.meta.created_at) / DAY_MS)
    }

    pub fn name(&self) -> &Arc<str> {
        &self.name
    }
    pub fn state(&self) -> ConnState {
        ConnState::from_u8(self.state.load(Ordering::Acquire))
    }
    pub(super) fn set_state(&self, s: ConnState) {
        self.state.store(s as u8, Ordering::Release);
    }
    pub fn qr(&self) -> Option<String> {
        self.qr.read().clone()
    }
    pub fn pair_code(&self) -> Option<String> {
        self.pair_code.read().clone()
    }
    pub fn client(&self) -> Option<Arc<Client>> {
        self.client.read().clone()
    }
    pub fn view(&self) -> InstanceView<'_> {
        InstanceView {
            instance_name: &self.meta.instance_name,
            number: self.meta.number.as_deref(),
            webhook: self.meta.webhook.as_deref(),
            connection_status: self.state(),
        }
    }
}
