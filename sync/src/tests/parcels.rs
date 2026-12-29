//! Reading shipping mail for parcels as it arrives, against the fake Gmail
//! and a real store, with invented shops and numbers.

use mailrs_domain::booking::Step;
use mailrs_domain::parcel::{Carrier, Parcel};
use mailrs_domain::{Address, ChangeEvent};
use mailrs_gmail::GmailError;
use mailrs_store::parcels::{self, Row};

use super::{Harness, harness};
use crate::fake::meta;
use crate::{now_millis, set_tracking};

const DAY: i64 = 24 * 60 * 60 * 1000;
const UPS: &str = "1Z999AA10123456784";
const SHOP: &str = "orders@shop.example";
const CARRIER: &str = "auto-reply@tracking.usps.com";
const PINECONE: &str = "orders@pinecone.example";

macro_rules! mail_file {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../mime/tests/fixtures/bookings/",
            $name,
            ".eml"
        ))
        .to_vec()
    };
}

/// A harness with the tracker on. The switch is one for the whole process,
/// so no test turns it off.
async fn tracking() -> Harness {
    set_tracking(true);
    harness().await
}

/// A mail of `from` that says `text`, signed by the domain it comes from.
fn signed(from: &str, subject: &str, text: &str) -> Vec<u8> {
    let domain = from.rsplit('@').next().unwrap();
    format!(
        "Authentication-Results: mx.google.com;\r\n \
         dkim=pass header.i=@{domain} header.s=s1 header.b=AbCd;\r\n \
         dmarc=pass header.from={domain}\r\n{}",
        unsigned(from, subject, text)
    )
    .into_bytes()
}

fn unsigned(from: &str, subject: &str, text: &str) -> String {
    format!(
        "From: Example Shop <{from}>\r\nTo: Dana Reyes <dana.reyes@example.com>\r\n\
         Subject: {subject}\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
    )
}

/// Puts a mail in the mailbox as message `id`, `days` old.
fn deliver(
    h: &Harness,
    id: &str,
    days: i64,
    from: &str,
    subject: &str,
    raw: Vec<u8>,
    labels: &[&str],
) {
    let mut m = meta(id, &format!("t-{id}"), now_millis() - days * DAY, labels);
    m.from = Some(Address {
        name: Some("Example Shop".into()),
        email: from.into(),
    });
    m.subject = subject.into();
    h.fake.seed(m);
    h.fake.with(|s| {
        s.raws.insert(id.into(), raw);
    });
}

/// A shop's mail that says a box with `number` has left.
fn shipped(h: &Harness, id: &str, days: i64, number: &str, labels: &[&str]) {
    let subject = "Your order #1001 has shipped";
    let raw = signed(SHOP, subject, &format!("UPS tracking number: {number}"));
    deliver(h, id, days, SHOP, subject, raw, labels);
}

async fn parcels(h: &Harness) -> Vec<Row> {
    h.db.read(parcels::list).await.unwrap()
}

async fn outcome(h: &Harness, id: &str) -> Option<(String, i64)> {
    let (account, id) = (h.account_id, id.to_string());
    h.db.read(move |c| parcels::outcome(c, account, &id))
        .await
        .unwrap()
}

/// How often the app was told that a parcel changed.
fn told(h: &Harness) -> usize {
    h.drain()
        .into_iter()
        .filter(|event| *event == ChangeEvent::ParcelsChanged)
        .count()
}

