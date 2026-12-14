//! Batch sending with built-in safeguards. A batch is a background job on the
//! WA runtime that sends one message per recipient, paced and capped by the
//! [`Policy`], skipping opted-out numbers and halting on repeated failures.
//! Progress is saved to the key-value store after every step. On restart,
//! unfinished batches resume once their instance reconnects; a recipient that
//! was mid-send when the process died is marked failed, never re-sent, so a
//! crash cannot cause a duplicate message.

use super::instance::ConnState;
use super::safety::{DAY_MS, HOUR_MS, normalize_number, render};
use super::{Manager, WaError};
use crate::kv::Kv;
use crate::webhook::now_ms;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_TEXT: usize = 4096;
const KEEP_BATCHES: usize = 50;
/// Hard ceiling when safeguards are off: bounds memory, not behaviour.
const UNSAFE_MAX_BATCH: usize = 5_000;
/// How long a restored batch waits for its instance to reconnect.
const RESUME_WAIT_MS: u64 = 5 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BatchStatus {
    Running,
    /// Paused by a cap or break; resumes by itself.
    Waiting,
    Completed,
    Cancelled,
    /// Stopped for safety (disconnect, daily cap, repeated failures).
    Halted,
}

impl BatchStatus {
    fn active(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecipientStatus {
    Pending,
    Sent,
    Failed,
    Skipped,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    pub number: String,
    #[serde(skip)]
    text: String,
    pub status: RecipientStatus,
    pub detail: Option<String>,
    pub message_id: Option<String>,
    pub sent_at: Option<u64>,
}

struct State {
    status: BatchStatus,
    reason: Option<String>,
    recipients: Vec<Recipient>,
    finished_at: Option<u64>,
}

pub struct Batch {
    id: String,
    instance: Arc<str>,
    created_at: u64,
    cancel: AtomicBool,
    /// Pacing, caps, breaks and the failure circuit-breaker. On by default;
    /// switched off per batch by the caller, who then owns the risk.
    safeguards: bool,
    /// Fixed pause between messages when safeguards are off.
    delay_ms: u64,
    state: Mutex<State>,
    store: Option<Arc<Kv>>,
}

/// On-disk form of a batch header (`batch/<id>`).
#[derive(Serialize, Deserialize)]
struct MetaRow {
    id: String,
    instance: String,
    created_at: u64,
    safeguards: bool,
    delay_ms: u64,
    status: BatchStatus,
    reason: Option<String>,
    finished_at: Option<u64>,
}

/// On-disk form of one recipient (`batch/<id>/r/<index>`); keeps the text so
/// a resumed batch sends exactly what was rendered.
#[derive(Serialize, Deserialize)]
struct RecRow {
    number: String,
    text: String,
    status: RecipientStatus,
    detail: Option<String>,
    message_id: Option<String>,
    #[serde(default)]
    sent_at: Option<u64>,
}

fn meta_key(id: &str) -> String {
    format!("batch/{id}")
}
fn rec_key(id: &str, i: usize) -> String {
    format!("batch/{id}/r/{i:06}")
}
fn inflight_key(id: &str) -> String {
    format!("batch/{id}/inflight")
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    total: usize,
    pending: usize,
    sent: usize,
    failed: usize,
    skipped: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchView {
    id: String,
    instance: Arc<str>,
    status: BatchStatus,
    reason: Option<String>,
    created_at: u64,
    finished_at: Option<u64>,
    safeguards: bool,
    counts: Counts,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipients: Option<Vec<Recipient>>,
}

/// Per-batch options. `Default` keeps the safeguards on.
pub struct BatchOptions {
    pub safeguards: bool,
    /// Only used when `safeguards` is false.
    pub delay_ms: u64,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self {
            safeguards: true,
            delay_ms: 0,
        }
    }
}

pub struct NewRecipient {
    pub number: String,
    pub vars: HashMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub batch: BatchView,
    /// Rejected up front (invalid or duplicate numbers).
    pub skipped: Vec<SkippedInput>,
    pub warnings: Vec<String>,
    pub estimate_seconds: (u64, u64),
}

#[derive(Serialize)]
pub struct SkippedInput {
    pub number: String,
    pub reason: &'static str,
}

impl Batch {
    fn persist(&self, key: String, value: serde_json::Value) {
        if let Some(kv) = &self.store
            && let Err(e) = kv.set(&key, value)
        {
            log::warn!("batch {}: could not save progress: {e}", self.id);
        }
    }

    fn save_meta(&self, st: &State) {
        let row = MetaRow {
            id: self.id.clone(),
            instance: self.instance.to_string(),
            created_at: self.created_at,
            safeguards: self.safeguards,
            delay_ms: self.delay_ms,
            status: st.status,
            reason: st.reason.clone(),
            finished_at: st.finished_at,
        };
        self.persist(meta_key(&self.id), json!(row));
    }

    fn save_rec(&self, i: usize, r: &Recipient) {
        let row = RecRow {
            number: r.number.clone(),
            text: r.text.clone(),
            status: r.status,
            detail: r.detail.clone(),
            message_id: r.message_id.clone(),
            sent_at: r.sent_at,
        };
        self.persist(rec_key(&self.id, i), json!(row));
    }

    /// Save the whole batch (header + every recipient).
    fn save_all(&self) {
        let st = self.state.lock();
        self.save_meta(&st);
        for (i, r) in st.recipients.iter().enumerate() {
            self.save_rec(i, r);
        }
    }

    /// Mark recipient `i` as being sent. Cleared by [`Batch::mark`].
    fn begin_send(&self, i: usize) {
        self.persist(inflight_key(&self.id), json!(i));
    }

    fn view(&self, with_recipients: bool) -> BatchView {
        let st = self.state.lock();
        let mut counts = Counts {
            total: st.recipients.len(),
            ..Counts::default()
        };
        for r in &st.recipients {
            match r.status {
                RecipientStatus::Pending => counts.pending += 1,
                RecipientStatus::Sent => counts.sent += 1,
                RecipientStatus::Failed => counts.failed += 1,
                RecipientStatus::Skipped => counts.skipped += 1,
            }
        }
        BatchView {
            id: self.id.clone(),
            instance: self.instance.clone(),
            status: st.status,
            reason: st.reason.clone(),
            created_at: self.created_at,
            finished_at: st.finished_at,
            safeguards: self.safeguards,
            counts,
            recipients: with_recipients.then(|| st.recipients.clone()),
        }
    }

    fn status(&self) -> BatchStatus {
        self.state.lock().status
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    fn set_status(&self, status: BatchStatus, reason: Option<&str>) {
        let mut st = self.state.lock();
        if st.status == status && st.reason.as_deref() == reason {
            return;
        }
        st.status = status;
        st.reason = reason.map(str::to_owned);
        self.save_meta(&st);
    }

    /// Number and text of recipient `i`, or `None` if it is already done
    /// (a resumed batch skips what it finished before the restart).
    fn work_at(&self, i: usize) -> Option<(String, String)> {
        let st = self.state.lock();
        let r = &st.recipients[i];
        (r.status == RecipientStatus::Pending).then(|| (r.number.clone(), r.text.clone()))
    }

    fn mark(&self, i: usize, status: RecipientStatus, detail: Option<String>, id: Option<String>) {
        let mut st = self.state.lock();
        let r = &mut st.recipients[i];
        r.status = status;
        r.detail = detail;
        r.message_id = id;
        r.sent_at = (status == RecipientStatus::Sent).then(now_ms);
        self.save_rec(i, &st.recipients[i]);
        if let Some(kv) = &self.store {
            let _ = kv.delete(&inflight_key(&self.id));
        }
    }

    fn finish(&self, status: BatchStatus, reason: Option<String>) {
        let mut st = self.state.lock();
        if status == BatchStatus::Cancelled {
            for r in st
                .recipients
                .iter_mut()
                .filter(|r| r.status == RecipientStatus::Pending)
            {
                r.status = RecipientStatus::Skipped;
                r.detail = Some("cancelled".into());
            }
        }
        st.status = status;
        st.reason = reason;
        st.finished_at = Some(now_ms());
        if self.store.is_some() {
            for (i, r) in st.recipients.iter().enumerate() {
                if r.detail.as_deref() == Some("cancelled") {
                    self.save_rec(i, r);
                }
            }
            self.save_meta(&st);
        }
    }

    /// Sleep in short slices so a cancel takes effect quickly.
    /// Returns false if the batch was cancelled meanwhile.
    async fn nap(&self, ms: u64) -> bool {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            if self.cancelled() {
                return false;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            tokio::time::sleep(left.min(Duration::from_millis(500))).await;
        }
    }
}

impl Manager {
    /// Validate, register and start a batch. Returns immediately; the job
    /// runs in the background.
    pub fn start_batch(
        &self,
        name: &str,
        template: &str,
        input: Vec<NewRecipient>,
        opts: BatchOptions,
    ) -> Result<Started, WaError> {
        let inst = self.get(name)?;
        let pol = &self.inner.policy;
        if inst.state() != ConnState::Open {
            return Err(WaError::NotConnected);
        }
        if template.trim().is_empty() || template.len() > MAX_TEXT {
            return Err(WaError::BadRequest(format!(
                "text must be 1-{MAX_TEXT} bytes"
            )));
        }
        let max = if opts.safeguards {
            pol.max_batch
        } else {
            UNSAFE_MAX_BATCH
        };
        if input.is_empty() || input.len() > max {
            return Err(WaError::BadRequest(format!("recipients must be 1-{max}")));
        }
        if self
            .inner
            .batches
            .iter()
            .any(|b| &*b.instance == name && b.status().active())
        {
            return Err(WaError::Conflict(
                "a batch is already running on this instance".into(),
            ));
        }

        let mut seen = HashSet::new();
        let mut recipients = Vec::with_capacity(input.len());
        let mut skipped = Vec::new();
        for r in input {
            let Some(number) = normalize_number(&r.number) else {
                skipped.push(SkippedInput {
                    number: r.number,
                    reason: "invalid number",
                });
                continue;
            };
            if !seen.insert(number.clone()) {
                skipped.push(SkippedInput {
                    number,
                    reason: "duplicate",
                });
                continue;
            }
            let text = render(template, &r.vars).map_err(|k| {
                WaError::BadRequest(format!("recipient {number}: missing variable '{k}'"))
            })?;
            recipients.push(Recipient {
                number,
                text,
                status: RecipientStatus::Pending,
                detail: None,
                message_id: None,
                sent_at: None,
            });
        }
        if recipients.is_empty() {
            return Err(WaError::BadRequest("no valid recipients".into()));
        }

        let now = now_ms();
        let mut warnings = Vec::new();
        let opted = recipients
            .iter()
            .filter(|r| self.inner.optout.contains(&r.number))
            .count();
        if opted > 0 {
            warnings.push(format!("{opted} opted-out recipient(s) will be skipped"));
        }
        let sendable = recipients.len() - opted;
        let estimate_seconds = if opts.safeguards {
            let daily = pol.daily_cap_for(inst.age_days(now));
            let left =
                daily.saturating_sub(inst.window.count_since(now.saturating_sub(DAY_MS))) as usize;
            if sendable > left {
                warnings.push(format!(
                    "daily limit for this instance is {daily}/24h ({left} left): the batch will halt after {left} message(s)"
                ));
            }
            pol.estimate_secs(sendable)
        } else {
            warnings.push(
                "safeguards are off: no pacing, caps, breaks or automatic halt. Sending fast can get the number restricted or banned".into(),
            );
            let secs = sendable.saturating_sub(1) as u64 * opts.delay_ms / 1000;
            (secs, secs)
        };

        let batch = Arc::new(Batch {
            id: uuid::Uuid::new_v4().simple().to_string(),
            instance: inst.name().clone(),
            created_at: now,
            cancel: AtomicBool::new(false),
            safeguards: opts.safeguards,
            delay_ms: opts.delay_ms,
            state: Mutex::new(State {
                status: BatchStatus::Running,
                reason: None,
                recipients,
                finished_at: None,
            }),
            store: self.inner.kv.clone(),
        });
        self.prune_batches();
        batch.save_all();
        self.inner.batches.insert(batch.id.clone(), batch.clone());
        let started = Started {
            batch: batch.view(false),
            skipped,
            warnings,
            estimate_seconds,
        };
        let this = self.clone();
        self.inner
            .rt
            .spawn(async move { this.run_batch(batch).await });
        Ok(started)
    }

    fn prune_batches(&self) {
        let batches = &self.inner.batches;
        if batches.len() < KEEP_BATCHES {
            return;
        }
        let oldest = batches
            .iter()
            .filter(|b| !b.status().active())
            .min_by_key(|b| b.created_at)
            .map(|b| b.id.clone());
        if let Some(id) = oldest {
            batches.remove(&id);
            if let Some(kv) = &self.inner.kv {
                let _ = kv.delete_prefix(&format!("batch/{id}/"));
                let _ = kv.delete(&meta_key(&id));
            }
        }
    }

    fn find_batch(&self, name: &str, id: &str) -> Result<Arc<Batch>, WaError> {
        self.inner
            .batches
            .get(id)
            .map(|b| b.value().clone())
            .filter(|b| &*b.instance == name)
            .ok_or(WaError::Missing("batch"))
    }

    pub fn batch_view(&self, name: &str, id: &str) -> Result<BatchView, WaError> {
        Ok(self.find_batch(name, id)?.view(true))
    }

    pub fn list_batches(&self, name: &str) -> Vec<BatchView> {
        let mut v: Vec<_> = self
            .inner
            .batches
            .iter()
            .filter(|b| &*b.instance == name)
            .map(|b| b.view(false))
            .collect();
        v.sort_unstable_by_key(|b| std::cmp::Reverse(b.created_at));
        v
    }

    /// Recent batches across all instances, newest first (no recipient lists).
    pub fn list_all_batches(&self) -> Vec<BatchView> {
        let mut v: Vec<_> = self.inner.batches.iter().map(|b| b.view(false)).collect();
        v.sort_unstable_by_key(|b| std::cmp::Reverse(b.created_at));
        v
    }

    pub fn policy(&self) -> &super::safety::Policy {
        &self.inner.policy
    }

    pub fn cancel_batch(&self, name: &str, id: &str) -> Result<BatchView, WaError> {
        let b = self.find_batch(name, id)?;
        if b.status().active() {
            b.cancel.store(true, Ordering::Release);
        }
        Ok(b.view(false))
    }

    async fn run_batch(self, batch: Arc<Batch>) {
        let pol = self.inner.policy.clone();
        let n = batch.state.lock().recipients.len();
        let (mut sent_run, mut fails) = (0u32, 0u32);

        for i in 0..n {
            if batch.cancelled() {
                return batch.finish(BatchStatus::Cancelled, None);
            }
            let Some((number, text)) = batch.work_at(i) else {
                continue;
            };
            if batch.cancelled() {
                return batch.finish(BatchStatus::Cancelled, None);
            }
            if self.inner.optout.contains(&number) {
                batch.mark(i, RecipientStatus::Skipped, Some("opted out".into()), None);
                continue;
            }
            let Ok(inst) = self.get(&batch.instance) else {
                return batch.finish(BatchStatus::Halted, Some("instance deleted".into()));
            };

            // Wait for room under the hourly cap; stop at the daily cap.
            loop {
                if inst.state() != ConnState::Open {
                    return batch.finish(BatchStatus::Halted, Some("instance disconnected".into()));
                }
                if !batch.safeguards {
                    break;
                }
                let now = now_ms();
                let daily = pol.daily_cap_for(inst.age_days(now));
                if inst.window.count_since(now.saturating_sub(DAY_MS)) >= daily {
                    return batch.finish(
                        BatchStatus::Halted,
                        Some(format!("daily limit reached ({daily} messages per 24h)")),
                    );
                }
                let hour_ago = now.saturating_sub(HOUR_MS);
                if inst.window.count_since(hour_ago) < pol.hourly_cap {
                    break;
                }
                let wait = inst
                    .window
                    .oldest_since(hour_ago)
                    .map_or(60_000, |t| (t + HOUR_MS).saturating_sub(now) + 1_000);
                batch.set_status(
                    BatchStatus::Waiting,
                    Some(&format!(
                        "hourly limit reached ({}/h); resumes automatically",
                        pol.hourly_cap
                    )),
                );
                if !batch.nap(wait).await {
                    return batch.finish(BatchStatus::Cancelled, None);
                }
            }
            batch.set_status(BatchStatus::Running, None);

            // Human-scale pacing between messages, with a longer break periodically.
            if sent_run > 0 && (batch.safeguards || batch.delay_ms > 0) {
                let pause = if !batch.safeguards {
                    Duration::from_millis(batch.delay_ms)
                } else if pol.break_every > 0 && sent_run % pol.break_every == 0 {
                    batch.set_status(
                        BatchStatus::Waiting,
                        Some("scheduled break between messages"),
                    );
                    pol.break_len()
                } else {
                    pol.delay()
                };
                if !batch.nap(pause.as_millis() as u64).await {
                    return batch.finish(BatchStatus::Cancelled, None);
                }
                batch.set_status(BatchStatus::Running, None);
            }

            batch.begin_send(i);
            match self.send_text(&batch.instance, &number, text).await {
                Ok(v) => {
                    let id = v["key"]["id"].as_str().map(str::to_owned);
                    batch.mark(i, RecipientStatus::Sent, None, id);
                    sent_run += 1;
                    fails = 0;
                }
                Err(e) => {
                    batch.mark(i, RecipientStatus::Failed, Some(e.to_string()), None);
                    fails += 1;
                    if batch.safeguards && fails >= pol.max_consecutive_failures {
                        return batch.finish(
                            BatchStatus::Halted,
                            Some(format!(
                                "{fails} failures in a row; stopped to protect the account"
                            )),
                        );
                    }
                }
            }
        }
        batch.finish(BatchStatus::Completed, None);
    }

    /// Load saved batches. Unfinished ones resume once their instance is
    /// connected (waiting up to [`RESUME_WAIT_MS`]). Batch sends from the last
    /// 24h are replayed into each instance's send window, so the hourly and
    /// daily caps still count them after a restart.
    pub(super) fn restore_batches(&self) {
        let Some(kv) = self.inner.kv.clone() else {
            return;
        };
        let entries = kv.scan("batch/");
        let mut resumed = 0;
        let mut sent: HashMap<String, Vec<u64>> = HashMap::new();
        let since = now_ms().saturating_sub(DAY_MS);
        for (key, value) in &entries {
            let id = &key["batch/".len()..];
            if id.contains('/') {
                continue; // recipient or inflight row
            }
            let Ok(meta) = serde_json::from_value::<MetaRow>(value.clone()) else {
                continue;
            };
            let prefix = format!("batch/{id}/r/");
            let recipients: Vec<Recipient> = entries
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .filter_map(|(_, v)| serde_json::from_value::<RecRow>(v.clone()).ok())
                .map(|r| Recipient {
                    number: r.number,
                    text: r.text,
                    status: r.status,
                    detail: r.detail,
                    message_id: r.message_id,
                    sent_at: r.sent_at,
                })
                .collect();
            for r in &recipients {
                if let Some(t) = r.sent_at.filter(|&t| t >= since) {
                    sent.entry(meta.instance.clone()).or_default().push(t);
                }
            }
            let batch = Arc::new(Batch {
                id: meta.id,
                instance: meta.instance.into(),
                created_at: meta.created_at,
                cancel: AtomicBool::new(false),
                safeguards: meta.safeguards,
                delay_ms: meta.delay_ms,
                state: Mutex::new(State {
                    status: meta.status,
                    reason: meta.reason,
                    recipients,
                    finished_at: meta.finished_at,
                }),
                store: Some(kv.clone()),
            });
            // The send in flight at crash time may or may not have gone out.
            if let Some(i) = kv.get(&inflight_key(&batch.id)).and_then(|v| v.as_u64()) {
                let i = i as usize;
                let pending = batch
                    .state
                    .lock()
                    .recipients
                    .get(i)
                    .is_some_and(|r| r.status == RecipientStatus::Pending);
                if pending {
                    batch.mark(
                        i,
                        RecipientStatus::Failed,
                        Some("interrupted by a restart during send; not retried to avoid a duplicate".into()),
                        None,
                    );
                }
            }
            let nothing_left = !batch
                .state
                .lock()
                .recipients
                .iter()
                .any(|r| r.status == RecipientStatus::Pending);
            if batch.status().active() && nothing_left {
                batch.finish(BatchStatus::Completed, None);
            } else if batch.status().active() {
                batch.set_status(
                    BatchStatus::Waiting,
                    Some("resuming after restart; waiting for the instance to connect"),
                );
                let this = self.clone();
                let b = batch.clone();
                self.inner
                    .rt
                    .spawn(async move { this.resume_batch(b).await });
                resumed += 1;
            }
            self.inner.batches.insert(batch.id.clone(), batch);
        }
        for (name, mut times) in sent {
            if let Ok(inst) = self.get(&name) {
                times.sort_unstable();
                for t in times {
                    inst.window.note(t);
                }
            }
        }
        if !self.inner.batches.is_empty() {
            log::info!(
                "restored {} batch(es), {resumed} resuming",
                self.inner.batches.len()
            );
        }
    }

    async fn resume_batch(self, batch: Arc<Batch>) {
        let deadline = Instant::now() + Duration::from_millis(RESUME_WAIT_MS);
        loop {
            let open = self
                .get(&batch.instance)
                .is_ok_and(|i| i.state() == ConnState::Open);
            if open {
                return self.run_batch(batch).await;
            }
            if self.get(&batch.instance).is_err() {
                return batch.finish(BatchStatus::Halted, Some("instance deleted".into()));
            }
            if Instant::now() >= deadline {
                return batch.finish(
                    BatchStatus::Halted,
                    Some("instance did not reconnect after restart".into()),
                );
            }
            if !batch.nap(2_000).await {
                return batch.finish(BatchStatus::Cancelled, None);
            }
        }
    }

    // ----- opt-out list -----

    pub fn optout_list(&self) -> Vec<String> {
        self.inner.optout.list()
    }

    /// Returns (added, rejected-as-invalid).
    pub fn optout_add(&self, numbers: &[String]) -> (usize, Vec<String>) {
        let (mut added, mut bad) = (0, Vec::new());
        for n in numbers {
            match normalize_number(n) {
                Some(d) => added += usize::from(self.inner.optout.add(d)),
                None => bad.push(n.clone()),
            }
        }
        (added, bad)
    }

    pub fn optout_remove(&self, number: &str) -> bool {
        normalize_number(number).is_some_and(|d| self.inner.optout.remove(&d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::Telemetry;
    use crate::wa::safety::Policy;
    use crate::webhook::Webhooks;

    fn manager(policy: Policy) -> Manager {
        let dir =
            std::env::temp_dir().join(format!("merlin-test-{}", uuid::Uuid::new_v4().simple()));
        let tel = Arc::new(Telemetry::new());
        let rt = tokio::runtime::Handle::current();
        Manager::new(
            rt.clone(),
            dir,
            Webhooks::start(&rt, 1, 16, tel.clone()),
            None,
            None,
            tel,
            policy,
        )
    }

    fn fast() -> Policy {
        Policy {
            min_delay_ms: 10,
            max_delay_ms: 20,
            hourly_cap: 2,
            daily_cap: 100,
            max_batch: 5,
            break_every: 0,
            max_consecutive_failures: 3,
            warmup: false,
            ..Policy::default()
        }
    }

    async fn open_instance(m: &Manager, name: &str) -> Arc<crate::wa::instance::Instance> {
        m.create(name.into(), None, None, None, None).await.unwrap();
        let inst = m.get(name).unwrap();
        inst.set_state(ConnState::Open);
        inst
    }

    impl Manager {
        fn start_default(
            &self,
            name: &str,
            text: &str,
            r: Vec<NewRecipient>,
        ) -> Result<Started, WaError> {
            self.start_batch(name, text, r, BatchOptions::default())
        }
    }

    fn rcpt(n: &str) -> NewRecipient {
        NewRecipient {
            number: n.into(),
            vars: HashMap::new(),
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn validates_input() {
        let m = manager(fast());
        assert!(matches!(
            m.start_default("nope", "hi", vec![rcpt("5511999999999")]),
            Err(WaError::NotFound)
        ));
        let inst = m.create("a".into(), None, None, None, None).await.unwrap();
        assert!(matches!(
            m.start_default("a", "hi", vec![rcpt("5511999999999")]),
            Err(WaError::NotConnected)
        ));
        inst.set_state(ConnState::Open);
        assert!(
            m.start_default("a", "  ", vec![rcpt("5511999999999")])
                .is_err()
        );
        assert!(m.start_default("a", "hi", vec![]).is_err());
        let many: Vec<_> = (0..6).map(|i| rcpt(&format!("551199999999{i}"))).collect();
        assert!(m.start_default("a", "hi", many).is_err(), "over max_batch");
        assert!(
            m.start_default("a", "hi", vec![rcpt("12")]).is_err(),
            "no valid recipient"
        );
        let err = m
            .start_default("a", "Oi {{nome}}", vec![rcpt("5511999999999")])
            .err()
            .unwrap();
        assert!(err.to_string().contains("nome"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dedupes_and_reports_skipped() {
        let m = manager(fast());
        open_instance(&m, "a").await;
        let s = m
            .start_default(
                "a",
                "hi",
                vec![
                    rcpt("+55 11 99999-9999"),
                    rcpt("5511999999999"),
                    rcpt("abc"),
                ],
            )
            .unwrap();
        let reasons: Vec<_> = s.skipped.iter().map(|k| k.reason).collect();
        assert_eq!(reasons, ["duplicate", "invalid number"]);
        assert_eq!(s.batch.counts.total, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn halts_after_consecutive_failures_and_skips_opt_outs() {
        let m = manager(fast());
        open_instance(&m, "a").await; // open but no client: every send fails
        m.optout_add(&["5511900000002".into()]);
        let list = [
            "5511900000001",
            "5511900000002",
            "5511900000003",
            "5511900000004",
            "5511900000005",
        ];
        let s = m
            .start_default("a", "hi", list.iter().map(|n| rcpt(n)).collect())
            .unwrap();
        assert_eq!(s.warnings.len(), 1);
        settle().await;
        let v = m.batch_view("a", &s.batch.id).unwrap();
        assert_eq!(v.status, BatchStatus::Halted);
        assert!(v.reason.unwrap().contains("3 failures in a row"));
        assert_eq!(
            (v.counts.failed, v.counts.skipped, v.counts.pending),
            (3, 1, 1)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hourly_cap_waits_and_cancel_stops_it() {
        let m = manager(fast());
        let inst = open_instance(&m, "a").await;
        let now = now_ms();
        inst.window.note(now);
        inst.window.note(now); // hourly_cap = 2 already used
        let s = m
            .start_default(
                "a",
                "hi",
                vec![rcpt("5511900000001"), rcpt("5511900000002")],
            )
            .unwrap();
        settle().await;
        let v = m.batch_view("a", &s.batch.id).unwrap();
        assert_eq!(v.status, BatchStatus::Waiting);
        assert!(v.reason.unwrap().contains("hourly limit"));
        assert!(
            matches!(
                m.start_default("a", "hi", vec![rcpt("5511900000003")]),
                Err(WaError::Conflict(_))
            ),
            "one active batch per instance"
        );
        m.cancel_batch("a", &s.batch.id).unwrap();
        tokio::time::sleep(Duration::from_millis(900)).await;
        let v = m.batch_view("a", &s.batch.id).unwrap();
        assert_eq!(v.status, BatchStatus::Cancelled);
        assert_eq!((v.counts.skipped, v.counts.pending), (2, 0));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn daily_cap_halts() {
        let mut p = fast();
        p.daily_cap = 2;
        p.hourly_cap = 2;
        let m = manager(p);
        let inst = open_instance(&m, "a").await;
        let now = now_ms();
        inst.window.note(now - 2 * HOUR_MS);
        inst.window.note(now - 2 * HOUR_MS);
        let s = m
            .start_default("a", "hi", vec![rcpt("5511900000001")])
            .unwrap();
        assert!(s.warnings.iter().any(|w| w.contains("daily limit")));
        settle().await;
        let v = m.batch_view("a", &s.batch.id).unwrap();
        assert_eq!(v.status, BatchStatus::Halted);
        assert!(v.reason.unwrap().contains("daily limit"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn safeguards_off_ignores_caps_and_failure_halt() {
        let m = manager(fast()); // hourly_cap = 2, max_batch = 5
        let inst = open_instance(&m, "a").await; // open, no client: sends fail
        let now = now_ms();
        inst.window.note(now);
        inst.window.note(now); // hourly cap already reached
        let list: Vec<_> = (0..8).map(|i| rcpt(&format!("551190000000{i}"))).collect();
        let opts = BatchOptions {
            safeguards: false,
            delay_ms: 0,
        };
        let s = m.start_batch("a", "hi", list, opts).unwrap(); // 8 > max_batch is fine
        assert!(!s.batch.safeguards);
        assert!(s.warnings.iter().any(|w| w.contains("safeguards are off")));
        settle().await;
        let v = m.batch_view("a", &s.batch.id).unwrap();
        // No cap wait and no halt after 3 failures: every recipient was attempted.
        assert_eq!(v.status, BatchStatus::Completed);
        assert_eq!((v.counts.failed, v.counts.pending), (8, 0));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn safeguards_off_still_respects_opt_out_and_disconnect() {
        let m = manager(fast());
        let inst = open_instance(&m, "a").await;
        m.optout_add(&["5511900000001".into()]);
        let opts = BatchOptions {
            safeguards: false,
            delay_ms: 0,
        };
        let s = m
            .start_batch("a", "hi", vec![rcpt("5511900000001")], opts)
            .unwrap();
        settle().await;
        let v = m.batch_view("a", &s.batch.id).unwrap();
        assert_eq!((v.counts.skipped, v.counts.failed), (1, 0));
        inst.set_state(ConnState::Close);
        let opts = BatchOptions {
            safeguards: false,
            delay_ms: 0,
        };
        assert!(matches!(
            m.start_batch("a", "hi", vec![rcpt("5511900000002")], opts),
            Err(WaError::NotConnected)
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn restored_batch_resumes_without_resending() {
        let m = manager(fast());
        let inst = m.create("a".into(), None, None, None, None).await.unwrap();
        let kv = m.inner.kv.clone().unwrap();
        let now = now_ms();
        kv.set(
            "batch/b1",
            json!({"id": "b1", "instance": "a", "created_at": now, "safeguards": false,
                   "delay_ms": 0, "status": "running", "reason": null, "finished_at": null}),
        )
        .unwrap();
        let row = |n: &str, st: &str, at: Option<u64>| {
            json!({"number": n, "text": "hi", "status": st, "detail": null,
                   "message_id": null, "sent_at": at})
        };
        kv.set("batch/b1/r/000000", row("5511900000001", "sent", Some(now)))
            .unwrap();
        kv.set("batch/b1/r/000001", row("5511900000002", "pending", None))
            .unwrap();
        kv.set("batch/b1/r/000002", row("5511900000003", "pending", None))
            .unwrap();
        kv.set("batch/b1/inflight", json!(1)).unwrap();

        m.restore_batches();
        assert_eq!(inst.window.count_since(now - 1), 1, "send window rebuilt");
        let v = m.batch_view("a", "b1").unwrap();
        assert_eq!(v.status, BatchStatus::Waiting);
        let r = v.recipients.unwrap();
        assert_eq!(
            r[1].status,
            RecipientStatus::Failed,
            "in-flight send not retried"
        );
        assert!(kv.get("batch/b1/inflight").is_none());

        inst.set_state(ConnState::Open); // no client: the remaining send fails
        tokio::time::sleep(Duration::from_millis(2_500)).await;
        let v = m.batch_view("a", "b1").unwrap();
        assert_eq!(v.status, BatchStatus::Completed);
        assert_eq!(
            (v.counts.sent, v.counts.failed, v.counts.pending),
            (1, 2, 0)
        );
        let saved: MetaRow = serde_json::from_value(kv.get("batch/b1").unwrap()).unwrap();
        assert_eq!(saved.status, BatchStatus::Completed);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn webhook_gets_a_signing_key_unless_global_one_exists() {
        let m = manager(fast());
        let a = m
            .create(
                "a".into(),
                None,
                Some("https://x.test/h".into()),
                None,
                None,
            )
            .await
            .unwrap();
        let generated = a.meta.webhook_secret.clone().unwrap();
        assert!(generated.len() >= 32);
        assert_eq!(a.webhook_secret.as_deref(), Some(generated.as_str()));
        let b = m
            .create(
                "b".into(),
                None,
                Some("https://x.test/h".into()),
                Some("mine-mine-mine".into()),
                None,
            )
            .await
            .unwrap();
        assert_eq!(b.meta.webhook_secret.as_deref(), Some("mine-mine-mine"));
        let c = m.create("c".into(), None, None, None, None).await.unwrap();
        assert!(c.meta.webhook_secret.is_none(), "no webhook, no key");
    }
}
