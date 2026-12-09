//! Sending safety: pacing policy, rolling send counters, opt-out list and
//! message templates. Everything here is pure or small-state so it can be
//! unit-tested without a WhatsApp connection.
//!
//! These controls reduce the chance that a bulk send looks (or is) abusive:
//! slow human-scale pacing, hard hourly/daily caps, a warm-up ramp for new
//! numbers, and honouring opt-outs. They do not guarantee that WhatsApp
//! will not restrict a number; recipients who did not ask for messages are
//! the main driver of bans, and no pacing fixes that.

use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

pub const HOUR_MS: u64 = 3_600_000;
pub const DAY_MS: u64 = 24 * HOUR_MS;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    /// Random pause between two messages of a batch (inclusive range).
    pub min_delay_ms: u64,
    pub max_delay_ms: u64,
    /// Rolling-window caps per instance, counting every message it sends.
    pub hourly_cap: u32,
    pub daily_cap: u32,
    pub max_batch: usize,
    /// Longer pause after every N sent messages (0 = disabled).
    pub break_every: u32,
    pub break_min_secs: u64,
    pub break_max_secs: u64,
    /// Halt the batch after this many failures in a row.
    pub max_consecutive_failures: u32,
    /// Ramp the daily cap up over the first days of a new instance.
    pub warmup: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            min_delay_ms: 8_000,
            max_delay_ms: 20_000,
            hourly_cap: 60,
            daily_cap: 250,
            max_batch: 200,
            break_every: 25,
            break_min_secs: 120,
            break_max_secs: 300,
            max_consecutive_failures: 3,
            warmup: true,
        }
    }
}

const WARMUP_BASE: u32 = 30;
const WARMUP_STEP: u32 = 30;

impl Policy {
    pub fn from_env() -> Self {
        fn get<T: FromStr>(key: &str, default: T) -> T {
            std::env::var(key)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        }
        let d = Self::default();
        let mut p = Self {
            min_delay_ms: get("MERLIN_BATCH_MIN_DELAY_MS", d.min_delay_ms),
            max_delay_ms: get("MERLIN_BATCH_MAX_DELAY_MS", d.max_delay_ms),
            hourly_cap: get("MERLIN_BATCH_HOURLY_CAP", d.hourly_cap),
            daily_cap: get("MERLIN_BATCH_DAILY_CAP", d.daily_cap),
            max_batch: get("MERLIN_BATCH_MAX_SIZE", d.max_batch),
            break_every: get("MERLIN_BATCH_BREAK_EVERY", d.break_every),
            break_min_secs: get("MERLIN_BATCH_BREAK_MIN_SECS", d.break_min_secs),
            break_max_secs: get("MERLIN_BATCH_BREAK_MAX_SECS", d.break_max_secs),
            max_consecutive_failures: get("MERLIN_BATCH_MAX_FAILURES", d.max_consecutive_failures),
            warmup: get("MERLIN_BATCH_WARMUP", d.warmup),
        };
        p.sanitize();
        p
    }

    /// Floors that keep a misconfiguration from disabling the protections.
    pub fn sanitize(&mut self) {
        self.min_delay_ms = self.min_delay_ms.max(1_000);
        self.max_delay_ms = self.max_delay_ms.max(self.min_delay_ms);
        self.break_max_secs = self.break_max_secs.max(self.break_min_secs);
        self.hourly_cap = self.hourly_cap.max(1);
        self.daily_cap = self.daily_cap.max(self.hourly_cap);
        self.max_batch = self.max_batch.max(1);
        self.max_consecutive_failures = self.max_consecutive_failures.max(1);
    }

    /// Daily cap for an instance of the given age. `None` age = unknown
    /// (instances created before ages were tracked) and counts as mature.
    pub fn daily_cap_for(&self, age_days: Option<u64>) -> u32 {
        match age_days {
            Some(d) if self.warmup => {
                let ramp =
                    WARMUP_BASE.saturating_add(WARMUP_STEP.saturating_mul(d.min(1_000) as u32));
                ramp.min(self.daily_cap)
            }
            _ => self.daily_cap,
        }
    }

