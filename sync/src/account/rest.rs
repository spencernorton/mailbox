//! A step of the search index's backlog that found nothing left to do.
//!
//! Finding nothing takes a read of the account's whole index, megabytes
//! for a thousand messages, and the engine asks at every poll. So a step
//! that comes back empty rests until something new may wait for it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a step rests when no change is counted, in case one came that
/// nothing counts, such as another program writing to the store.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);

/// The count of changes a step last found nothing at, and when.
#[derive(Default)]
pub(super) struct Rest(Mutex<Option<(u64, Instant)>>);

impl Rest {
    /// Whether looking again at this count would find nothing again.
    pub(super) fn holds(&self, changes: u64) -> bool {
        self.0
            .lock()
            .expect("rest poisoned")
            .is_some_and(|(at, since)| at == changes && since.elapsed() < LOOK_AGAIN)
    }

    /// The step found nothing. `changes` is the count from before it
    /// looked, so a change that came meanwhile ends the rest at once.
    pub(super) fn begin(&self, changes: u64) {
        *self.0.lock().expect("rest poisoned") = Some((changes, Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rest_ends_with_a_change_or_with_time() {
        let rest = Rest::default();
        assert!(!rest.holds(3), "a step that has not looked yet looks");
        rest.begin(3);
        assert!(rest.holds(3));
        assert!(!rest.holds(4), "a change ends it");
        if let Some(long_ago) = Instant::now().checked_sub(LOOK_AGAIN) {
            *rest.0.lock().unwrap() = Some((3, long_ago));
            assert!(!rest.holds(3), "so does time");
        }
    }
}
