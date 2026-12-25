//! What a shipping mail says, read by rules: how far the parcel is, its
//! numbers, the day it is due and where it was left.
//!
//! The subject says how far it is. The words of a shipping mail's body do
//! not, since most of them draw the whole way, "Shipped, Out for delivery,
//! Delivered", under a parcel that has only just left. A mail that gives no
//! order, shipment or tracking number says nothing that can be followed.
//!
//! The words are English. A shop that marks its mail up for machines is
//! read in any language, by the booking reader.

use chrono::NaiveDate;

use super::carrier::{self, Carrier, Tracking};
use super::{Due, Sighting, Trouble, when};
use crate::EpochMillis;
use crate::booking::{Booking, HttpsUrl, Kind, Mail, State, Step, Zoned, clean, fold, registrable};

/// What the rules read of a mail.
pub struct Letter<'a> {
    pub from: &'a str,
    pub from_name: &'a str,
    pub subject: &'a str,
    /// The mail as plain text.
    pub text: &'a str,
    /// Every link of the HTML part: its address and its words.
    pub links: &'a [(String, String)],
    /// The day the mail was sent, where the person is.
    pub sent: NaiveDate,
    pub at: EpochMillis,
}

/// How far a mail says the parcel is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    At(Step),
    Held(Trouble),
    /// News of a parcel, without what the news is.
    Something,
}

/// Lines of a mail the rules look at, and the parcels one mail may name.
const LINES: usize = 120;
const PARCELS: usize = 12;

/// Who brings dinner, tickets and rides, in the words of parcels.
const NOT_PARCELS: [&str; 16] = [
    "bolt.eu",
    "deliveroo.co.uk",
    "deliveroo.com",
    "dominos.com",
    "doordash.com",
    "foodpanda.com",
    "getir.com",
    "glovoapp.com",
    "gopuff.com",
    "grubhub.com",
    "instacart.com",
    "just-eat.co.uk",
    "postmates.com",
    "uber.com",
    "ubereats.com",
    "wolt.com",
];

/// Words that make a subject about something else than a parcel coming.
const ELSEWHERE: [&str; 14] = [
    " return ",
    " returns ",
    " returned ",
    " refund",
    " refunded ",
    " exchange ",
    " gift card",
    " e gift",
    " egift",
    " ticket",
    " voucher ",
    " download ",
    " license ",
    " daily digest ",
];

/// Words that do so too, but for a parcel that came: "Your package was
/// delivered. Leave a review!"
const ASIDES: [&str; 3] = [" survey ", " review ", " feedback "];

/// Words of a mail about a parcel the person sends.
const OUTGOING: [&str; 10] = [
    " shipping label ",
    " your label ",
    " label is ready ",
    " click n ship ",
    " pickup request",
    " pickup scheduled ",
    " you sold ",
    " you made the sale ",
    " your item sold ",
    " ship your item ",
];

/// Phrases and what each says, folded. The first that is there decides, so
/// the ones that turn a later one round come before it.
const PHRASES: [(&str, Said); 75] = [
    (" could not be delivered ", Said::Held(Trouble::Attempted)),
    (" couldn t be delivered ", Said::Held(Trouble::Attempted)),
    (" couldn t deliver ", Said::Held(Trouble::Attempted)),
    (" unable to deliver ", Said::Held(Trouble::Attempted)),
    (" delivery attempt", Said::Held(Trouble::Attempted)),
    (" attempted delivery ", Said::Held(Trouble::Attempted)),
    (" attempted to deliver ", Said::Held(Trouble::Attempted)),
    (" we missed you ", Said::Held(Trouble::Attempted)),
    (" missed delivery ", Said::Held(Trouble::Attempted)),
    (" returned to sender ", Said::Held(Trouble::Returned)),
    (" return to sender ", Said::Held(Trouble::Returned)),
    (" returned to the sender ", Said::Held(Trouble::Returned)),
    (" delayed ", Said::Held(Trouble::Delayed)),
    (" delay ", Said::Held(Trouble::Delayed)),
    (" delivery exception ", Said::Held(Trouble::Delayed)),
    (" running late ", Said::Held(Trouble::Delayed)),
    (" out for delivery ", Said::At(Step::OutForDelivery)),
    (" with your driver ", Said::At(Step::OutForDelivery)),
    (" ready for pickup ", Said::At(Step::ReadyForPickup)),
    (" ready for pick up ", Said::At(Step::ReadyForPickup)),
    (" available for pickup ", Said::At(Step::ReadyForPickup)),
    (" available for pick up ", Said::At(Step::ReadyForPickup)),
    (" ready to collect ", Said::At(Step::ReadyForPickup)),
    (" ready to be picked up ", Said::At(Step::ReadyForPickup)),
    (" be delivered ", Said::At(Step::Shipped)),
    (" being delivered ", Said::At(Step::Shipped)),
    (" was delivered ", Said::At(Step::Delivered)),
    (" were delivered ", Said::At(Step::Delivered)),
    (" been delivered ", Said::At(Step::Delivered)),
    (" item delivered ", Said::At(Step::Delivered)),
    (" items delivered ", Said::At(Step::Delivered)),
    (" order delivered ", Said::At(Step::Delivered)),
    (" package delivered ", Said::At(Step::Delivered)),
    (" packages delivered ", Said::At(Step::Delivered)),
    (" parcel delivered ", Said::At(Step::Delivered)),
    (" shipment delivered ", Said::At(Step::Delivered)),
    (" delivery complete", Said::At(Step::Delivered)),
    (" delivery has been made ", Said::At(Step::Delivered)),
    (" package has arrived ", Said::At(Step::Delivered)),
    (" order has arrived ", Said::At(Step::Delivered)),
    (" package is here ", Said::At(Step::Delivered)),
    (" shipped ", Said::At(Step::Shipped)),
    (" on its way ", Said::At(Step::Shipped)),
    (" on the way ", Said::At(Step::Shipped)),
    (" on their way ", Said::At(Step::Shipped)),
    (" dispatched ", Said::At(Step::Shipped)),
    (" despatched ", Said::At(Step::Shipped)),
    (" order has been sent ", Said::At(Step::Shipped)),
    (" parcel has been sent ", Said::At(Step::Shipped)),
    (" to the carrier ", Said::At(Step::Shipped)),
    (" to our carrier ", Said::At(Step::Shipped)),
    (" left our ", Said::At(Step::Shipped)),
    (" on the move ", Said::At(Step::Shipped)),
    (" in transit ", Said::At(Step::Shipped)),
    (" with its carrier ", Said::At(Step::Shipped)),
    (" expected delivery ", Said::At(Step::Shipped)),
    (" expects to deliver ", Said::At(Step::Shipped)),
    (" estimated delivery ", Said::At(Step::Shipped)),
    (" scheduled delivery ", Said::At(Step::Shipped)),
    (" scheduled for delivery ", Said::At(Step::Shipped)),
    (" shipping confirm", Said::At(Step::Shipped)),
    (" shipment confirm", Said::At(Step::Shipped)),
    (" ship notification ", Said::At(Step::Shipped)),
    (" shipping alert ", Said::At(Step::Shipped)),
    (" in our system ", Said::At(Step::Shipped)),
    (" headed your way ", Said::At(Step::Shipped)),
    (" heading your way ", Said::At(Step::Shipped)),
    (" arriving today ", Said::At(Step::Shipped)),
    (" arriving tomorrow ", Said::At(Step::Shipped)),
    (" arriving soon ", Said::At(Step::Shipped)),
    (" arrives today ", Said::At(Step::Shipped)),
    (" arrives tomorrow ", Said::At(Step::Shipped)),
    (" track your ", Said::Something),
    (" tracking ", Said::Something),
    (" shipment ", Said::Something),
];

