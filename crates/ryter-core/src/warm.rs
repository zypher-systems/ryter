//! Keeping a session's cached prefix warm while it sits idle (0.77.0).
//!
//! Opt-in, off by default (`[cache] keep_warm`): each ping is a call the
//! user pays for, recorded under its own kind ([`crate::CallKind::CacheWarm`]).
//! When it is on and the session has sat idle for nearly as long as the
//! provider's cache keeps the prefix, the last request is sent again with no
//! room to answer: a cache read, which restarts the cache's clock. It stops
//! after [`PINGS`] pings in a row with nothing sent between, when the
//! session changes, and when Ryter closes.
//!
//! Only where Ryter marks the cache and knows how long it holds
//! ([`crate::llm::Provider::warm_ttl`]): Anthropic's Messages, and Claude
//! through OpenRouter. Elsewhere there is nothing to ping.

use std::time::{Duration, Instant};

/// Pings in a row before keeping warm stops until the next message: about
/// half an hour idle at the five-minute cache, six hours at the hour.
pub const PINGS: u32 = 6;

/// How long before the cache would let the prefix go a ping is sent: a
/// cache's clock runs from the start of the request that last read it.
pub fn lead(ttl: Duration) -> Duration {
    (ttl / 10).min(Duration::from_secs(30))
}

/// When the next ping is due, from the last call that read the prefix.
#[derive(Debug, Clone, Default)]
pub struct KeepWarm {
    /// When the last call (a turn's, or a ping) started.
    last: Option<Instant>,
    /// How long the provider keeps the prefix; `None`: nothing to keep.
    ttl: Option<Duration>,
    /// Pings sent since the last real call.
    pings: u32,
}

impl KeepWarm {
    /// A conversation's call started at `now`, on a cache that holds its
    /// prefix for `ttl` (`None`: one Ryter doesn't keep warm). The count of
    /// pings starts again.
    pub fn called(&mut self, now: Instant, ttl: Option<Duration>) {
        self.last = Some(now);
        self.ttl = ttl;
        self.pings = 0;
    }

    /// A ping started at `now`.
    pub fn pinged(&mut self, now: Instant) {
        self.last = Some(now);
        self.pings += 1;
    }

    /// Nothing to keep warm until the next call: the session changed, or a
    /// ping failed.
    pub fn stop(&mut self) {
        *self = Self::default();
    }

    /// When the next ping is due; `None` when none will be.
    pub fn next_at(&self) -> Option<Instant> {
        let (last, ttl) = (self.last?, self.ttl?);
        (self.pings < PINGS).then(|| last + ttl.saturating_sub(lead(ttl)))
    }

    /// Whether a ping is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        self.next_at().is_some_and(|at| now >= at)
    }

    /// Pings sent since the last real call.
    pub fn pings(&self) -> u32 {
        self.pings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ping_is_due_just_before_the_cache_lets_go() {
        let t0 = Instant::now();
        let five = Duration::from_secs(300);
        let mut w = KeepWarm::default();
        assert!(!w.due(t0 + five * 10), "nothing called: nothing to keep");
        w.called(t0, Some(five));
        assert_eq!(w.next_at(), Some(t0 + Duration::from_secs(270)));
        assert!(!w.due(t0 + Duration::from_secs(269)));
        assert!(w.due(t0 + Duration::from_secs(270)));
        // Each ping restarts the clock; after PINGS in a row, no more.
        let mut now = t0;
        for _ in 0..PINGS {
            now += Duration::from_secs(270);
            assert!(w.due(now));
            w.pinged(now);
        }
        assert!(!w.due(now + five * 100));
        // A real call starts the count again.
        w.called(now, Some(five));
        assert!(w.due(now + Duration::from_secs(270)));
        // A cache Ryter doesn't keep warm is never pinged.
        w.called(now, None);
        assert!(!w.due(now + five * 100));
        w.called(now, Some(Duration::from_secs(3600)));
        assert_eq!(w.next_at(), Some(now + Duration::from_secs(3570)));
        w.stop();
        assert_eq!(w.next_at(), None);
    }
}
