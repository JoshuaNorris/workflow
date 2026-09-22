//! Frame pacing: a token bucket, not a flat cap (D2).
//!
//! A plain 60fps ceiling makes a keypress feel ~20ms slower than it is, because
//! the key's frame and the agent's echo two milliseconds later land in the same
//! 16ms shadow and only one of them gets drawn. A bucket fixes both ends: a
//! handful of frames may follow each other immediately, and the refill rate
//! holds the long-run average at 60fps under a PTY streaming as fast as it can.
//!
//! Nothing streams until M3.3, so today this only ever hands out a token
//! immediately. It is here now because the loop's shape depends on it — "wait
//! for a message *or* for the next frame to be allowed" is a different loop from
//! "wait for a message".

use std::time::{Duration, Instant};

/// Bursts this many frames back to back before the refill rate takes over.
const BURST: u32 = 3;
/// One token back per interval — 60fps in the long run.
const INTERVAL: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug)]
pub struct Pacer {
    capacity: u32,
    tokens: u32,
    interval: Duration,
    /// When the current token's refill clock started.
    last: Instant,
}

impl Pacer {
    pub fn new(now: Instant) -> Pacer {
        Pacer::with(BURST, INTERVAL, now)
    }

    pub fn with(capacity: u32, interval: Duration, now: Instant) -> Pacer {
        Pacer {
            capacity,
            tokens: capacity,
            interval,
            last: now,
        }
    }

    /// May a frame be drawn? Consumes a token if so.
    pub fn try_take(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens == 0 {
            return false;
        }
        self.tokens -= 1;
        true
    }

    /// When the next token arrives. `now` if one is already waiting, so a caller
    /// that sleeps until this and then takes never spins.
    pub fn next_token(&self, now: Instant) -> Instant {
        if self.tokens > 0 {
            return now;
        }
        (self.last + self.interval).max(now)
    }

    fn refill(&mut self, now: Instant) {
        if self.tokens >= self.capacity {
            // Idle: the clock has nothing to count, so start it from here rather
            // than banking credit for a burst that never happened.
            self.last = now;
            return;
        }
        let elapsed = now.saturating_duration_since(self.last);
        let earned = (elapsed.as_nanos() / self.interval.as_nanos()) as u32;
        if earned == 0 {
            return;
        }
        self.tokens = (self.tokens + earned).min(self.capacity);
        self.last += self.interval * earned;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn a_burst_is_allowed_then_the_rate_takes_over() {
        let base = Instant::now();
        let mut pacer = Pacer::new(base);
        for i in 0..BURST {
            assert!(pacer.try_take(base), "frame {i} should be immediate");
        }
        assert!(!pacer.try_take(base), "the burst is spent");
        assert_eq!(pacer.next_token(base), at(base, 16));
        assert!(pacer.try_take(at(base, 16)));
    }

    #[test]
    fn idling_does_not_bank_more_than_the_burst() {
        let base = Instant::now();
        let mut pacer = Pacer::new(base);
        // A second of doing nothing must not buy sixty instant frames.
        let later = at(base, 1000);
        for _ in 0..BURST {
            assert!(pacer.try_take(later));
        }
        assert!(!pacer.try_take(later));
    }

    #[test]
    fn a_waiting_token_means_no_sleep() {
        let base = Instant::now();
        let pacer = Pacer::new(base);
        assert_eq!(pacer.next_token(base), base);
    }
}