/// Subjects of shops the reader knows, whose words fit any other mail.
const UPDATES: [&str; 5] = [
    " order update ",
    " delivery update ",
    " shipping update ",
    " package update ",
    " delivery estimate update ",
];

/// Labels of a day. In a subject they are news. In the text they stand in
/// every mail of the parcel, from the order on.
const DAY_LABELS: [&str; 3] = [
    " expected delivery ",
    " estimated delivery ",
    " scheduled delivery ",
];

/// The stations of a parcel's way, in the words of the bars mails draw.
const WAY: [&[&str]; 4] = [
    &[
        " ordered ",
        " order placed ",
        " order received ",
        " order confirmed ",
        " label created ",
        " processing ",
        " preparing ",
    ],
    &[
        " shipped ",
        " dispatched ",
        " in transit ",
        " on the way ",
        " on its way ",
    ],
    &[" out for delivery "],
    &[" delivered "],
];

/// Words that make what follows them a promise, such as "we will write when
/// your order is delivered". It says nothing of now.
const NOT_YET: [&str; 7] = [
    " when ",
    " once ",
    " if ",
    " until ",
    " after ",
    " before ",
    " as soon as ",
];

/// Words of a carrier's mail about money or a parcel the person sent.
const PAPERS: [&str; 4] = [" receipt ", " invoice ", " payment ", " claim "];

/// What folded words say of a parcel.
fn said(folded: &str) -> Option<Said> {
    said_at(folded).map(|(_, said)| said)
}

/// The same, with the place of the words that say it.
fn said_at(folded: &str) -> Option<(usize, Said)> {
    let phrase = PHRASES
        .iter()
        .find_map(|(phrase, said)| Some((folded.find(phrase)?, *said)));
    let said = phrase.or_else(|| {
        // "Delivered: a lamp", "Your order 12345: Delivered", and "USPS
        // Delivered, Front Door".
        let mut words = folded.split_whitespace().peekable();
        words.next_if(|word| Carrier::named(&format!(" {word} ")).is_some());
        let at = match words.next() == Some("delivered") {
            true => folded.find(" delivered "),
            false => folded
                .ends_with(" delivered ")
                .then(|| folded.len() - " delivered ".len()),
        };
        Some((at?, Said::At(Step::Delivered)))
    });
    match said {
        None | Some((_, Said::At(Step::Delivered))) => delivered_elsewhere(folded).or(said),
        said => said,
    }
}

/// Whether what `folded` says at `at` is promised and not told.
fn promised(folded: &str, at: usize) -> bool {
    // The space the phrase begins with ends the word before it.
    has_any(&folded[..=at], &NOT_YET)
}

/// What a sentence of the text says has come about.
fn told(sentence: &str) -> Option<Said> {
    let (at, said) = said_at(sentence).filter(|(_, said)| *said != Said::Something)?;
    let label = DAY_LABELS
        .iter()
        .any(|label| sentence[at..].starts_with(label));
    (!label && !promised(sentence, at) && !draws_the_way(sentence)).then_some(said)
}

/// What a parcel "delivered to" somebody else than the person is: on its
/// way with the carrier, back with its sender, or waiting to be fetched.
fn delivered_elsewhere(folded: &str) -> Option<(usize, Said)> {
    /// What may stand before the place.
    const BEFORE: [&str; 16] = [
        "a", "an", "the", "your", "our", "its", "local", "nearest", "nearby", "chosen", "selected",
        "ups", "usps", "fedex", "dhl", "dpd",
    ];
    let (before, rest) = folded.split_once(" delivered to ")?;
    let mut place = rest
        .split_whitespace()
        .skip_while(|word| BEFORE.contains(word));
    let said = match (place.next()?, place.next().unwrap_or_default()) {
        ("sender" | "shipper", _) | ("original", "sender" | "shipper") => {
            Said::Held(Trouble::Returned)
        }
        ("carrier" | "courier", _) | ("shipping" | "delivery", "carrier" | "partner") => {
            Said::At(Step::Shipped)
        }
        ("pickup" | "parcelshop", _)
        | ("access" | "pick" | "collection" | "service", "point" | "up")
        | ("parcel", "shop")
        | ("post", "office") => Said::At(Step::ReadyForPickup),
        _ => return None,
    };
    Some((before.len(), said))
}

fn has_any(folded: &str, words: &[&str]) -> bool {
    words.iter().any(|word| folded.contains(word))
}

/// Whether a line draws the way of a parcel, "Shipped > Out for delivery >
/// Delivered", which stands in the mail wherever the parcel is.
fn draws_the_way(folded: &str) -> bool {
    /// Delivered as a verb, which tells and does not draw.
    const TELLS: [&str; 5] = [
        " be delivered ",
        " been delivered ",
        " being delivered ",
        " was delivered ",
        " were delivered ",
    ];
    let without = |text: String, words: &[&str]| {
        words
            .iter()
            .fold(text, |text, word| text.replace(word, " "))
    };
    let mut rest = without(folded.to_string(), &TELLS);
    let mut stations = 0;
    for names in WAY {
        let left = without(rest.clone(), names);
        stations += usize::from(left != rest);
        rest = left;
    }
    stations > 2 || (stations == 2 && rest.trim().is_empty())
}

/// The lines that draw it one station below the other, by their places.
fn drawn(lines: &[String]) -> Vec<usize> {
    let stations: Vec<(usize, usize)> = lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| {
            let line = fold(line);
            let station = WAY
                .iter()
                .position(|names| names.contains(&line.as_str()))?;
            Some((at, station))
        })
        .collect();
    let near = |a: &(usize, usize), b: &(usize, usize)| b.0 - a.0 <= 3;
    let down = stations.chunk_by(|a, b| near(a, b) && a.1 < b.1);
    let up = stations.chunk_by(|a, b| near(a, b) && a.1 > b.1);
    down.chain(up)
        .filter(|way| way.len() > 2)
        .flatten()
        .map(|(at, _)| *at)
        .collect()
}

/// The part of a subject that tells the news, folded. eBay names the item
/// after a colon, and an item may be called anything.
fn headline(domain: &str, subject: &str) -> String {
    let tells = |head: &String| {
        said(head).is_some() || has_any(head, &UPDATES) || head.contains(" order confirmed ")
    };
    let head = subject.split_once(':').map(|(head, _)| fold(head));
    head.filter(|head| domain.starts_with("ebay.") && tells(head))
        .unwrap_or_else(|| fold(subject))
}

/// Whether a subject is about something the person bought or was sent.
fn subject_says(folded: &str) -> Option<Said> {
    match said_at(folded) {
        // "Returned to sender" is about a parcel; every other return is not.
        Some((_, said @ Said::Held(Trouble::Returned))) => Some(said),
        _ if has_any(folded, &ELSEWHERE) => None,
        // "Know when your package is delivered" is an offer.
        Some((at, said @ Said::At(Step::Delivered))) => (!promised(folded, at)).then_some(said),
        _ if has_any(folded, &ASIDES) => None,
        Some((_, said)) => Some(said),
        None => has_any(folded, &UPDATES).then_some(Said::Something),
    }
}

