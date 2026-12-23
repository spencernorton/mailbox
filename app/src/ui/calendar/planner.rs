//! The Scheduling group's best times: every quarter-hour start over the
//! next two weeks, within the person's working hours, weighed against
//! what each calendar that answered says. A start anyone is busy or away
//! at is out. The rest are ranked by a penalty of points, each point for
//! one plain reason (later, far from the time asked, over lunch, on an
//! odd quarter, tentative for someone, outside someone's working day,
//! straight after a meeting), and the few with the least are offered, no
//! more than two a day and never on top of each other.

use chrono::{Datelike, NaiveDate, Offset, Timelike};
use chrono_tz::Tz;
use mailrs_domain::EpochMillis;
use mailrs_domain::calendar::hours::WorkingHours;
use mailrs_domain::calendar::{BusyKind, BusySpan};

use mailrs_client::calendar_layout as layout;

const MINUTE: EpochMillis = 60_000;
/// Starts lie this far apart.
const STEP: EpochMillis = 15 * MINUTE;
/// How far ahead the planner looks, in days, today being the first.
pub const HORIZON_DAYS: i64 = 14;
/// How many times it offers.
pub const MOST_PICKS: usize = 5;
/// How many of them one day may hold.
const PER_DAY: usize = 2;

// What each reason costs. A day later costs less than a tentative guest,
// and a whole working day of other reasons less than someone's evening.
const LATER_DAY: i64 = 6;
const SAME_DAY: i64 = -20;
/// For each half hour between the start and the time of day asked for.
const HALF_HOUR_AWAY: i64 = 2;
const LUNCH: i64 = 10;
const DAY_EDGE: i64 = 4;
const HALF_PAST: i64 = 3;
const QUARTER: i64 = 8;
const TENTATIVE: i64 = 40;
const OUTSIDE_HOURS: i64 = 45;
const BACK_TO_BACK: i64 = 3;

/// One calendar the planner weighs: what it marks taken, and the
/// working week its owner keeps, in their own zone, when their server
/// says.
#[derive(Debug, Clone)]
pub struct Calendar<'a> {
    pub busy: &'a [BusySpan],
    pub hours: Option<(WorkingHours, Tz)>,
}

/// What the planner looks for: a meeting `length` long, starting from
/// `from` (now) and ending by `to`, for `calendars`, in the person's
/// own working hours `own`. `zone` is the person's own, where those
/// hours, their lunch and their days are read; the window shows the
/// times in the event's. It leans towards the day and time of day of
/// `asked`, the start the event has now.
#[derive(Debug, Clone)]
pub struct Wanted<'a> {
    pub calendars: &'a [Calendar<'a>],
    pub length: EpochMillis,
    pub from: EpochMillis,
    pub to: EpochMillis,
    pub zone: Tz,
    pub own: WorkingHours,
    pub asked: EpochMillis,
}

/// A time the planner offers, its penalty, and who it does not quite
/// suit: the calendars, by their place in [`Wanted::calendars`], that
/// are tentative then, and those whose working day it falls outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub start: EpochMillis,
    pub end: EpochMillis,
    pub penalty: i64,
    pub tentative: Vec<usize>,
    pub outside: Vec<usize>,
}

fn local(at: EpochMillis, zone: Tz) -> chrono::DateTime<Tz> {
    chrono::DateTime::from_timestamp_millis(at)
        .unwrap_or_default()
        .with_timezone(&zone)
}

fn minutes_into_day(at: &chrono::DateTime<Tz>) -> i64 {
    i64::from(at.hour()) * 60 + i64::from(at.minute())
}

/// The offset from UTC `zone` keeps at `at`, in seconds.
fn offset_at(at: EpochMillis, zone: Tz) -> i32 {
    local(at, zone).offset().fix().local_minus_utc()
}

