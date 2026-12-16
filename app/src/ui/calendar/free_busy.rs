//! What the guests' calendars say about an event's time, for quick
//! create's People tab and the event window's Scheduling group: each
//! guest's mark, the days to ask about, and the next start that suits
//! everyone, from the free/busy their calendars share
//! (`CalendarCopy::schedules`). No widgets here, so the rules live under
//! tests.

use std::collections::{HashMap, HashSet};

use chrono::{NaiveDate, TimeZone};
use chrono_tz::Tz;
use mailrs_domain::calendar::{BusyKind, BusySpan, Schedule, TheirHours};
use mailrs_domain::{AccountId, EpochMillis};
use mailrs_domain::translate::{fill, gettext};

use crate::ui::calendar::{layout, words};

/// How far apart the starts a suggestion weighs lie.
pub const SUGGESTION_STEP: EpochMillis = 15 * 60_000;

/// Asks the server of an account what each address's calendar says
/// about their time over a span, on the sync runtime: `None` when it
/// cannot say at all.
pub type Schedules = dyn Fn(
    mailrs_domain::AccountId,
    Vec<String>,
    EpochMillis,
    EpochMillis,
) -> tokio::task::JoinHandle<Option<Vec<mailrs_domain::calendar::Schedule>>>;

/// What one calendar said: its taken stretches, `None` when it would
/// not say, and its owner's working week when the server gave it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub busy: Option<Vec<BusySpan>>,
    pub working: Option<TheirHours>,
}

/// What the calendars answered over one span of one account, for the
/// event window: each address asked about once, a reply to an ask made
/// for another span dropped, and anyone the server left out kept as
/// unknown rather than asked again.
#[derive(Debug, Default)]
pub struct Answers {
    span: Option<(AccountId, EpochMillis, EpochMillis)>,
    /// Counts the times the answers started again, so a late reply to
    /// an ask made before is dropped even when the same span comes back.
    generation: u64,
    known: HashMap<String, Answer>,
    pending: HashSet<String>,
}

impl Answers {
    /// Holds answers for `account` from `from` to `to`, and starts again
    /// when that is not the span they were for.
    pub fn cover(&mut self, account: AccountId, from: EpochMillis, to: EpochMillis) {
        if self.span != Some((account, from, to)) {
            self.span = Some((account, from, to));
            self.known.clear();
            self.pending.clear();
            self.generation += 1;
        }
    }

    /// The addresses in `wanted` with no answer and no ask out, each once
    /// and now counted as asked, and the generation the reply must carry.
    pub fn ask_for(&mut self, wanted: impl IntoIterator<Item = String>) -> (u64, Vec<String>) {
        let mut asked = Vec::new();
        for address in wanted {
            let key = address.to_lowercase();
            if !self.known.contains_key(&key) && self.pending.insert(key) {
                asked.push(address);
            }
        }
        (self.generation, asked)
    }

    /// Keeps the reply to an ask about `asked` made at `generation`:
    /// what each schedule says, and nothing known for anyone it left out
    /// or for all of them when there was no reply. Answers whether it was
    /// kept; a reply from before the answers started again is not.
    pub fn take(&mut self, generation: u64, asked: &[String], reply: Option<Vec<Schedule>>) -> bool {
        if generation != self.generation {
            return false;
        }
        for schedule in reply.into_iter().flatten() {
            self.known.insert(
                schedule.email.to_lowercase(),
                Answer {
                    busy: schedule.busy,
                    working: schedule.working,
                },
            );
        }
        for address in asked {
            let key = address.to_lowercase();
            self.pending.remove(&key);
            self.known.entry(key).or_default();
        }
        true
    }

    /// What `address`'s calendar said, or `None` before it answered.
    pub fn get(&self, address: &str) -> Option<&Answer> {
        self.known.get(&address.to_lowercase())
    }

