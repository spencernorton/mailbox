//! How often a Microsoft account looks at its mail:
//! - While the window is open: Inbox every 5 seconds, lightweight top-level
//!   folder count probe every 15 seconds (triggering an immediate delta for any
//!   synced folder whose total or unread count moved — e.g. Exchange-rule-filed
//!   mail), and a single-round-trip `$batch` delta across every synced folder
//!   every 60 seconds.
//! - While only the tray runs: a `$batch` delta across every synced folder
//!   every 15 seconds, so notifications stay near-real-time.
//! - Either way every folder is listed again every 5 minutes and at each full
//!   check, and one whose counts changed is read once: a rule fills folders
//!   nobody opened.
//! - On Graph 429 throttling, active polling backs off smoothly up to 60s and
//!   decays back to the fast cadence on clean polls.

use std::time::Duration;

use tokio::time::Instant;

use super::{GraphApi, Microsoft};
use mailrs_domain::Role;

pub(super) const INBOX_EVERY: Duration = Duration::from_secs(5);
pub(super) const COUNT_PROBE_EVERY: Duration = Duration::from_secs(15);
pub(super) const OTHERS_EVERY: Duration = Duration::from_secs(60);
/// Between two listings of every folder, which walk the whole tree: a call
/// for each folder that holds others.
const LIST_EVERY: Duration = Duration::from_secs(5 * 60);
pub(super) const TRAY_EVERY: Duration = Duration::from_secs(15);
const MAX_THROTTLE_POLL: Duration = Duration::from_secs(60);

/// Which folders a look reads and whether a lightweight folder-count probe is
/// due to catch non-Inbox arrivals ahead of the periodic full sweep.
pub(super) struct Due {
    pub folders: Vec<String>,
    pub slow: bool,
    pub probe_counts: bool,
    pub requested: u64,
}

impl<G: GraphApi> Microsoft<G> {
    pub(super) fn poll_every(&self) -> Duration {
        let known = self.known();
        let base = match known.window_open {
            true => INBOX_EVERY,
            false => TRAY_EVERY,
        };
        if known.throttle_level == 0 {
            return base;
        }
        let mult = 1u32 << known.throttle_level.min(4);
        base.saturating_mul(mult).min(MAX_THROTTLE_POLL)
    }

    /// The folders this look covers: the Inbox every tick, every synced folder
    /// when the periodic sweep is due or after an explicit full-check poke, and
    /// a lightweight folder-count probe between sweeps while the window is open.
    pub(super) fn due(&self, synced: Vec<String>) -> Due {
        let known = self.known();
        let slow = !known.window_open
            || known.full_check_requested != known.full_check_completed
            || known
                .last_slow
                .is_none_or(|at| at.elapsed() >= OTHERS_EVERY);
        let inbox = known.roles.get(&Role::Inbox).cloned();
        let probe_counts = !slow
            && known.window_open
            && synced.len() > 1
            && known
                .last_count_probe
                .is_none_or(|at| at.elapsed() >= COUNT_PROBE_EVERY);
        let folders = match slow {
            true => synced,
            false => synced
                .into_iter()
                .filter(|f| Some(f) == inbox.as_ref())
                .collect(),
        };
        Due {
            folders,
            slow,
            probe_counts,
            requested: known.full_check_requested,
        }
    }

    /// Whether this look lists the folders again, which finds the mail a rule
    /// filed into a folder nobody opened: when it is a sweep, and either
    /// someone asked for a check or five minutes passed since the last
    /// listing. While only the tray runs every look is a sweep, seconds
    /// apart, so the five minutes set the pace there.
    pub(super) fn relist_due(&self) -> bool {
        let slow = self.due(Vec::new()).slow;
        let known = self.known();
        slow && (known.full_check_requested != known.full_check_completed
            || known
                .last_listed
                .is_none_or(|at| at.elapsed() >= LIST_EVERY))
    }

    /// Notes that a look read every synced folder, answering the pokes up
    /// to the one numbered `requested`. A poke during the look stays due.
    pub(super) fn slow_poll_done(&self, requested: u64) {
        let mut known = self.known();
        let now = Instant::now();
        known.last_slow = Some(now);
        known.last_count_probe = Some(now);
        known.full_check_completed = requested;
    }

    /// Notes that the lightweight non-Inbox count probe completed.
    pub(super) fn count_probe_done(&self) {
        self.known().last_count_probe = Some(Instant::now());
    }

    /// Smoothly decays throttle backoff after a clean sync pass.
    pub(super) fn note_poll_ok(&self) {
        let mut known = self.known();
        known.throttle_level = known.throttle_level.saturating_sub(1);
    }

    /// Widens the active poll interval after Graph returns 429/503 throttling.
    pub(super) fn note_throttled(&self) {
        let mut known = self.known();
        known.throttle_level = (known.throttle_level + 1).min(4);
    }

    /// Makes the next look read every synced folder. The engine calls it
    /// on explicit pokes (Check for Mail, sends, drafts, reconnect).
    pub(super) fn check_every_folder(&self) {
        let mut known = self.known();
        known.full_check_requested = known.full_check_requested.wrapping_add(1);
    }

    /// Forces the next tick to run the lightweight folder-count probe right
    /// away (used by tests without sleeping 15 seconds).
    #[cfg(test)]
    pub(crate) fn expire_count_probe(&self) {
        self.known().last_count_probe = None;
    }
}
