//! The carriers a parcel comes with, the numbers they give it, and the
//! page each one shows it on.
//!
//! A number is taken for a tracking number when the mail names it as one,
//! when it stands in a link to the carrier's own page, or when its shape
//! and its check digit leave no doubt. Twelve digits on their own are an
//! invoice as easily as a FedEx number, so they are never enough.

use serde::{Deserialize, Serialize};

use crate::booking::{HttpsUrl, registrable};

/// Who brings a parcel. The store holds the name, so a carrier this build
/// does not know keeps the one its mail gave.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Carrier {
    Usps,
    Ups,
    FedEx,
    Dhl,
    Amazon,
    OnTrac,
    CanadaPost,
    RoyalMail,
    Evri,
    Dpd,
    Gls,
    Ctt,
    AustraliaPost,
    Other(String),
}

/// A carrier, its name, the names other mail calls it by, folded, and the
/// registrable domains it writes from and shows parcels on, its own first.
struct Known {
    carrier: Carrier,
    name: &'static str,
    called: &'static [&'static str],
    domains: &'static [&'static str],
}

static KNOWN: [Known; 13] = [
    Known {
        carrier: Carrier::Usps,
        name: "USPS",
        called: &["usps", "united states postal service"],
        domains: &["usps.com"],
    },
    Known {
        carrier: Carrier::Ups,
        name: "UPS",
        called: &["ups", "united parcel service"],
        domains: &["ups.com"],
    },
    Known {
        carrier: Carrier::FedEx,
        name: "FedEx",
        called: &["fedex", "federal express"],
        domains: &["fedex.com"],
    },
    Known {
        carrier: Carrier::Dhl,
        name: "DHL",
        called: &["dhl"],
        domains: &["dhl.com", "dhl.de", "dhlparcel.co.uk", "dhlglobalmail.com"],
    },
    Known {
        carrier: Carrier::Amazon,
        name: "Amazon",
        called: &["amazon logistics"],
        domains: &[],
    },
    Known {
        carrier: Carrier::OnTrac,
        name: "OnTrac",
        called: &["ontrac", "lasership"],
        domains: &["ontrac.com", "lasership.com"],
    },
    Known {
        carrier: Carrier::CanadaPost,
        name: "Canada Post",
        called: &["canada post"],
        domains: &["canadapost.ca", "canadapost-postescanada.ca"],
    },
    Known {
        carrier: Carrier::RoyalMail,
        name: "Royal Mail",
        called: &["royal mail"],
        domains: &["royalmail.com"],
    },
    Known {
        carrier: Carrier::Evri,
        name: "Evri",
        called: &["evri"],
        domains: &["evri.com"],
    },
    Known {
        carrier: Carrier::Dpd,
        name: "DPD",
        called: &["dpd"],
        domains: &["dpd.com", "dpd.de", "dpd.co.uk", "dpd.fr"],
    },
    Known {
        carrier: Carrier::Gls,
        name: "GLS",
        called: &["gls"],
        domains: &["gls-group.com", "gls-group.eu"],
    },
    Known {
        carrier: Carrier::Ctt,
        name: "CTT",
        called: &["ctt", "ctt expresso"],
        domains: &["ctt.pt"],
    },
    Known {
        carrier: Carrier::AustraliaPost,
        name: "Australia Post",
        called: &["australia post", "auspost"],
        domains: &["auspost.com.au"],
    },
];

impl From<String> for Carrier {
    fn from(name: String) -> Carrier {
        KNOWN
            .iter()
            .find(|k| k.name == name)
            .map_or(Carrier::Other(name), |k| k.carrier.clone())
    }
}

impl From<Carrier> for String {
    fn from(carrier: Carrier) -> String {
        match carrier {
            Carrier::Other(name) => name,
            known => known.name().to_string(),
        }
    }
}

impl Carrier {
    /// The name a person reads. Carriers write theirs the same way in
    /// every language.
    pub fn name(&self) -> &str {
        match self {
            Carrier::Other(name) => name,
            known => KNOWN
                .iter()
                .find(|k| k.carrier == *known)
                .map_or("", |k| k.name),
        }
    }