/// Shops whose "Order confirmed" is always about things that are sent.
fn sells_things(domain: &str) -> bool {
    domain.starts_with("ebay.")
}

/// Whether the tracker leaves this sender out. Amazon gives no tracking
/// number, opens a parcel's page only to its buyer, signed in, and tells of
/// some deliveries and not of others, so nobody could say where one is.
pub fn left_out(from: &str) -> bool {
    registrable(from).is_some_and(|domain| {
        domain.starts_with("amazon.") || NOT_PARCELS.contains(&domain.as_str())
    })
}

/// Whether a mail may be about a parcel, by its sender and its subject.
/// A false hit costs one body read.
pub fn likely(from: &str, subject: &str) -> bool {
    let Some(domain) = registrable(from) else {
        return false;
    };
    if left_out(from) {
        return false;
    }
    let folded = headline(&domain, subject);
    has_any(&folded, &OUTGOING)
        || subject_says(&folded).is_some()
        || (sells_things(&domain) && folded.contains(" order confirmed "))
        || carries(&domain, &folded)
}

/// Whether a carrier writes about a parcel, whatever its subject calls the
/// news: "Notice left", "Follow your delivery on a live map".
fn carries(domain: &str, folded: &str) -> bool {
    Carrier::of_domain(domain).is_some()
        && ![&ELSEWHERE[..], &ASIDES, &PAPERS]
            .iter()
            .any(|words| has_any(folded, words))
}

/// The lines of a mail with something on them, without the invisible marks
/// that pad a preview.
pub(super) fn lines(text: &str, most: usize) -> Vec<String> {
    text.lines().filter_map(clean).take(most).collect()
}

/// What follows `label` in a line, past the marks between them.
fn after<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    // Lower case keeps the length of what it is asked about, since a label
    // is plain ASCII and is looked for byte by byte.
    let at = line
        .as_bytes()
        .windows(label.len())
        .position(|window| window.eq_ignore_ascii_case(label.as_bytes()))?;
    let word = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
    let rest = &line[at + label.len()..];
    let inside = at > 0 && word(line.as_bytes().get(at - 1))
        || word(label.as_bytes().last()) && word(rest.as_bytes().first());
    (!inside).then(|| rest.trim_start_matches(|c: char| !c.is_alphanumeric() || c == 'º'))
}

/// What a label names, on its line or on the one below.
fn labelled<'a>(lines: &'a [String], labels: &[&str]) -> Option<&'a str> {
    lines.iter().enumerate().find_map(|(at, line)| {
        labels.iter().find_map(|label| {
            let rest = after(line, label)?;
            match rest.is_empty() {
                true => lines.get(at + 1).map(|below| below.trim()),
                false => Some(rest),
            }
        })
    })
}

/// An order's number: at least four letters, figures and dashes, three of
/// them figures.
fn order_number(text: &str) -> Option<String> {
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let end = text.find(|c| !fits(c)).unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let whole = !rest.starts_with(['/', '@', ':'])
        && (4..=40).contains(&word.len())
        && word.bytes().filter(u8::is_ascii_digit).count() >= 3;
    whole.then(|| word.to_string())
}

/// The order a mail is about, from its subject or its text.
fn order(subject: &str, lines: &[String]) -> Option<String> {
    const LABELS: [&str; 7] = [
        "order number",
        "order no.",
        "order no",
        "order id",
        "order #",
        "order:",
        "order",
    ];
    let title = [subject.to_string()];
    LABELS
        .iter()
        .find_map(|label| order_number(labelled(&title, &[label])?))
        .or_else(|| {
            // A sentence such as "your order will ship to 12 High Street"
            // names no number, so in the text only a label will do.
            LABELS[..6].iter().find_map(|label| {
                lines.iter().enumerate().find_map(|(at, line)| {
                    let rest = after(line, label)?;
                    match rest.is_empty() {
                        true => order_number(lines.get(at + 1)?),
                        false => order_number(rest),
                    }
                })
            })
        })
}

/// Every tracking number a mail or a page names, the surest first. `linked`
/// are those its links to carriers name, and `folded` is all its text,
/// which may name the carrier.
pub(super) fn numbers(
    subject: &str,
    lines: &[String],
    linked: &[Tracking],
    folded: &str,
) -> Vec<Tracking> {
    const LABELS: [&str; 9] = [
        "tracking number",
        "tracking no",
        "tracking id",
        "tracking code",
        "tracking #",
        "waybill number",
        "parcel number",
        "shipment number",
        "consignment number",
    ];
    let mut found: Vec<Tracking> = Vec::new();
    // The carriers share the form of the postal numbers, so the carrier to
    // whose page a link leads knows better than the number does.
    let mut add = |tracking: Tracking| {
        let link = linked.iter().find(|link| link.number == tracking.number);
        let carrier = link.map_or(tracking.carrier, |link| link.carrier.clone());
        match found
            .iter_mut()
            .find(|known| known.number == tracking.number)
        {
            Some(known) if known.carrier.is_none() => known.carrier = carrier,
            Some(_) => {}
            None => found.push(Tracking {
                carrier,
                ..tracking
            }),
        }
    };
    let subject = [subject.to_string()];
    for line in subject.iter().chain(lines) {
        proven_in(line).into_iter().for_each(&mut add);
    }
    linked.iter().cloned().for_each(&mut add);
    for (at, line) in lines.iter().enumerate() {
        let named = LABELS.iter().find_map(|label| after(line, label));
        let value = match named {
            Some("") => lines.get(at + 1).map(String::as_str),
            other => other,
        };
        if let Some(value) = value {
            first_number(value)
                .and_then(|number| carrier::labelled(&number, folded))
                .into_iter()
                .for_each(&mut add);
        }
    }
    found.truncate(PARCELS);
    found
}

/// The number at the start of a label's value: one word, or its groups up
/// to the first word that is not one. Letters may lead the groups, as in
/// `AB 1234 5678 9GB`, unless they name the carrier.
fn first_number(value: &str) -> Option<String> {
    let mut words = value
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .skip_while(|word| Carrier::named(&fold(word)).is_some())
        .peekable();
    let first = *words.peek()?;
    if carrier::plausible(&carrier::tidy(first)) {
        return Some(first.to_string());
    }
    let group = |at: usize, word: &str| {
        let code = word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        let counts = word.len() > 1 && word.bytes().any(|b| b.is_ascii_digit());
        code && word.len() <= 6 && (at == 0 || counts)
    };
    let joined: String = words
        .enumerate()
        .take_while(|(at, word)| group(*at, word))
        .map(|(_, word)| word)
        .collect();
    (!joined.is_empty()).then_some(joined)
}

/// The numbers of a line that prove themselves, whole or in groups.
fn proven_in(line: &str) -> Vec<Tracking> {
    // An address holds figures of its own kind.
    let words: Vec<&str> = line
        .split_whitespace()
        .filter(|word| !word.contains("://"))
        .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .collect();
    let mut found = Vec::new();
    for (at, word) in words.iter().enumerate() {
        let mut joined = String::new();
        for part in words[at..].iter().take(8) {
            joined.push_str(part);
            if joined.len() > 34 {
                break;
            }
            if let Some(tracking) = carrier::proven(&carrier::tidy(&joined)) {
                found.push(tracking);
                break;
            }
            // Only groups of figures join up; a word stands alone.
            if !word.starts_with("1Z") && !part.bytes().all(|b| b.is_ascii_digit()) {
                break;
            }
        }
    }
    found
}

