//! Process metrics, counters and a bounded ring buffer of message logs.
//! Hot path cost: a few relaxed atomics, plus one short mutex push per message.
//! Entries are stored as `Arc<LogEntry>` so reads (dashboard polls every 2s,
//! up to 500 entries) copy pointers instead of deep-cloning JSON payloads.

use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const LOG_CAP: usize = 500;
const HISTORY_CAP: usize = 60;

#[derive(Default)]
pub struct Counters {
    pub sent: AtomicU64,
    pub send_failed: AtomicU64,
    pub received: AtomicU64,
    pub webhooks_ok: AtomicU64,
    pub webhooks_failed: AtomicU64,
    pub webhooks_dropped: AtomicU64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: u64,
    pub ts: u64,
    pub instance: Arc<str>,
    /// "out" = sent to WhatsApp, "in" = received from WhatsApp.
    pub direction: &'static str,
    pub kind: &'static str,
    pub jid: String,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub request: serde_json::Value,
    pub response: serde_json::Value,
}

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    pub ts: u64,
    pub cpu: f32,
    pub rss: u64,
    pub sent: u64,
    pub received: u64,
}

pub struct Telemetry {
    pub c: Counters,
    started: Instant,
    next_id: AtomicU64,
    logs: Mutex<VecDeque<Arc<LogEntry>>>,
    history: Mutex<VecDeque<Sample>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub uptime_secs: u64,
    pub cpu: f32,
    pub rss: u64,
    pub threads: usize,
    pub sent: u64,
    pub send_failed: u64,
    pub received: u64,
    pub webhooks_ok: u64,
    pub webhooks_failed: u64,
    pub webhooks_dropped: u64,
    pub history: Vec<Sample>,
}

impl Telemetry {
    pub fn new() -> Self {
        Self {
            c: Counters::default(),
            started: Instant::now(),
            next_id: AtomicU64::new(1),
            logs: Mutex::new(VecDeque::with_capacity(LOG_CAP)),
            history: Mutex::new(VecDeque::with_capacity(HISTORY_CAP)),
        }
    }

    pub fn log(&self, mut e: LogEntry) {
        e.id = self.next_id.fetch_add(1, Relaxed);
        let e = Arc::new(e); // allocate outside the lock
        let mut l = self.logs.lock();
        if l.len() == LOG_CAP {
            l.pop_front();
        }
        l.push_back(e);
    }

    /// Newest first, optionally filtered by instance.
    pub fn logs(&self, limit: usize, instance: Option<&str>) -> Vec<Arc<LogEntry>> {
        self.logs
            .lock()
            .iter()
            .rev()
            .filter(|e| instance.is_none_or(|i| &*e.instance == i))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn snapshot(&self) -> Snapshot {
        let h = self.history.lock();
        let last = h.back().copied().unwrap_or_default();
        Snapshot {
            uptime_secs: self.started.elapsed().as_secs(),
            cpu: last.cpu,
            rss: last.rss,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
            sent: self.c.sent.load(Relaxed),
            send_failed: self.c.send_failed.load(Relaxed),
            received: self.c.received.load(Relaxed),
            webhooks_ok: self.c.webhooks_ok.load(Relaxed),
            webhooks_failed: self.c.webhooks_failed.load(Relaxed),
            webhooks_dropped: self.c.webhooks_dropped.load(Relaxed),
            history: h.iter().copied().collect(),
        }
    }

    /// Sample CPU/RSS of this process every 2s on the WA runtime.
    pub fn spawn_sampler(self: &Arc<Self>, rt: &tokio::runtime::Handle) {
        let this = self.clone();
        rt.spawn(async move {
            use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
            let pid = Pid::from_u32(std::process::id());
            let Ok(mut sys) = System::new() else {
                return log::warn!("sysinfo unavailable; CPU/RSS metrics disabled");
            };
            let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            loop {
                tick.tick().await;
                sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
                let (cpu, rss) = sys
                    .process(pid)
                    .map_or((0.0, 0), |p| (p.cpu_usage(), p.memory()));
                let s = Sample {
                    ts: crate::webhook::now_ms(),
                    cpu,
                    rss,
                    sent: this.c.sent.load(Relaxed),
                    received: this.c.received.load(Relaxed),
                };
                let mut h = this.history.lock();
                if h.len() == HISTORY_CAP {
                    h.pop_front();
                }
                h.push_back(s);
            }
        });
    }
}
