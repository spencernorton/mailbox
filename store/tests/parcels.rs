mod common;

use common::{db, meta, store};
use mailrs_domain::Address;
use mailrs_domain::booking::{Day, HttpsUrl, Step};
use mailrs_domain::parcel::{Carrier, Due, Group, Notices, Sighting, Trouble, carrier};
use mailrs_store::accounts;
use mailrs_store::parcels::{self, Look};
use rusqlite::Connection;

const DAY: i64 = 24 * 60 * 60 * 1000;
const UPS: &str = "1Z999AA10123456784";
const USPS: &str = "9400100000000000000006";

/// A mail of the shop about its order 1001.
fn shop(step: Step, at: i64) -> Sighting {
    Sighting {
        order: Some("1001".into()),
        shop: Some("Example Shop".into()),
        step: Some(step),
        ..Sighting::new("shop.example", at)
    }
}

fn numbered(number: &str, step: Step, at: i64) -> Sighting {
    Sighting {
        tracking: carrier::proven(number),
        ..shop(step, at)
    }
}

/// A mail of a carrier, which knows the number and no order.
fn carrier(number: &str, step: Step, at: i64) -> Sighting {
    Sighting {
        tracking: carrier::proven(number),
        step: Some(step),
        ..Sighting::new("carrier.example", at)
    }
}

/// The day of an instant, for a person in Greenwich.
fn day_of(at: i64) -> Day {
    Day(at.div_euclid(DAY) as i32)
}

fn prune(conn: &Connection, now: i64) {
    let today = day_of(now).date().unwrap();
    parcels::prune(conn, now, today, day_of).unwrap();
}

fn steps(conn: &Connection) -> Vec<(Option<String>, Step)> {
    let mut rows = parcels::list(conn).unwrap();
    rows.sort_by_key(|row| row.id);
    rows.into_iter()
        .map(|row| (row.parcel.tracking, row.parcel.step))
        .collect()
}

#[test]
fn mails_of_the_shop_and_the_carrier_are_one_parcel() {
    let (conn, account) = db();
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let first = file("m1", shop(Step::Ordered, 10));
    assert_eq!(file("m2", numbered(UPS, Step::Shipped, 20)), first);
    assert_eq!(file("m3", carrier(UPS, Step::OutForDelivery, 30)), first);
    assert_eq!(file("m4", shop(Step::Delivered, 40)), first);
    let rows = parcels::list(&conn).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].parcel.step, Step::Delivered);
    assert_eq!(rows[0].parcel.shop.as_deref(), Some("Example Shop"));
    assert_eq!(rows[0].parcel.steps.len(), 4);
    assert_eq!(parcels::of_message(&conn, account, "m3").unwrap(), first);
}

#[test]
fn the_carrier_may_write_first() {
    let (conn, account) = db();
    parcels::file(&conn, account, "m1", &[shop(Step::Ordered, 10)]).unwrap();
    parcels::file(&conn, account, "m2", &[carrier(UPS, Step::Shipped, 20)]).unwrap();
    assert_eq!(steps(&conn).len(), 2, "nothing says they are one yet");
    let filed = parcels::file(&conn, account, "m3", &[numbered(UPS, Step::Shipped, 30)]).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(steps(&conn), [(Some(UPS.into()), Step::Shipped)]);
    for mail in ["m1", "m2", "m3"] {
        assert_eq!(parcels::of_message(&conn, account, mail).unwrap(), filed);
    }
}

#[test]
fn every_box_of_an_order_is_a_parcel_of_its_own() {
    let (conn, account) = db();
    parcels::file(&conn, account, "m1", &[shop(Step::Ordered, 10)]).unwrap();
    let boxes = [
        numbered(UPS, Step::Shipped, 20),
        numbered(USPS, Step::Shipped, 20),
    ];
    assert_eq!(
        parcels::file(&conn, account, "m2", &boxes).unwrap().len(),
        2
    );
    parcels::file(
        &conn,
        account,
        "m3",
        &[numbered(USPS, Step::OutForDelivery, 30)],
    )
    .unwrap();
    // A mail that names the order alone means the box that is nearest.
    parcels::file(&conn, account, "m4", &[shop(Step::Delivered, 40)]).unwrap();
    assert_eq!(
        steps(&conn),
        [
            (Some(UPS.into()), Step::Shipped),
            (Some(USPS.into()), Step::Delivered)
        ]
    );
    parcels::file(&conn, account, "m5", &[shop(Step::Delivered, 50)]).unwrap();
    assert!(
        steps(&conn)
            .iter()
            .all(|(_, step)| *step == Step::Delivered)
    );
}