#[tokio::test]
async fn a_parcel_is_followed_from_the_shop_to_the_door() {
    let h = tracking().await;
    shipped(&h, "left", 4, UPS, &["INBOX"]);
    let (from, subject) = (
        "mcinfo@ups.com",
        "UPS Update: Package Out for Delivery Today",
    );
    let text = format!("Your package is out for delivery today.\r\n\r\nTracking Number: {UPS}");
    deliver(
        &h,
        "van",
        1,
        from,
        subject,
        signed(from, subject, &text),
        &["INBOX"],
    );
    h.bootstrap_all().await;
    assert!(!h.sync.parcels_step().await.unwrap());
    let rows = parcels(&h).await;
    assert_eq!(rows.len(), 1, "one parcel, two senders");
    assert_eq!(rows[0].parcel.step, Step::OutForDelivery);
    assert_eq!(rows[0].parcel.tracking.as_deref(), Some(UPS));
    assert_eq!(rows[0].parcel.shop.as_deref(), Some("Example Shop"));

    // Many people throw the last mail out the moment they see it.
    let subject = "UPS Update: Package Delivered";
    let text = format!("Your package was delivered.\r\n\r\nTracking Number: {UPS}");
    let mut door = meta("door", "t-door", now_millis(), &["INBOX"]);
    door.from = Some(Address {
        name: None,
        email: from.into(),
    });
    door.subject = subject.into();
    h.fake.deliver(door);
    h.fake.with(|s| {
        s.raws.insert("door".into(), signed(from, subject, &text));
    });
    h.fake.remote_relabel("door", &["TRASH"], &["INBOX"]);
    h.sync.incremental().await.unwrap();
    assert_eq!(h.labels_of("door").await, ["TRASH"]);
    h.sync.parcels_step().await.unwrap();
    let rows = parcels(&h).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].parcel.step, Step::Delivered);
}

/// USPS mails everybody with an account the day a parcel is due, and that it
/// came only to people who asked for it.
#[tokio::test]
async fn the_delivery_mail_of_usps_shows_that_its_mails_are_on() {
    let h = tracking().await;
    let number = "9400100000000000000006";
    let from = "auto-reply@usps.com";
    let usps = |subject: &str, text: &str| {
        let text = format!("Hello Dana Reyes,\r\n\r\n{text}\r\n\r\nTracking Number: {number}");
        signed(from, subject, &text)
    };
    let last = async || {
        let known = h.db.read(|c| parcels::notices(c, &Carrier::Usps)).await;
        known.unwrap().last
    };
    let subject = format!("USPS® Expected Delivery on Friday, October 16, 2026 by 9:00pm {number}");
    let text =
        "Your item is out for delivery on October 16, 2026 at 6:10 am in SPRINGFIELD, IL 62701.";
    deliver(
        &h,
        "van",
        1,
        from,
        &subject,
        usps(&subject, text),
        &["INBOX"],
    );
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    assert_eq!(parcels(&h).await[0].parcel.step, Step::OutForDelivery);
    assert_eq!(last().await, None);

    let subject = format!("USPS® Item Delivered, Left with Individual {number}");
    let text = "Your item was delivered to an individual at the address at 1:07 pm on October 16, 2026 \
                in SPRINGFIELD, IL 62701.";
    let at = now_millis();
    let mut door = meta("door", "t-door", at, &["INBOX"]);
    door.from = Some(Address {
        name: None,
        email: from.into(),
    });
    door.subject = subject.clone();
    h.fake.deliver(door);
    h.fake.with(|s| {
        s.raws.insert("door".into(), usps(&subject, text));
    });
    h.sync.incremental().await.unwrap();
    h.sync.parcels_step().await.unwrap();
    assert_eq!(parcels(&h).await[0].parcel.step, Step::Delivered);
    assert_eq!(last().await, Some(at));
}

#[tokio::test]
async fn a_shop_that_marks_its_mail_up_files_each_of_its_boxes() {
    let h = tracking().await;
    let subject = "Your order is on its way";
    deliver(
        &h,
        "both",
        2,
        PINECONE,
        subject,
        mail_file!("order-two-parcels"),
        &["INBOX"],
    );
    let subject = "Parcel one is out for delivery";
    deliver(
        &h,
        "one",
        1,
        PINECONE,
        subject,
        mail_file!("order-parcel-update"),
        &["INBOX"],
    );
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    let mut rows = parcels(&h).await;
    rows.sort_by(|a, b| a.parcel.tracking.cmp(&b.parcel.tracking));
    let numbers: Vec<_> = rows
        .iter()
        .filter_map(|r| r.parcel.tracking.as_deref())
        .collect();
    assert_eq!(numbers, ["CT12345670", "CT12345671"]);
    assert_eq!(rows[0].parcel.step, Step::OutForDelivery);
    assert_eq!(rows[0].parcel.shop.as_deref(), Some("Pinecone Workshop"));
}

