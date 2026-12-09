use std::{env, path::PathBuf};

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub api_key: String,
    pub data_dir: PathBuf,
    pub global_webhook: Option<String>,
    pub workers: usize,
    pub wa_threads: usize,
    /// Empty = derive from asset content hash.
    pub asset_version: String,
}

impl Config {
    pub fn from_env() -> Self {
        let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
        Self {
            bind: env::var("MERLIN_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            api_key: api_key_from_env(),
            data_dir: env::var("MERLIN_DATA_DIR")
                .unwrap_or_else(|_| "./data".into())
                .into(),
            global_webhook: env::var("MERLIN_WEBHOOK_URL")
                .ok()
                .filter(|s| !s.is_empty()),
            workers: env::var("MERLIN_HTTP_WORKERS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(cpus),
            wa_threads: env::var("MERLIN_WA_THREADS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(cpus),
            asset_version: env::var("MERLIN_ASSET_VERSION").unwrap_or_default(),
        }
    }
}

const MIN_KEY_LEN: usize = 16;

/// Never falls back to a well-known secret: an unset or too-short
/// `MERLIN_API_KEY` yields a random key, printed once at startup.
fn api_key_from_env() -> String {
    match env::var("MERLIN_API_KEY") {
        Ok(k) if k.trim().len() >= MIN_KEY_LEN => k,
        other => {
            let key = uuid::Uuid::new_v4().simple().to_string();
            let why = if other.is_ok() {
                "shorter than 16 chars"
            } else {
                "not set"
            };
            log::warn!("MERLIN_API_KEY {why}; generated a random key for this run: {key}");
            key
        }
    }
}
