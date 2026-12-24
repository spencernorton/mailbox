//! Amazon's mail. It gives no tracking number, and names the shipment only
//! in the link behind "Track package", where every mail about it carries
//! the same id. The subject says how far the shipment is and what is in it.

use super::carrier::unwrapped;
use super::read::{Letter, Said, labelled, lines, place, said};
use super::{Sighting, Trouble, when};
use crate::booking::{HttpsUrl, Step, clean, fold, registrable};

pub(super) fn is(domain: &str) -> bool {
    domain.starts_with("amazon.")
}

/// What a subject says before its colon, and the names of the items after
/// it, as many as Amazon found room for.
struct Head {
    said: Said,
    title: Option<String>,
}

/// `Shipped 2 items: Desk lamp, Wool socks`, `Delivered: "Desk lamp"`.
fn head(subject: &str) -> Option<Head> {
    let (head, rest) = subject.split_once(':')?;
    let folded = fold(head);
    let mut words: Vec<&str> = folded.split_whitespace().collect();
    if let [.., _, "item" | "items"] = words[..] {
        words.truncate(words.len() - 2);
    }
    let said = match words.join(" ").as_str() {
        "ordered" => Said::At(Step::Ordered),
        "shipped" => Said::At(Step::Shipped),
        "out for delivery" => Said::At(Step::OutForDelivery),
        "delivered" => Said::At(Step::Delivered),
        "ready for pickup" => Said::At(Step::ReadyForPickup),
        "delivery update"
        | "delivery estimate update"
        | "arriving today"
        | "now arriving today"
        | "arriving early" => Said::Something,
        "delivery attempted" | "delivery attempt" => Said::Held(Trouble::Attempted),
        _ => return None,
    };
    Some(Head {
        said,
        title: item(rest),
    })
}

/// The name of an item as a subject cuts it off.
pub(super) fn item(text: &str) -> Option<String> {
    let text = clean(text)?;
    let text = text
        .trim_matches(|c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}') || c.is_whitespace());
    let name = match text.strip_suffix("...") {
        Some(cut) => format!("{}\u{2026}", cut.trim_end()),
        None => text.to_string(),
    };
    (!name.is_empty()).then_some(name)
}

/// Whether the mail is about a shipment. Amazon writes a great deal else
/// from the same addresses.
pub(super) fn likely(from: &str, subject: &str) -> bool {
    !from.to_ascii_lowercase().starts_with("digital") && head(subject).is_some()
}

/// `111-2222222-3333333`.
fn is_order(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 3
        && [3, 7, 7].iter().zip(&parts).all(|(len, part)| {
            part.len() == *len && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        && parts[1..]
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_digit()))
}

/// The shipment behind a "Track package" link: its order, its id and the
/// page itself, without the click counter around it.
fn shipment(letter: &Letter<'_>, domain: &str) -> Option<(Option<String>, String, HttpsUrl)> {
    letter.links.iter().find_map(|(href, _)| {
        unwrapped(href).iter().find_map(|link| {
            let url = HttpsUrl::parse(link)?;
            if registrable(url.host()).as_deref() != Some(domain) {
                return None;
            }
            let (path, query) = url.as_str().split_once('?')?;
            if !path.contains("/progress-tracker/") {
                return None;
            }
            let value = |name: &str| {
                query
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .find(|(key, value)| *key == name && !value.is_empty())
                    .map(|(_, value)| value.to_string())
            };
            // The link that asks for a photo or a rating carries the id of
            // an item in the same place.
            if value("itemId").is_some() || value("intent").is_some() {
                return None;
            }
            let id = value("shipmentId").filter(|id| {
                (4..=40).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
            })?;
            Some((value("orderId").filter(|order| is_order(order)), id, url))
        })
    })
}

pub(super) fn read(letter: &Letter<'_>, domain: &str) -> Vec<Sighting> {
    let Some(head) = head(letter.subject) else {
        return Vec::new();
    };
    let lines = lines(letter.text);
    let mut base = Sighting::new(domain, letter.at);
    base.shop = Some("Amazon".to_string());
    match head.said {
        Said::At(step) => base.step = Some(step),
        Said::Held(trouble) => base.trouble = Some(trouble),
        // "Delivery update" is a delay when the mail says so. Else it is a
        // new day.
        Said::Something => {
            base.trouble = lines
                .iter()
                .take(20)
                .find_map(|line| match said(&fold(line)) {
                    Some(Said::Held(trouble)) => Some(trouble),
                    _ => None,
                });
        }
    }
    if base.step == Some(Step::Ordered) {
        return orders(letter, &lines, head, &base);
    }
    base.title = head.title;
    if base.step == Some(Step::Delivered) {
        base.place = place(&lines);
    } else {
        base.due = when::find(lines.iter().map(String::as_str), letter.sent);
    }
    if let Some((order, id, page)) = shipment(letter, domain) {
        base.order = order;
        base.shipment = Some(id);
        base.track = Some(page);
    }
    if base.order.is_none() {
        base.order = labelled(&lines, &["order #"])
            .map(str::to_string)
            .filter(|order| is_order(order));
    }
    match base.shipment.is_some() || base.order.is_some() {
        true => vec![base],
        false => Vec::new(),
    }
}