/// A mail of the shop in two parts, one of text and one of HTML.
fn in_two_parts(subject: &str, text: &str, html: &str) -> Vec<u8> {
    format!(
        "Authentication-Results: mx.google.com;\r\n \
         dkim=pass header.i=@shop.example header.s=s1 header.b=AbCd;\r\n \
         dmarc=pass header.from=shop.example\r\n\
         From: Example Shop <{SHOP}>\r\nTo: Dana Reyes <dana.reyes@example.com>\r\n\
         Subject: {subject}\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/alternative; boundary=b1\r\n\r\n\
         --b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n\
         --b1\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n--b1--\r\n"
    )
    .into_bytes()
}

/// The one parcel a mail in two parts tells of.
async fn told_in_two_parts(subject: &str, text: &str, html: &str) -> Parcel {
    let h = tracking().await;
    let raw = in_two_parts(subject, text, html);
    deliver(&h, "both", 0, SHOP, subject, raw, &["INBOX"]);
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    let mut rows = parcels(&h).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows.remove(0).parcel
}

#[tokio::test]
async fn what_only_the_html_of_a_mail_says_is_read_too() {
    let numbered = told_in_two_parts(
        "Your parcel is out for delivery",
        "Your parcel is out for delivery today.",
        &format!(
            "<p>Your parcel is out for delivery today.</p><p>Tracking number: <b>{UPS}</b></p>"
        ),
    )
    .await;
    assert_eq!(numbered.tracking.as_deref(), Some(UPS));
    assert_eq!(numbered.step, Step::OutForDelivery);

    let left = told_in_two_parts(
        "Your package was delivered",
        "Order number: 1001",
        "<p>Your package was left near the front door.</p><p>Order number: 1001</p>",
    )
    .await;
    assert_eq!(left.step, Step::Delivered);
    assert_eq!(left.place.as_deref(), Some("Left near the front door"));
}

/// The HTML names the stations the text part leaves out, and none of them
/// is news.
#[tokio::test]
async fn the_html_adds_details_and_no_step() {
    let html = "<h1>Out for delivery is next</h1><p>Your order is out for delivery soon.</p>\
                <p>Estimated delivery: tomorrow</p><p>Order number: 1001</p>";
    let text = format!("Your order is on its way.\r\nOrder number: 1001\r\nTracking number: {UPS}");
    let parcel = told_in_two_parts("Track your Example order", &text, html).await;
    assert_eq!(parcel.step, Step::Shipped);
    assert_eq!(parcel.tracking.as_deref(), Some(UPS));
    assert!(parcel.due.is_some());
}

/// Some shops build the same markup into every mail of an order.
#[tokio::test]
async fn words_that_go_further_than_the_markup_count() {
    let html = format!(
        r#"<script type="application/ld+json">{{"@context": "http://schema.org", "@type": "Order",
        "orderNumber": "1001", "orderStatus": "http://schema.org/OrderInTransit",
        "seller": {{"@type": "Organization", "name": "Example Shop"}},
        "orderDelivery": {{"@type": "ParcelDelivery", "trackingNumber": "{UPS}",
        "deliveryStatus": {{"@type": "DeliveryEvent", "name": "In transit"}}}}}}</script>
        <p>Your package was delivered. Your package was left near the front door.</p>
        <p>Tracking number: {UPS}</p>"#
    );
    let h = tracking().await;
    let subject = "Your package was delivered";
    let raw = String::from_utf8(signed(SHOP, subject, &html)).unwrap();
    let raw = raw.replace("text/plain", "text/html").into_bytes();
    deliver(&h, "door", 0, SHOP, subject, raw, &["INBOX"]);
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    let rows = parcels(&h).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let parcel = &rows[0].parcel;
    assert_eq!(parcel.step, Step::Delivered);
    assert_eq!(
        parcel.reached(Step::Shipped),
        Some(parcel.said_at),
        "the markup was read too"
    );
    assert_eq!(parcel.place.as_deref(), Some("Left near the front door"));
}

