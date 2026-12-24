mod common;

use common::{db, meta, store};
use mailrs_domain::booking::{Day, Step};
use mailrs_domain::parcel::{Carrier, Due, Sighting, Trouble, carrier};
use mailrs_store::{accounts, parcels};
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
    parcels::prune(&conn, now).unwrap();
    assert_eq!(steps(&conn), [(Some(USPS.into()), Step::Shipped)]);
    assert_eq!(parcels::outcome(&conn, account, "m1").unwrap(), None);
    assert!(parcels::outcome(&conn, account, "new").unwrap().is_some());
}