/// `start` to `end` cut where the clock changes inside it, if it does:
/// each piece then runs straight on the clock. A span within one day
/// holds one change at most.
fn pieces(start: EpochMillis, end: EpochMillis, zone: Tz) -> Vec<(EpochMillis, EpochMillis)> {
    let before = offset_at(start, zone);
    // The end itself is not part of the span: one that stops right as
    // the clock changes ran on the old clock throughout.
    let last = end - 1;
    if end <= start || offset_at(last, zone) == before {
        return vec![(start, end)];
    }
    // The first millisecond on the new clock, found by halving.
    let (mut same, mut changed) = (start, last);
    while changed - same > 1 {
        let middle = same + (changed - same) / 2;
        if offset_at(middle, zone) == before {
            same = middle;
        } else {
            changed = middle;
        }
    }
    vec![(start, changed), (changed, end)]
}

/// Whether `start` to `end` falls inside `hours` on their own clock: a
/// day they work, from their start to their end, ending that same day.
/// Where the clock changes inside it, each piece is read on its own, so
/// an hour the clocks repeat in autumn cannot hide outside the stretch.
fn within(hours: &WorkingHours, zone: Tz, start: EpochMillis, end: EpochMillis) -> bool {
    let first = local(start, zone);
    if !hours.is_working_day(first.weekday()) {
        return false;
    }
    let day = first.date_naive();
    // In milliseconds, so a start or length with seconds in it is read
    // to the millisecond at both ends.
    let opens = i64::from(hours.start_minutes) * MINUTE;
    let closes = i64::from(hours.end_minutes) * MINUTE;
    pieces(start, end, zone).into_iter().all(|(from, to)| {
        let at = local(from, zone);
        let begins = i64::from(at.num_seconds_from_midnight()) * 1000
            + i64::from(at.timestamp_subsec_millis());
        let ends = begins + (to - from);
        at.date_naive() == day && begins >= opens && ends <= closes && ends <= 24 * 60 * MINUTE
    })
}

/// The penalty for a start, with who is tentative and outside their
/// hours, or `None` when someone is busy or away then.
fn weigh(wanted: &Wanted, start: EpochMillis, first_day: NaiveDate) -> Option<Pick> {
    let end = start + wanted.length;
    let mut penalty = 0;
    let mut tentative = Vec::new();
    let mut outside = Vec::new();
    for (index, calendar) in wanted.calendars.iter().enumerate() {
        let mut unsure = false;
        let mut crowded = false;
        for span in calendar.busy {
            if span.start < end && span.end > start {
                match span.kind {
                    BusyKind::Busy | BusyKind::Away => return None,
                    BusyKind::Tentative => unsure = true,
                }
            } else if (span.end > start - STEP && span.end <= start)
                || (span.start >= end && span.start < end + STEP)
            {
                crowded = true;
            }
        }
        if unsure {
            tentative.push(index);
            penalty += TENTATIVE;
        }
        if crowded {
            penalty += BACK_TO_BACK;
        }
        if let Some((hours, zone)) = &calendar.hours
            && !within(hours, *zone, start, end)
        {
            outside.push(index);
            penalty += OUTSIDE_HOURS;
        }
    }
    let zone = wanted.zone;
    let at = local(start, zone);
    let day = at.date_naive();
    penalty += (day - first_day).num_days() * LATER_DAY;
    let asked = local(wanted.asked, zone);
    if day == asked.date_naive() {
        penalty += SAME_DAY;
    }
    // The time of day asked for, when it lies in the working day; else
    // mid-morning, a time most people take a meeting at.
    let (open, close) = (
        i64::from(wanted.own.start_minutes),
        i64::from(wanted.own.end_minutes),
    );
    let asked_minutes = minutes_into_day(&asked);
    let aim = if asked_minutes >= open && asked_minutes < close {
        asked_minutes
    } else {
        10 * 60
    };
    let begins = minutes_into_day(&at);
    penalty += (begins - aim).abs() / 30 * HALF_HOUR_AWAY;
    let ends = begins + wanted.length / MINUTE;
    if begins < 13 * 60 && ends > 12 * 60 {
        penalty += LUNCH;
    }
    if begins < open + 30 {
        penalty += DAY_EDGE;
    }
    if ends > close - 30 {
        penalty += DAY_EDGE;
    }
    penalty += match at.minute() {
        0 => 0,
        30 => HALF_PAST,
        _ => QUARTER,
    };
    Some(Pick {
        start,
        end,
        penalty,
        tentative,
        outside,
    })
}

