//! A shop's page about a parcel, read for the tracking number that the mail
//! left out.
//!
//! "Track your package" often leads past a click counter or two to the
//! carrier's own page, or to that of a service such as Narvar, and either
//! keeps the number in its address. Other pages write it down. Such pages
//! hold a great many figures, order and article numbers among them, so a
//! number counts only when it proves itself or has the form of the carrier
//! the page names, and when the page is about no other.

use super::carrier::{self, Carrier, Tracking};
use super::read::{lines, numbers};
use crate::booking::fold;

/// Lines of a page the rules look at. A second parcel may stand far down.
const LINES: usize = 2000;

/// What the rules read of a page.
pub struct Page<'a> {
    /// Where the link has led.
    pub address: &'a str,
    /// The page as plain text.
    pub text: &'a str,
    /// Every link on it: its address and its words.
    pub links: &'a [(String, String)],
}

/// The number of the parcel the page is about, unless it names none or
/// more than one.
pub fn number(page: &Page<'_>) -> Option<Tracking> {
    let named = named_in(page.address);
    if !named.is_empty() {
        return only(named);
    }
    let lines = lines(page.text, LINES);
    let folded = fold(&lines.join(" "));
    let linked: Vec<Tracking> = page
        .links
        .iter()
        .flat_map(|(href, _)| carrier::all_in_link(href))
        .collect();
    only(numbers("", &lines, &linked, &folded))
}

/// The number an address names by itself: that of a carrier's own page, or
/// of one that says which number it is about. A link that has led to such
/// an address has told what there is to know, and the page need not be
/// asked for.
pub fn in_address(address: &str) -> Option<Tracking> {
    only(named_in(address))
}

/// Whether a page wants to know who the person is before it shows anything.
pub fn asks_to_sign_in(address: &str) -> bool {
    let path = address.split_once("://").map_or(address, |(_, rest)| rest);
    let folded = fold(path);
    [" signin ", " sign in ", " login ", " log in "]
        .iter()
        .any(|words| folded.contains(words))
}

/// The one number of `found`, if it has the form its carrier gives it. With
/// a second one beside it, nobody can tell which of them is the parcel.
fn only(found: Vec<Tracking>) -> Option<Tracking> {
    let [tracking] = <[Tracking; 1]>::try_from(found).ok()?;
    let fits = tracking.carrier.as_ref()?.fits(&tracking.number);
    fits.then_some(tracking)
}

/// The numbers an address names, the carrier with them: those of a
/// carrier's own page, or of a page that says what it is about, such as
/// `/tracking/fedex?tracking_numbers=…` and `/tracking/…`.
fn named_in(address: &str) -> Vec<Tracking> {
    let own = carrier::all_in_link(address);
    if !own.is_empty() {
        return own;
    }
    let Some((_, rest)) = address.split_once("://") else {
        return Vec::new();
    };
    let text = carrier::decoded(rest).unwrap_or_else(|| rest.to_string());
    let (path, query) = text.split_once('?').unwrap_or((&text, ""));
    let mut carrier = None;
    let mut values = Vec::new();
    // In a path the number stands right behind `tracking`, or behind the
    // carrier that follows it. Further on it may be that of an order.
    let mut next = false;
    for part in path.split(['/', '#']).skip(1) {
        let named = Carrier::named(&fold(part));
        if next && named.is_none() {
            values.push(part);
        }
        next = carrier::is_about_tracking(&part.to_ascii_lowercase()) || next && named.is_some();
        carrier = carrier.or(named);
    }
    for part in query.split(['&', ';', '#']) {
        let Some((name, value)) = part.split_once('=') else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        if names_carrier(&name) {
            carrier = carrier.or_else(|| Carrier::named(&fold(value)));
        }
        // A `trk_id` tells one click from another.
        if carrier::is_about_tracking(&name) && !name.ends_with("id") {
            values.push(value);
        }
    }
    let mut found: Vec<Tracking> = Vec::new();
    for value in values.iter().flat_map(|value| value.split(',')) {
        let value = value.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let number = carrier::tidy(value);
        if !carrier::plausible(&number) {
            continue;
        }
        // The page knows its carrier better than the form of a number does.
        // Most carriers have no form to tell, and `order-10001001` is not
        // how one of their numbers is written.
        let capitals = !value.bytes().any(|b| b.is_ascii_lowercase());
        let proven = carrier::proven(&number);
        let tracking = match carrier.clone().filter(|carrier| carrier.fits(&number)) {
            Some(carrier) if capitals || proven.is_some() => Tracking {
                number,
                carrier: Some(carrier),
            },
            _ => proven.unwrap_or(Tracking {
                number,
                carrier: None,
            }),
        };
        if !found.contains(&tracking) {
            found.push(tracking);
        }
    }
    // Numbers of nobody in particular are the shop's own.
    if found.iter().all(|tracking| tracking.carrier.is_none()) {
        found.clear();
    }
    found
}

