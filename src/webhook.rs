//! Async webhook fan-out. Events go into a bounded channel; a pool of tasks
//! POSTs them with a shared, keep-alive `reqwest` client. Never blocks the
//! WhatsApp event loop: when the queue is full the event is dropped and counted.

use crate::telemetry::Telemetry;
use hmac::{Hmac, KeyInit, Mac};
use serde::Serialize;
use sha2::Sha256;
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
    /// When set, the body is signed (see [`sign`]).
    #[serde(skip)]
    pub secret: Option<Arc<str>>,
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
                    let Ok(body) = serde_json::to_vec(&ev) else {
                        tel.c.webhooks_failed.fetch_add(1, Relaxed);
                        continue;
                    };
                    let mut req = http.post(&*url).header("content-type", "application/json");
                    if let Some(secret) = &ev.secret {
                        let ts = now_ms() / 1000;
                        req = req
                            .header("x-merlin-timestamp", ts)
                            .header("x-merlin-signature", sign(secret.as_bytes(), ts, &body));
                    }
                    match req
                        .body(body)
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

/// `sha256=<hex>` of HMAC-SHA256 over `"{timestamp}.{body}"`. The timestamp
/// (unix seconds) travels in `X-Merlin-Timestamp`; receivers should check it
/// is recent to reject replays, then compare signatures in constant time.
pub fn sign(secret: &[u8], timestamp: u64, body: &[u8]) -> String {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(secret).expect("HMAC takes any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    let mut out = String::with_capacity(7 + tag.len() * 2);
    out.push_str("sha256=");
    for b in tag {
        out.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_is_stable_and_depends_on_every_input() {
        let a = sign(b"secret", 1_700_000_000, b"{\"x\":1}");
        assert!(a.starts_with("sha256=") && a.len() == 7 + 64);
        assert_eq!(a, sign(b"secret", 1_700_000_000, b"{\"x\":1}"));
        assert_ne!(a, sign(b"other", 1_700_000_000, b"{\"x\":1}"));
        assert_ne!(a, sign(b"secret", 1_700_000_001, b"{\"x\":1}"));
        assert_ne!(a, sign(b"secret", 1_700_000_000, b"{\"x\":2}"));
    }

    /// RFC 4231 test case 2 (key "Jefe") with the ts-prefix removed by
    /// signing the full message through the same primitive.
    #[test]
    fn hmac_sha256_matches_rfc4231() {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(b"Jefe").unwrap();
        mac.update(b"what do ya want for nothing?");
        let tag: Vec<u8> = mac.finalize().into_bytes().to_vec();
        let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    /// End to end: a real delivery carries a signature that verifies against
    /// the exact bytes received, and unsigned events carry no signature.
    #[tokio::test(flavor = "multi_thread")]
    async fn delivery_is_signed_over_the_received_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url: Arc<str> = format!("http://{}/hook", listener.local_addr().unwrap()).into();
        let tel = Arc::new(Telemetry::new());
        let hooks = Webhooks::start(&tokio::runtime::Handle::current(), 1, 8, tel.clone());
        let ev = |secret: Option<&str>| WebhookEvent {
            event: "test.event",
            instance: "i".into(),
            date_time: 1,
            data: serde_json::json!({ "k": "v" }),
            url: url.clone(),
            secret: secret.map(Into::into),
        };
        hooks.emit(ev(Some("s3cret")));
        hooks.emit(ev(None));

        let mut got = Vec::new();
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut n = 0;
            let (head, body) = loop {
                n += sock.read(&mut buf[n..]).await.unwrap();
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some((h, b)) = text.split_once("\r\n\r\n") {
                    let len: usize = h
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    if b.len() >= len {
                        break (h.to_ascii_lowercase(), b.to_owned());
                    }
                }
            };
            sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .await
                .unwrap();
            got.push((head, body));
        }
        let signed = got
            .iter()
            .find(|(h, _)| h.contains("x-merlin-signature"))
            .expect("one signed delivery");
        let unsigned = got
            .iter()
            .find(|(h, _)| !h.contains("x-merlin-signature"))
            .expect("one unsigned delivery");
        assert!(!unsigned.0.contains("x-merlin-timestamp"));
        let header = |name: &str| {
            signed
                .0
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{name}: ")))
                .unwrap()
                .to_owned()
        };
        let ts: u64 = header("x-merlin-timestamp").parse().unwrap();
        assert!(now_ms() / 1000 - ts < 10);
        let expected = sign(b"s3cret", ts, signed.1.as_bytes());
        assert_eq!(header("x-merlin-signature"), expected);
        assert!(signed.1.contains("\"event\":\"test.event\""));
    }
}
