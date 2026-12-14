use std::{
    env,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub api_key: String,
    pub data_dir: PathBuf,
    pub global_webhook: Option<String>,
    /// HMAC key signing webhooks that have no key of their own.
    pub webhook_secret: Option<String>,
    pub workers: usize,
    pub wa_threads: usize,
    /// Empty = derive from asset content hash.
    pub asset_version: String,
    /// Safeguards applied to batch sending.
    pub policy: crate::wa::Policy,
    /// Requests per minute allowed per API key (0 = unlimited) and burst size.
    pub rate_per_min: u32,
    pub rate_burst: u32,
    /// Failed authentications per minute allowed per client address.
    pub auth_fail_per_min: u32,
    /// Reverse proxies allowed to set `X-Forwarded-For`.
    pub trusted_proxies: Vec<crate::http::proxy::Cidr>,
}

impl Config {
    pub fn from_env() -> Self {
        let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
        let data_dir: PathBuf = env::var("MERLIN_DATA_DIR")
            .unwrap_or_else(|_| "./data".into())
            .into();
        Self {
            bind: env::var("MERLIN_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            api_key: api_key_from_env(&data_dir),
            data_dir,
            global_webhook: env::var("MERLIN_WEBHOOK_URL")
                .ok()
                .filter(|s| !s.is_empty()),
            webhook_secret: env::var("MERLIN_WEBHOOK_SECRET")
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
            policy: crate::wa::Policy::from_env(),
            rate_per_min: num("MERLIN_RATE_LIMIT_PER_MIN", 600),
            rate_burst: num("MERLIN_RATE_BURST", 100),
            auth_fail_per_min: num("MERLIN_AUTH_FAIL_PER_MIN", 20),
            trusted_proxies: trusted_proxies_from_env(),
        }
    }
}

const MIN_KEY_LEN: usize = 16;

/// Never falls back to a well-known secret. Without a strong `MERLIN_API_KEY`,
/// a random key is generated once and kept in `<data_dir>/api-key` (mode 0600),
/// so it survives restarts. Only the file path is logged, never the key.
fn api_key_from_env(data_dir: &Path) -> String {
    let why = match env::var("MERLIN_API_KEY") {
        Ok(k) if k.trim().len() >= MIN_KEY_LEN => return k,
        // Set but too weak: a typo-sized key silently replaced by a random one
        // is confusing (the login just fails), so refuse to start instead.
        Ok(k) if !k.trim().is_empty() => {
            eprintln!(
                "error: MERLIN_API_KEY is too short ({} chars, minimum {MIN_KEY_LEN}).\n\
                 Use a longer key, e.g.: MERLIN_API_KEY=$(openssl rand -hex 16)\n\
                 Or leave it unset: a random key is then saved to {}",
                k.trim().len(),
                data_dir.join("api-key").display()
            );
            std::process::exit(1);
        }
        _ => "not set",
    };
    let path = data_dir.join("api-key");
    if let Ok(k) = std::fs::read_to_string(&path) {
        let k = k.trim();
        if k.len() >= MIN_KEY_LEN {
            log::warn!(
                "MERLIN_API_KEY {why}; using the generated key in {}",
                path.display()
            );
            return k.to_owned();
        }
    }
    let key = uuid::Uuid::new_v4().simple().to_string();
    match write_private(&path, &key) {
        Ok(()) => log::warn!(
            "MERLIN_API_KEY {why}; generated a key, saved to {}",
            path.display()
        ),
        Err(e) => log::warn!(
            "MERLIN_API_KEY {why}; generated an in-memory key (could not save to {}: {e}). \
             Set MERLIN_API_KEY to keep access across restarts",
            path.display()
        ),
    }
    key
}

fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)?.write_all(content.as_bytes())
}

fn trusted_proxies_from_env() -> Vec<crate::http::proxy::Cidr> {
    let raw = env::var("MERLIN_TRUSTED_PROXIES").unwrap_or_default();
    match crate::http::proxy::parse_list(&raw) {
        Ok(list) => list,
        Err(bad) => {
            eprintln!(
                "error: MERLIN_TRUSTED_PROXIES has invalid entries: {}\n\
                 Use addresses or CIDR ranges, comma-separated, e.g.: 127.0.0.1,10.0.0.0/8",
                bad.join(", ")
            );
            std::process::exit(1);
        }
    }
}

fn num(key: &str, default: u32) -> u32 {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}