/// `seen`, due on day `day` and brought by USPS.
fn due(day: i32, seen: Sighting) -> Sighting {
    Sighting {
        carrier: Some(Carrier::Usps),
        due: Some(Due {
            first: Day(day),
            last: Day(day),
            from: None,
            by: None,
        }),
        ..seen
    }
}

#[test]
fn a_shop_without_numbers_is_joined_to_the_only_parcel_of_that_day() {
    let (conn, account) = db();
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let ebay = file("m1", due(14, shop(Step::Shipped, 10)));
    file("m2", due(15, carrier(UPS, Step::Shipped, 15)));
    assert_eq!(steps(&conn).len(), 2, "another day");
    assert_eq!(file("m3", due(14, carrier(USPS, Step::Shipped, 20))), ebay);
    file("m4", shop(Step::Delivered, 30));
    assert_eq!(
        steps(&conn),
        [
            (Some(USPS.into()), Step::Delivered),
            (Some(UPS.into()), Step::Shipped)
        ]
    );
    // From now on the number alone finds it.
    assert_eq!(file("m5", carrier(USPS, Step::Shipped, 40)), ebay);
}

#[test]
fn two_parcels_of_one_day_are_never_guessed_at() {
    let (conn, account) = db();
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let other = "9200100000000000000015";
    file("m1", due(14, carrier(USPS, Step::Shipped, 10)));
    file("m2", due(14, carrier(other, Step::Shipped, 11)));
    file("m3", due(14, shop(Step::Shipped, 20)));
    assert_eq!(steps(&conn).len(), 3);

    let (conn, account) = db();
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    file("m1", due(14, shop(Step::Shipped, 10)));
    let second = Sighting {
        order: Some("1002".into()),
        ..shop(Step::Shipped, 11)
    };
    file("m2", due(14, second));
    file("m3", due(14, carrier(USPS, Step::Shipped, 20)));
    assert_eq!(steps(&conn).len(), 3);
}

#[test]
fn one_nobody_waits_for_takes_no_other_with_it() {
    for called_off in [false, true] {
        let (conn, account) = db();
        let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap()[0];
        let ebay = file("m1", due(14, shop(Step::Shipped, 10)));
        if called_off {
            let off = Sighting {
                step: None,
                trouble: Some(Trouble::Cancelled),
                ..shop(Step::Shipped, 15)
            };
            assert_eq!(file("off", off), ebay);
        } else {
            parcels::set_hidden(&conn, ebay, true).unwrap();
        }
        let usps = file("m2", due(14, carrier(USPS, Step::Shipped, 20)));
        assert_ne!(usps, ebay);
        // Nor when the mail that comes next is about the one put away.
        file("m3", due(14, shop(Step::Shipped, 12)));
        let row = parcels::get(&conn, usps).unwrap().unwrap();
        assert!(!row.hidden && row.parcel.trouble.is_none(), "{row:?}");
        assert!(row.parcel.shop.is_none());
    }
}

#[test]
fn a_parcel_on_the_page_stays_there_when_it_turns_out_to_be_a_hidden_one() {
    let (conn, account) = db();
    let order = parcels::file(&conn, account, "m1", &[shop(Step::Ordered, 10)]).unwrap()[0];
    parcels::set_hidden(&conn, order, true).unwrap();
    parcels::file(&conn, account, "m2", &[carrier(UPS, Step::Shipped, 20)]).unwrap();
    let filed = parcels::file(&conn, account, "m3", &[numbered(UPS, Step::Shipped, 30)]).unwrap();
    assert_eq!(filed, [order]);
    assert_eq!(steps(&conn), [(Some(UPS.into()), Step::Shipped)]);
}