#[tokio::test]
async fn a_box_only_the_html_names_is_a_parcel_and_a_number_cut_short_is_none() {
    let h = tracking().await;
    let subject = "Your order #1001 has shipped";
    let other = "9400100000000000000006";
    for (id, text, html) in [
        // The other box, and the first one's number over two lines.
        (
            "boxes",
            format!("Tracking number: {UPS}"),
            format!("<p>Tracking number: {UPS}</p><p>Tracking number: {other}</p>"),
        ),
        (
            "short",
            "Tracking number: 0000 0000 0000 0000 0012".to_string(),
            "<p>Tracking number: 0000 0000 0000<br>0000 0012</p>".to_string(),
        ),
    ] {
        let raw = in_two_parts(subject, &text, &html);
        deliver(&h, id, 1, SHOP, subject, raw, &["INBOX"]);
    }
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    let mut numbers: Vec<_> = parcels(&h)
        .await
        .into_iter()
        .filter_map(|row| row.parcel.tracking)
        .collect();
    numbers.sort();
    assert_eq!(numbers, ["00000000000000000012", UPS, other]);
}

/// Many small shops count their orders from 1001 and have the same service
/// write for them.
#[tokio::test]
async fn one_order_number_of_two_shops_is_two_parcels() {
    let h = tracking().await;
    let subject = "Your order #1001 has shipped";
    for (id, from) in [
        ("m1", "store+1@g.shopifyemail.com"),
        ("m2", "store+2@g.shopifyemail.com"),
        ("m3", "store+1@g.shopifyemail.com"),
    ] {
        let raw = signed(from, subject, "It is on its way.");
        deliver(&h, id, 1, from, subject, raw, &["INBOX"]);
    }
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    assert_eq!(parcels(&h).await.len(), 2);
}

#[tokio::test]
async fn a_mail_its_sender_did_not_sign_files_nothing() {
    let h = tracking().await;
    let subject = "Your order #1001 was delivered";
    let raw = unsigned(SHOP, subject, &format!("UPS tracking number: {UPS}"));
    deliver(&h, "fake", 1, SHOP, subject, raw.into_bytes(), &["INBOX"]);
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    assert!(parcels(&h).await.is_empty());
    assert_eq!(outcome(&h, "fake").await, Some(("none".into(), 0)));
    assert_eq!(told(&h), 0);
}

#[tokio::test]
async fn ordinary_mail_is_never_fetched_and_no_mail_twice() {
    let h = tracking().await;
    shipped(&h, "left", 2, UPS, &["INBOX"]);
    let (from, subject) = ("ann@example.com", "Lunch on Thursday?");
    deliver(
        &h,
        "lunch",
        1,
        from,
        subject,
        signed(from, subject, "At one?"),
        &["INBOX"],
    );
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    assert_eq!(h.fake.with(|s| s.structure_fetches), 1);
    assert_eq!(told(&h), 1);
    h.sync.parcels_step().await.unwrap();
    assert_eq!(h.fake.with(|s| s.structure_fetches), 1);
    assert_eq!(told(&h), 0);
    assert_eq!(outcome(&h, "lunch").await, Some(("skip".into(), 0)));
}

#[tokio::test]
async fn junk_and_mail_older_than_six_weeks_are_not_read() {
    let h = tracking().await;
    shipped(&h, "junk", 1, UPS, &["SPAM"]);
    shipped(&h, "old", 60, UPS, &["INBOX"]);
    h.bootstrap_all().await;
    h.sync.parcels_step().await.unwrap();
    assert!(parcels(&h).await.is_empty());
    assert_eq!(h.fake.with(|s| s.structure_fetches), 0);
}