    /// The registrable domain that is the carrier's own, which its logo is
    /// looked up by.
    pub fn domain(&self) -> Option<&'static str> {
        KNOWN
            .iter()
            .find(|k| k.carrier == *self)?
            .domains
            .first()
            .copied()
    }

    /// What stands for the carrier where there is no logo: its name when
    /// that is an abbreviation ("UPS"), or else the first letters of its
    /// first two words ("RM").
    pub fn initials(&self) -> String {
        let mut words = self.name().split_whitespace();
        let first = words.next().unwrap_or_default();
        let capital = |c: char| c.is_uppercase() || c.is_ascii_digit();
        if (2..=4).contains(&first.chars().count()) && first.chars().all(capital) {
            return first.to_string();
        }
        std::iter::once(first)
            .chain(words.next())
            .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
            .flat_map(char::to_uppercase)
            .collect()
    }

    /// The carrier that writes from this registrable domain.
    pub fn of_domain(domain: &str) -> Option<Carrier> {
        KNOWN
            .iter()
            .find(|k| k.domains.contains(&domain))
            .map(|k| k.carrier.clone())
    }

    /// The first carrier `folded` names, in text folded as subjects are.
    pub fn named(folded: &str) -> Option<Carrier> {
        KNOWN
            .iter()
            .flat_map(|k| k.called.iter().map(move |name| (k, name)))
            .filter_map(|(k, name)| Some((folded.find(&format!(" {name} "))?, k)))
            .min_by_key(|(at, _)| *at)
            .map(|(_, k)| k.carrier.clone())
    }

    /// The carrier's own page about the parcel with this number.
    pub fn page(&self, number: &str) -> Option<HttpsUrl> {
        // Only letters and digits ever stand in a number, so nothing in it
        // can change the address around it.
        if !plausible(number) {
            return None;
        }
        let page = match self {
            Carrier::Usps => {
                format!("https://tools.usps.com/go/TrackConfirmAction?tLabels={number}")
            }
            Carrier::Ups => format!("https://www.ups.com/track?tracknum={number}"),
            Carrier::FedEx => format!("https://www.fedex.com/fedextrack/?trknbr={number}"),
            Carrier::Dhl => format!(
                "https://www.dhl.com/global-en/home/tracking.html?tracking-id={number}&submit=1"
            ),
            Carrier::Amazon => format!("https://track.amazon.com/tracking/{number}"),
            Carrier::OnTrac => format!("https://www.ontrac.com/tracking/?number={number}"),
            Carrier::CanadaPost => format!(
                "https://www.canadapost-postescanada.ca/track-reperage/en#/search?searchFor={number}"
            ),
            // The form Royal Mail asks others to link with.
            Carrier::RoyalMail => {
                format!("https://www.royalmail.com/portal/rm/track?trackNumber={number}")
            }
            Carrier::Evri => format!("https://www.evri.com/track/parcel/{number}/details"),
            Carrier::Dpd => format!("https://tracking.dpd.de/status/en_US/parcel/{number}"),
            Carrier::Gls => format!("https://gls-group.com/track/{number}"),
            Carrier::Ctt => format!(
                "https://www.ctt.pt/feapl_2/app/open/objectSearch/objectSearch.jspx?objects={number}"
            ),
            Carrier::AustraliaPost => {
                format!("https://auspost.com.au/mypost/track/details/{number}")
            }
            Carrier::Other(_) => return None,
        };
        HttpsUrl::parse(&page)
    }

    /// Whether this carrier hands out numbers of this shape.
    pub(super) fn fits(&self, number: &str) -> bool {
        let digits = number.bytes().all(|b| b.is_ascii_digit());
        let len = number.len();
        match self {
            Carrier::Usps => (digits && (20..=34).contains(&len)) || is_postal(number),
            Carrier::Ups => is_ups(number),
            Carrier::FedEx => digits && matches!(len, 12 | 14 | 15 | 20 | 22 | 34),
            Carrier::Dhl => plausible(number) && len >= 10,
            Carrier::Amazon => is_amazon(number),
            _ => plausible(number),
        }
    }
}

/// A number and the carrier it belongs to, when that is known.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tracking {
    pub number: String,
    pub carrier: Option<Carrier>,
}