    /// Whether an ask is still out.
    pub fn checking(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The account and span the answers are for.
    pub fn span(&self) -> Option<(AccountId, EpochMillis, EpochMillis)> {
        self.span
    }
}

fn local_day(at: EpochMillis, zone: Tz) -> NaiveDate {
    chrono::DateTime::from_timestamp_millis(at)
        .unwrap_or_default()
        .with_timezone(&zone)
        .date_naive()
}

/// The last day a span from `start` to `end` touches in `zone`: an end
/// at midnight belongs to the day before it.
pub fn last_day(start: EpochMillis, end: EpochMillis, zone: Tz) -> NaiveDate {
    local_day((end - 1).max(start), zone).max(local_day(start, zone))
}

/// The whole days a span touches in `zone`, first and last, and the
/// instants from the first day's midnight to the midnight after the last
/// one. Each midnight is the zone's own, so a day the clocks go back
/// runs 25 hours.
pub fn days_covered(
    start: EpochMillis,
    end: EpochMillis,
    zone: Tz,
) -> ((NaiveDate, NaiveDate), EpochMillis, EpochMillis) {
    let first = local_day(start, zone);
    let last = last_day(start, end, zone);
    let from = layout::instant_at(first, 0.0, &zone);
    let to = layout::instant_at(last + chrono::Duration::days(1), 0.0, &zone);
    ((first, last), from, to)
}


/// How a guest's calendar marks the event's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Their calendar will not say, or has not answered yet.
    Unknown,
    Free,
    /// Taken for some of it: `from` when the taken stretch starts after
    /// the event does, `until` when it ends before the event does, and
    /// neither when it covers the event whole.
    Taken {
        kind: BusyKind,
        from: Option<EpochMillis>,
        until: Option<EpochMillis>,
    },
}

/// What the People tab offers once the calendars have answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suggestion {
    /// Nothing to say: nobody's calendar answered, or the time suits
    /// everyone whose calendar did.
    Nothing,
    /// The first later start that day that suits everyone.
    MoveTo(EpochMillis),
    /// Someone is taken and no later start that day suits everyone.
    NoTimeLater,
}

/// The mark for a guest whose calendar answered `busy` (`None` when it
/// would not say) over the event's `start` to `end`.
pub fn mark(busy: Option<&[BusySpan]>, start: EpochMillis, end: EpochMillis) -> Mark {
    let Some(busy) = busy else {
        return Mark::Unknown;
    };
    let mut overlapping: Vec<&BusySpan> = busy
        .iter()
        .filter(|b| b.start < end && b.end > start)
        .collect();
    if overlapping.is_empty() {
        return Mark::Free;
    }
    overlapping.sort_by_key(|b| b.start);
    let kind = overlapping
        .iter()
        .map(|b| b.kind)
        .max_by_key(|k| weight(*k))
        .unwrap_or(BusyKind::Busy);
    let first = overlapping[0];
    let last_end = overlapping.iter().map(|b| b.end).max().unwrap_or(end);
    if first.start > start {
        Mark::Taken {
            kind,
            from: Some(first.start),
            until: None,
        }
    } else if last_end < end {
        Mark::Taken {
            kind,
            from: None,
            until: Some(last_end),
        }
    } else {
        Mark::Taken {
            kind,
            from: None,
            until: None,
        }
    }
}

/// How strongly a kind of taken time holds a guest: out of office over
/// busy over tentative, so a mark says the strongest.
fn weight(kind: BusyKind) -> u8 {
    match kind {
        BusyKind::Tentative => 0,
        BusyKind::Busy => 1,
        BusyKind::Away => 2,
    }
}

/// What to offer for an event of `length` at `start`, given the taken
/// time of everyone whose calendar answered: the first start after it,
/// in steps of `step`, that lets the whole event end by `latest` with
/// nobody's time taken. Tentative time counts as taken.
pub fn suggestion(
    answered: &[&[BusySpan]],
    start: EpochMillis,
    length: EpochMillis,
    step: EpochMillis,
    latest: EpochMillis,
) -> Suggestion {
    if answered.is_empty() || step <= 0 {
        return Suggestion::Nothing;
    }
    let taken = |at: EpochMillis| {
        answered
            .iter()
            .any(|busy| busy.iter().any(|b| b.start < at + length && b.end > at))
    };
    if !taken(start) {
        return Suggestion::Nothing;
    }
    let mut at = start + step;
    while at + length <= latest {
        if !taken(at) {
            return Suggestion::MoveTo(at);
        }
        at += step;
    }
    Suggestion::NoTimeLater
}