/// Where the parcel was left, in the mail's own words.
fn place(lines: &[String]) -> Option<String> {
    lines.iter().take(60).find_map(|line| {
        let low = line.to_ascii_lowercase();
        let (word, from) = [
            (" was left ", "Left "),
            (" was handed ", "Handed "),
            (" item was delivered ", "Delivered "),
            (" package was delivered ", "Delivered "),
        ]
        .into_iter()
        .find_map(|(cue, word)| Some((word, low.find(cue)? + cue.len())))?;
        let rest = &line[from..];
        // "in or at the mailbox at 1:23 pm on December 17 in SPRINGFIELD".
        let end = [
            ". ", "! ", " at 0", " at 1", " at 2", " at 3", " at 4", " at 5", " at 6", " at 7",
            " at 8", " at 9", " on ",
        ]
        .iter()
        .filter_map(|stop| rest.find(stop))
        .min()
        .unwrap_or(rest.len());
        let words = rest[..end].trim().trim_end_matches(['.', '!']);
        (words.contains(' ') && words.chars().count() <= 80).then(|| format!("{word}{words}"))
    })
}

/// The page where the mail has the person follow the parcel, by the words of
/// its link: the shop's own, or else that of whoever writes for it.
fn track(letter: &Letter<'_>, domain: &str) -> Option<HttpsUrl> {
    const WORDS: [&str; 5] = [
        " track ",
        " tracking ",
        " shipment status ",
        " package status ",
        " delivery status ",
    ];
    // "Do not track me", "Track your return".
    const OTHERS: [&str; 4] = [" not ", " return", " cancel", " unsubscribe "];
    letter
        .links
        .iter()
        .filter(|(_, words)| words.chars().count() <= 60)
        .filter_map(|(href, words)| {
            let folded = fold(words);
            let rank = WORDS.iter().position(|word| folded.contains(word))?;
            let url = HttpsUrl::parse(&over_https(href)).filter(|_| !has_any(&folded, &OTHERS))?;
            let own = registrable(url.host()).as_deref() == Some(domain);
            Some(((rank, !own), url))
        })
        .min_by_key(|(place, _)| *place)
        .map(|(_, url)| url)
}

/// The address with `https` for `http`. Hardly a site is without it, and
/// what a link says about the person is nobody else's business.
pub fn over_https(address: &str) -> String {
    let address = address.trim();
    let plain = address
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"));
    match plain {
        Some(_) => format!("https://{}", &address[7..]),
        None => address.to_string(),
    }
}

/// Who the order numbers of a mail belong to: the domain that signed it. A
/// shop without a domain of its own has a service write for it, from one
/// domain for all its shops, and there the address and the name tell them
/// apart.
pub fn sender(mail: &Mail, address: &str, name: &str) -> String {
    const SERVICES: [&str; 2] = ["shopifyemail.com", "squarespace.info"];
    let domain = mail.from_domain.as_str();
    match SERVICES.contains(&domain) {
        true => format!("{} {}", address.to_ascii_lowercase(), fold(name).trim()),
        false => domain.to_string(),
    }
}

/// The shop's name: the one it signs its mail with, unless that is the
/// name of somebody else.
fn shop(letter: &Letter<'_>, domain: &str) -> Option<String> {
    let named = clean(letter.from_name).filter(|name| {
        let folded = fold(name);
        let borrowed = Carrier::named(&folded).is_some()
            || folded.contains(" amazon ")
            || (folded.contains(" ebay ") && !domain.starts_with("ebay."));
        !borrowed && !name.contains(['@', '/']) && name.chars().count() <= 40
    });
    named.or_else(|| Some(domain.to_string()))
}

/// The item in an eBay subject, `📦PACKAGE DELIVERED: Desk lamp`.
fn title(subject: &str, domain: &str) -> Option<String> {
    if !domain.starts_with("ebay.") {
        return None;
    }
    let (_, rest) = subject.split_once(':')?;
    item(rest)
}

/// The name of an item as a subject cuts it off.
fn item(text: &str) -> Option<String> {
    let text = clean(text)?;
    let text = text
        .trim_matches(|c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}') || c.is_whitespace());
    let name = match text.strip_suffix("...") {
        Some(cut) => format!("{}\u{2026}", cut.trim_end()),
        None => text.to_string(),
    };
    (!name.is_empty()).then_some(name)
}

/// Reads a mail for the parcels it is about. Only a mail its sender's own
/// domain signed counts, since "your parcel is held" is what a stranger
/// after a card number writes.
pub fn read(letter: &Letter<'_>, mail: &Mail) -> Vec<Sighting> {
    let domain = mail.from_domain.as_str();
    if !mail.verified || !likely(letter.from, letter.subject) {
        return Vec::new();
    }
    let subject = headline(domain, letter.subject);
    let lines = lines(letter.text, LINES);
    let folded = fold(&format!("{} {}", letter.subject, lines.join(" ")));
    let links = letter.links.iter();
    let linked: Vec<Tracking> = links
        .filter_map(|(href, _)| carrier::from_link(href))
        .collect();
    let numbers = numbers(letter.subject, &lines, &linked, &folded);
    let own = Carrier::of_domain(domain);
    let mut base = Sighting::new(domain, letter.at);
    base.outgoing = has_any(&subject, &OUTGOING);
    if base.outgoing {
        base.step = Some(Step::Shipped);
        // Remembered by its number alone, so that the carrier's mails about
        // it are known for somebody else's parcel.
        return numbers
            .into_iter()
            .map(|tracking| Sighting {
                tracking: Some(tracking),
                ..base.clone()
            })
            .collect();
    }
    let news = match subject_says(&subject) {
        None if sells_things(domain) && subject.contains(" order confirmed ") => {
            Some(Said::At(Step::Ordered))
        }
        // These stand, whatever the text goes on to say.
        said @ Some(Said::At(Step::Delivered) | Said::Held(_)) => said,
        // A carrier's subject may keep its form from the first mail to the
        // last, and then the first sentence tells where the parcel is.
        said if own.is_some() || matches!(said, Some(Said::Something)) => {
            let drawn = drawn(&lines);
            let first = lines
                .iter()
                .enumerate()
                .take(12)
                .filter(|(at, _)| !drawn.contains(at))
                .flat_map(|(_, line)| line.split_inclusive(['.', '!']))
                .find_map(|sentence| told(&fold(sentence)));
            match (said, first) {
                // "Out for delivery" in the subject stands, though the text
                // goes on that the parcel will be delivered today.
                (Some(Said::At(subject)), Some(Said::At(text))) => {
                    Some(Said::At(subject.max(text)))
                }
                (said, first) => first
                    .or(said)
                    .or_else(|| carries(domain, &subject).then_some(Said::Something)),
            }
        }
        said => said,
    };
    match news {
        Some(Said::At(step)) => base.step = Some(step),
        Some(Said::Held(trouble)) => base.trouble = Some(trouble),
        Some(Said::Something) => {}
        None => return Vec::new(),
    }
    if base.step != Some(Step::Delivered) {
        let subject = std::iter::once(letter.subject);
        base.due = when::find(subject.chain(lines.iter().map(String::as_str)), letter.sent);
    } else {
        base.place = place(&lines);
    }
    match &own {
        Some(_) => {
            base.shipper = labelled(
                &lines,
                &["package shipped from", "shipped from", "ship from"],
            )
            .and_then(clean)
            .filter(|name| name.chars().count() <= 60);
        }
        None => {
            base.shop = shop(letter, domain);
            base.order = order(letter.subject, &lines);
            base.title = title(letter.subject, domain);
            base.track = track(letter, domain);
            base.carrier = labelled(
                &lines,
                &["carrier", "shipped with", "shipped via", "courier"],
            )
            .and_then(|name| Carrier::named(&fold(name)));
        }
    }
    if numbers.is_empty() {
        // A shop's order can be followed by its number alone. A carrier's
        // mail without one is about nothing in particular.
        return match base.order.is_some() {
            true => vec![base],
            false => Vec::new(),
        };
    }
    numbers
        .into_iter()
        .map(|mut tracking| {
            if tracking.carrier.is_none() {
                tracking.carrier = own.clone().or_else(|| base.carrier.clone());
            }
            Sighting {
                tracking: Some(tracking),
                ..base.clone()
            }
        })
        .collect()
}

