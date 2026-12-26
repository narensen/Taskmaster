//! Bounded restart backoff policy for supervising the bundled tm-daemon.

use std::time::Duration;

/// Backoff delays for consecutive quick daemon failures.
pub const DEFAULT_DELAYS: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(15),
];

/// If the daemon stays alive at least this long, a later exit starts backoff fresh.
pub const DEFAULT_STABLE_AFTER: Duration = Duration::from_secs(60);

/// Tracks consecutive daemon failures and computes bounded restart backoff delays.
#[derive(Debug, Clone)]
pub struct RestartTracker {
    delays: Vec<Duration>,
    stable_after: Duration,
    failures: usize,
}

impl Default for RestartTracker {
    fn default() -> Self {
        Self::new(DEFAULT_DELAYS.to_vec(), DEFAULT_STABLE_AFTER)
    }
}

impl RestartTracker {
    pub fn new(delays: Vec<Duration>, stable_after: Duration) -> Self {
        Self { delays, stable_after, failures: 0 }
    }

    /// Record a daemon exit after running for `uptime`.
    /// Returns `Some(delay)` to wait before restarting, or `None` when the retry budget
    /// is exhausted and supervision should stop.
    pub fn on_exit(&mut self, uptime: Duration) -> Option<Duration> {
        if uptime >= self.stable_after {
            self.failures = 0;
        }
        if self.failures >= self.delays.len() {
            return None;
        }
        let delay = self.delays[self.failures];
        self.failures += 1;
        Some(delay)
    }

    /// Number of consecutive quick failures recorded so far.
    pub fn failures(&self) -> usize {
        self.failures
    }

    /// Maximum consecutive quick failures before stopping restarts.
    pub fn max_failures(&self) -> usize {
        self.delays.len()
    }

    /// Reset failure history (for example after a manual restart).
    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_failures_back_off_and_stop_after_budget() {
        let mut tracker = RestartTracker::default();
        assert_eq!(tracker.max_failures(), 5);

        let expected = [1, 2, 5, 10, 15];
        for (i, secs) in expected.iter().enumerate() {
            assert_eq!(
                tracker.on_exit(Duration::from_secs(2)),
                Some(Duration::from_secs(*secs)),
                "attempt {i}"
            );
            assert_eq!(tracker.failures(), i + 1);
        }

        // Next quick failure stops restarting rather than looping forever.
        assert_eq!(tracker.on_exit(Duration::from_secs(2)), None);
        assert_eq!(tracker.on_exit(Duration::from_secs(0)), None);
        assert_eq!(tracker.failures(), 5);
    }

    #[test]
    fn stable_uptime_resets_failure_count() {
        let mut tracker = RestartTracker::default();
        assert_eq!(tracker.on_exit(Duration::from_secs(1)), Some(Duration::from_secs(1)));
        assert_eq!(tracker.on_exit(Duration::from_secs(1)), Some(Duration::from_secs(2)));
        assert_eq!(tracker.failures(), 2);

        // After staying up past the stability threshold, backoff starts from the beginning.
        assert_eq!(tracker.on_exit(DEFAULT_STABLE_AFTER), Some(Duration::from_secs(1)));
        assert_eq!(tracker.failures(), 1);
    }

    #[test]
    fn manual_reset_restores_full_budget() {
        let mut tracker = RestartTracker::new(
            vec![Duration::from_millis(100), Duration::from_millis(200)],
            Duration::from_secs(30),
        );
        assert_eq!(tracker.on_exit(Duration::from_secs(1)), Some(Duration::from_millis(100)));
        assert_eq!(tracker.on_exit(Duration::from_secs(1)), Some(Duration::from_millis(200)));
        assert_eq!(tracker.on_exit(Duration::from_secs(1)), None);

        tracker.reset();
        assert_eq!(tracker.failures(), 0);
        assert_eq!(tracker.on_exit(Duration::from_secs(1)), Some(Duration::from_millis(100)));
    }
}