/// A mark as the guest's row says it, with its clock times in `zone`,
/// and the style class that colours it: `None` for a mark that says
/// nothing.
pub fn mark_words<Z: TimeZone>(mark: Mark, zone: &Z) -> Option<(String, &'static str)>
where
    Z::Offset: std::fmt::Display,
{
    let (kind, from, until) = match mark {
        Mark::Unknown => return None,
        Mark::Free => return Some((gettext("Free"), "success")),
        Mark::Taken { kind, from, until } => (kind, from, until),
    };
    let class = match kind {
        BusyKind::Tentative => "warning",
        BusyKind::Busy | BusyKind::Away => "error",
    };
    let time = |at: EpochMillis| words::clock_words(at, zone);
    let text = match (kind, from, until) {
        (BusyKind::Busy, Some(at), _) => fill(&gettext("Busy from {time}"), &[("time", &time(at))]),
        (BusyKind::Busy, None, Some(at)) => {
            fill(&gettext("Busy until {time}"), &[("time", &time(at))])
        }
        (BusyKind::Busy, None, None) => gettext("Busy"),
        (BusyKind::Tentative, Some(at), _) => {
            fill(&gettext("Tentative from {time}"), &[("time", &time(at))])
        }
        (BusyKind::Tentative, None, Some(at)) => {
            fill(&gettext("Tentative until {time}"), &[("time", &time(at))])
        }
        (BusyKind::Tentative, None, None) => gettext("Tentative"),
        (BusyKind::Away, Some(at), _) => fill(&gettext("Away from {time}"), &[("time", &time(at))]),
        (BusyKind::Away, None, Some(at)) => {
            fill(&gettext("Away until {time}"), &[("time", &time(at))])
        }
        (BusyKind::Away, None, None) => gettext("Away"),
    };
    Some((text, class))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(email: &str, busy: Option<Vec<BusySpan>>) -> Schedule {
        Schedule {
            email: email.into(),
            busy,
            working: None,
        }
    }

    #[test]
    fn each_address_is_asked_about_once_whatever_its_case() {
        let mut answers = Answers::default();
        answers.cover(1, 0, 10);
        let (generation, asked) =
            answers.ask_for(["Rui@work.example".to_string(), "rui@WORK.example".to_string()]);
        assert_eq!(asked, ["Rui@work.example"]);
        assert!(answers.checking());
        let (_, again) = answers.ask_for(["rui@work.example".to_string()]);
        assert!(again.is_empty(), "an ask is out for Rui");
        assert!(answers.take(generation, &asked, Some(vec![schedule("rui@work.example", Some(vec![]))])));
        assert!(!answers.checking());
        assert_eq!(answers.get("RUI@work.example").unwrap().busy, Some(vec![]));
        let (_, later) = answers.ask_for(["rui@work.example".to_string()]);
        assert!(later.is_empty(), "Rui answered");
    }

    #[test]
    fn someone_the_server_left_out_stays_unknown_instead_of_asked_again() {
        let mut answers = Answers::default();
        answers.cover(1, 0, 10);
        let (generation, asked) = answers.ask_for(["mum@family.example".to_string()]);
        assert!(answers.take(generation, &asked, None));
        assert_eq!(answers.get("mum@family.example"), Some(&Answer::default()));
        assert!(answers.ask_for(["mum@family.example".to_string()]).1.is_empty());
    }

    #[test]
    fn a_reply_for_a_span_left_behind_is_dropped_even_when_it_comes_back() {
        let mut answers = Answers::default();
        answers.cover(1, 0, 10);
        let (first, asked) = answers.ask_for(["rui@work.example".to_string()]);
        answers.cover(1, 10, 20);
        answers.cover(1, 0, 10);
        let (second, asked_again) = answers.ask_for(["rui@work.example".to_string()]);
        assert_eq!(asked_again, asked, "asked again for the span it is back on");
        let late = Some(vec![schedule("rui@work.example", Some(vec![]))]);
        assert!(!answers.take(first, &asked, late), "the first ask is stale");
        assert!(answers.checking(), "the second ask is still out");
        assert!(answers.take(second, &asked_again, None));
        assert!(!answers.checking());
    }

    #[test]
    fn the_same_span_keeps_what_it_has() {
        let mut answers = Answers::default();
        answers.cover(1, 0, 10);
        let (generation, asked) = answers.ask_for(["rui@work.example".to_string()]);
        answers.take(generation, &asked, None);
        answers.cover(1, 0, 10);
        assert!(answers.get("rui@work.example").is_some());
        answers.cover(2, 0, 10);
        assert!(answers.get("rui@work.example").is_none(), "another account starts again");
        assert_eq!(answers.span(), Some((2, 0, 10)));
    }

    const MIN: EpochMillis = 60_000;

    fn span(start: i64, end: i64, kind: BusyKind) -> BusySpan {
        BusySpan {
            start: start * MIN,
            end: end * MIN,
            kind,
        }
    }

    #[test]
    fn a_guest_is_free_taken_part_of_the_time_or_unknown() {
        let (start, end) = (840 * MIN, 900 * MIN); // 14:00 to 15:00
        assert_eq!(mark(None, start, end), Mark::Unknown);
        assert_eq!(mark(Some(&[]), start, end), Mark::Free);
        let after = [span(900, 960, BusyKind::Busy)];
        assert_eq!(mark(Some(&after), start, end), Mark::Free, "back to back is free");
        let later = [span(870, 930, BusyKind::Busy)];
        assert_eq!(
            mark(Some(&later), start, end),
            Mark::Taken {
                kind: BusyKind::Busy,
                from: Some(870 * MIN),
                until: None
            }
        );
        let earlier = [span(800, 870, BusyKind::Tentative)];
        assert_eq!(
            mark(Some(&earlier), start, end),
            Mark::Taken {
                kind: BusyKind::Tentative,
                from: None,
                until: Some(870 * MIN)
            }
        );
        let whole = [
            span(800, 860, BusyKind::Tentative),
            span(850, 960, BusyKind::Away),
        ];
        assert_eq!(
            mark(Some(&whole), start, end),
            Mark::Taken {
                kind: BusyKind::Away,
                from: None,
                until: None
            },
            "the strongest kind, covering it all"
        );
    }

    #[test]
    fn the_first_later_start_that_suits_everyone_is_offered() {
        let (start, length, step) = (840 * MIN, 60 * MIN, 15 * MIN);
        let latest = 1440 * MIN;
        let jonas = [span(870, 900, BusyKind::Busy)]; // 14:30 to 15:00
        let priya: [BusySpan; 0] = [];
        assert_eq!(
            suggestion(&[&priya, &jonas], start, length, step, latest),
            Suggestion::MoveTo(900 * MIN)
        );
        assert_eq!(
            suggestion(&[&priya], start, length, step, latest),
            Suggestion::Nothing,
            "everyone free already"
        );
        assert_eq!(
            suggestion(&[], start, length, step, latest),
            Suggestion::Nothing,
            "no calendar answered"
        );
        let all_day = [span(0, 1440, BusyKind::Away)];
        assert_eq!(
            suggestion(&[&all_day], start, length, step, latest),
            Suggestion::NoTimeLater
        );
        let tentative = [span(840, 960, BusyKind::Tentative)];
        assert_eq!(
            suggestion(&[&tentative], start, length, step, latest),
            Suggestion::MoveTo(960 * MIN),
            "tentative time counts as taken"
        );
    }

    #[test]
    fn a_mark_says_its_time_in_words() {
        let utc = chrono::Utc;
        assert_eq!(mark_words(Mark::Unknown, &utc), None);
        assert_eq!(mark_words(Mark::Free, &utc).unwrap().1, "success");
        let (text, class) = mark_words(
            Mark::Taken {
                kind: BusyKind::Busy,
                from: Some(870 * MIN),
                until: None,
            },
            &utc,
        )
        .unwrap();
        assert!(text.contains(&words::clock_words(870 * MIN, &utc)), "{text}");
        assert_eq!(class, "error");
        assert_eq!(
            mark_words(
                Mark::Taken {
                    kind: BusyKind::Tentative,
                    from: None,
                    until: None
                },
                &utc
            )
            .unwrap()
            .1,
            "warning"
        );
    }
}