/// The parcels of an order a shop marked up for machines, which reads the
/// same in every language.
pub fn marked(booking: &Booking) -> Vec<Sighting> {
    let Kind::Order(order) = &booking.kind else {
        return Vec::new();
    };
    if !booking.verified {
        return Vec::new();
    }
    let things: u32 = order.items.iter().map(|i| u32::from(i.quantity)).sum();
    let base = Sighting {
        order: order.number.clone(),
        shop: clean(&order.shop),
        title: order.items.first().and_then(|item| clean(&item.name)),
        count: u16::try_from(things + order.more).ok().filter(|n| *n > 0),
        trouble: match booking.state {
            State::Cancelled { .. } => Some(Trouble::Cancelled),
            _ => None,
        },
        ..Sighting::new(&booking.key.sender, booking.version_at)
    };
    let sightings = order.parcels.iter().take(PARCELS).map(|parcel| {
        let tracking = parcel.tracking.as_deref().and_then(|number| {
            let named = parcel.carrier.as_deref().unwrap_or_default();
            let mut tracking = carrier::labelled(number, &fold(named))?;
            if tracking.carrier.is_none() {
                tracking.carrier = clean(named).map(Carrier::Other);
            }
            Some(tracking)
        });
        Sighting {
            tracking,
            step: Some(parcel.step),
            due: due(parcel.from.as_ref(), parcel.until.as_ref()),
            track: parcel.track.clone(),
            ..base.clone()
        }
    });
    // One with neither number could not be told from the next.
    sightings
        .filter(|seen| seen.order.is_some() || seen.tracking.is_some())
        .collect()
}

