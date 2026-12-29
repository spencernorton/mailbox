//! The Packages page as data: which parcels it lists, under which heading,
//! and the words for where each one is. A `Parcel` is what the mails say;
//! this turns it into the reader's language.

use chrono::{NaiveDate, NaiveTime};
use mailrs_domain::booking::{Clock, Day, HttpsUrl, Step};
use mailrs_domain::parcel::{Carrier, Due, Group, Parcel, Trouble};
use mailrs_domain::translate::{date_locale, fill, fill_plural, gettext};
use mailrs_domain::{AccountId, EpochMillis};
use mailrs_store::parcels::{self as store, Row};

use crate::clock_format::time_text;
use crate::format::{day_month, short_date};

pub mod lookup;
pub mod news;
pub mod notices;

/// How a parcel's news feels, which colours its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Plain,
    /// It came.
    Good,
    /// Something stands in its way, or nobody has heard of it.
    Trouble,
}

/// One of the places a parcel passes, for the line under its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    pub name: String,
    /// The day a mail told of it, "Tue, 15 Dec".
    pub when: String,
    pub passed: bool,
}

/// The mail a parcel was last named in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub account_id: AccountId,
    pub thread_id: String,
}

/// One parcel, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: i64,
    pub group: Group,
    pub title: String,
    /// The shop and the carrier: "Example Shop · UPS".
    pub from: String,
    /// Who brings it, whose logo leads the line.
    pub carrier: Option<Carrier>,
    /// "Arrives tomorrow".
    pub status: String,
    /// What there is to add to the status: "by 21:00".
    pub detail: String,
    pub mood: Mood,
    pub stops: Vec<Stop>,
    /// The carrier's number, or else the shop's.
    pub tracking: Option<String>,
    pub order: Option<String>,
    /// Where to follow it on the web.
    pub page: Option<HttpsUrl>,
    /// The mail, while the store still has one.
    pub mail: Option<Mail>,
    /// The person said it came, so the person may take that back.
    pub by_hand: bool,
}

impl Card {
    pub fn delivered(&self) -> bool {
        self.group == Group::Delivered
    }

