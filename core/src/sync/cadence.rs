//! How long a healthy account waits before its next sync round.
//!
//! Desktop mail clients stay responsive while running in the background or tray:
//! instead of backing off exponentially whenever the window loses focus, each
//! account follows its effective [`SyncInterval`] (global default or per-account
//! override). Fast rounds check only `INBOX` plus any focused/requested folder,
//! while full folder sweeps run on a slower cadence (`FULL_SWEEP_MIN_INTERVAL`).
//!
//! This module only decides durations: no clocks, no network, so every rule is
//! a plain unit test. Failures keep their own exponential backoff in the worker.
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::settings::SyncInterval;

/// Fast foreground check wait for the 30-second preset when no push channel is live.
pub(crate) const ACTIVE_INTERVAL_FAST: Duration = Duration::from_secs(15);
/// Foreground check wait for the default 1-minute preset when no push channel is live.
pub(crate) const ACTIVE_INTERVAL_DEFAULT: Duration = Duration::from_secs(20);
/// Foreground status check wait while a push watcher (IMAP IDLE / EWS streaming)
/// is live, to catch cross-client `\Seen` / `\Flagged` updates on servers that
/// do not push flag changes over the push channel.
pub(crate) const PUSH_LIVE_ACTIVE_FLOOR: Duration = Duration::from_secs(60);
/// Background status check floor while a push watcher is live.
pub(crate) const PUSH_LIVE_BACKGROUND_FLOOR: Duration = Duration::from_secs(2 * 60);
/// Minimum interval between full all-folder sweeps. Intermediate ticks run fast
/// rounds targeting only `INBOX` plus any focused/requested folder.
pub(crate) const FULL_SWEEP_MIN_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Coming to the front starts a fast round right away, but never sooner than
/// this after the previous round ended, so rapid window switching cannot turn
/// into a stream of logins.
pub(crate) const FRONT_WAKE_MIN_GAP: Duration = Duration::from_secs(3);

/// How the app is being used right now, as told by the host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Activity {
    /// The window is in front: someone is looking at the mail.
    #[default]
    Active,
    /// The app is running but out of sight, including behind a locked screen.
    Background,
}

/// Pure cadence helper for a single account worker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cadence;

impl Cadence {
    /// Kept for call sites that notify cadence after a round; steady desktop
    /// intervals no longer back off exponentially during quiet background periods.
    pub(crate) fn record(&mut self, _changed: bool) {}

    /// Kept for call sites that reset cadence on wake or foreground return.
    pub(crate) fn reset(&mut self) {}

    /// Wait before the next scheduled round, or `None` when configured for
    /// [`SyncInterval::Manual`] (wait indefinitely for explicit user/action wakes).
    pub(crate) fn wait_for(
        &self,
        activity: Activity,
        interval: SyncInterval,
        push_live: bool,
    ) -> Option<Duration> {
        let base = interval.poll_duration()?;
        let wait = if push_live {
            match activity {
                Activity::Active => base.max(PUSH_LIVE_ACTIVE_FLOOR),
                Activity::Background => base.max(PUSH_LIVE_BACKGROUND_FLOOR),
            }
        } else {
            match (activity, interval) {
                (Activity::Active, SyncInterval::Seconds30) => ACTIVE_INTERVAL_FAST,
                (Activity::Active, SyncInterval::Minute1 | SyncInterval::Invalid) => {
                    ACTIVE_INTERVAL_DEFAULT
                }
                _ => base,
            }
        };
        Some(wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_never_schedules_a_periodic_timer() {
        let cadence = Cadence;
        for activity in [Activity::Active, Activity::Background] {
            for push_live in [false, true] {
                assert_eq!(
                    cadence.wait_for(activity, SyncInterval::Manual, push_live),
                    None
                );
            }
        }
    }

    #[test]
    fn background_without_push_follows_configured_interval_without_quiet_backoff() {
        let mut cadence = Cadence;
        for _ in 0..20 {
            cadence.record(false);
        }
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Seconds30, false),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Minute1, false),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Minutes3, false),
            Some(Duration::from_secs(180))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Minutes5, false),
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Minutes15, false),
            Some(Duration::from_secs(900))
        );
    }

    #[test]
    fn foreground_without_push_stays_snappy_for_short_presets_and_respects_long_presets() {
        let cadence = Cadence;
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Seconds30, false),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Minute1, false),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Minutes3, false),
            Some(Duration::from_secs(180))
        );
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Minutes5, false),
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Minutes15, false),
            Some(Duration::from_secs(900))
        );
    }

    #[test]
    fn push_live_keeps_lightweight_status_checks_for_flag_convergence() {
        let cadence = Cadence;
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Seconds30, true),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Seconds30, true),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Minute1, true),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Minute1, true),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            cadence.wait_for(Activity::Active, SyncInterval::Minutes5, true),
            Some(Duration::from_secs(300))
        );
        assert_eq!(
            cadence.wait_for(Activity::Background, SyncInterval::Minutes15, true),
            Some(Duration::from_secs(900))
        );
    }

    #[test]
    fn activity_serializes_as_camel_case_words_for_hosts() {
        let words: Vec<String> = [Activity::Active, Activity::Background]
            .iter()
            .map(|activity| serde_json::to_string(activity).unwrap())
            .collect();
        assert_eq!(words, ["\"active\"", "\"background\""]);
    }
}