impl Tracking {
    /// The key that names the parcel with this number and no other.
    pub fn key(&self) -> String {
        format!("tracking:{}", self.number)
    }
}

/// A number as its carrier writes it: capitals and digits, with the spaces
/// and dashes that group it for reading taken out.
pub fn tidy(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | '-'))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Whether a tidied number may be a tracking number at all.
pub fn plausible(number: &str) -> bool {
    (8..=35).contains(&number.len())
        && number
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && number.bytes().filter(u8::is_ascii_digit).count() >= 6
}

fn digit(byte: u8) -> u32 {
    u32::from(byte - b'0')
}

/// `1Z`, fifteen letters and digits and a check digit.
fn is_ups(number: &str) -> bool {
    let Some(rest) = number.strip_prefix("1Z").map(str::as_bytes) else {
        return false;
    };
    if rest.len() != 16 || !rest[15].is_ascii_digit() || !plausible(number) {
        return false;
    }
    let sum: u32 = rest[..15]
        .iter()
        .enumerate()
        .map(|(at, byte)| {
            let value = match byte {
                b'0'..=b'9' => digit(*byte),
                _ => (u32::from(*byte) + 10 - 63) % 10,
            };
            if at % 2 == 1 { value * 2 } else { value }
        })
        .sum();
    (10 - sum % 10) % 10 == digit(rest[15])
}

/// The check digit most long numbers end in: every other digit from the
/// right counts three times.
fn checks_mod_ten(number: &str) -> bool {
    let bytes = number.as_bytes();
    let Some((last, rest)) = bytes.split_last() else {
        return false;
    };
    let sum: u32 = rest
        .iter()
        .rev()
        .enumerate()
        .map(|(at, b)| digit(*b) * if at % 2 == 0 { 3 } else { 1 })
        .sum();
    (10 - sum % 10) % 10 == digit(*last)
}

/// The 22 digits of a USPS label, which begin with 92 to 95.
fn is_usps(number: &str) -> bool {
    number.len() == 22
        && number.bytes().all(|b| b.is_ascii_digit())
        && ["92", "93", "94", "95"]
            .iter()
            .any(|p| number.starts_with(p))
        && checks_mod_ten(number)
}

/// The number the world's posts share: two letters, nine digits of which
/// the last is a check digit, and the country that sent it.
fn is_postal(number: &str) -> bool {
    let bytes = number.as_bytes();
    if bytes.len() != 13
        || !bytes[..2].iter().all(u8::is_ascii_uppercase)
        || !bytes[2..11].iter().all(u8::is_ascii_digit)
        || !bytes[11..].iter().all(u8::is_ascii_uppercase)
    {
        return false;
    }
    let sum: u32 = bytes[2..10]
        .iter()
        .zip([8, 6, 4, 2, 3, 5, 9, 7])
        .map(|(b, weight)| digit(*b) * weight)
        .sum();
    let check = match 11 - sum % 11 {
        10 => 0,
        11 => 5,
        other => other,
    };
    check == digit(bytes[10])
}

