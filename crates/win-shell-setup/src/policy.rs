//! Watchdog crash policy: restart the shell host on isolated failures, but
//! restore the system shell when the host keeps crashing in a short window.

use std::time::{Duration, Instant};

/// What the watchdog should do after observing a host exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchdogAction {
    /// Relaunch `win-shell.exe` (host mode).
    RestartHost,
    /// Too many crashes in the window: run the restore path and bring back
    /// `explorer.exe`.
    RestoreSystemShell,
}

/// Tracks crash timestamps inside a sliding window.
///
/// With `max_restarts = 3` and `window = 30s`: crashes 1–3 trigger a restart
/// attempt; a 4th crash within 30 seconds (meaning all 3 restarts failed)
/// triggers a full restore. After 30 quiet seconds the counter naturally
/// resets because stale timestamps are pruned.
#[derive(Clone, Debug)]
pub struct CrashPolicy {
    window: Duration,
    max_restarts: usize,
    crashes: Vec<Instant>,
}

impl CrashPolicy {
    pub fn new(max_restarts: usize, window: Duration) -> Self {
        Self {
            window,
            max_restarts,
            crashes: Vec::new(),
        }
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    pub fn max_restarts(&self) -> usize {
        self.max_restarts
    }

    /// Number of crashes still inside the active window.
    pub fn recent_crash_count(&self, now: Instant) -> usize {
        self.crashes
            .iter()
            .filter(|&&at| now.saturating_duration_since(at) <= self.window)
            .count()
    }

    /// Records a crash at `now` and returns the action to take.
    pub fn record_crash(&mut self, now: Instant) -> WatchdogAction {
        self.crashes
            .retain(|&at| now.saturating_duration_since(at) <= self.window);
        self.crashes.push(now);
        if self.crashes.len() > self.max_restarts {
            WatchdogAction::RestoreSystemShell
        } else {
            WatchdogAction::RestartHost
        }
    }
}

impl Default for CrashPolicy {
    fn default() -> Self {
        Self::new(3, Duration::from_secs(30))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_restarts_then_restore_within_window() {
        let mut policy = CrashPolicy::default();
        let start = Instant::now();
        assert_eq!(policy.record_crash(start), WatchdogAction::RestartHost);
        assert_eq!(
            policy.record_crash(start + Duration::from_secs(5)),
            WatchdogAction::RestartHost
        );
        assert_eq!(
            policy.record_crash(start + Duration::from_secs(10)),
            WatchdogAction::RestartHost
        );
        assert_eq!(
            policy.recent_crash_count(start + Duration::from_secs(10)),
            3
        );
        assert_eq!(
            policy.record_crash(start + Duration::from_secs(20)),
            WatchdogAction::RestoreSystemShell
        );
        assert_eq!(
            policy.recent_crash_count(start + Duration::from_secs(20)),
            4
        );
    }

    #[test]
    fn window_expiry_resets_budget() {
        let mut policy = CrashPolicy::default();
        let start = Instant::now();
        for offset in [0u64, 2, 4] {
            assert_eq!(
                policy.record_crash(start + Duration::from_secs(offset)),
                WatchdogAction::RestartHost
            );
        }
        // More than 30 s after the first three crashes: they are stale.
        let later = start + Duration::from_secs(40);
        assert_eq!(policy.recent_crash_count(later), 0);
        assert_eq!(policy.record_crash(later), WatchdogAction::RestartHost);
        assert_eq!(policy.recent_crash_count(later), 1);
    }

    #[test]
    fn custom_single_restart_policy_restores_on_second_crash() {
        let mut policy = CrashPolicy::new(1, Duration::from_secs(10));
        let t0 = Instant::now();
        assert_eq!(policy.record_crash(t0), WatchdogAction::RestartHost);
        assert_eq!(
            policy.record_crash(t0 + Duration::from_secs(3)),
            WatchdogAction::RestoreSystemShell
        );
    }
}
