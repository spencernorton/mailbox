//! Which parcels are news: the ones a mail has just reported as delivered,
//! or as further along when the person asked to hear of that too. Each step
//! of a parcel is told once, and one nobody asked about is marked as told in
//! silence, so changing the setting later brings no old news.

use chrono::NaiveDate;
use mailrs_domain::EpochMillis;
use mailrs_domain::booking::{Day, Step};
use mailrs_domain::parcel::Parcel;
use mailrs_domain::translate::{fill, fill_plural, gettext};
use mailrs_store::parcels::Row;

use super::{day_words, hours, sender, title};

/// What the person asked to be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    /// It came, or it waits to be picked up.
    Delivered,
    /// The morning it goes out for delivery too.
    OutToo,
    Never,
}

/// The days after which a delivery is no news. Mail that comes late, after
/// a week away or from an account just added, still tells of the last few.
const FRESH_DAYS: i32 = 7;

/// How far behind this computer's clock the time of a mail may be. Its
/// server has a clock of its own, and most count whole seconds.
const SLACK: EpochMillis = 60 * 1000;

/// How many parcels get a notice each. More at once share one.
const SEPARATE: usize = 3;

/// What one notice says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// The parcels and the step each has come to, written down as told once
    /// the desktop took the notice.
    pub parcels: Vec<(i64, Step)>,
}

impl Notice {
    /// The one parcel it is about, when there is only one.
    pub fn parcel(&self) -> Option<i64> {
        match self.parcels[..] {
            [(id, _)] => Some(id),
            _ => None,
        }
    }
}

/// What to post, and what to mark as told without a word.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub notices: Vec<Notice>,
    pub quiet: Vec<(i64, Step)>,
}

