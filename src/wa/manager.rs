//! Instance registry: create / list / delete and persistence to disk.

use super::batch::Batch;
use super::instance::{Instance, InstanceMeta};
use super::safety::{OptOut, Policy};
use super::{WaError, jid::digits};
use crate::telemetry::Telemetry;
use crate::webhook::{Webhooks, now_ms};
use dashmap::DashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Defaults applied to instances that have no webhook settings of their own.
pub(super) struct GlobalWebhook {
    pub(super) url: Option<Arc<str>>,
    pub(super) secret: Option<Arc<str>>,
}

#[derive(Clone)]
pub struct Manager {
    pub(super) inner: Arc<ManagerInner>,
}

pub(super) struct ManagerInner {
    pub(super) instances: DashMap<Arc<str>, Arc<Instance>>,
    /// Dedicated WA runtime; ntex workers never run protocol/crypto work.
    pub(super) rt: tokio::runtime::Handle,
    data_dir: PathBuf,
    pub(super) webhooks: Webhooks,
    global_webhook: GlobalWebhook,
    persist_lock: tokio::sync::Mutex<()>,
    pub(super) tel: Arc<Telemetry>,
    pub(super) policy: Policy,
    pub(super) optout: OptOut,
    pub(super) batches: DashMap<String, Arc<Batch>>,
    /// Batch progress on disk, so a restart can resume. `None` if the store
    /// could not be opened (batches then live in memory only).
    pub(super) kv: Option<Arc<crate::kv::Kv>>,
}

impl Manager {
    pub fn new(
        rt: tokio::runtime::Handle,
        data_dir: PathBuf,
        webhooks: Webhooks,
        global_webhook: Option<String>,
        webhook_secret: Option<String>,
        tel: Arc<Telemetry>,
        policy: Policy,
    ) -> Self {
        std::fs::create_dir_all(data_dir.join("sessions")).expect("create data dir");
        let optout = OptOut::load(data_dir.join("optout.json"));
        let kv = match crate::kv::Kv::open(data_dir.join("merlin.kv")) {
            Ok(kv) => Some(Arc::new(kv)),
            Err(e) => {
                log::error!("batch store unavailable, batches won't survive a restart: {e}");
                None
            }
        };
        Self {
            inner: Arc::new(ManagerInner {
                instances: DashMap::new(),
                rt,
                data_dir,
                webhooks,
                global_webhook: GlobalWebhook {
                    url: global_webhook.map(Into::into),
                    secret: webhook_secret.filter(|s| !s.is_empty()).map(Into::into),
                },
                persist_lock: tokio::sync::Mutex::new(()),
                tel,
                policy,
                optout,
                batches: DashMap::new(),
                kv,
            }),
        }
    }

    pub fn telemetry(&self) -> &Telemetry {
        &self.inner.tel
    }

    fn registry_path(&self) -> PathBuf {
        self.inner.data_dir.join("instances.json")
    }

    pub(super) fn session_path(&self, name: &str) -> PathBuf {
        self.inner
            .data_dir
            .join("sessions")
            .join(format!("{name}.db"))
    }

    /// Load persisted instances and reconnect the ones with a stored session.
    pub async fn restore(&self) {
        let Ok(raw) = std::fs::read(self.registry_path()) else {
            return;
        };
        let metas: Vec<InstanceMeta> = match serde_json::from_slice(&raw) {
            Ok(m) => m,
            Err(e) => return log::error!("instances.json corrupt: {e}"),
        };
        for meta in metas {
            let has_session = self.session_path(&meta.instance_name).exists();
            let inst = self.insert(meta);
            if has_session && let Err(e) = self.connect(&inst, None).await {
                log::error!("restore {}: {e}", inst.name());
            }
        }
        log::info!("restored {} instance(s)", self.inner.instances.len());
        self.restore_batches();
    }

    fn insert(&self, meta: InstanceMeta) -> Arc<Instance> {
        let inst = Arc::new(Instance::new(meta, &self.inner.global_webhook));
        self.inner
            .instances
            .insert(inst.name().clone(), inst.clone());
        inst
    }

    /// Atomic write (tmp + rename) of the registry. One-time-ish cost, kept simple.
    async fn persist(&self) {
        let _g = self.inner.persist_lock.lock().await;
        let metas: Vec<InstanceMeta> = self
            .inner
            .instances
            .iter()
            .map(|e| e.value().meta.clone())
            .collect();
        let path = self.registry_path();
        let tmp = path.with_extension("json.tmp");
        let res = serde_json::to_vec_pretty(&metas)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = res {
            log::error!("persist instances: {e}");
        }
    }

    pub fn get(&self, name: &str) -> Result<Arc<Instance>, WaError> {
        self.inner
            .instances
            .get(name)
            .map(|e| e.value().clone())
            .ok_or(WaError::NotFound)
    }

    pub fn list(&self) -> Vec<Arc<Instance>> {
        let mut v: Vec<_> = self
            .inner
            .instances
            .iter()
            .map(|e| e.value().clone())
            .collect();
        v.sort_unstable_by(|a, b| a.name().cmp(b.name()));
        v
    }

    pub async fn create(
        &self,
        name: String,
        number: Option<String>,
        webhook: Option<String>,
        webhook_secret: Option<String>,
        token: Option<String>,
    ) -> Result<Arc<Instance>, WaError> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(WaError::BadRequest(
                "instanceName must be 1-64 chars of [A-Za-z0-9_-]".into(),
            ));
        }
        if self.inner.instances.contains_key(name.as_str()) {
            return Err(WaError::AlreadyExists);
        }
        let token = match token.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) {
            Some(t) if t.len() < 16 => {
                return Err(WaError::BadRequest(
                    "token must be at least 16 chars".into(),
                ));
            }
            Some(t) => t,
            None => uuid::Uuid::new_v4().simple().to_string(),
        };
        let meta = InstanceMeta {
            instance_name: name,
            token,
            number: number.map(|n| digits(&n)).filter(|n| !n.is_empty()),
            // A webhook always gets a signing key: the one given, the global one,
            // or a fresh random one returned once in the create response.
            webhook_secret: webhook.as_ref().and_then(|_| {
                webhook_secret.filter(|s| !s.is_empty()).or_else(|| {
                    self.inner
                        .global_webhook
                        .secret
                        .is_none()
                        .then(|| uuid::Uuid::new_v4().simple().to_string())
                })
            }),
            webhook,
            created_at: now_ms(),
        };
        let inst = self.insert(meta);
        self.persist().await;
        Ok(inst)
    }

    pub async fn delete(&self, name: &str) -> Result<(), WaError> {
        self.logout(name).await?;
        self.inner.instances.remove(name);
        self.persist().await;
        Ok(())
    }
}