/// The page never showed the shop's half, which has no number, so it has no
/// say in whether the parcel is on it.
#[test]
fn a_parcel_taken_off_the_page_stays_off_it_when_its_order_turns_up() {
    for tracked_first in [true, false] {
        let (conn, account) = db();
        let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap()[0];
        let tracked = |id| file(id, carrier(UPS, Step::Shipped, 10));
        let order = |id| file(id, shop(Step::Shipped, 20));
        let ups = if tracked_first {
            let ups = tracked("m1");
            order("m2");
            ups
        } else {
            order("m1");
            tracked("m2")
        };
        parcels::set_hidden(&conn, ups, true).unwrap();
        let one = file("m3", numbered(UPS, Step::OutForDelivery, 30));
        assert!(steps(&conn).is_empty(), "tracked first: {tracked_first}");
        let row = parcels::get(&conn, one).unwrap().unwrap();
        assert_eq!(row.parcel.step, Step::OutForDelivery);
        assert_eq!(
            parcels::rows_of_message(&conn, account, "m1").unwrap(),
            [row]
        );
    }
}

#[test]
fn an_order_number_joins_the_mail_of_one_shop_only() {
    let (conn, account) = db();
    let long = |sender: &str, step, at| Sighting {
        order: Some("111-0000000-0000001".into()),
        sender: sender.into(),
        ..shop(step, at)
    };
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let first = file("m1", long("shop.example", Step::Shipped, 10));
    assert_ne!(
        file("m2", long("other.example", Step::Delivered, 20)),
        first
    );
    assert_eq!(
        file("m3", long("shop.example", Step::OutForDelivery, 30)),
        first
    );
    assert_eq!(steps(&conn).len(), 2);
}

#[test]
fn a_mail_read_twice_changes_nothing() {
    let (conn, account) = db();
    let seen = [numbered(UPS, Step::Shipped, 20)];
    parcels::file(&conn, account, "m1", &seen).unwrap();
    let once = parcels::list(&conn).unwrap();
    parcels::file(&conn, account, "m1", &seen).unwrap();
    assert_eq!(parcels::list(&conn).unwrap(), once);
}