/// One mail confirms several orders, each with its own day above its
/// number. The subject names the items of all of them together.
fn orders(letter: &Letter<'_>, lines: &[String], head: Head, base: &Sighting) -> Vec<Sighting> {
    let mut found: Vec<Sighting> = Vec::new();
    let mut from = 0;
    for (at, line) in lines.iter().enumerate() {
        let order = line
            .split_whitespace()
            .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
            .find(|word| is_order(word));
        let Some(order) = order else { continue };
        if found.iter().any(|f| f.order.as_deref() == Some(order)) {
            continue;
        }
        let due = when::find(lines[from..at].iter().map(String::as_str), letter.sent);
        from = at + 1;
        found.push(Sighting {
            order: Some(order.to_string()),
            due,
            ..base.clone()
        });
    }
    if let [only] = &mut found[..] {
        only.title = head.title;
    }
    found
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;
    use crate::booking::Day;

    /// The way every one of these mails draws, however far the parcel is.
    const WAY: &str = "Ordered\nShipped\nOut for delivery\nDelivered";
    const LINK: &str = "https://www.amazon.com/gp/r.html?C=EXAMPLE&U=https%3A%2F%2Fwww.amazon.com%2Fprogress-tracker%2Fpackage%3F_encoding%3DUTF8%26orderId%3D111-0000000-0000001%26packageIndex%3D0%26shipmentId%3DAbCdEfGh1%26vt%3DYOUR_ORDERS&H=EXAMPLE";

    fn found(from: &str, subject: &str, text: &str, links: &[&str]) -> Vec<Sighting> {
        let links: Vec<(String, String)> = links
            .iter()
            .map(|href| (href.to_string(), "Track package".to_string()))
            .collect();
        super::super::read(
            &Letter {
                from,
                from_name: "Amazon.com",
                subject,
                text,
                links: &links,
                sent: NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
                at: 1000,
            },
            &crate::booking::Mail {
                from_domain: "amazon.com".into(),
                date: 1000,
                verified: true,
            },
        )
    }

    fn on(day: u32) -> Day {
        Day::of(NaiveDate::from_ymd_opt(2026, 12, day).unwrap())
    }

    #[test]
    fn a_shipment_keeps_its_id_from_the_first_mail_to_the_last() {
        let shipped = found(
            "shipment-tracking@amazon.com",
            "Shipped 2 items: Desk lamp, Wool socks",
            &format!(
                "Dana, your package was shipped!\n{WAY}\nArriving tomorrow\nDana - SPRINGFIELD, IL\nOrder #\n\
                 \u{202a}111-0000000-0000001\u{202c}\nTrack package"
            ),
            &["https://www.amazon.com/gp/css/order-history", LINK],
        );
        let [shipped] = &shipped[..] else {
            panic!("{shipped:?}")
        };
        assert_eq!(shipped.step, Some(Step::Shipped));
        assert_eq!(shipped.title.as_deref(), Some("Desk lamp, Wool socks"));
        assert_eq!(shipped.count, None, "the title names them both");
        assert_eq!(shipped.shop.as_deref(), Some("Amazon"));
        assert_eq!(shipped.order.as_deref(), Some("111-0000000-0000001"));
        assert_eq!(shipped.strong(), ["shipment:amazon.com:AbCdEfGh1"]);
        assert_eq!(shipped.due.unwrap().last, on(16));
        let page = shipped.track.as_ref().unwrap().as_str();
        assert!(
            page.starts_with("https://www.amazon.com/progress-tracker/package?"),
            "{page}"
        );

        let out = found(
            "shipment-tracking@amazon.com",
            "Out for delivery 2 items: Desk lamp, Wool socks",
            &format!(
                "Dana, your package is out for delivery!\n{WAY}\nArriving today 4:00 PM - 8:00 PM\nOrder #\n111-0000000-0000001"
            ),
            &[LINK],
        );
        assert_eq!(out[0].step, Some(Step::OutForDelivery));
        assert_eq!(out[0].strong(), shipped.strong());
        let due = out[0].due.unwrap();
        assert_eq!(
            (due.last, due.from, due.by),
            (on(15), Some(16 * 60), Some(20 * 60))
        );

        let came = found(
            "order-update@amazon.com",
            "Delivered 2 items: Desk lamp, Wool socks",
            "Dana, your package was delivered!\nDelivered today\n\
             Your package was left near the front door or porch.\nOrder #\n111-0000000-0000001",
            &[LINK],
        );
        assert_eq!(came[0].step, Some(Step::Delivered));
        assert_eq!(came[0].strong(), shipped.strong());
        assert_eq!(
            came[0].place.as_deref(),
            Some("Left near the front door or porch")
        );
        assert_eq!(came[0].due, None);
    }

    #[test]
    fn the_link_that_asks_for_a_rating_names_no_shipment() {
        // Nor does what the click counter keeps for itself hide one.
        let counted = LINK.replace("&H=EXAMPLE", "&intent=email&H=EXAMPLE");
        let seen = found(
            "order-update@amazon.com",
            "Delivered 1 item: Desk lamp",
            "",
            &[&counted],
        );
        assert_eq!(seen[0].shipment.as_deref(), Some("AbCdEfGh1"));
        let page = seen[0].track.as_ref().unwrap().as_str();
        assert!(
            !page.contains("intent") && !page.contains("EXAMPLE"),
            "{page}"
        );
        let rating = LINK.replace(
            "shipmentId%3DAbCdEfGh1",
            "shipmentId%3D100000000000001%26itemId%3Dexample%26intent%3Drate",
        );
        let seen = found(
            "order-update@amazon.com",
            "Delivered 1 item: Desk lamp",
            "Order #\n111-0000000-0000002",
            &[&rating],
        );
        assert_eq!(seen[0].shipment, None);
        assert_eq!(seen[0].order.as_deref(), Some("111-0000000-0000002"));
        let elsewhere = LINK.replace("www.amazon.com%2Fprogress", "amazon.example%2Fprogress");
        let seen = found(
            "order-update@amazon.com",
            "Delivered 1 item: Desk lamp",
            "",
            &[&elsewhere],
        );
        assert!(
            seen.is_empty(),
            "another site's link gives neither id nor order"
        );
    }

    #[test]
    fn one_mail_confirms_several_orders_each_with_its_day() {
        let text = format!(
            "Thanks for your order!\n{WAY}\nArriving Friday\nDana - SPRINGFIELD, IL\nOrder #\n111-0000000-0000001\nView or edit order\n\
             Grand Total:\n$12.00\n{WAY}\nArriving December 19 - December 22\nOrder #\n111-0000000-0000002\nView or edit order"
        );
        let seen = found(
            "auto-confirm@amazon.com",
            "Ordered 3 items: Desk lamp, Wool socks, and more",
            &text,
            &[],
        );
        let days: Vec<_> = seen
            .iter()
            .map(|s| (s.order.as_deref().unwrap(), s.due.unwrap().last, &s.title))
            .collect();
        assert_eq!(
            days,
            [
                ("111-0000000-0000001", on(18), &None),
                ("111-0000000-0000002", on(22), &None)
            ]
        );
        let single = found(
            "auto-confirm@amazon.com",
            "Ordered 1 item: Desk lamp",
            "Arriving Friday\nOrder #\n111-0000000-0000001",
            &[],
        );
        assert_eq!(single[0].title.as_deref(), Some("Desk lamp"));
        assert_eq!(single[0].step, Some(Step::Ordered));
        let on_one_line = found(
            "auto-confirm@amazon.com",
            "Ordered: Desk lamp",
            "Arriving Friday\nOrder #111-0000000-0000001\nView or edit order",
            &[],
        );
        assert_eq!(on_one_line[0].order.as_deref(), Some("111-0000000-0000001"));
        assert_eq!(on_one_line[0].due.unwrap().last, on(18));
    }

    #[test]
    fn an_update_is_a_delay_only_when_it_says_so() {
        let late = found(
            "order-update@amazon.com",
            "Delivery update: Desk lamp",
            &format!(
                "{WAY}\nYour package is delayed\nEstimated to arrive by December 28\nOrder #\n111-0000000-0000001"
            ),
            &[LINK],
        );
        assert_eq!(
            (late[0].step, late[0].trouble),
            (None, Some(Trouble::Delayed))
        );
        assert_eq!(late[0].due.unwrap().last, on(28));
        let early = found(
            "order-update@amazon.com",
            "Delivery update: Desk lamp",
            "Now arriving Thursday\nOrder #\n111-0000000-0000001",
            &[LINK],
        );
        assert_eq!(early[0].trouble, None);
        assert_eq!(early[0].due.unwrap().last, on(17));
    }

    #[test]
    fn other_mail_from_amazon_is_left_alone() {
        for (from, subject) in [
            (
                "return@amazon.com",
                "Return request confirmed for Desk lamp",
            ),
            ("return@amazon.com", "Dropoff confirmed: Desk lamp"),
            ("no-reply@amazon.com", "Your invitation has expired"),
            ("store-news@amazon.com", "Reminder: lamps for less"),
            ("digital-no-reply@amazon.com", "Ordered 1 item: A novel"),
        ] {
            let seen = found(from, subject, "Order #\n111-0000000-0000001", &[LINK]);
            assert!(seen.is_empty(), "{subject}");
        }
    }

    #[test]
    fn a_title_loses_its_quotes_and_shows_where_it_was_cut() {
        assert_eq!(
            item(" \"Desk lamp with a very long...\""),
            Some("Desk lamp with a very long\u{2026}".into())
        );
        assert_eq!(item(" \u{201c}Desk lamp\u{201d}"), Some("Desk lamp".into()));
        assert_eq!(item("  "), None);
    }
}
