//! Token-bucket rate limiting. One bucket per key (API key identity, or client
//! address for failed logins). A bucket holds up to `burst` tokens and refills
//! at `per_min / 60` tokens per second; a request costs one token.

use dashmap::DashMap;
use parking_lot::Mutex;
use std::time::{Duration, Instant};

/// Above this many tracked keys, idle buckets are dropped.
const PRUNE_ABOVE: usize = 10_000;
const IDLE: Duration = Duration::from_secs(600);

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    Limited { retry_after_secs: u64 },
}

struct Bucket {
    tokens: f64,
    last: Instant,
}

pub struct Limiter {
    /// Tokens added per second; 0 disables the limiter.
    rate: f64,
    burst: f64,
    buckets: DashMap<String, Mutex<Bucket>>,
}

impl Limiter {
    pub fn new(per_min: u32, burst: u32) -> Self {
        Self {
            rate: f64::from(per_min) / 60.0,
            burst: f64::from(burst.max(1)),
            buckets: DashMap::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.rate > 0.0
    }

    /// Spend one token for `key`.
    pub fn check(&self, key: &str) -> Verdict {
        self.check_at(key, Instant::now(), true)
    }

    /// Would `key` be allowed right now? Spends nothing.
    pub fn peek(&self, key: &str) -> Verdict {
        self.check_at(key, Instant::now(), false)
    }

    fn check_at(&self, key: &str, now: Instant, spend: bool) -> Verdict {
        if !self.enabled() {
            return Verdict::Allowed;
        }
        if self.buckets.get(key).is_none() {
            if self.buckets.len() > PRUNE_ABOVE {
                self.buckets
                    .retain(|_, b| now.duration_since(b.lock().last) < IDLE);
            }
            self.buckets.entry(key.to_owned()).or_insert_with(|| {
                Mutex::new(Bucket {
                    tokens: self.burst,
                    last: now,
                })
            });
        }
        let Some(entry) = self.buckets.get(key) else {
            return Verdict::Allowed;
        };
        let mut b = entry.lock();
        let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
        b.tokens = (b.tokens + elapsed * self.rate).min(self.burst);
        b.last = now;
        if b.tokens >= 1.0 {
            if spend {
                b.tokens -= 1.0;
            }
            Verdict::Allowed
        } else {
            let wait = ((1.0 - b.tokens) / self.rate).ceil().max(1.0) as u64;
            Verdict::Limited {
                retry_after_secs: wait,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_refill() {
        let l = Limiter::new(60, 3); // 1 token/s, burst 3
        let t0 = Instant::now();
        for _ in 0..3 {
            assert_eq!(l.check_at("k", t0, true), Verdict::Allowed);
        }
        assert_eq!(
            l.check_at("k", t0, true),
            Verdict::Limited {
                retry_after_secs: 1
            }
        );
        assert_eq!(
            l.check_at("k", t0 + Duration::from_millis(1100), true),
            Verdict::Allowed
        );
        assert!(matches!(
            l.check_at("k", t0 + Duration::from_millis(1100), true),
            Verdict::Limited { .. }
        ));
    }

    #[test]
    fn keys_are_independent_and_peek_is_free() {
        let l = Limiter::new(60, 1);
        let t0 = Instant::now();
        assert_eq!(l.check_at("a", t0, true), Verdict::Allowed);
        assert!(matches!(l.check_at("a", t0, true), Verdict::Limited { .. }));
        assert_eq!(l.check_at("b", t0, true), Verdict::Allowed);
        assert_eq!(l.check_at("c", t0, false), Verdict::Allowed);
        assert_eq!(
            l.check_at("c", t0, false),
            Verdict::Allowed,
            "peek must not spend"
        );
        assert_eq!(l.check_at("c", t0, true), Verdict::Allowed);
    }

    #[test]
    fn zero_rate_disables() {
        let l = Limiter::new(0, 1);
        for _ in 0..100 {
            assert_eq!(l.check("k"), Verdict::Allowed);
        }
    }

    #[test]
    fn retry_after_grows_with_deficit() {
        let l = Limiter::new(6, 1); // one token every 10s
        let t0 = Instant::now();
        l.check_at("k", t0, true);
        assert_eq!(
            l.check_at("k", t0, true),
            Verdict::Limited {
                retry_after_secs: 10
            }
        );
    }
}