#[test]
fn a_parcel_outlives_its_mail_and_goes_with_its_last_account() {
    let (conn, home) = db();
    let work = accounts::insert_account(&conn, "work@example.com", 0).unwrap();
    store(&conn, &[meta(home, "m1", "t1", 10, &["INBOX"])]);
    parcels::file(&conn, home, "m1", &[numbered(UPS, Step::Shipped, 10)]).unwrap();
    parcels::file(&conn, work, "m2", &[carrier(UPS, Step::OutForDelivery, 20)]).unwrap();
    parcels::file(&conn, home, "m3", &[carrier(USPS, Step::Shipped, 30)]).unwrap();
    let id = parcels::of_message(&conn, home, "m1").unwrap()[0];
    assert_eq!(
        parcels::mail_of(&conn, id).unwrap(),
        Some((home, "t1".into(), "m1".into())),
        "the newest that is still there"
    );
    conn.execute("DELETE FROM messages", []).unwrap();
    assert_eq!(parcels::mail_of(&conn, id).unwrap(), None);
    assert_eq!(steps(&conn).len(), 2);

    accounts::delete_account(&conn, home).unwrap();
    assert_eq!(steps(&conn), [(Some(UPS.into()), Step::OutForDelivery)]);
    accounts::delete_account(&conn, work).unwrap();
    assert!(steps(&conn).is_empty());
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM parcel_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn a_parcel_taken_off_the_page_stays_off() {
    let (conn, account) = db();
    let id = parcels::file(&conn, account, "m1", &[numbered(UPS, Step::Shipped, 10)]).unwrap()[0];
    parcels::set_hidden(&conn, id, true).unwrap();
    parcels::file(&conn, account, "m2", &[carrier(UPS, Step::Delivered, 20)]).unwrap();
    assert!(parcels::list(&conn).unwrap().is_empty());
    parcels::set_hidden(&conn, id, false).unwrap();
    assert_eq!(steps(&conn), [(Some(UPS.into()), Step::Delivered)]);
}

#[test]
fn the_person_can_say_it_came_and_take_that_back() {
    let (conn, account) = db();
    let id = parcels::file(&conn, account, "m1", &[numbered(UPS, Step::Shipped, 10)]).unwrap()[0];
    parcels::set_received(&conn, id, true, 90).unwrap();
    assert_eq!(steps(&conn)[0].1, Step::Delivered);
    parcels::set_received(&conn, id, false, 95).unwrap();
    assert_eq!(steps(&conn)[0].1, Step::Shipped);
}

#[test]
fn what_was_told_never_goes_back_and_survives_a_merge() {
    let (conn, account) = db();
    let placed = parcels::file(&conn, account, "m1", &[shop(Step::Ordered, 10)]).unwrap()[0];
    let known =
        parcels::file(&conn, account, "m2", &[carrier(UPS, Step::Delivered, 20)]).unwrap()[0];
    let of = |id| parcels::get(&conn, id).unwrap().unwrap().told;
    parcels::told(&conn, known, Step::Delivered).unwrap();
    parcels::told(&conn, known, Step::OutForDelivery).unwrap();
    assert_eq!(of(known), Some(Step::Delivered));
    parcels::file(&conn, account, "m3", &[numbered(UPS, Step::Delivered, 30)]).unwrap();
    assert_eq!(of(placed), Some(Step::Delivered));
}

#[test]
fn a_delay_is_kept_with_the_parcel() {
    let (conn, account) = db();
    parcels::file(&conn, account, "m1", &[numbered(UPS, Step::Shipped, 10)]).unwrap();
    let late = Sighting {
        step: None,
        trouble: Some(Trouble::Delayed),
        ..carrier(UPS, Step::Shipped, 20)
    };
    parcels::file(&conn, account, "m2", &[late]).unwrap();
    let row = &parcels::list(&conn).unwrap()[0];
    assert_eq!(row.parcel.trouble, Some(Trouble::Delayed));
    assert_eq!(row.parcel.step, Step::Shipped);
}

#[test]
fn mail_in_the_trash_is_read_and_junk_and_sent_mail_are_not() {
    let (conn, account) = db();
    store(
        &conn,
        &[
            meta(account, "old", "t0", 5, &["INBOX"]),
            meta(account, "in", "t1", 100, &["INBOX"]),
            meta(account, "gone", "t2", 110, &["TRASH"]),
            meta(account, "junk", "t3", 120, &["SPAM"]),
            meta(account, "mine", "t4", 130, &["SENT"]),
        ],
    );
    let waiting = || -> Vec<String> {
        parcels::candidates(&conn, account, 50, 10)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    assert_eq!(waiting(), ["gone", "in"]);
    parcels::record(&conn, account, "gone", "none", 0, 200).unwrap();
    parcels::record(&conn, account, "in", "retry", 1, 200).unwrap();
    assert_eq!(waiting(), ["in"], "a failed read is tried again");
    assert_eq!(
        parcels::candidates(&conn, account, 50, 10).unwrap()[0].tries,
        1
    );
    assert_eq!(
        parcels::outcome(&conn, account, "gone").unwrap(),
        Some(("none".into(), 0))
    );
}

#[test]
fn the_tracker_remembers_when_it_was_turned_on() {
    let (conn, _) = db();
    assert_eq!(parcels::since(&conn).unwrap(), None);
    parcels::set_since(&conn, Some(100)).unwrap();
    parcels::set_since(&conn, Some(200)).unwrap();
    assert_eq!(parcels::since(&conn).unwrap(), Some(100));
    parcels::set_since(&conn, None).unwrap();
    parcels::set_since(&conn, Some(400)).unwrap();
    assert_eq!(parcels::since(&conn).unwrap(), Some(400));
}

/// A mail of USPS itself.
fn from_usps(step: Step, at: i64) -> Sighting {
    Sighting {
        sender: "usps.com".into(),
        ..carrier(USPS, step, at)
    }
}

#[test]
fn a_carrier_that_reports_a_delivery_is_known_to_do_so() {
    let (conn, account) = db();
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let last = |carrier| parcels::notices(&conn, &carrier).unwrap().last;
    file("m1", from_usps(Step::OutForDelivery, 10));
    file("m2", numbered(USPS, Step::Delivered, 20));
    assert_eq!(last(Carrier::Usps), None, "the shop said it, not USPS");
    file("m3", from_usps(Step::Delivered, 30));
    assert_eq!(last(Carrier::Usps), Some(30));
    assert_eq!(last(Carrier::Ups), None);
    // An older mail read after it is no newer one.
    file("m4", from_usps(Step::Delivered, 25));
    assert_eq!(last(Carrier::Usps), Some(30));
}

#[test]
fn a_report_goes_with_its_parcel() {
    let (conn, account) = db();
    let last = || parcels::notices(&conn, &Carrier::Usps).unwrap().last;
    let other = accounts::insert_account(&conn, "dana@example.net", 0).unwrap();
    parcels::file(&conn, other, "m1", &[from_usps(Step::Delivered, 30)]).unwrap();
    assert_eq!(last(), Some(30));
    // The person can take the parcel off the page.
    let id = parcels::list(&conn).unwrap()[0].id;
    parcels::set_hidden(&conn, id, true).unwrap();
    assert_eq!(last(), Some(30));
    // Nothing is left of the account it came to.
    accounts::delete_account(&conn, other).unwrap();
    assert_eq!(last(), None);

    // One the person sent says nothing of what comes to them, also when
    // the mail about its label is read last.
    let of_sent = |step, at, outgoing| Sighting {
        outgoing,
        tracking: carrier::proven("9400100000000000000013"),
        ..from_usps(step, at)
    };
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    file("m2", of_sent(Step::Delivered, 40, false));
    assert_eq!(last(), Some(40));
    file("m3", of_sent(Step::Shipped, 20, true));
    assert_eq!(last(), None);
}

#[test]
fn turning_the_mails_on_brings_a_declined_offer_back() {
    let (conn, account) = db();
    let known = || parcels::notices(&conn, &Carrier::Usps).unwrap();
    assert_eq!(known(), Notices::default());
    parcels::decline_notices(&conn, &Carrier::Usps, true).unwrap();
    assert!(known().declined);
    parcels::asked_for_notices(&conn, &Carrier::Usps, 50).unwrap();
    let asked = Notices {
        asked: Some(50),
        ..Notices::default()
    };
    assert_eq!(known(), asked);
    // The first mail that comes leaves the rest as it was.
    parcels::file(&conn, account, "m1", &[from_usps(Step::Delivered, 60)]).unwrap();
    let both = Notices {
        last: Some(60),
        ..asked
    };
    assert_eq!(known(), both);
    parcels::decline_notices(&conn, &Carrier::Usps, true).unwrap();
    parcels::decline_notices(&conn, &Carrier::Usps, false).unwrap();
    assert_eq!(known(), both);
}

#[test]
fn the_address_a_carrier_writes_to_is_that_of_its_newest_mail() {
    let (conn, account) = db();
    let other = accounts::insert_account(&conn, "dana@example.net", 0).unwrap();
    let mail = |account, id: &str, from: &str, to: &[&str], at| {
        let mut mail = meta(account, id, id, at, &["INBOX"]);
        mail.from.as_mut().unwrap().email = from.into();
        mail.to = to
            .iter()
            .map(|to| Address {
                name: None,
                email: (*to).into(),
            })
            .collect();
        store(&conn, &[mail]);
    };
    let file = |account, id: &str, at| {
        parcels::file(&conn, account, id, &[from_usps(Step::Shipped, at)]).unwrap();
    };
    let written_to = || parcels::written_to(&conn, &Carrier::Usps).unwrap();
    assert_eq!(written_to(), None);
    let usps = Carrier::Usps.domain().unwrap();
    let (usps, tracking) = (format!("news@{usps}"), format!("news@tracking.{usps}"));
    mail(account, "m1", &usps, &["old@example.com"], 10);
    assert_eq!(written_to(), None, "about no parcel");
    file(account, "m1", 10);
    assert_eq!(written_to().as_deref(), Some("old@example.com"));
    // One that says less counts as written to the account that has it.
    mail(other, "m2", &tracking, &[], 20);
    file(other, "m2", 20);
    for (id, from, at) in [
        ("m3", "orders@shop.example", 30),
        ("m4", "news@usps.com.example", 40),
    ] {
        mail(account, id, from, &["me@example.com"], at);
        file(account, id, at);
    }
    assert_eq!(written_to().as_deref(), Some("dana@example.net"));
    // Nor does the one count that a parcel is sent from.
    mail(account, "m5", &usps, &["shop@example.com"], 50);
    let label = Sighting {
        outgoing: true,
        tracking: carrier::proven("9400100000000000000013"),
        ..from_usps(Step::Shipped, 50)
    };
    parcels::file(&conn, account, "m5", &[label]).unwrap();
    assert_eq!(written_to().as_deref(), Some("dana@example.net"));
    accounts::delete_account(&conn, other).unwrap();
    assert_eq!(written_to().as_deref(), Some("old@example.com"));
}

#[test]
fn old_parcels_and_reads_are_dropped() {
    let (conn, account) = db();
    let now = 200 * DAY;
    store(&conn, &[meta(account, "new", "t1", now - DAY, &["INBOX"])]);
    parcels::file(
        &conn,
        account,
        "m1",
        &[numbered(UPS, Step::Shipped, 10 * DAY)],
    )
    .unwrap();
    parcels::file(
        &conn,
        account,
        "m2",
        &[numbered(USPS, Step::Shipped, now - DAY)],
    )
    .unwrap();
    parcels::record(&conn, account, "m1", "filed", 0, 10 * DAY).unwrap();
    parcels::record(&conn, account, "new", "none", 0, 10 * DAY).unwrap();
    prune(&conn, now);
    assert_eq!(steps(&conn), [(Some(USPS.into()), Step::Shipped)]);
    assert_eq!(parcels::outcome(&conn, account, "m1").unwrap(), None);
    assert!(parcels::outcome(&conn, account, "new").unwrap().is_some());
}

#[test]
fn two_weeks_after_a_parcel_came_only_its_number_is_left() {
    let (conn, account) = db();
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let came = 100 * DAY;
    let named = |seen| Sighting {
        title: Some("Desk lamp".into()),
        ..seen
    };
    let id = file("m1", named(numbered(UPS, Step::Shipped, came - DAY)))[0];
    file("m2", carrier(UPS, Step::Delivered, came));
    parcels::told(&conn, id, Step::Delivered).unwrap();
    // Another box of the order is still on its way.
    file("m3", named(numbered(USPS, Step::Shipped, came)));

    prune(&conn, came + 13 * DAY);
    assert_eq!(steps(&conn).len(), 2);
    prune(&conn, came + 14 * DAY);
    assert_eq!(steps(&conn), [(Some(USPS.into()), Step::Shipped)]);
    let left = parcels::get(&conn, id).unwrap().unwrap();
    assert!(left.hidden);
    let json = left.parcel.to_json().unwrap();
    assert!(
        !json.contains("lamp") && !json.contains("Example"),
        "{json}"
    );
    let keys = |id: i64| -> Vec<String> {
        let mut ask = conn
            .prepare("SELECT key FROM parcel_keys WHERE parcel_id = ?1")
            .unwrap();
        let keys = ask.query_map([id], |row| row.get(0)).unwrap();
        keys.collect::<rusqlite::Result<_>>().unwrap()
    };
    assert_eq!(keys(id), [format!("tracking:{UPS}")]);

    // The carrier asks how it was, and the shop too.
    let late = came + 20 * DAY;
    assert_eq!(file("m4", carrier(UPS, Step::Delivered, late)), [id]);
    assert_eq!(
        file("m5", named(numbered(UPS, Step::Delivered, late))),
        [id]
    );
    assert_eq!(steps(&conn).len(), 1, "it stays off the page");
    assert_eq!(
        parcels::get(&conn, id).unwrap().unwrap().told,
        Some(Step::Delivered),
        "and is no news again"
    );
    prune(&conn, late);
    let left = parcels::get(&conn, id).unwrap().unwrap();
    assert_eq!(left.parcel.title, None);
    prune(&conn, late + 121 * DAY);
    assert_eq!(parcels::get(&conn, id).unwrap(), None);
}

#[test]
fn what_an_older_build_read_of_a_sender_left_out_goes() {
    let (conn, account) = db();
    let now = 100 * DAY;
    let of = |sender: &str| Sighting {
        sender: sender.into(),
        ..shop(Step::Shipped, now)
    };
    parcels::file(&conn, account, "m1", &[of("amazon.com")]).unwrap();
    let kept = parcels::file(&conn, account, "m2", &[of("shop.example")]).unwrap();
    prune(&conn, now);
    let rows = parcels::list(&conn).unwrap();
    assert_eq!(rows.iter().map(|row| row.id).collect::<Vec<_>>(), kept);
}

#[test]
fn a_number_off_the_shops_page_puts_the_parcel_on_ours() {
    let (conn, account) = db();
    let page = HttpsUrl::parse("https://shop.example/t/1").unwrap();
    let now = 100 * DAY;
    let today = day_of(now).date().unwrap();
    let linked = |step, at| Sighting {
        track: Some(page.clone()),
        ..shop(step, at)
    };
    let file = |id: &str, seen| parcels::file(&conn, account, id, &[seen]).unwrap();
    let id = file("m1", linked(Step::Shipped, now))[0];
    // The carrier's own mail came first, and nothing says that they are one.
    let known = file("m2", carrier(UPS, Step::OutForDelivery, now + 10))[0];
    let to_look_at = |now| parcels::to_look_at(&conn, now, today, day_of).unwrap();
    assert_eq!(to_look_at(now), [(id, page.clone())]);

    assert!(!parcels::looked(&conn, id, &page, &Look::Nothing, now).unwrap());
    assert!(to_look_at(now).is_empty(), "not at once again");
    let later = now + DAY / 24;
    assert_eq!(to_look_at(later).len(), 1);

    let found = Look::Found(carrier::proven(UPS).unwrap());
    let other = HttpsUrl::parse("https://shop.example/t/2").unwrap();
    assert!(!parcels::looked(&conn, id, &other, &found, later).unwrap());
    assert!(parcels::looked(&conn, id, &page, &found, later).unwrap());
    assert_eq!(steps(&conn), [(Some(UPS.into()), Step::OutForDelivery)]);
    assert_eq!(parcels::get(&conn, known).unwrap(), None);
    let row = parcels::get(&conn, id).unwrap().unwrap();
    assert_eq!(row.parcel.shop.as_deref(), Some("Example Shop"));
    assert_eq!(row.parcel.group(today, day_of), Some(Group::Today));
    assert!(to_look_at(later + DAY).is_empty(), "it has its number");
    // From now on the carrier's mail is about it.
    assert_eq!(file("m3", carrier(UPS, Step::Delivered, later)), [id]);
}

#[test]
fn a_page_that_opens_to_nobody_is_left_alone() {
    let (conn, account) = db();
    let page = HttpsUrl::parse("https://shop.example/t/1").unwrap();
    let now = 100 * DAY;
    let seen = Sighting {
        track: Some(page.clone()),
        ..shop(Step::Shipped, now)
    };
    let id = parcels::file(&conn, account, "m1", &[seen]).unwrap()[0];
    parcels::looked(&conn, id, &page, &Look::Closed, now).unwrap();
    let later = now + 3 * DAY;
    let today = day_of(later).date().unwrap();
    assert!(
        parcels::to_look_at(&conn, later, today, day_of)
            .unwrap()
            .is_empty()
    );
}