/// Whether a part of an address, in lower case, tells who carries a parcel.
fn names_carrier(name: &str) -> bool {
    const WORDS: [&str; 7] = [
        "carrier", "company", "courier", "method", "provider", "service", "shipper",
    ];
    WORDS.iter().any(|word| name.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPS: &str = "1Z999AA10123456784";
    const USPS: &str = "9400100000000000000006";

    fn on(address: &str, text: &str, links: &[(&str, &str)]) -> Option<(String, Carrier)> {
        let links: Vec<(String, String)> = links
            .iter()
            .map(|(href, words)| (href.to_string(), words.to_string()))
            .collect();
        let found = number(&Page {
            address,
            text,
            links: &links,
        })?;
        Some((found.number, found.carrier?))
    }

    fn some(number: &str, carrier: Carrier) -> Option<(String, Carrier)> {
        Some((number.to_string(), carrier))
    }

    #[test]
    fn the_address_a_link_leads_to_names_the_number() {
        for (address, expected) in [
            (
                "https://www.fedex.com/fedextrack/?trknbr=000000000012",
                some("000000000012", Carrier::FedEx),
            ),
            (
                "https://parcels.example/shop/tracking/fedex?tracking_numbers=000000000012&lang=en",
                some("000000000012", Carrier::FedEx),
            ),
            (
                "https://parcels.example/tracking/1Z999AA10123456784",
                some(UPS, Carrier::Ups),
            ),
            (
                "https://parcels.example/t?carrier=usps&tracking_number=9400%201000%200000%200000%200000%2006",
                some(USPS, Carrier::Usps),
            ),
            // A service names the brand, the carrier, the parcel and the
            // order.
            (
                "https://parcels.example/tracking/brand/ups?tracking_numbers=1Z999AA10123456784&order_number=100012345678",
                some(UPS, Carrier::Ups),
            ),
            (
                "https://parcels.example/tracking/dhl/0000000012",
                some("0000000012", Carrier::Dhl),
            ),
            // The number of an order, of a click, and an order as a word.
            (
                "https://shop.example/tracking/fedex/order/100012345678",
                None,
            ),
            (
                "https://click.shop.example/trk?trk_id=2026122501&utm_campaign=dhl_news",
                None,
            ),
            (
                "https://shop.example/track/order-10001001?carrier=dpd",
                None,
            ),
            // Twelve digits of nobody in particular.
            (
                "https://parcels.example/t?tracking_number=000000000012",
                None,
            ),
            // A number, and nothing says what it numbers.
            ("https://shop.example/orders/9400100000000000000006", None),
            // Two boxes, and only one of them can be this parcel.
            (
                "https://parcels.example/tracking/ups?tracking_numbers=1Z999AA10123456784,1Z999AA10000000015",
                None,
            ),
            (
                "https://parcels.example/tracking/ups?tracking_numbers=1Z999AA10123456784,000000000012",
                None,
            ),
            (
                "https://www.fedex.com/fedextrack/?trknbr=000000000012,000000000013",
                None,
            ),
        ] {
            let found = in_address(address).map(|t| (t.number, t.carrier.unwrap()));
            assert_eq!(found, expected, "{address}");
            assert_eq!(on(address, "", &[]), expected, "{address}");
        }
    }

    #[test]
    fn a_page_that_writes_one_number_down_gives_it() {
        let shop = "https://shop.example/orders/1001";
        let text = |number: &str| {
            format!(
                "Order 100012345678\nShipped with FedEx\nTracking number\n{number}\nItem 000011112222"
            )
        };
        assert_eq!(
            on(shop, &text("0000 0000 0012"), &[]),
            some("000000000012", Carrier::FedEx)
        );
        assert_eq!(on(shop, &text("soon"), &[]), None, "only the shop's own");
        assert_eq!(
            on(shop, &format!("Your parcel {USPS} is on its way."), &[]),
            some(USPS, Carrier::Usps)
        );
        assert_eq!(
            on(
                shop,
                "Your parcel is on its way.",
                &[(
                    "https://www.ups.com/track?tracknum=1Z999AA10123456784",
                    "UPS"
                )]
            ),
            some(UPS, Carrier::Ups)
        );
    }

    #[test]
    fn a_page_about_more_than_one_parcel_gives_none() {
        let shop = "https://shop.example/orders/1001";
        let first = format!("Tracking number: {UPS}");
        assert_eq!(on(shop, &first, &[]), some(UPS, Carrier::Ups));
        let far_down = "Desk lamp\n".repeat(300);
        for second in [
            format!("Tracking number: {USPS}"),
            format!("{far_down}Tracking number: {USPS}"),
            // One whose carrier nobody names is a second parcel too.
            "Tracking number: XX000000000012".to_string(),
        ] {
            assert_eq!(on(shop, &format!("{first}\n{second}"), &[]), None);
            // Nor does the page about that one alone, unless it proves itself.
            let alone = second
                .contains(USPS)
                .then_some((USPS.to_string(), Carrier::Usps));
            assert_eq!(on(shop, &second, &[]), alone);
        }
        let both = "https://www.fedex.com/fedextrack/?trknbr=000000000012,000000000013";
        assert_eq!(on(shop, "On their way", &[(both, "Track")]), None);
    }

    #[test]
    fn a_page_behind_a_sign_in_is_known_by_its_address() {
        for address in [
            "https://shop.example/signin?return_to=%2Forders%2F1001",
            "https://shop.example/account/login",
            "https://shop.example/users/sign_in",
        ] {
            assert!(asks_to_sign_in(address), "{address}");
        }
        assert!(!asks_to_sign_in("https://shop.example/designing/1001"));
    }
}
