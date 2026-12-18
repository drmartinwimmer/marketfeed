use chrono::{DateTime, Utc};
use std::time::Duration;

/// Time source and wait abstraction enabling deterministic testing of freshness, throttling,
/// and backoff logic without real sleeps or system-clock dependency.
pub trait CacheClock: Send + Sync {
    /// Returns the current UTC timestamp.
    fn now(&self) -> DateTime<Utc>;

    /// Blocks for `duration` when a short-window rate limit requires waiting.
    fn sleep(&self, duration: Duration);
}

/// Default wall-clock implementation backed by [`Utc::now`] and [`std::thread::sleep`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl CacheClock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn sleep(&self, duration: Duration) {
        if !duration.is_zero() {
            std::thread::sleep(duration);
        }
    }
}