    pub fn delay(&self) -> Duration {
        Duration::from_millis(rand_between(self.min_delay_ms, self.max_delay_ms))
    }

    pub fn break_len(&self) -> Duration {
        Duration::from_secs(rand_between(self.break_min_secs, self.break_max_secs))
    }

    /// (min, max) seconds a batch of `n` sendable messages will take, from
    /// pacing and breaks plus the mandatory wait imposed by the hourly cap.
    pub fn estimate_secs(&self, n: usize) -> (u64, u64) {
        let gaps = n.saturating_sub(1) as u64;
        let breaks = if self.break_every > 0 {
            gaps / u64::from(self.break_every)
        } else {
            0
        };
        let regular = gaps - breaks;
        let min = regular * self.min_delay_ms / 1000 + breaks * self.break_min_secs;
        let max = regular * self.max_delay_ms / 1000 + breaks * self.break_max_secs;
        let cap_floor = (gaps / u64::from(self.hourly_cap)) * 3600;
        (min.max(cap_floor), max.max(cap_floor))
    }
}

/// Uniform-ish value in `[lo, hi]`. Not security-sensitive: it only spreads
/// message timing, so a v4 UUID is plenty of entropy and avoids a new dep.
pub fn rand_between(lo: u64, hi: u64) -> u64 {
    if hi <= lo {
        return lo;
    }
    lo + (uuid::Uuid::new_v4().as_u128() % u128::from(hi - lo + 1)) as u64
}

/// Timestamps (ms) of recent successful sends, kept for 24h.
#[derive(Default)]
pub struct SendWindow(Mutex<VecDeque<u64>>);

impl SendWindow {
    pub fn note(&self, now: u64) {
        let mut q = self.0.lock();
        while q.front().is_some_and(|&t| t + DAY_MS < now) {
            q.pop_front();
        }
        q.push_back(now);
    }

    pub fn count_since(&self, since: u64) -> u32 {
        self.0
            .lock()
            .iter()
            .rev()
            .take_while(|&&t| t >= since)
            .count() as u32
    }

    pub fn oldest_since(&self, since: u64) -> Option<u64> {
        self.0.lock().iter().copied().find(|&t| t >= since)
    }
}

/// Numbers that must never receive bulk messages. Persisted as a JSON array.
pub struct OptOut {
    path: PathBuf,
    set: RwLock<HashSet<String>>,
}

impl OptOut {
    pub fn load(path: PathBuf) -> Self {
        let set = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .collect();
        Self {
            path,
            set: RwLock::new(set),
        }
    }

    pub fn contains(&self, number: &str) -> bool {
        self.set.read().contains(number)
    }

    pub fn list(&self) -> Vec<String> {
        let mut v: Vec<_> = self.set.read().iter().cloned().collect();
        v.sort_unstable();
        v
    }

    /// Returns true if the number was newly added.
    pub fn add(&self, number: String) -> bool {
        let added = self.set.write().insert(number);
        if added {
            self.save();
        }
        added
    }

    pub fn remove(&self, number: &str) -> bool {
        let removed = self.set.write().remove(number);
        if removed {
            self.save();
        }
        removed
    }

    fn save(&self) {
        let tmp = self.path.with_extension("json.tmp");
        let res = serde_json::to_vec(&self.list())
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        if let Err(e) = res {
            log::error!("persist opt-out list: {e}");
        }
    }
}

/// Phone number as digits only, or `None` if it cannot be a phone number.
pub fn normalize_number(s: &str) -> Option<String> {
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    (8..=15).contains(&d.len()).then_some(d)
}

/// Whole-message replies that mean "stop contacting me".
pub fn is_optout_keyword(text: &str) -> bool {
    const WORDS: [&str; 7] = [
        "parar",
        "pare",
        "sair",
        "stop",
        "cancelar",
        "descadastrar",
        "unsubscribe",
    ];
    let t = text
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    WORDS.contains(&t.as_str())
}