/// Goes over every parcel. `since` is when the tracker was turned on: what a
/// mail said before then is on the page and is no news. Until that is known
/// nothing can be told, or put aside as told. `named` is whether a notice may
/// say what is in the parcel, which the person can turn off for every
/// notification.
pub fn plan(
    rows: &[Row],
    since: Option<EpochMillis>,
    wish: Wish,
    named: bool,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> Plan {
    let mut plan = Plan::default();
    let Some(since) = since else { return plan };
    let mut news: Vec<(&Row, Day)> = Vec::new();
    for row in rows {
        let parcel = &row.parcel;
        let step = parcel.step;
        // One without a number is not on the page. Its news keeps until a
        // mail or the shop's page brings the number.
        let shown = parcel.tracking.is_some();
        if !shown || step < Step::OutForDelivery || row.told >= Some(step) {
            continue;
        }
        let at = parcel.reached(step).unwrap_or(parcel.said_at);
        let day = day_of(at);
        let age = Day::of(today).0 - day.0;
        let wanted = match step {
            Step::OutForDelivery => wish == Wish::OutToo && age == 0,
            _ => wish != Wish::Never && age <= FRESH_DAYS,
        };
        let heard = at + SLACK >= since;
        match wanted && heard && !row.hidden && parcel.is_expected() && !parcel.by_hand {
            true => news.push((row, day)),
            false => plan.quiet.push((row.id, step)),
        }
    }
    news.sort_by_key(|(row, _)| (row.parcel.reached(row.parcel.step), row.id));
    plan.notices = match news.len() > SEPARATE {
        true => vec![together(&news, named)],
        false => news
            .into_iter()
            .map(|(row, day)| alone(row, day, named, today))
            .collect(),
    };
    plan
}

fn alone(row: &Row, day: Day, named: bool, today: NaiveDate) -> Notice {
    let parcel = &row.parcel;
    let parcels = vec![(row.id, parcel.step)];
    if !named {
        let title = match parcel.step {
            Step::Delivered => gettext("A package was delivered"),
            Step::ReadyForPickup => gettext("A package is ready for pickup"),
            _ => gettext("A package is out for delivery"),
        };
        return Notice {
            title,
            body: String::new(),
            parcels,
        };
    }
    let said = match parcel.step {
        Step::Delivered => gettext("Delivered: {title}"),
        Step::ReadyForPickup => gettext("Ready for pickup: {title}"),
        _ => gettext("Out for delivery: {title}"),
    };
    Notice {
        title: fill(&said, &[("title", &title(parcel))]),
        body: body(parcel, day, today),
        parcels,
    }
}

/// "Example Shop · Left near the front door", with the day when the news is
/// not of today.
fn body(parcel: &Parcel, day: Day, today: NaiveDate) -> String {
    // The title of an untitled parcel names the sender already.
    let sender = parcel.title.is_some().then(|| sender(parcel)).flatten();
    let more = match parcel.step {
        Step::OutForDelivery => parcel
            .due
            .filter(|due| due.last == Day::of(today))
            .map(hours),
        _ => parcel.place.clone(),
    };
    let late = day
        .date()
        .filter(|day| *day != today)
        .map(|day| match parcel.step {
            Step::ReadyForPickup => fill(
                &gettext("Ready for pickup {when}"),
                &[("when", &day_words(day, today))],
            ),
            _ => fill(
                &gettext("Delivered {when}"),
                &[("when", &day_words(day, today))],
            ),
        });
    [sender.map(str::to_string), more, late]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One notice for all of `news`, naming what fits.
fn together(news: &[(&Row, Day)], named: bool) -> Notice {
    let count = news.len();
    let values = [("count", count.to_string())];
    let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let all_came = news
        .iter()
        .all(|(row, _)| row.parcel.step == Step::Delivered);
    let title = match all_came {
        true => fill_plural(
            "{count} package was delivered",
            "{count} packages were delivered",
            count,
            &values,
        ),
        false => fill_plural(
            "News about {count} package",
            "News about {count} packages",
            count,
            &values,
        ),
    };
    let body = match named {
        true => news
            .iter()
            .map(|(row, _)| super::title(&row.parcel))
            .collect::<Vec<_>>()
            .join("\n"),
        false => String::new(),
    };
    Notice {
        title,
        body,
        parcels: news
            .iter()
            .map(|(row, _)| (row.id, row.parcel.step))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use mailrs_domain::parcel::{Due, Sighting, Trouble, carrier};

    use super::*;

    const HOUR: i64 = 3_600_000;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 17).unwrap()
    }

    /// `hour` o'clock, `ago` days before today.
    fn at(ago: i64, hour: i64) -> EpochMillis {
        (i64::from(Day::of(today()).0) - ago) * 24 * HOUR + hour * HOUR
    }

    fn day_of(at: EpochMillis) -> Day {
        Day(at.div_euclid(24 * HOUR) as i32)
    }

    fn row(id: i64, step: Step, at: EpochMillis) -> Row {
        Row {
            id,
            parcel: Parcel::new(&Sighting {
                shop: Some("Example Shop".into()),
                title: Some(format!("Lamp {id}")),
                tracking: carrier::proven("1Z999AA10123456784"),
                order: Some("1001".into()),
                step: Some(step),
                ..Sighting::new("shop.example", at)
            }),
            hidden: false,
            told: None,
        }
    }

    /// The plan for a tracker that was turned on ten days ago.
    fn planned(rows: &[Row], wish: Wish) -> Plan {
        plan(rows, Some(at(10, 0)), wish, true, today(), day_of)
    }

    fn titles(plan: &Plan) -> Vec<&str> {
        plan.notices.iter().map(|n| n.title.as_str()).collect()
    }

    #[test]
    fn a_delivery_is_told_once() {
        let mut row = row(1, Step::Delivered, at(0, 11));
        row.parcel.place = Some("Left near the front door".into());
        let plan = planned(std::slice::from_ref(&row), Wish::Delivered);
        assert_eq!(titles(&plan), ["Delivered: Lamp 1"]);
        assert_eq!(
            plan.notices[0].body,
            "Example Shop · Left near the front door"
        );
        assert_eq!(plan.notices[0].parcel(), Some(1));
        assert!(plan.quiet.is_empty());
        row.told = Some(Step::Delivered);
        assert_eq!(planned(&[row], Wish::Delivered), Plan::default());
    }

    #[test]
    fn a_delivery_waits_for_the_number_of_its_parcel() {
        let mut row = row(1, Step::Delivered, at(0, 11));
        let number = row.parcel.tracking.take();
        let waits = planned(std::slice::from_ref(&row), Wish::Delivered);
        assert_eq!(waits, Plan::default(), "it is not on the page either");
        row.parcel.tracking = number;
        assert_eq!(
            titles(&planned(&[row], Wish::Delivered)),
            ["Delivered: Lamp 1"]
        );
    }

    #[test]
    fn steps_before_the_delivery_are_told_only_when_asked_for() {
        let mut out = row(1, Step::OutForDelivery, at(0, 7));
        out.parcel.due = Some(Due {
            first: Day::of(today()),
            last: Day::of(today()),
            from: None,
            by: None,
        });
        let rows = [out, row(2, Step::Shipped, at(0, 8))];
        let asked = planned(&rows, Wish::OutToo);
        assert_eq!(titles(&asked), ["Out for delivery: Lamp 1"]);
        let not = planned(&rows, Wish::Delivered);
        assert!(not.notices.is_empty());
        // Marked, so asking for it later does not bring up this morning's.
        assert_eq!(not.quiet, [(1, Step::OutForDelivery)]);
    }

    #[test]
    fn a_parcel_that_waits_to_be_picked_up_is_told_like_a_delivery() {
        let rows = [row(1, Step::ReadyForPickup, at(0, 9))];
        assert_eq!(
            titles(&planned(&rows, Wish::Delivered)),
            ["Ready for pickup: Lamp 1"]
        );
    }

    #[test]
    fn what_was_known_before_the_tracker_or_by_the_person_is_no_news() {
        let mut mine = row(2, Step::Shipped, at(1, 9));
        mine.parcel.received(at(0, 9));
        let mut sent = row(3, Step::Delivered, at(0, 9));
        sent.parcel.outgoing = true;
        let mut called_off = row(4, Step::OutForDelivery, at(0, 9));
        called_off.parcel.trouble = Some(Trouble::Cancelled);
        let rows = [row(1, Step::Delivered, at(11, 9)), mine, sent, called_off];
        let plan = planned(&rows, Wish::OutToo);
        assert!(plan.notices.is_empty());
        assert_eq!(plan.quiet.len(), 4);
    }

    /// A row marked as told is never told again, so a pass that comes too
    /// early leaves everything as it is.
    #[test]
    fn nothing_is_put_aside_before_the_start_of_the_tracker_is_known() {
        let rows = [row(1, Step::Delivered, at(0, 9))];
        let early = plan(&rows, None, Wish::Delivered, true, today(), day_of);
        assert_eq!(early, Plan::default());
        let later = plan(
            &rows,
            Some(at(0, 8)),
            Wish::Delivered,
            true,
            today(),
            day_of,
        );
        assert_eq!(titles(&later), ["Delivered: Lamp 1"]);
        // Its server says it came half a minute before the first pass.
        let started = Some(at(0, 9) + 30_000);
        let first = plan(&rows, started, Wish::Delivered, true, today(), day_of);
        assert_eq!(titles(&first), ["Delivered: Lamp 1"]);
    }

    #[test]
    fn a_late_mail_says_the_day_and_last_weeks_is_no_news() {
        let late = planned(&[row(1, Step::Delivered, at(1, 18))], Wish::Delivered);
        assert_eq!(late.notices[0].body, "Example Shop · Delivered yesterday");
        let old = planned(&[row(1, Step::Delivered, at(8, 18))], Wish::Delivered);
        assert!(old.notices.is_empty());
        let van = planned(&[row(1, Step::OutForDelivery, at(1, 7))], Wish::OutToo);
        assert!(van.notices.is_empty(), "that van is home");
    }

    #[test]
    fn many_at_once_share_one_notice() {
        let rows: Vec<Row> = (1..=4)
            .map(|id| row(id, Step::Delivered, at(0, 8 + id)))
            .collect();
        assert_eq!(planned(&rows[..3], Wish::Delivered).notices.len(), 3);
        let plan = planned(&rows, Wish::Delivered);
        assert_eq!(titles(&plan), ["4 packages were delivered"]);
        assert_eq!(plan.notices[0].body, "Lamp 1\nLamp 2\nLamp 3\nLamp 4");
        assert_eq!(plan.notices[0].parcel(), None);
        assert_eq!(plan.notices[0].parcels.len(), 4);
        let mut mixed = rows;
        mixed[0] = row(1, Step::ReadyForPickup, at(0, 9));
        assert_eq!(
            titles(&planned(&mixed, Wish::Delivered)),
            ["News about 4 packages"]
        );
    }

    #[test]
    fn a_notice_keeps_quiet_about_what_it_is_when_previews_are_off() {
        let rows = [row(1, Step::Delivered, at(0, 11))];
        let private = plan(
            &rows,
            Some(at(10, 0)),
            Wish::Delivered,
            false,
            today(),
            day_of,
        );
        assert_eq!(titles(&private), ["A package was delivered"]);
        assert!(private.notices[0].body.is_empty());
    }

    #[test]
    fn a_person_who_wants_none_gets_none_and_no_old_news_later() {
        let rows = [row(1, Step::Delivered, at(0, 11))];
        let plan = planned(&rows, Wish::Never);
        assert!(plan.notices.is_empty());
        assert_eq!(plan.quiet, [(1, Step::Delivered)]);
    }
}
