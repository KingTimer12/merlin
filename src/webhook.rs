//! Async webhook fan-out. Events go into a bounded channel; a pool of tasks
//! POSTs them with a shared, keep-alive `reqwest` client. Never blocks the
//! WhatsApp event loop: when the queue is full the event is dropped and counted.

use crate::telemetry::Telemetry;
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use tokio::sync::mpsc;

#[derive(Serialize)]
pub struct WebhookEvent {
    pub event: &'static str,
    pub instance: Arc<str>,
    pub date_time: u64,
    pub data: serde_json::Value,
    #[serde(skip)]
    pub url: Arc<str>,
}

#[derive(Clone)]
pub struct Webhooks {
    tx: mpsc::Sender<WebhookEvent>,
    tel: Arc<Telemetry>,
}

impl Webhooks {
    pub fn start(
        rt: &tokio::runtime::Handle,
        workers: usize,
        capacity: usize,
        tel: Arc<Telemetry>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<WebhookEvent>(capacity);
        let rx = Arc::new(tokio::sync::Mutex::new(rx));
        let http = reqwest::Client::builder()
            .pool_max_idle_per_host(64)
            .tcp_nodelay(true)
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("reqwest client");
        for _ in 0..workers.max(1) {
            let rx = rx.clone();
            let http = http.clone();
            let tel = tel.clone();
            rt.spawn(async move {
                loop {
                    let Some(ev) = rx.lock().await.recv().await else {
                        break;
                    };
                    let url = ev.url.clone();
                    match http
                        .post(&*url)
                        .json(&ev)
                        .send()
                        .await
                        .and_then(|r| r.error_for_status())
                    {
                        Ok(_) => tel.c.webhooks_ok.fetch_add(1, Relaxed),
                        Err(e) => {
                            // no userinfo/path/query (may hold secrets) in logs
                            log::warn!("webhook {} failed: {}", origin(&url), e.without_url());
                            tel.c.webhooks_failed.fetch_add(1, Relaxed)
                        }
                    };
                }
            });
        }
        Self { tx, tel }
    }

    #[inline]
    pub fn emit(&self, ev: WebhookEvent) {
        if self.tx.try_send(ev).is_err() {
            self.tel.c.webhooks_dropped.fetch_add(1, Relaxed);
        }
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// `scheme://host[:port]` of a URL, dropping userinfo, path and query.
fn origin(url: &str) -> String {
    reqwest::Url::parse(url)
        .map(|u| format!("{}://{}", u.scheme(), u.host_str().unwrap_or("?")))
        .unwrap_or_else(|_| "<invalid url>".into())
}