    /// The row as a screen reader says it.
    pub fn spoken(&self) -> String {
        [&self.title, &self.status, &self.detail, &self.from]
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Every parcel the page lists, and the mail each was last named in.
pub fn load(conn: &rusqlite::Connection) -> mailrs_store::Result<Vec<(Row, Option<Mail>)>> {
    store::list(conn)?
        .into_iter()
        .map(|row| {
            let mail = store::mail_of(conn, row.id)?.map(|(account_id, thread_id, _)| Mail {
                account_id,
                thread_id,
            });
            Ok((row, mail))
        })
        .collect()
}

/// The page on `today`: its groups in order, what comes first at the top of
/// each, and the newest delivery at the top of the last. `day_of` tells the
/// local day of an instant.
pub fn cards(
    rows: &[(Row, Option<Mail>)],
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> Vec<Card> {
    let mut found: Vec<((Group, i64), Card)> = rows
        .iter()
        .filter_map(|(row, mail)| {
            let parcel = &row.parcel;
            let group = parcel.group(today, &day_of)?;
            let place = match (group, parcel.due) {
                (Group::Delivered, _) => -parcel.reached(Step::Delivered).unwrap_or_default(),
                (Group::Silent, _) => -parcel.said_at,
                (_, Some(due)) => i64::from(due.last.0),
                (_, None) => i64::MAX,
            };
            let card = card(row, mail.clone(), group, today, &day_of);
            Some(((group, place), card))
        })
        .collect();
    found.sort_by_key(|(place, card)| (*place, card.id));
    found.into_iter().map(|(_, card)| card).collect()
}

fn card(
    row: &Row,
    mail: Option<Mail>,
    group: Group,
    today: NaiveDate,
    day_of: &impl Fn(EpochMillis) -> Day,
) -> Card {
    let parcel = &row.parcel;
    let (status, detail, mood) = status(parcel, group, today, day_of);
    // A title that is only the shop's name needs no second mention of it.
    let shop = parcel
        .title
        .is_some()
        .then(|| sender(parcel))
        .flatten()
        .map(str::to_string);
    let carrier = parcel.carrier.as_ref().map(|c| c.name().to_string());
    let mut from: Vec<String> = shop.into_iter().chain(carrier).collect();
    from.dedup();
    Card {
        id: row.id,
        group,
        title: title(parcel),
        from: from.join(" · "),
        carrier: parcel.carrier.clone(),
        status,
        detail,
        mood,
        stops: stops(parcel, today, day_of),
        tracking: parcel.tracking.clone(),
        order: parcel.order.clone(),
        page: parcel.page(),
        mail,
        by_hand: parcel.by_hand,
    }
}

/// Who it comes from: the shop, or else the sender the carrier names.
pub fn sender(parcel: &Parcel) -> Option<&str> {
    parcel.shop.as_deref().or(parcel.shipper.as_deref())
}

/// What a parcel is called: what is in it, or else who it comes from.
pub fn title(parcel: &Parcel) -> String {
    let Some(title) = &parcel.title else {
        return match (sender(parcel), &parcel.carrier) {
            (Some(sender), _) => fill(&gettext("Package from {sender}"), &[("sender", sender)]),
            (None, Some(carrier)) => fill(
                &gettext("{carrier} package"),
                &[("carrier", carrier.name())],
            ),
            (None, None) => gettext("Package"),
        };
    };
    match parcel.count.map_or(0, |count| count.saturating_sub(1)) {
        0 => title.clone(),
        more => fill_plural(
            "{title} and {count} more",
            "{title} and {count} more",
            usize::from(more),
            &[("title", title), ("count", &more.to_string())],
        ),
    }
}

fn clock(at: Clock) -> Option<String> {
    NaiveTime::from_hms_opt(u32::from(at / 60), u32::from(at % 60), 0).map(time_text)
}

/// "by 21:00", or "10:00 to 14:00".
fn hours(due: Due) -> String {
    let (from, by) = (due.from.and_then(clock), due.by.and_then(clock));
    match (from, by) {
        (Some(from), Some(by)) => fill(&gettext("{from} to {to}"), &[("from", &from), ("to", &by)]),
        (None, Some(by)) => fill(&gettext("by {time}"), &[("time", &by)]),
        (Some(from), None) => fill(&gettext("from {time}"), &[("time", &from)]),
        (None, None) => String::new(),
    }
}

/// A day inside a sentence: "today", "tomorrow", "yesterday", the weekday
/// within the coming week, else "Mon, 4 Jan".
pub fn day_words(day: NaiveDate, today: NaiveDate) -> String {
    match (day - today).num_days() {
        0 => gettext("today"),
        1 => gettext("tomorrow"),
        -1 => gettext("yesterday"),
        2..=6 => day.format_localized("%A", date_locale()).to_string(),
        _ => short_date(day, today),
    }
}

/// "Arrives tomorrow", "Arrives 9 Jan to 12 Jan", or "Was due yesterday".
fn due_words(due: Due, today: NaiveDate) -> Option<String> {
    let (first, last) = (due.first.date()?, due.last.date()?);
    Some(if last < today {
        fill(
            &gettext("Was due {when}"),
            &[("when", &day_words(last, today))],
        )
    } else if first < last {
        // Without the weekdays, which only make a run of days longer.
        let (from, to) = (day_month(first, today), day_month(last, today));
        let when = fill(&gettext("{from} to {to}"), &[("from", &from), ("to", &to)]);
        fill(&gettext("Arrives {when}"), &[("when", &when)])
    } else {
        fill(
            &gettext("Arrives {when}"),
            &[("when", &day_words(last, today))],
        )
    })
}

/// Where the parcel is, what there is to add to that, and how it feels.
fn status(
    parcel: &Parcel,
    group: Group,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> (String, String, Mood) {
    let day = |at: EpochMillis| day_of(at).date();
    let on = |said: String, day: Option<NaiveDate>| match day {
        Some(day) => fill(&said, &[("when", &day_words(day, today))]),
        None => String::new(),
    };
    let due = parcel.due.and_then(|due| due_words(due, today));
    let late = parcel.due.is_some_and(|due| due.last < Day::of(today));
    let time = match late {
        true => String::new(),
        false => parcel.due.map(hours).unwrap_or_default(),
    };
    if group == Group::Delivered {
        let came = parcel.reached(Step::Delivered).and_then(day);
        let detail = match parcel.by_hand {
            true => gettext("You marked it"),
            false => parcel.place.clone().unwrap_or_default(),
        };
        return (on(gettext("Delivered {when}"), came), detail, Mood::Good);
    }
    if group == Group::Silent {
        let left = parcel.reached(parcel.step).and_then(day);
        let status = match (parcel.step, due) {
            (Step::OutForDelivery, _) => on(gettext("Out for delivery {when}"), left),
            (Step::ReadyForPickup, _) => on(gettext("Ready for pickup {when}"), left),
            (_, Some(due)) => due,
            (Step::Ordered, None) => on(gettext("Ordered {when}"), left),
            (_, None) => on(gettext("Shipped {when}"), left),
        };
        return (status, String::new(), Mood::Plain);
    }
    match parcel.trouble {
        Some(Trouble::Delayed) => {
            let detail = due.unwrap_or_else(|| gettext("No new date yet"));
            return (gettext("Delayed"), detail, Mood::Trouble);
        }
        Some(Trouble::Attempted) => {
            let detail = due.filter(|_| !late).unwrap_or_default();
            return (gettext("Delivery attempted"), detail, Mood::Trouble);
        }
        Some(Trouble::Returned) => {
            return (
                gettext("Going back to the sender"),
                String::new(),
                Mood::Trouble,
            );
        }
        Some(Trouble::Cancelled) | None => {}
    }
    match (parcel.step, due) {
        (Step::OutForDelivery, _) => (gettext("Out for delivery"), time, Mood::Plain),
        (Step::ReadyForPickup, _) => (
            gettext("Ready for pickup"),
            parcel.place.clone().unwrap_or_default(),
            Mood::Plain,
        ),
        (Step::Ordered, Some(due)) => (due, gettext("Not shipped yet"), Mood::Plain),
        (_, Some(due)) => (due, time, Mood::Plain),
        (Step::Ordered, None) => (gettext("Ordered"), gettext("Not shipped yet"), Mood::Plain),
        (_, None) => (gettext("On its way"), String::new(), Mood::Plain),
    }
}

/// The name of a step, as the booking card in a mail says it.
pub fn step_name(step: Step) -> String {
    match step {
        Step::Ordered => gettext("Ordered"),
        Step::Shipped => gettext("Shipped"),
        Step::OutForDelivery => gettext("Out for delivery"),
        Step::ReadyForPickup => gettext("Ready for pickup"),
        Step::Delivered => gettext("Delivered"),
    }
}

/// The four places a parcel passes. One that waits to be picked up is not
/// out for delivery, so that place takes its name.
fn stops(parcel: &Parcel, today: NaiveDate, day_of: impl Fn(EpochMillis) -> Day) -> Vec<Stop> {
    let third = match parcel.reached(Step::ReadyForPickup) {
        Some(_) => Step::ReadyForPickup,
        None => Step::OutForDelivery,
    };
    [Step::Ordered, Step::Shipped, third, Step::Delivered]
        .into_iter()
        // A van that did not make it leaves its day behind, but the parcel
        // is not there any more.
        .map(|step| (step, step <= parcel.step))
        .map(|(step, passed)| Stop {
            name: step_name(step),
            when: parcel
                .reached(step)
                .filter(|_| passed)
                .and_then(|at| day_of(at).date())
                .map(|day| match day == today {
                    true => gettext("Today"),
                    false => short_date(day, today),
                })
                .unwrap_or_default(),
            passed,
        })
        .collect()
}

/// The heading of a group.
pub fn heading(group: Group) -> String {
    match group {
        Group::Today => gettext("Today"),
        Group::Coming => gettext("On the Way"),
        Group::Silent => gettext("No Delivery Notice"),
        Group::Delivered => gettext("Delivered"),
    }
}

/// What a heading needs to have explained.
pub fn heading_note(group: Group) -> Option<String> {
    match group {
        Group::Silent => Some(gettext("They were due, but no mail said that they came")),
        Group::Delivered => Some(gettext("Removed from the list after two weeks")),
        Group::Today | Group::Coming => None,
    }
}

/// The line under the page's title: "2 today · 3 on the way".
pub fn summary(cards: &[Card]) -> String {
    let count = |group| cards.iter().filter(|card| card.group == group).count();
    let (today, coming) = (count(Group::Today), count(Group::Coming));
    let mut parts = Vec::new();
    if today > 0 {
        parts.push(fill_plural(
            "{count} today",
            "{count} today",
            today,
            &[("count", &today.to_string())],
        ));
    }
    if coming > 0 {
        parts.push(fill_plural(
            "{count} on the way",
            "{count} on the way",
            coming,
            &[("count", &coming.to_string())],
        ));
    }
    match parts.is_empty() {
        true => gettext("Nothing on the way"),
        false => parts.join(" · "),
    }
}

#[cfg(test)]
mod tests {
    use mailrs_domain::parcel::{Sighting, Tracking};

    use super::*;

    fn date(month: u32, day: u32) -> NaiveDate {
        let year = if month == 1 { 2027 } else { 2026 };
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    /// Thursday.
    fn today() -> NaiveDate {
        date(12, 17)
    }

    const HOUR: i64 = 3_600_000;

    fn noon(day: NaiveDate) -> EpochMillis {
        i64::from(Day::of(day).0) * 24 * HOUR + 12 * HOUR
    }

    fn day_of(at: EpochMillis) -> Day {
        Day(at.div_euclid(24 * HOUR) as i32)
    }

    fn due(first: NaiveDate, last: NaiveDate) -> Option<Due> {
        Some(Due {
            first: Day::of(first),
            last: Day::of(last),
            from: None,
            by: Some(21 * 60),
        })
    }

    /// What the shop said about the parcel on `day`.
    fn mail(step: Step, day: NaiveDate) -> Sighting {
        Sighting {
            shop: Some("Example Shop".into()),
            title: Some("Desk lamp".into()),
            tracking: Some(Tracking {
                number: "1Z999AA10123456784".into(),
                carrier: Some(Carrier::Ups),
            }),
            step: Some(step),
            ..Sighting::new("shop.example", noon(day))
        }
    }

    fn row(id: i64, seen: &Sighting) -> (Row, Option<Mail>) {
        let row = Row {
            id,
            parcel: Parcel::new(seen),
            hidden: false,
            told: None,
        };
        (row, None)
    }

    /// The one card of a parcel, on the 24-hour clock.
    fn one(seen: &Sighting) -> Card {
        crate::clock_format::set_preference(Some(
            mailrs_domain::calendar::clock::ClockFormat::Hour24,
        ));
        let mut cards = cards(&[row(1, seen)], today(), day_of);
        assert_eq!(cards.len(), 1);
        cards.remove(0)
    }

    fn says(seen: &Sighting) -> (String, String) {
        let card = one(seen);
        (card.status, card.detail)
    }

    fn pair(status: &str, detail: &str) -> (String, String) {
        (status.into(), detail.into())
    }

    #[test]
    fn a_parcel_says_when_it_comes() {
        let shipped = |due| Sighting {
            due,
            ..mail(Step::Shipped, date(12, 16))
        };
        let on = |day| shipped(due(day, day));
        assert_eq!(says(&on(today())), pair("Arrives today", "by 21:00"));
        assert_eq!(
            says(&on(date(12, 18))),
            pair("Arrives tomorrow", "by 21:00")
        );
        assert_eq!(says(&on(date(12, 21))), pair("Arrives Monday", "by 21:00"));
        assert_eq!(
            says(&on(date(1, 4))),
            pair("Arrives Mon, 4 Jan 2027", "by 21:00")
        );
        assert_eq!(says(&on(date(12, 16))), pair("Was due yesterday", ""));
        assert_eq!(says(&shipped(None)), pair("On its way", ""));
        let mut run = shipped(due(date(12, 19), date(12, 22)));
        run.due.as_mut().unwrap().by = None;
        assert_eq!(says(&run), pair("Arrives 19 Dec to 22 Dec", ""));
    }

    #[test]
    fn a_window_of_hours_is_said_whole() {
        let mut out = mail(Step::OutForDelivery, today());
        out.due = due(today(), today());
        out.due.as_mut().unwrap().from = Some(10 * 60);
        assert_eq!(says(&out), pair("Out for delivery", "10:00 to 21:00"));
    }

    #[test]
    fn an_order_that_has_not_left_says_so() {
        let ordered = mail(Step::Ordered, date(12, 16));
        assert_eq!(says(&ordered), pair("Ordered", "Not shipped yet"));
        let promised = Sighting {
            due: due(date(12, 18), date(12, 18)),
            ..ordered
        };
        assert_eq!(says(&promised), pair("Arrives tomorrow", "Not shipped yet"));
    }

    #[test]
    fn a_delivery_says_the_day_and_where_it_was_left() {
        let mut came = mail(Step::Delivered, date(12, 16));
        came.place = Some("Left near the front door".into());
        let card = one(&came);
        assert_eq!(card.status, "Delivered yesterday");
        assert_eq!(card.detail, "Left near the front door");
        assert_eq!(card.mood, Mood::Good);
        assert!(card.stops.iter().all(|stop| stop.passed));
        assert!(!card.by_hand);
    }

    #[test]
    fn trouble_comes_before_the_day() {
        let trouble = |trouble, due| Sighting {
            trouble: Some(trouble),
            step: Some(Step::Shipped),
            due,
            ..mail(Step::Shipped, today())
        };
        let delayed = trouble(Trouble::Delayed, None);
        assert_eq!(says(&delayed), pair("Delayed", "No new date yet"));
        assert_eq!(one(&delayed).mood, Mood::Trouble);
        let new_day = trouble(Trouble::Delayed, due(date(12, 18), date(12, 18)));
        assert_eq!(says(&new_day), pair("Delayed", "Arrives tomorrow"));
        assert_eq!(
            says(&trouble(Trouble::Attempted, None)),
            pair("Delivery attempted", "")
        );
        assert_eq!(
            says(&trouble(Trouble::Returned, None)),
            pair("Going back to the sender", "")
        );
    }

    #[test]
    fn a_parcel_nobody_reported_says_what_was_last_heard() {
        let mut quiet = mail(Step::Shipped, date(12, 8));
        quiet.due = due(date(12, 10), date(12, 10));
        let card = one(&quiet);
        assert_eq!(card.group, Group::Silent);
        assert_eq!(card.status, "Was due Thu, 10 Dec");
        let van = mail(Step::OutForDelivery, date(12, 16));
        assert_eq!(says(&van), pair("Out for delivery yesterday", ""));
        assert!(heading_note(Group::Silent).is_some());
    }

    #[test]
    fn a_parcel_is_called_by_what_is_in_it() {
        let mut seen = mail(Step::Shipped, today());
        assert_eq!(one(&seen).title, "Desk lamp");
        assert_eq!(one(&seen).from, "Example Shop · UPS");
        assert_eq!(one(&seen).carrier, Some(Carrier::Ups));
        seen.count = Some(1);
        assert_eq!(one(&seen).title, "Desk lamp");
        seen.count = Some(3);
        assert_eq!(one(&seen).title, "Desk lamp and 2 more");
        seen.title = None;
        assert_eq!(one(&seen).title, "Package from Example Shop");
        assert_eq!(one(&seen).from, "UPS", "the title has the shop already");
        seen.shop = None;
        seen.shipper = Some("Linden Books".into());
        assert_eq!(one(&seen).title, "Package from Linden Books");
        seen.shipper = None;
        assert_eq!(one(&seen).title, "UPS package");
    }

    #[test]
    fn a_shop_that_brings_its_own_parcels_is_named_once() {
        let seen = Sighting {
            tracking: Some(Tracking {
                number: "EX0000000012".into(),
                carrier: Some(Carrier::Other("Example Shop".into())),
            }),
            ..mail(Step::Shipped, today())
        };
        assert_eq!(one(&seen).from, "Example Shop");
    }

    #[test]
    fn a_pickup_takes_the_place_of_the_van() {
        let names = |seen: &Sighting| -> Vec<String> {
            one(seen).stops.into_iter().map(|stop| stop.name).collect()
        };
        assert_eq!(
            names(&mail(Step::Shipped, today())),
            ["Ordered", "Shipped", "Out for delivery", "Delivered"]
        );
        let ready = mail(Step::ReadyForPickup, today());
        assert_eq!(
            names(&ready),
            ["Ordered", "Shipped", "Ready for pickup", "Delivered"]
        );
        let stops = one(&ready).stops;
        assert_eq!(stops[2].when, "Today");
        assert!(stops[2].passed && !stops[3].passed);
    }

    #[test]
    fn a_van_that_did_not_make_it_leaves_no_day() {
        let (mut parcel_row, mail_row) = row(1, &mail(Step::OutForDelivery, date(12, 16)));
        parcel_row.parcel.take(&Sighting {
            trouble: Some(Trouble::Attempted),
            ..mail(Step::Shipped, today())
        });
        let cards = cards(&[(parcel_row, mail_row)], today(), day_of);
        let van = &cards[0].stops[2];
        assert_eq!(van.name, "Out for delivery");
        assert!(!van.passed);
        assert_eq!(van.when, "");
    }

    #[test]
    fn the_page_puts_what_comes_first_at_the_top() {
        let shipped = |id, day| {
            let seen = Sighting {
                due: due(day, day),
                ..mail(Step::Shipped, date(12, 16))
            };
            row(id, &seen)
        };
        let rows = [
            row(1, &mail(Step::Delivered, date(12, 14))),
            row(2, &mail(Step::Delivered, date(12, 16))),
            row(3, &mail(Step::Shipped, date(12, 16))),
            shipped(4, date(12, 22)),
            shipped(5, date(12, 18)),
            shipped(6, today()),
        ];
        let cards = cards(&rows, today(), day_of);
        let order: Vec<i64> = cards.iter().map(|card| card.id).collect();
        assert_eq!(order, [6, 5, 4, 3, 2, 1]);
        assert_eq!(summary(&cards), "1 today · 3 on the way");
        assert_eq!(summary(&cards[4..]), "Nothing on the way");
    }

    #[test]
    fn a_screen_reader_hears_the_name_first() {
        let mut out = mail(Step::OutForDelivery, today());
        out.due = due(today(), today());
        assert_eq!(
            one(&out).spoken(),
            "Desk lamp, Out for delivery, by 21:00, Example Shop · UPS"
        );
    }
}