/// The best times for `wanted`, best first: the time asked for while it
/// suits everyone, then by penalty; no more than [`MOST_PICKS`], two a
/// day at most, each a meeting's length or an hour clear of the others.
/// Empty when nothing in the person's working hours is free for
/// everyone.
pub fn best_times(wanted: &Wanted) -> Vec<Pick> {
    let zone = wanted.zone;
    let length = wanted.length;
    if length <= 0 || wanted.to <= wanted.from {
        return Vec::new();
    }
    let first = wanted.from + (STEP - wanted.from.rem_euclid(STEP)) % STEP;
    let first_day = local(first, zone).date_naive();
    let last_day = local(wanted.to - 1, zone).date_naive();
    let (open, close) = (
        f64::from(wanted.own.start_minutes) / 60.0,
        f64::from(wanted.own.end_minutes) / 60.0,
    );
    let mut found = Vec::new();
    let mut day = first_day;
    while day <= last_day {
        if wanted.own.is_working_day(day.weekday()) {
            let opens = layout::instant_at(day, open, &zone);
            let closes = layout::instant_at(day, close, &zone).min(wanted.to);
            let mut start = opens.max(first);
            start += (STEP - start.rem_euclid(STEP)) % STEP;
            while start + length <= closes {
                // Read on the person's clock too, for a day it goes back.
                if within(&wanted.own, zone, start, start + length)
                    && let Some(pick) = weigh(wanted, start, first_day)
                {
                    found.push(pick);
                }
                start += STEP;
            }
        }
        day += chrono::Duration::days(1);
    }
    // The time asked for, when it lies between quarter hours, is weighed
    // as it stands, so it can keep first place too.
    let asked = wanted.asked;
    if asked.rem_euclid(STEP) != 0
        && asked >= wanted.from
        && asked + length <= wanted.to
        && within(&wanted.own, zone, asked, asked + length)
        && let Some(pick) = weigh(wanted, asked, first_day)
    {
        found.push(pick);
    }
    // The time asked for keeps first place while it suits everyone:
    // nobody tentative and nobody outside their working day. The rest go
    // by their penalty.
    found.sort_by_key(|p| {
        let kept = p.start == wanted.asked && p.tentative.is_empty() && p.outside.is_empty();
        (!kept, p.penalty, p.start)
    });
    let apart = length.max(60 * MINUTE);
    let mut picked: Vec<Pick> = Vec::new();
    for pick in found {
        if picked.len() == MOST_PICKS {
            break;
        }
        let day = local(pick.start, zone).date_naive();
        let same_day = picked
            .iter()
            .filter(|p| local(p.start, zone).date_naive() == day)
            .count();
        let crowds = picked.iter().any(|p| (p.start - pick.start).abs() < apart);
        if same_day < PER_DAY && !crowds {
            picked.push(pick);
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: EpochMillis = 60 * MINUTE;

    fn lisbon() -> Tz {
        "Europe/Lisbon".parse().unwrap()
    }

    /// Monday 14 December 2026 plus `days`, at `hours` on Lisbon's clock.
    fn at(days: i64, hours: f64) -> EpochMillis {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap() + chrono::Duration::days(days);
        layout::instant_at(day, hours, &lisbon())
    }

    fn taken(start: EpochMillis, end: EpochMillis, kind: BusyKind) -> BusySpan {
        BusySpan { start, end, kind }
    }

    /// A one-hour meeting asked for at `asked`, looked for from Monday
    /// 08:00 over two weeks.
    fn wanted<'a>(calendars: &'a [Calendar<'a>], asked: EpochMillis) -> Wanted<'a> {
        Wanted {
            calendars,
            length: HOUR,
            from: at(0, 8.0),
            to: at(HORIZON_DAYS, 0.0),
            zone: lisbon(),
            own: WorkingHours::default(),
            asked,
        }
    }

    fn free<'a>() -> Calendar<'a> {
        Calendar {
            busy: &[],
            hours: None,
        }
    }

    #[test]
    fn the_time_asked_for_wins_when_everyone_is_free() {
        let calendars = [free(), free()];
        let picks = best_times(&wanted(&calendars, at(1, 10.0)));
        assert_eq!(picks[0].start, at(1, 10.0));
        assert_eq!(picks[0].end, at(1, 11.0));
        assert!(picks[0].tentative.is_empty() && picks[0].outside.is_empty());
    }

    #[test]
    fn a_busy_guest_moves_it_to_the_nearest_free_hour_that_day() {
        let rui = [taken(at(1, 10.0), at(1, 11.0), BusyKind::Busy)];
        let calendars = [
            free(),
            Calendar {
                busy: &rui,
                hours: None,
            },
        ];
        let picks = best_times(&wanted(&calendars, at(1, 10.0)));
        assert_eq!(picks[0].start, at(1, 11.0), "straight after Rui's meeting");
        for pick in &picks {
            assert!(
                pick.end <= at(1, 10.0) || pick.start >= at(1, 11.0),
                "nothing on top of a busy hour"
            );
        }
    }

    #[test]
    fn away_rules_out_and_tentative_only_counts_against() {
        let ana = [taken(at(0, 9.0), at(0, 18.0), BusyKind::Away)];
        let rui = [taken(at(1, 9.0), at(1, 18.0), BusyKind::Tentative)];
        let calendars = [
            Calendar {
                busy: &ana,
                hours: None,
            },
            Calendar {
                busy: &rui,
                hours: None,
            },
        ];
        let picks = best_times(&wanted(&calendars, at(0, 10.0)));
        assert!(picks.iter().all(|p| p.start >= at(1, 0.0)), "Ana is away on Monday");
        assert!(
            picks.iter().all(|p| p.start >= at(2, 0.0)),
            "a whole free day beats Rui's tentative Tuesday: {picks:?}"
        );
        let only_tuesday = Wanted {
            to: at(2, 0.0),
            ..wanted(&calendars, at(0, 10.0))
        };
        let picks = best_times(&only_tuesday);
        assert!(!picks.is_empty(), "tentative is not a no");
        assert_eq!(picks[0].tentative, vec![1]);
    }

    #[test]
    fn nothing_is_offered_in_the_past_or_outside_working_hours() {
        let calendars = [free()];
        let late = Wanted {
            from: at(0, 16.2),
            ..wanted(&calendars, at(0, 16.0))
        };
        for pick in best_times(&late) {
            let start = local(pick.start, lisbon());
            let end = local(pick.end, lisbon());
            assert!(pick.start >= at(0, 16.25), "on the next quarter hour or later");
            assert!(start.weekday().num_days_from_monday() < 5, "a weekday");
            assert!(start.hour() >= 9, "after nine");
            assert!(minutes_into_day(&end) <= 18 * 60, "done by six");
        }
    }

    #[test]
    fn a_guest_in_another_zone_pulls_the_time_into_their_working_day() {
        let new_york: Tz = "America/New_York".parse().unwrap();
        let calendars = [
            free(),
            Calendar {
                busy: &[],
                hours: Some((WorkingHours::default(), new_york)),
            },
        ];
        let picks = best_times(&wanted(&calendars, at(1, 10.0)));
        // New York's nine o'clock is two in the afternoon in Lisbon.
        assert!(local(picks[0].start, lisbon()).hour() >= 14, "{picks:?}");
        assert!(picks[0].outside.is_empty());
    }

    #[test]
    fn no_more_than_two_a_day_and_never_on_top_of_each_other() {
        let calendars = [free()];
        let picks = best_times(&wanted(&calendars, at(1, 10.0)));
        assert_eq!(picks.len(), MOST_PICKS);
        for (i, a) in picks.iter().enumerate() {
            let day = local(a.start, lisbon()).date_naive();
            let same = picks
                .iter()
                .filter(|b| local(b.start, lisbon()).date_naive() == day)
                .count();
            assert!(same <= PER_DAY);
            for b in &picks[i + 1..] {
                assert!((a.start - b.start).abs() >= HOUR, "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn the_time_asked_for_keeps_its_place_while_it_suits_everyone() {
        let calendars = [free()];
        let picks = best_times(&wanted(&calendars, at(1, 12.75)));
        assert_eq!(picks[0].start, at(1, 12.75), "over lunch and on a quarter, but picked");
        // Christmas Day, near the end of the two weeks, behind many
        // earlier free hours.
        let picks = best_times(&wanted(&calendars, at(11, 10.0)));
        assert_eq!(picks[0].start, at(11, 10.0));
    }

    #[test]
    fn a_time_asked_for_between_quarter_hours_keeps_its_place_too() {
        let calendars = [free()];
        let ten_past = at(1, 10.0) + 10 * MINUTE;
        let picks = best_times(&wanted(&calendars, ten_past));
        assert_eq!(picks[0].start, ten_past);
        assert!(
            picks[1..].iter().all(|p| (p.start - ten_past).abs() >= HOUR),
            "no quarter hour crowds it: {picks:?}"
        );
    }

    #[test]
    fn a_time_asked_for_just_after_now_is_not_rounded_away() {
        let calendars = [free()];
        let ten_past = at(1, 10.0) + 10 * MINUTE;
        let soon = Wanted {
            from: at(1, 10.0) + MINUTE,
            ..wanted(&calendars, ten_past)
        };
        assert_eq!(best_times(&soon)[0].start, ten_past);
    }

    #[test]
    fn a_clock_change_between_quarter_hours_is_still_seen() {
        // Five to the change, on Lisbon's first 01:55: half an hour runs
        // through the repeated 01:00 to 01:10 before a day from 01:10.
        let from_ten_past = WorkingHours {
            start_minutes: 70,
            end_minutes: 120,
            days: [true; 7],
        };
        let start = chrono::DateTime::parse_from_rfc3339("2026-10-25T00:55:00Z")
            .unwrap()
            .timestamp_millis();
        assert!(!within(&from_ten_past, lisbon(), start, start + 30 * MINUTE));
        assert!(within(&from_ten_past, lisbon(), start, start + 5 * MINUTE));
        let pieces = pieces(start, start + 30 * MINUTE, lisbon());
        assert_eq!(pieces.len(), 2, "cut at the change");
        assert_eq!(pieces[0].1, start + 5 * MINUTE);
    }

    #[test]
    fn the_hour_the_clocks_skip_in_spring_is_read_exactly() {
        // Lisbon goes from 01:00 to 02:00 at 01:00 UTC on 29 March 2026.
        // Half an hour from 00:31 UTC ends at 02:01 on the clock.
        let till_two = WorkingHours {
            start_minutes: 0,
            end_minutes: 120,
            days: [true; 7],
        };
        let start = chrono::DateTime::parse_from_rfc3339("2026-03-29T00:31:00Z")
            .unwrap()
            .timestamp_millis();
        let pieces = pieces(start, start + 30 * MINUTE, lisbon());
        assert_eq!(pieces[0].1, start + 29 * MINUTE, "cut at the change itself");
        assert!(!within(&till_two, lisbon(), start, start + 30 * MINUTE));
        assert!(within(&till_two, lisbon(), start, start + 29 * MINUTE));
    }

    #[test]
    fn seconds_count_at_the_end_of_the_working_day() {
        let hours = WorkingHours::default();
        let start = at(1, 17.5) + 30_000;
        assert!(!within(&hours, lisbon(), start, at(1, 18.0) + MINUTE));
        assert!(within(&hours, lisbon(), start, at(1, 18.0)));
    }

    #[test]
    fn the_persons_own_hours_are_read_on_their_clock_on_the_day_it_goes_back() {
        // A working Sunday of only 01:30 to 02:00 on 25 October 2026, the
        // night Lisbon's clocks go back an hour at 02:00.
        let own = WorkingHours {
            start_minutes: 90,
            end_minutes: 120,
            days: [false, false, false, false, false, false, true],
        };
        let first = chrono::DateTime::parse_from_rfc3339("2026-10-25T00:30:00Z")
            .unwrap()
            .timestamp_millis();
        let calendars = [free()];
        let hour = Wanted {
            calendars: &calendars,
            length: HOUR,
            from: first - HOUR,
            to: first + 6 * HOUR,
            zone: lisbon(),
            own,
            asked: first,
        };
        assert!(best_times(&hour).is_empty(), "an hour would run back before 01:30");
        let half = Wanted {
            length: 30 * MINUTE,
            ..hour
        };
        assert!(best_times(&half).iter().any(|p| p.start == first));
    }

    #[test]
    fn the_time_asked_for_takes_its_chances_when_someone_is_tentative() {
        let rui = [taken(at(1, 10.0), at(1, 11.0), BusyKind::Tentative)];
        let calendars = [Calendar {
            busy: &rui,
            hours: None,
        }];
        let picks = best_times(&wanted(&calendars, at(1, 10.0)));
        assert_ne!(picks[0].start, at(1, 10.0), "a free hour beats Rui's maybe");
    }

    #[test]
    fn on_the_hour_and_out_of_lunch_when_there_is_the_choice() {
        // Free only from 11:45 to 14:00 each day, asked for at no time in
        // particular.
        let mut busy = Vec::new();
        for day in 0..HORIZON_DAYS {
            busy.push(taken(at(day, 9.0), at(day, 11.75), BusyKind::Busy));
            busy.push(taken(at(day, 14.0), at(day, 18.0), BusyKind::Busy));
        }
        let calendars = [Calendar {
            busy: &busy,
            hours: None,
        }];
        let picks = best_times(&wanted(&calendars, at(1, 7.0)));
        let start = local(picks[0].start, lisbon());
        assert_eq!(
            (start.hour(), start.minute()),
            (13, 0),
            "a meeting over lunch, or on a quarter, loses to one after it: {picks:?}"
        );
    }

    #[test]
    fn sooner_wins_when_all_else_is_equal() {
        // Every weekday is taken but for one free hour at 15:00.
        let mut busy = Vec::new();
        for day in 0..HORIZON_DAYS {
            busy.push(taken(at(day, 9.0), at(day, 15.0), BusyKind::Busy));
            busy.push(taken(at(day, 16.0), at(day, 18.0), BusyKind::Busy));
        }
        let calendars = [Calendar {
            busy: &busy,
            hours: None,
        }];
        let picks = best_times(&wanted(&calendars, at(0, 7.0)));
        let days: Vec<i64> = picks
            .iter()
            .map(|p| (local(p.start, lisbon()).date_naive() - local(at(0, 0.0), lisbon()).date_naive()).num_days())
            .collect();
        assert_eq!(days, vec![0, 1, 2, 3, 4], "the next five working days in order");
    }

    #[test]
    fn a_meeting_longer_than_the_working_day_finds_nothing() {
        let calendars = [free()];
        let long = Wanted {
            length: 10 * HOUR,
            ..wanted(&calendars, at(1, 9.0))
        };
        assert!(best_times(&long).is_empty());
    }

    #[test]
    fn working_hours_end_on_their_own_clock() {
        let hours = WorkingHours::default();
        let zone = lisbon();
        assert!(within(&hours, zone, at(1, 17.0), at(1, 18.0)));
        assert!(!within(&hours, zone, at(1, 17.5), at(1, 18.5)), "runs past six");
        assert!(!within(&hours, zone, at(5, 10.0), at(5, 11.0)), "Saturday");
        let all_day = WorkingHours {
            start_minutes: 0,
            end_minutes: 24 * 60,
            days: [true; 7],
        };
        assert!(within(&all_day, zone, at(1, 23.0), at(2, 0.0)), "to midnight");
    }

    #[test]
    fn an_hour_the_clocks_repeat_is_read_on_the_clock() {
        // Lisbon goes back from 02:00 to 01:00 on 25 October 2026. An hour
        // from the first 01:30 ends at the second, having passed through
        // 01:00 to 01:30 again, before a Sunday that starts at 01:30.
        let sunday_late = WorkingHours {
            start_minutes: 90,
            end_minutes: 120,
            days: [false, false, false, false, false, false, true],
        };
        let first = chrono::DateTime::parse_from_rfc3339("2026-10-25T00:30:00Z")
            .unwrap()
            .timestamp_millis();
        assert!(!within(&sunday_late, lisbon(), first, first + HOUR));
        assert!(
            within(&sunday_late, lisbon(), first, first + 30 * MINUTE),
            "the half hour up to the change is inside"
        );
    }
}