/// `TBA` and twelve digits: a parcel Amazon brings itself.
fn is_amazon(number: &str) -> bool {
    number
        .strip_prefix("TBA")
        .is_some_and(|rest| rest.len() == 12 && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// A USPS number without the ZIP code its label may have before it: `420`
/// and five or nine digits.
fn without_zip(number: &str) -> &str {
    let bare = |zip: usize| number.get(3 + zip..).filter(|rest| is_usps(rest));
    match number.starts_with("420") {
        true => bare(5).or_else(|| bare(9)).unwrap_or(number),
        false => number,
    }
}

/// The carrier of a number that proves itself, whatever stands around it.
pub fn proven(number: &str) -> Option<Tracking> {
    let number = without_zip(number);
    let carrier = if is_ups(number) {
        Some(Carrier::Ups)
    } else if is_usps(number) {
        Some(Carrier::Usps)
    } else if is_amazon(number) {
        Some(Carrier::Amazon)
    } else if is_postal(number) {
        match &number[11..] {
            "US" => Some(Carrier::Usps),
            "CA" => Some(Carrier::CanadaPost),
            "GB" => Some(Carrier::RoyalMail),
            "AU" => Some(Carrier::AustraliaPost),
            "PT" => Some(Carrier::Ctt),
            _ => None,
        }
    } else {
        return None;
    };
    Some(Tracking {
        number: number.to_string(),
        carrier,
    })
}

/// Undoes percent-encoding, or `None` when there was none to undo.
pub(super) fn decoded(text: &str) -> Option<String> {
    if !text.contains('%') {
        return None;
    }
    let bytes = text.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = (bytes[at] == b'%' && at + 2 < bytes.len())
            .then(|| Some(hex(bytes[at + 1])? * 16 + hex(bytes[at + 2])?))
            .flatten();
        match pair {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// The most addresses one link is searched for.
const WRAPPED: usize = 8;

/// The `https` addresses in a link: itself, and every one that a click
/// counter or a link checker wrapped in it.
pub fn unwrapped(href: &str) -> Vec<String> {
    let mut found = vec![href.to_string()];
    let mut at = 0;
    while let Some(link) = found.get(at).cloned() {
        at += 1;
        // Encoded, as one part of the link around it.
        let parts = link.split(['/', '?', '&', '#', ';']).filter_map(|part| {
            let value = part.split_once('=').map(|(_, value)| value);
            encoded_address(part).or_else(|| encoded_address(value?))
        });
        // As it is, and then nothing tells where it ends.
        let plain = link.match_indices("https://").map(|(at, _)| at);
        let plain = plain.filter(|at| *at > 0).take(WRAPPED);
        let plain = plain.map(|at| link[at..].to_string());
        for inner in parts.chain(plain) {
            if found.len() < WRAPPED && !found.contains(&inner) {
                found.push(inner);
            }
        }
    }
    found
}

/// The address that percent-encoded text holds, encoded up to three times.
fn encoded_address(text: &str) -> Option<String> {
    let mut text = decoded(text)?;
    for _ in 0..2 {
        if text.starts_with("https://") {
            break;
        }
        text = decoded(&text)?;
    }
    text.starts_with("https://").then_some(text)
}

/// The number in a link to a carrier's own tracking page.
pub fn from_link(href: &str) -> Option<Tracking> {
    all_in_link(href).into_iter().next()
}

/// Every number in such a link, the first one first. The help and the
/// unsubscribe links of the same mail carry figures too, so one that does
/// not prove itself counts only where such a page keeps its number.
pub(super) fn all_in_link(href: &str) -> Vec<Tracking> {
    let numbers = unwrapped(href).iter().find_map(|link| {
        let url = HttpsUrl::parse(link)?;
        let carrier = Carrier::of_domain(&registrable(url.host())?)?;
        let rest = &url.as_str()[8..];
        let text = decoded(rest).unwrap_or_else(|| rest.to_string());
        // Whether a part of the path so far was about tracking.
        let mut tracks = false;
        let numbers: Vec<(u8, String)> = text
            .split(['/', '?', '&', '#', ',', ';', '*'])
            .skip(1)
            .filter_map(|part| {
                let (name, value) = part.split_once('=').unwrap_or(("", part));
                let name = name.to_ascii_lowercase();
                let holds = match name.as_str() {
                    "" => tracks,
                    name => is_about_tracking(name),
                };
                let may_hold = tracks && HOLDS.contains(&name.as_str());
                tracks |= name.is_empty() && is_about_tracking(&value.to_ascii_lowercase());
                let number = tidy(value.trim_matches(|c: char| !c.is_ascii_alphanumeric()));
                if !plausible(&number) || !carrier.fits(&number) {
                    return None;
                }
                match proven(&number) {
                    Some(proven) => Some((0, proven.number)),
                    None if holds => Some((1, number)),
                    None => may_hold.then_some((2, number)),
                }
            })
            .collect();
        // The surest of them.
        let least = numbers.iter().map(|(doubt, _)| *doubt).min()?;
        let sure = numbers
            .into_iter()
            .filter(move |(doubt, _)| *doubt == least);
        Some(sure.map(move |(_, number)| Tracking {
            number,
            carrier: Some(carrier.clone()),
        }))
    });
    let mut found: Vec<Tracking> = Vec::new();
    for tracking in numbers.into_iter().flatten() {
        if !found.contains(&tracking) {
            found.push(tracking);
        }
    }
    found
}

/// Names that hold the number on a tracking page, and anything elsewhere.
const HOLDS: [&str; 6] = ["con", "match", "number", "query", "reference", "searchfor"];

/// Whether a part of an address, in lower case, is about following a
/// parcel, as `tLabels`, `trknbr`, `parcel` and `track-your-item` are.
pub(super) fn is_about_tracking(name: &str) -> bool {
    const WORDS: [&str; 10] = [
        "awb",
        "consignment",
        "idc",
        "label",
        "object",
        "parcel",
        "piece",
        "track",
        "trk",
        "verfolg",
    ];
    WORDS.iter().any(|word| name.contains(word))
}

/// The tracking number a label names, `Tracking number: 9400 1…`. `folded`
/// is the text around it, which may name the carrier.
pub fn labelled(value: &str, folded: &str) -> Option<Tracking> {
    let number = tidy(value.trim_matches(|c: char| !c.is_ascii_alphanumeric()));
    if !plausible(&number) {
        return None;
    }
    if let Some(found) = proven(&number) {
        return Some(found);
    }
    let carrier = Carrier::named(folded).filter(|carrier| carrier.fits(&number));
    Some(Tracking { number, carrier })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carrier(number: &str) -> Option<Option<Carrier>> {
        proven(number).map(|t| t.carrier)
    }

    #[test]
    fn a_carrier_without_a_logo_has_letters_to_stand_for_it() {
        let letters = |name: &str| Carrier::from(name.to_string()).initials();
        for (name, initials) in [
            ("UPS", "UPS"),
            ("USPS", "USPS"),
            ("FedEx", "F"),
            ("Royal Mail", "RM"),
            ("Swift Courier", "SC"),
            ("swift courier of the north", "SC"),
            ("4PX Express", "4PX"),
            ("LONGHAUL", "L"),
            ("\"Nord\" Post", "NP"),
            ("ヤマト運輸", "ヤ"),
            ("", ""),
            ("- -", ""),
        ] {
            assert_eq!(letters(name), initials, "{name}");
        }
    }

    #[test]
    fn a_carrier_writes_from_its_own_domain() {
        for known in &KNOWN {
            let Some(domain) = known.carrier.domain() else {
                assert_eq!(known.carrier, Carrier::Amazon, "has no domain here");
                continue;
            };
            assert_eq!(Carrier::of_domain(domain), Some(known.carrier.clone()));
        }
        assert_eq!(Carrier::Other("Swift Courier".into()).domain(), None);
    }

    #[test]
    fn a_check_digit_proves_a_number() {
        // Made up, or from the carriers' own guides.
        assert_eq!(carrier("1Z999AA10123456784"), Some(Some(Carrier::Ups)));
        assert_eq!(carrier("9400100000000000000005"), None, "wrong check digit");
        assert_eq!(carrier("9400100000000000000006"), Some(Some(Carrier::Usps)));
        for zip in ["42000000", "420000000000"] {
            let found = proven(&format!("{zip}9400100000000000000006")).unwrap();
            assert_eq!(found.number, "9400100000000000000006", "without its ZIP");
        }
        assert_eq!(carrier("EA123456785US"), Some(Some(Carrier::Usps)));
        assert_eq!(carrier("RR473124829GB"), Some(Some(Carrier::RoyalMail)));
        assert_eq!(
            carrier("RR473124829SE"),
            Some(None),
            "a post we have no page for"
        );
        assert_eq!(carrier("TBA000000000001"), Some(Some(Carrier::Amazon)));
    }

    #[test]
    fn one_wrong_digit_and_a_bare_number_prove_nothing() {
        for number in [
            "1Z999AA10123456785",
            "1Z999AA1012345678",
            "9400100000000000000007",
            "9100100000000000000006",
            "RR473124828GB",
            "TBA00000000001",
            "123456789012",
            // Of the right length, with marks where letters go.
            "1Z000.000000000000",
            "1Z999AA1/123456784",
            "1Z\u{e9}99AA1012345678",
            "",
        ] {
            assert_eq!(proven(number), None, "{number}");
        }
    }

    #[test]
    fn a_number_loses_the_spaces_and_dashes_that_group_it() {
        assert_eq!(
            tidy("9400 1000 0000 0000 0000 06"),
            "9400100000000000000006"
        );
        assert_eq!(tidy("1z-999aa1-0123456784"), "1Z999AA10123456784");
        assert!(plausible("GFUS0100000000001"));
        assert!(!plausible("ABCDEFGHIJ"), "letters alone are a word");
        assert!(!plausible("1234567"), "too short");
    }

    #[test]
    fn a_link_to_the_carrier_gives_its_number() {
        for (link, name, number) in [
            (
                "https://tools.usps.com/go/TrackConfirmAction?tLabels=9400100000000000000006",
                "USPS",
                "9400100000000000000006",
            ),
            (
                "https://www.ups.com/track?loc=en_US&tracknum=1Z999AA10123456784&requester=ST/",
                "UPS",
                "1Z999AA10123456784",
            ),
            (
                "https://www.fedex.com/fedextrack/?trknbr=000000000012&trkqual=1",
                "FedEx",
                "000000000012",
            ),
            (
                "https://www.evri.com/track/parcel/H00AAA0000000001/details",
                "Evri",
                "H00AAA0000000001",
            ),
            // A click counter around it, encoded once and twice.
            (
                "https://click.shop.example/r?u=https%3A%2F%2Fwww.ups.com%2Ftrack%3Ftracknum%3D1Z999AA10123456784&x=1",
                "UPS",
                "1Z999AA10123456784",
            ),
            (
                "https://safe.example/?url=https%3A%2F%2Fclick.example%2F%3Fu%3Dhttps%253A%252F%252Fwww.ups.com%252Ftrack%253Ftracknum%253D1Z999AA10123456784",
                "UPS",
                "1Z999AA10123456784",
            ),
            // One that names a second address after it, and one that is not
            // encoded at all.
            (
                "https://click.shop.example/r?u=https%3A%2F%2Fwww.fedex.com%2Ffedextrack%2F%3Ftrknbr%3D000000000012&fallback=https%3A%2F%2Fshop.example%2Fhelp",
                "FedEx",
                "000000000012",
            ),
            (
                "https://click.shop.example/r?u=https://www.fedex.com/fedextrack/?trknbr=000000000012",
                "FedEx",
                "000000000012",
            ),
            // In the path of the link around it, and between the marks of a
            // link checker.
            (
                "https://count.example/L0/https:%2F%2Fwww.fedex.com%2Ffedextrack%2F%3Ftrknbr=000000000012%26x=1/1/0100",
                "FedEx",
                "000000000012",
            ),
            (
                "https://safe.example/v3/__https://www.fedex.com/fedextrack/?trknbr=000000000012__;!!A1b2$",
                "FedEx",
                "000000000012",
            ),
            // The label's number with the ZIP code before it.
            (
                "https://tools.usps.com/go/TrackConfirmAction?tLabels=420000009400100000000000000006",
                "USPS",
                "9400100000000000000006",
            ),
            // A name that is always the number's goes before one that may be.
            (
                "https://www.fedex.com/fedextrack/?reference=202612151234&trknbr=000000000012",
                "FedEx",
                "000000000012",
            ),
            // The other places a page keeps its number.
            (
                "https://www.dhl.de/de/privatkunden/pakete-empfangen/verfolgen.html?lang=de&idc=00340000000000000012",
                "DHL",
                "00340000000000000012",
            ),
            (
                "https://track.dpd.co.uk/parcels/15500000000012*20001",
                "DPD",
                "15500000000012",
            ),
            (
                "https://gls-group.eu/EU/en/parcel-tracking?match=00000000012",
                "GLS",
                "00000000012",
            ),
            (
                "https://www.ontrac.com/tracking/?number=D10000000000012",
                "OnTrac",
                "D10000000000012",
            ),
        ] {
            let found = from_link(link).unwrap_or_else(|| panic!("{link}"));
            assert_eq!(found.number, number, "{link}");
            assert_eq!(found.carrier.unwrap().name(), name, "{link}");
        }
    }

    #[test]
    fn a_link_elsewhere_or_without_a_number_gives_none() {
        for link in [
            "https://www.ups.com/us/en/home.page",
            "https://www.usps.com/manage/welcome.htm",
            "https://ups.com.track.example/track?tracknum=1Z999AA10123456784",
            "http://www.ups.com/track?tracknum=1Z999AA10123456784",
            "https://shop.example/track/1Z999AA10123456784",
            // What the foot of a carrier's mail links to.
            "https://www.dhl.com/en/unsubscribe?mid=2026121501",
            "https://www.fedex.com/preferences?cid=202612151234",
            "https://www.royalmail.com/help?ref=12345678",
            "https://www.dhl.com/global-en/home/tracking.html?mid=2026121501",
            "https://click.shop.example/r?u=https%3A%2F%2Fwww.dhl.com%2Fglobal-en%2Fhome%2Ftracking.html&number=2026121501",
            "https://%",
            "https://shop.example/a%zz?b=%&c=100%",
            "",
        ] {
            assert_eq!(from_link(link), None, "{link}");
        }
    }

    #[test]
    fn every_page_of_a_carrier_gives_its_number_back() {
        // A number no check digit proves, in the page's own address.
        for (carrier, number) in [
            (Carrier::Usps, "42000000940000000000000000000001"),
            (Carrier::Ups, "1Z999AA10123456784"),
            (Carrier::FedEx, "000000000012"),
            (Carrier::Dhl, "0000000012"),
            (Carrier::OnTrac, "D10000000000012"),
            (Carrier::CanadaPost, "0000000000000012"),
            (Carrier::RoyalMail, "00000000000012AB"),
            (Carrier::Evri, "H00AAA0000000001"),
            (Carrier::Dpd, "15500000000012"),
            (Carrier::Gls, "00000000012"),
            (Carrier::Ctt, "DA000000012PT"),
            (Carrier::AustraliaPost, "ABC0000000012"),
        ] {
            let page = carrier.page(number).unwrap();
            let found = from_link(page.as_str()).unwrap_or_else(|| panic!("{}", page.as_str()));
            assert_eq!(
                (found.number.as_str(), found.carrier),
                (number, Some(carrier))
            );
        }
    }

    #[test]
    fn a_labelled_number_takes_the_carrier_its_mail_names() {
        let read = |value: &str, around: &str| {
            labelled(value, &crate::booking::fold(around))
                .map(|t| (t.number, t.carrier.map(|c| c.name().to_string())))
        };
        assert_eq!(
            read("000000000012.", "Shipped with FedEx Ground"),
            Some(("000000000012".into(), Some("FedEx".into())))
        );
        assert_eq!(
            read("9400 1000 0000 0000 0000 06", "Shipped with FedEx"),
            Some(("9400100000000000000006".into(), Some("USPS".into()))),
            "the number says more than the words"
        );
        assert_eq!(
            read("GFUS0100000000001", "On its way"),
            Some(("GFUS0100000000001".into(), None))
        );
        assert_eq!(read("coming soon", "FedEx"), None);
        assert_eq!(
            read("Dana Reyes, 12345678", "FedEx"),
            None,
            "words around it"
        );
    }

    #[test]
    fn every_carrier_shows_a_number_on_its_own_site() {
        for known in &KNOWN {
            let page = known.carrier.page("1Z999AA10123456784").unwrap();
            let domain = registrable(page.host()).unwrap();
            assert!(
                known.domains.contains(&domain.as_str()) || domain == "amazon.com",
                "{}",
                known.name
            );
            assert_eq!(Carrier::from(known.name.to_string()), known.carrier);
            assert!(page.as_str().contains("1Z999AA10123456784"));
        }
        assert_eq!(Carrier::Usps.page("1&x=<script>"), None);
        assert_eq!(
            Carrier::Other("Gofo".into()).page("GFUS0100000000001"),
            None
        );
    }

    #[test]
    fn a_name_in_the_text_is_a_whole_word() {
        let named = |text: &str| Carrier::named(&crate::booking::fold(text));
        assert_eq!(named("Sent by UPS Ground"), Some(Carrier::Ups));
        assert_eq!(named("Upstairs, groups and cups"), None);
        assert_eq!(
            named("FedEx, then USPS"),
            Some(Carrier::FedEx),
            "the first one"
        );
    }
}