fn due(from: Option<&Zoned>, until: Option<&Zoned>) -> Option<Due> {
    let last = until.or(from)?;
    let first = from.unwrap_or(last);
    let by = last.clock();
    Some(Due {
        first: first.day()?,
        last: last.day()?.max(first.day()?),
        from: first
            .clock()
            .filter(|from| first.day() == last.day() && by.is_some_and(|by| *from < by)),
        by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::booking::Day;

    /// A mail of Tuesday, December 15.
    struct Post<'a> {
        from: &'a str,
        name: &'a str,
        subject: &'a str,
        text: &'a str,
        links: &'a [(&'a str, &'a str)],
        verified: bool,
    }

    impl Default for Post<'_> {
        fn default() -> Self {
            Post {
                from: "hello@shop.example",
                name: "Example Shop",
                subject: "Your order has shipped",
                text: "",
                links: &[],
                verified: true,
            }
        }
    }

    fn found(post: Post<'_>) -> Vec<Sighting> {
        let links: Vec<(String, String)> = post
            .links
            .iter()
            .map(|(href, words)| (href.to_string(), words.to_string()))
            .collect();
        read(
            &Letter {
                from: post.from,
                from_name: post.name,
                subject: post.subject,
                text: post.text,
                links: &links,
                sent: NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
                at: 1000,
            },
            &Mail {
                from_domain: registrable(post.from).unwrap(),
                date: 1000,
                verified: post.verified,
            },
        )
    }

    fn one(post: Post<'_>) -> Sighting {
        let mut all = found(post);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    fn on(day: u32) -> Day {
        Day::of(NaiveDate::from_ymd_opt(2026, 12, day).unwrap())
    }

    #[test]
    fn a_shop_mail_gives_the_number_the_order_and_the_day() {
        let seen = one(Post {
            subject: "Your order #EX-1001 is on its way",
            text: "Good news, Dana!\nCarrier: UPS Ground\nTracking number:\n1Z 999 AA1 0123 4567 84\n\
                   Estimated delivery: Friday, December 18\nOrder number: EX-1001",
            links: &[("https://click.shop.example/t/1", "Track your package")],
            ..Post::default()
        });
        assert_eq!(seen.step, Some(Step::Shipped));
        assert_eq!(seen.order.as_deref(), Some("EX-1001"));
        assert_eq!(seen.shop.as_deref(), Some("Example Shop"));
        let tracking = seen.tracking.unwrap();
        assert_eq!(tracking.number, "1Z999AA10123456784");
        assert_eq!(tracking.carrier, Some(Carrier::Ups));
        assert_eq!(seen.due.unwrap().last, on(18));
        assert_eq!(
            seen.track.unwrap().as_str(),
            "https://click.shop.example/t/1"
        );
    }

    #[test]
    fn a_number_is_read_from_the_link_when_the_text_has_none() {
        let seen = one(Post {
            text: "Follow your parcel with the button below.",
            links: &[
                ("https://shop.example/help", "Help"),
                (
                    "https://click.shop.example/r?u=https%3A%2F%2Fwww.fedex.com%2Ffedextrack%2F%3Ftrknbr%3D000000000012",
                    "Track",
                ),
            ],
            ..Post::default()
        });
        assert_eq!(seen.tracking.unwrap().number, "000000000012");
    }

    /// The carriers share the form of the postal numbers, and hand some of
    /// their parcels to each other.
    #[test]
    fn the_carrier_whose_page_a_link_opens_has_the_parcel() {
        let seen = one(Post {
            text: "Tracking number: 9200100000000000000015",
            links: &[(
                "https://www.fedex.com/fedextrack/?trknbr=9200100000000000000015",
                "9200100000000000000015",
            )],
            ..Post::default()
        });
        assert_eq!(seen.tracking.unwrap().carrier, Some(Carrier::FedEx));
    }

    #[test]
    fn the_page_to_follow_a_parcel_on_is_known_by_the_words_of_its_link() {
        let track = |links: &[(&str, &str)]| {
            let seen = one(Post {
                text: "Order number: 1001",
                links,
                ..Post::default()
            });
            seen.track.map(|url| url.as_str().to_string())
        };
        let own = "https://shop.example/t/1";
        let service = "https://parcels.example/t/1";
        for (links, expected) in [
            (
                &[(service, "Track package"), (own, "TRACK MY ORDER")][..],
                Some(own),
            ),
            (
                &[(own, "View your order"), (service, "Track package")],
                Some(service),
            ),
            (
                &[(own, "Tracking preferences"), (service, "Track package")],
                Some(service),
            ),
            (&[(own, "See the shipment status")], Some(own)),
            // The connection keeps to itself what the link says.
            (&[("http://shop.example/t/1", "Track package")], Some(own)),
            (
                &[(own, "Do not track me"), (own, "Track your return")],
                None,
            ),
            (&[("mailto:hello@shop.example", "Track package")], None),
        ] {
            assert_eq!(track(links).as_deref(), expected, "{links:?}");
        }
    }

    #[test]
    fn a_number_written_in_groups_is_joined() {
        let number = |value: &str| {
            let text = format!("Tracking number: {value}");
            found(Post {
                text: &text,
                ..Post::default()
            })
            .into_iter()
            .filter_map(|seen| seen.tracking.map(|t| t.number))
            .collect::<Vec<_>>()
        };
        assert_eq!(number("PP 0000 1111 222"), ["PP00001111222"]);
        assert_eq!(number("AB 0000 1111 2GB."), ["AB000011112GB"]);
        assert_eq!(number("0000 1111 2222 and more"), ["000011112222"]);
        assert_eq!(number("FedEx 0000 0000 0012"), ["000000000012"]);
        assert_eq!(
            number("USPS 9400 1000 0000 0000 0000 06"),
            ["9400100000000000000006"],
            "the carrier's name is no part of it"
        );
        assert!(number("SENT BY MAIL").is_empty());
        assert!(number("TBD 12 December").is_empty());
    }

    #[test]
    fn one_mail_about_two_boxes_gives_two_parcels() {
        let seen = found(Post {
            text: "Order number: 1001\nTracking number: 1Z999AA10123456784\n\
                   Tracking number: 9400 1000 0000 0000 0000 06",
            ..Post::default()
        });
        let numbers: Vec<_> = seen
            .iter()
            .map(|s| s.tracking.as_ref().unwrap().number.as_str())
            .collect();
        assert_eq!(numbers, ["1Z999AA10123456784", "9400100000000000000006"]);
        assert!(seen.iter().all(|s| s.order.as_deref() == Some("1001")));
    }

    #[test]
    fn a_shop_that_only_gives_its_order_number_is_followed_by_it() {
        let seen = one(Post {
            subject: "Out For Delivery!",
            text: "GET READY\nItems from your order are out for delivery!\nOrder Number: EX_0001001\n\
                   Order Date: 12-10-2026",
            ..Post::default()
        });
        assert_eq!(seen.step, Some(Step::OutForDelivery));
        assert_eq!(seen.order.as_deref(), Some("EX_0001001"));
        assert_eq!(
            seen.due, None,
            "the day of the order is not the day it comes"
        );
    }

    #[test]
    fn a_carrier_says_in_its_first_sentence_where_the_parcel_is() {
        let subject = "USPS\u{ae} Expected Delivery by Tuesday, December 15, 2026 arriving by 9:00pm 9400100000000000000006";
        let post = |text| Post {
            from: "auto-reply@tracking.usps.com",
            name: "auto-reply",
            subject,
            text,
            ..Post::default()
        };
        let shipped = one(post(
            "Hello Dana Reyes,\nUSPS expects to deliver your package today by 9:00pm.\n\
             Tracking Number: 9400100000000000000006\nPackage Shipped from: Example Goods",
        ));
        assert_eq!(shipped.step, Some(Step::Shipped));
        assert_eq!(shipped.shipper.as_deref(), Some("Example Goods"));
        assert_eq!((&shipped.shop, &shipped.order), (&None, &None));
        assert_eq!(
            shipped.due,
            Some(Due {
                first: on(15),
                last: on(15),
                from: None,
                by: Some(21 * 60)
            })
        );
        let out = one(post(
            "Your item is out for delivery on December 15, 2026 at 9:41 am in SPRINGFIELD, IL 62701.\n\
             Tracking Number: 9400100000000000000006",
        ));
        assert_eq!(out.step, Some(Step::OutForDelivery));
        assert_eq!(out.strong(), shipped.strong());
    }

    #[test]
    fn a_carrier_reports_a_delivery_and_where_it_left_it() {
        let seen = one(Post {
            from: "auto-reply@tracking.usps.com",
            subject: "USPS\u{ae} Item Delivered, In/At Mailbox 9400100000000000000006",
            text: "Your item was delivered in or at the mailbox at 1:23 pm on December 15, 2026 in SPRINGFIELD, IL 62701.\n\
                   Tracking Number: 9400100000000000000006",
            ..Post::default()
        });
        assert_eq!(seen.step, Some(Step::Delivered));
        assert_eq!(
            seen.place.as_deref(),
            Some("Delivered in or at the mailbox")
        );
        let fedex = one(Post {
            from: "trackingupdates@fedex.com",
            subject: "FedEx Shipment 000000000012: Your package has been delivered",
            text: "Tracking number: 000000000012\nStatus: Delivered",
            ..Post::default()
        });
        assert_eq!(fedex.step, Some(Step::Delivered));
        assert_eq!(fedex.tracking.unwrap().carrier, Some(Carrier::FedEx));
    }

    #[test]
    fn a_carrier_that_could_not_deliver_or_is_late_says_so() {
        for (subject, trouble) in [
            ("Delivery exception for your package", Trouble::Delayed),
            ("Your package is delayed", Trouble::Delayed),
            ("We missed you: delivery attempted", Trouble::Attempted),
            (
                "Your package is being returned to sender",
                Trouble::Returned,
            ),
        ] {
            let seen = one(Post {
                from: "mcinfo@ups.com",
                subject,
                text: "Tracking Number: 1Z999AA10123456784",
                ..Post::default()
            });
            assert_eq!(
                (seen.step, seen.trouble),
                (None, Some(trouble)),
                "{subject}"
            );
        }
    }

    #[test]
    fn carriers_and_shops_have_many_ways_to_say_where_it_is() {
        use Step::{Delivered, OutForDelivery, ReadyForPickup, Shipped};
        const UPS: &str = "mcinfo@ups.com";
        const USPS: &str = "auto-reply@usps.com";
        const SHOP: &str = "orders@shop.example";
        for (from, subject, text, step, trouble) in [
            (
                UPS,
                "UPS Update: Follow Your Delivery on a Live Map",
                "Your package is out for delivery.",
                Some(OutForDelivery),
                None,
            ),
            (
                UPS,
                "UPS Update: Your Package Is Out for Delivery",
                "Your package will be delivered today by 7:00 PM.",
                Some(OutForDelivery),
                None,
            ),
            (
                UPS,
                "UPS Delivery Notification",
                "This notice confirms that the following shipment has been delivered.",
                Some(Delivered),
                None,
            ),
            (
                UPS,
                "UPS Update: Your package has been delivered to a UPS Access Point",
                "Pick up your package by December 22.",
                Some(ReadyForPickup),
                None,
            ),
            (
                UPS,
                "UPS Update: Your package will be delivered to a UPS Access Point",
                "",
                Some(Shipped),
                None,
            ),
            (
                UPS,
                "UPS Update: New Scheduled Delivery Date",
                "Your package is running late.",
                None,
                Some(Trouble::Delayed),
            ),
            (
                "noreply@dpd.co.uk",
                "Your parcel is coming today",
                "We'll deliver your parcel today between 10:30 and 11:30.",
                None,
                None,
            ),
            (
                USPS,
                "USPS\u{ae} Delivered, Front Door/Porch",
                "",
                Some(Delivered),
                None,
            ),
            (
                USPS,
                "USPS\u{ae} Delivered, To Original Sender",
                "Your item was delivered to the original sender.",
                None,
                Some(Trouble::Returned),
            ),
            (
                USPS,
                "USPS\u{ae} Notice Left",
                "Our driver attempted delivery and left a notice.",
                None,
                Some(Trouble::Attempted),
            ),
            (
                SHOP,
                "Your order has been handed to the carrier",
                "",
                Some(Shipped),
                None,
            ),
            (
                SHOP,
                "Your order was delivered to your neighbor",
                "",
                Some(Delivered),
                None,
            ),
            (
                SHOP,
                "Your package was delivered. Leave a review!",
                "",
                Some(Delivered),
                None,
            ),
            (
                SHOP,
                "Good news! Your order is on the move",
                "",
                Some(Shipped),
                None,
            ),
            (
                SHOP,
                "Your order is arriving today",
                "",
                Some(Shipped),
                None,
            ),
        ] {
            let text = format!("{text}\nTracking number: 1Z999AA10123456784");
            let seen = one(Post {
                from,
                subject,
                text: &text,
                ..Post::default()
            });
            assert_eq!((seen.step, seen.trouble), (step, trouble), "{subject}");
        }
    }

    /// Words that promise when they come first only set a time after it.
    #[test]
    fn a_time_after_the_news_leaves_it_news() {
        for (text, step) in [
            (
                "Your parcel is ready for pickup until December 22.",
                Step::ReadyForPickup,
            ),
            (
                "Your package is out for delivery and will arrive before 8:00 PM.",
                Step::OutForDelivery,
            ),
            (
                "Out for delivery, estimated delivery 2:00 PM",
                Step::OutForDelivery,
            ),
            ("Your package was delivered after 2:00 PM.", Step::Delivered),
        ] {
            let text = format!("{text}\nTracking number: 1Z999AA10123456784");
            let seen = one(Post {
                from: "mcinfo@ups.com",
                subject: "UPS Update: Notice left",
                text: &text,
                ..Post::default()
            });
            assert_eq!(seen.step, Some(step), "{text}");
        }
    }

    #[test]
    fn a_promise_is_no_news() {
        let number = "Tracking number: 1Z999AA10123456784";
        let step = |from, subject, text: &str| {
            let text = format!("{text}\n{number}");
            one(Post {
                from,
                subject,
                text: &text,
                ..Post::default()
            })
            .step
        };
        assert_eq!(
            step(
                "orders@shop.example",
                "Track your Example order",
                "We'll write again when your package is delivered. Your order has left our warehouse."
            ),
            Some(Step::Shipped)
        );
        assert_eq!(
            step(
                "mcinfo@ups.com",
                "We have your package",
                "We will let you know once your package has been delivered."
            ),
            None
        );
        let offer = Post {
            subject: "Know when your package is delivered",
            text: number,
            ..Post::default()
        };
        assert!(found(offer).is_empty());
    }

    #[test]
    fn a_bar_that_draws_the_way_does_not_say_where_the_parcel_is() {
        let step = |from, subject, text: &str| {
            let text = format!("{text}\nTracking number: 1Z999AA10123456784");
            one(Post {
                from,
                subject,
                text: &text,
                ..Post::default()
            })
            .step
        };
        let tomorrow = "UPS Update: Package Scheduled for Delivery Tomorrow";
        for bar in [
            "Label Created | On the Way | Out for Delivery | Delivered",
            "Shipped > Out for delivery > Delivered",
            "Out for Delivery Delivered",
            "Delivered\nOut for Delivery\nOn the Way\nLabel Created",
        ] {
            assert_eq!(
                step("mcinfo@ups.com", tomorrow, bar),
                Some(Step::Shipped),
                "{bar}"
            );
            assert_eq!(
                step("orders@shop.example", "Track your Example order", bar),
                None,
                "{bar}"
            );
        }
        // A line of the same words above the bar is the news.
        let news = "Out for delivery\nOrdered\nShipped\nOut for delivery\nDelivered";
        assert_eq!(
            step("orders@shop.example", "Track your Example order", news),
            Some(Step::OutForDelivery)
        );
        let sentence = "Your package was shipped, is out for delivery and will be delivered today.";
        assert_eq!(
            step("mcinfo@ups.com", tomorrow, sentence),
            Some(Step::OutForDelivery)
        );
    }

    #[test]
    fn ebay_names_the_item_and_the_carrier_but_no_number() {
        let post = |subject, text| Post {
            from: "ebay@ebay.com",
            name: "eBay",
            subject,
            text,
            ..Post::default()
        };
        let placed = one(post(
            "Order confirmed: Brass desk lamp, 1960s, with...",
            "Estimated: Sat, Dec 19 - Fri, Dec 25. Look out for an update.\nThanks for shopping!\n\
             Your order will ship to:\nDana Reyes\n12 High Street\nEstimated delivery:\nSat, Dec 19 - Fri, Dec 25\n\
             Order number:\n01-00000-00001",
        ));
        assert_eq!(placed.step, Some(Step::Ordered));
        assert_eq!(placed.order.as_deref(), Some("01-00000-00001"));
        assert_eq!(
            placed.title.as_deref(),
            Some("Brass desk lamp, 1960s, with\u{2026}")
        );
        let due = placed.due.unwrap();
        assert_eq!((due.first, due.last), (on(19), on(25)));

        let sent = one(post(
            "Your package is now with its carrier!",
            "\u{34f}Shipped with USPS\nStart tracking!\nOrder number:\n01-00000-00001",
        ));
        assert_eq!(sent.step, Some(Step::Shipped));
        assert_eq!(sent.carrier, Some(Carrier::Usps));
        assert_eq!(sent.title, None);
        assert_eq!(sent.weak(), placed.weak());

        let came = one(post(
            "\u{1f4e6}PACKAGE DELIVERED: Brass desk lamp, 1960s, with...",
            "Delivered on Mon, Dec 14 at 14:32 Local time\nYour package is here.\nOrder number:\n01-00000-00001",
        ));
        assert_eq!(came.step, Some(Step::Delivered));
        assert_eq!(came.weak(), placed.weak());

        // An item may be called anything.
        for subject in [
            "PACKAGE DELIVERED: Return ticket to Mars, a novel",
            "PACKAGE DELIVERED: Shipping label printer",
        ] {
            let came = one(post(subject, "Order number:\n01-00000-00001"));
            assert_eq!(came.step, Some(Step::Delivered), "{subject}");
            assert!(subject.ends_with(&came.title.unwrap()), "{subject}");
            assert!(!came.outgoing, "{subject}");
        }
    }

    #[test]
    fn a_vague_subject_is_settled_by_the_first_sentence() {
        let seen = one(Post {
            from: "ebay@ebay.com",
            subject: "\u{1f69a} Order update: Brass desk lamp",
            text: "Estimated delivery: Sat, Dec 19 - Fri, Dec 25\nHere we go! Your order is being prepared.\n\
                   Order number:\n01-00000-00001",
            ..Post::default()
        });
        assert_eq!(seen.step, None, "still at the shop");
        assert_eq!(seen.due.unwrap().last, on(25));
        let moving = one(Post {
            subject: "Track your Example order",
            text: "Your order is on its way\nOrder number: 1001",
            ..Post::default()
        });
        assert_eq!(moving.step, Some(Step::Shipped));
    }

    #[test]
    fn a_label_the_person_made_marks_the_parcel_as_sent_by_them() {
        let seen = one(Post {
            from: "noreply-ecns@usps.com",
            subject: "USPS - Click-N-Ship(R) Payment Confirmation",
            text: "Label number 9400 1000 0000 0000 0000 06",
            ..Post::default()
        });
        assert!(seen.outgoing);
        assert_eq!(
            seen.strong().as_deref(),
            Some("tracking:9400100000000000000006")
        );
    }

    #[test]
    fn mail_that_is_no_news_of_a_parcel_gives_nothing() {
        let text = "Order number: EX-1001\nTracking number: 1Z999AA10123456784";
        for (from, subject) in [
            ("hello@shop.example", "Your order is confirmed"),
            ("hello@shop.example", "Your return has shipped"),
            ("hello@shop.example", "Your refund is on its way"),
            ("hello@shop.example", "Your e-gift card has been delivered"),
            ("hello@shop.example", "Tickets delivered"),
            ("no-reply@doordash.com", "Your order was delivered"),
            ("hello@shop.example", "How was your last visit?"),
            (
                "informeddelivery@email.informeddelivery.usps.com",
                "Your Daily Digest for Tue, 12/15 is ready to view",
            ),
            ("hello@shop.example", "Review your order"),
            ("receipts@ups.com", "Your UPS receipt"),
            ("billing@fedex.com", "Your FedEx invoice is ready"),
        ] {
            let post = Post {
                from,
                subject,
                text,
                ..Post::default()
            };
            assert!(found(post).is_empty(), "{from} / {subject}");
        }
        let post = Post {
            text: "Free delivery on orders over 50.",
            ..Post::default()
        };
        assert!(found(post).is_empty(), "no number to follow it by");
    }

    #[test]
    fn a_marked_up_order_needs_no_words() {
        use crate::booking::{Item, Key, Links, Order, Parcel, Source, Tag, Zoned, time};
        let at = |text: &str| Zoned::new(time::parse(text).unwrap(), None);
        let order = |tracking: Option<&str>, carrier: &str| Booking {
            key: Key::new(Tag::Order, "loja.example", Some("PT-1001"), ""),
            kind: Kind::Order(Order {
                shop: "Loja Exemplo".into(),
                number: Some("PT-1001".into()),
                items: vec![Item {
                    name: "Candeeiro de mesa".into(),
                    image: None,
                    quantity: 2,
                    price: None,
                }],
                more: 1,
                parcels: vec![Parcel {
                    carrier: Some(carrier.into()),
                    tracking: tracking.map(str::to_string),
                    from: Some(at("2026-12-17T10:00:00")),
                    until: Some(at("2026-12-17T14:00:00")),
                    track: None,
                    step: Step::OutForDelivery,
                    steps: vec![],
                }],
                ..Default::default()
            }),
            state: State::Confirmed,
            source: Source::Markup,
            verified: true,
            version_at: 1000,
            links: Links::default(),
            before: vec![],
        };
        let seen = marked(&order(Some("EA123456785PT"), "CTT Expresso"));
        let [seen] = &seen[..] else {
            panic!("{seen:?}")
        };
        assert_eq!(seen.step, Some(Step::OutForDelivery));
        assert_eq!(seen.title.as_deref(), Some("Candeeiro de mesa"));
        assert_eq!(seen.count, Some(3));
        assert_eq!(seen.tracking.as_ref().unwrap().carrier, Some(Carrier::Ctt));
        let due = seen.due.unwrap();
        assert_eq!((due.last, due.from, due.by), (on(17), Some(600), Some(840)));
        // A carrier we have no page for keeps its name.
        let other = marked(&order(Some("XY0000000001"), "Correio Rápido"));
        let carrier = other[0].tracking.as_ref().unwrap().carrier.clone();
        assert_eq!(carrier, Some(Carrier::Other("Correio Rápido".into())));
        let by_order = marked(&order(None, "CTT"));
        assert_eq!(
            by_order[0].weak().as_deref(),
            Some("order:loja.example:PT-1001")
        );
        let stranger = Booking {
            verified: false,
            ..order(None, "CTT")
        };
        assert!(marked(&stranger).is_empty());
    }

    #[test]
    fn a_mail_nobody_vouches_for_gives_nothing() {
        let post = Post {
            text: "Tracking number: 1Z999AA10123456784",
            verified: false,
            ..Post::default()
        };
        assert!(found(post).is_empty());
    }

    #[test]
    fn a_service_that_writes_for_many_shops_keeps_them_apart() {
        let of = |address: &str, name| {
            let mail = Mail {
                from_domain: registrable(address).unwrap(),
                date: 1000,
                verified: true,
            };
            sender(&mail, address, name)
        };
        assert_eq!(
            of("orders@mail.shop.example", "Example Shop"),
            "shop.example"
        );
        assert_eq!(
            of("Support@shop.example", "Example Support"),
            "shop.example",
            "a shop with its own domain may write from any address of it"
        );
        let first = of("store+1@g.shopifyemail.com", "Example Shop");
        assert_eq!(first, of("Store+1@g.shopifyemail.com", "Example  Shop"));
        assert_ne!(first, of("store+2@g.shopifyemail.com", "Example Shop"));
        assert_ne!(
            of("no-reply@squarespace.info", "Example Shop"),
            of("no-reply@squarespace.info", "Linden Books")
        );
    }

    #[test]
    fn a_shop_cannot_sign_with_the_name_of_another() {
        let named = |name| {
            one(Post {
                name,
                text: "Order number: 1001",
                ..Post::default()
            })
            .shop
        };
        assert_eq!(named("Example Shop").as_deref(), Some("Example Shop"));
        for name in ["Amazon Delivery", "UPS", "eBay", "hello@bank.example", ""] {
            assert_eq!(named(name).as_deref(), Some("shop.example"), "{name}");
        }
    }

    #[test]
    fn an_order_number_is_not_any_word_after_order() {
        let read = |text: &str| order("Shipped", &lines(text, LINES));
        assert_eq!(read("Your order will ship to:\n12 High Street"), None);
        assert_eq!(read("Order #\n1001"), Some("1001".into()));
        assert_eq!(read("Order No. 2026/1001"), None, "no form we know");
        assert_eq!(
            read("[Order #1001](https://shop.example/o)"),
            Some("1001".into())
        );
        assert_eq!(order("Order 1001 has shipped", &[]), Some("1001".into()));
        assert_eq!(order("Your order has shipped", &[]), None);
    }

    #[test]
    fn the_sender_and_the_subject_decide_what_is_read() {
        for (from, subject) in [
            ("a@shop.example", "Your order has shipped"),
            ("a@shop.example", "Your package was delivered"),
            ("a@shop.example", "Track your Example order \u{1f4e6}"),
            (
                "mcinfo@ups.com",
                "UPS Update: Package Scheduled for Delivery Tomorrow",
            ),
            ("a@shop.example", "Shipment update"),
            ("auto-reply@usps.com", "Notice left"),
        ] {
            assert!(likely(from, subject), "{from} / {subject}");
        }
        for (from, subject) in [
            ("friend@mail.example", "Dinner on Friday?"),
            ("a@shop.example", "New in: lamps"),
            ("a@shop.example", "Your order is confirmed"),
            ("orders@ubereats.com", "Your order is on its way"),
            ("not an address", "Your order has shipped"),
        ] {
            assert!(!likely(from, subject), "{from} / {subject}");
        }
    }

    #[test]
    fn mail_from_amazon_is_left_out() {
        for domain in ["amazon.com", "amazon.co.uk", "mail.amazon.de"] {
            let from = format!("shipment@{domain}");
            assert!(left_out(&from), "{from}");
            for subject in ["Shipped: Desk lamp", "Your package was delivered"] {
                assert!(!likely(&from, subject), "{from} / {subject}");
            }
        }
        assert!(!left_out("orders@amazon-lamps.example"));
    }
}