/// Replaces `{{name}}` placeholders. A placeholder without a value is an
/// error (never sent literally to a recipient); the missing key is returned.
pub fn render(template: &str, vars: &HashMap<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            out.push_str(&rest[i..]);
            return Ok(out);
        };
        let key = after[..j].trim();
        out.push_str(vars.get(key).ok_or_else(|| key.to_owned())?);
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(k: &str, v: &str) -> HashMap<String, String> {
        HashMap::from([(k.to_owned(), v.to_owned())])
    }

    #[test]
    fn render_replaces_and_rejects_missing() {
        assert_eq!(
            render("Oi {{ nome }}, tudo bem?", &vars("nome", "Ana")).unwrap(),
            "Oi Ana, tudo bem?"
        );
        assert_eq!(render("sem vars", &HashMap::new()).unwrap(), "sem vars");
        assert_eq!(render("Oi {{nome}}", &HashMap::new()), Err("nome".into()));
        assert_eq!(
            render("aberto {{ nome", &vars("nome", "x")).unwrap(),
            "aberto {{ nome"
        );
    }

    #[test]
    fn optout_keywords_match_whole_message_only() {
        assert!(is_optout_keyword(" PARAR! "));
        assert!(is_optout_keyword("sair"));
        assert!(!is_optout_keyword("não quero parar de receber"));
        assert!(!is_optout_keyword("quero sair às 18h"));
    }

    #[test]
    fn number_normalization() {
        assert_eq!(
            normalize_number("+55 (11) 99999-9999").as_deref(),
            Some("5511999999999")
        );
        assert_eq!(normalize_number("1234"), None);
        assert_eq!(normalize_number("1234567890123456"), None);
    }

    #[test]
    fn warmup_ramps_then_caps() {
        let p = Policy::default();
        assert_eq!(p.daily_cap_for(Some(0)), 30);
        assert_eq!(p.daily_cap_for(Some(2)), 90);
        assert_eq!(p.daily_cap_for(Some(30)), 250);
        assert_eq!(p.daily_cap_for(None), 250);
        let off = Policy {
            warmup: false,
            ..Policy::default()
        };
        assert_eq!(off.daily_cap_for(Some(0)), 250);
    }

    #[test]
    fn sanitize_keeps_floors() {
        let mut p = Policy {
            min_delay_ms: 0,
            max_delay_ms: 0,
            hourly_cap: 0,
            daily_cap: 0,
            ..Policy::default()
        };
        p.sanitize();
        assert!(p.min_delay_ms >= 1_000 && p.max_delay_ms >= p.min_delay_ms);
        assert!(p.hourly_cap >= 1 && p.daily_cap >= p.hourly_cap);
    }

    #[test]
    fn window_counts_and_expires() {
        let w = SendWindow::default();
        for t in [1_000, 2_000, 3_000] {
            w.note(t);
        }
        assert_eq!(w.count_since(2_000), 2);
        assert_eq!(w.oldest_since(1_500), Some(2_000));
        w.note(DAY_MS + 5_000); // prunes entries older than 24h
        assert_eq!(w.count_since(0), 1);
    }

    #[test]
    fn jitter_stays_in_range() {
        for _ in 0..200 {
            let v = rand_between(10, 20);
            assert!((10..=20).contains(&v));
        }
        assert_eq!(rand_between(5, 5), 5);
    }

    #[test]
    fn estimate_includes_breaks_and_hourly_floor() {
        let p = Policy {
            hourly_cap: 10,
            break_every: 5,
            ..Policy::default()
        };
        let (min, max) = p.estimate_secs(1);
        assert_eq!((min, max), (0, 0));
        let (min, _) = p.estimate_secs(21); // 20 gaps, 4 breaks, 2 hourly waits
        assert!(min >= 7_200);
    }
}