/// The notification for a message waits for what the message says.
#[tokio::test]
async fn a_message_that_just_arrived_is_read_when_asked_for() {
    let h = tracking().await;
    shipped(&h, "left", 0, UPS, &["INBOX"]);
    let (from, subject) = ("ann@example.com", "Lunch on Thursday?");
    deliver(
        &h,
        "lunch",
        0,
        from,
        subject,
        signed(from, subject, "At one?"),
        &["INBOX"],
    );
    h.bootstrap_all().await;
    let found = h.sync.parcels_in("left").await.unwrap();
    assert_eq!(found.len(), 1);
    let row = &parcels(&h).await[0];
    assert_eq!(row.id, found[0]);
    // The notices tell of nothing from before the tracker was on, and this
    // may be the first thing it reads.
    let since = h.db.read(parcels::since).await.unwrap();
    assert!(since.is_some_and(|since| since <= row.parcel.said_at));
    assert!(h.sync.parcels_in("lunch").await.unwrap().is_empty());
    assert!(h.sync.parcels_in("gone").await.unwrap().is_empty());
    // Neither asking again nor the step reads it a second time.
    assert_eq!(h.sync.parcels_in("left").await.unwrap(), found);
    h.sync.parcels_step().await.unwrap();
    assert_eq!(h.fake.with(|s| s.structure_fetches), 1);
}

#[tokio::test]
async fn new_mail_read_for_its_notification_is_not_read_by_the_step_as_well() {
    let h = tracking().await;
    shipped(&h, "left", 0, UPS, &["INBOX"]);
    h.bootstrap_all().await;
    let (step, asked, again) = tokio::join!(
        h.sync.parcels_step(),
        h.sync.parcels_in("left"),
        h.sync.parcels_in("left"),
    );
    step.unwrap();
    assert_eq!(asked.unwrap().len(), 1);
    assert_eq!(again.unwrap().len(), 1);
    assert_eq!(h.fake.with(|s| s.structure_fetches), 1);
    assert_eq!(told(&h), 1);
}

#[tokio::test]
async fn a_step_reads_at_most_twenty_mails_and_says_more_wait() {
    let h = tracking().await;
    for i in 0..25 {
        shipped(&h, &format!("p{i}"), 1, UPS, &["INBOX"]);
    }
    h.bootstrap_all().await;
    assert!(h.sync.parcels_step().await.unwrap());
    assert_eq!(h.fake.with(|s| s.structure_fetches), 20);
    assert!(!h.sync.parcels_step().await.unwrap());
    assert_eq!(h.fake.with(|s| s.structure_fetches), 25);
    assert_eq!(parcels(&h).await.len(), 1);
}

#[tokio::test]
async fn a_failed_fetch_is_tried_again_and_given_up_on_the_third_time() {
    let h = tracking().await;
    shipped(&h, "left", 1, UPS, &["INBOX"]);
    h.bootstrap_all().await;
    for (round, expected) in ["retry", "retry", "failed"].into_iter().enumerate() {
        h.fake.fail_next(GmailError::NotFound);
        h.sync.parcels_step().await.unwrap();
        let tries = round as i64 + 1;
        assert_eq!(outcome(&h, "left").await, Some((expected.into(), tries)));
    }
    h.sync.parcels_step().await.unwrap();
    assert!(parcels(&h).await.is_empty(), "it is not asked for again");
}

/// The carrier's own mail names the number and no shop, and says how far
/// the parcel is in its first sentence.
#[tokio::test]
async fn a_pass_of_the_engine_reads_for_parcels() {
    use std::time::Duration;
    use tokio::time::Instant;

    let h = tracking().await;
    let subject =
        "USPS® Expected Delivery on Friday, October 16, 2026 by 9:00pm 9400100000000000000006";
    let text = "Hello Dana Reyes,\r\n\r\nYour item is out for delivery on October 16, 2026 at 6:10 am \
                in SPRINGFIELD, IL 62701.\r\n\r\nTracking Number: 9400100000000000000006";
    deliver(
        &h,
        "van",
        1,
        CARRIER,
        subject,
        signed(CARRIER, subject, text),
        &["INBOX"],
    );
    h.bootstrap_all().await;
    let (mut next_poll, mut next_prune, mut stagger) = (
        Instant::now(),
        Instant::now() + Duration::from_secs(3600),
        Duration::ZERO,
    );
    crate::engine::tick(
        &h.sync,
        &mut next_poll,
        &mut next_prune,
        &mut stagger,
        &crate::EngineConfig::default(),
    )
    .await
    .unwrap();
    let rows = parcels(&h).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].parcel.step, Step::OutForDelivery);
    let since = h.db.read(parcels::since).await.unwrap();
    assert!(
        since.is_some(),
        "the first pass marks when the tracker began"
    );
}
