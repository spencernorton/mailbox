//! The words about a carrier that writes of a delivery only once the person
//! asks for it: the offer over the parcels nobody reported, the steps that
//! turn its mails on, and whether they come.

use chrono::NaiveDate;
use mailrs_domain::EpochMillis;
use mailrs_domain::booking::Day;
use mailrs_domain::parcel::notices::silent;
use mailrs_domain::parcel::{Carrier, Coming, Notices};
use mailrs_domain::translate::{fill, fill_plural, gettext};
use mailrs_store::parcels::{self as store, Row};

use super::{Mail, Mood, day_words};

/// What the store knows of the mails of each carrier that has to be asked.
pub fn load(conn: &rusqlite::Connection) -> mailrs_store::Result<Vec<(Carrier, Notices)>> {
    Carrier::with_notices()
        .map(|carrier| {
            let notices = store::notices(conn, &carrier)?;
            Ok((carrier, notices))
        })
        .collect()
}

/// What stands over the parcels nobody reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub carrier: Carrier,
    pub title: String,
    pub body: String,
}

/// The offer to turn on the mails of a carrier whose parcels go by without
/// one. The person can put it away.
pub fn offer(
    rows: &[(Row, Option<Mail>)],
    known: &[(Carrier, Notices)],
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> Option<Offer> {
    let parcels = || rows.iter().map(|(row, _)| &row.parcel);
    known.iter().find_map(|(carrier, notices)| {
        silent(carrier, parcels(), today, &day_of).next()?;
        let (title, body) = match notices.coming(carrier, parcels(), today, &day_of) {
            _ if notices.declined => return None,
            Coming::Off => (
                gettext("{carrier} can tell you when a package is delivered"),
                gettext("Turn on its delivery mails once, in your own {carrier} account."),
            ),
            Coming::Missing(_) => (
                gettext("{carrier} did not tell you of these deliveries"),
                gettext("Go through the steps again. The mails may be off, or go to an address that is not in Penguin Mail."),
            ),
            Coming::Awaited(_) | Coming::On(_) => return None,
        };
        let named = |text: String| fill(&text, &[("carrier", carrier.name())]);
        Some(Offer {
            carrier: carrier.clone(),
            title: named(title),
            body: named(body),
        })
    })
}

/// How things stand with the mails of one carrier.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    pub coming: Coming,
    /// The address the carrier writes to about parcels already, when Penguin
    /// Mail has such a mail.
    pub address: Option<String>,
}

pub fn standing(
    conn: &rusqlite::Connection,
    carrier: &Carrier,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> mailrs_store::Result<Standing> {
    let rows = store::list(conn)?;
    let parcels = rows.iter().map(|row| &row.parcel);
    let coming = store::notices(conn, carrier)?.coming(carrier, parcels, today, day_of);
    Ok(Standing {
        coming,
        address: store::written_to(conn, carrier)?,
    })
}

/// The name of the steps, on the button that opens them and over them.
pub fn title(carrier: &Carrier) -> String {
    fill(
        &gettext("Connect {carrier}"),
        &[("carrier", carrier.name())],
    )
}

/// One line that says how things stand, and how that feels.
pub fn line(
    carrier: &Carrier,
    coming: Coming,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> (String, Mood) {
    let on = |said: String, at: EpochMillis| {
        let when = day_of(at).date().map(|day| day_words(day, today));
        fill(&said, &[("when", &when.unwrap_or_default())])
    };
    match coming {
        Coming::Off => (
            fill(
                &gettext(
                    "{carrier} mails you when a package is delivered, once you turn that on in your own account.",
                ),
                &[("carrier", carrier.name())],
            ),
            Mood::Plain,
        ),
        Coming::Awaited(at) => (
            on(
                gettext("Set up {when}. The next delivery shows whether it works."),
                at,
            ),
            Mood::Plain,
        ),
        Coming::On(at) => (
            on(
                gettext("Connected. The last delivery mail came {when}."),
                at,
            ),
            Mood::Good,
        ),
        Coming::Missing(count) => (
            fill_plural(
                "No delivery mail came for {count} package. Go through the steps again.",
                "No delivery mail came for {count} packages. Go through the steps again.",
                count,
                &[("count", &count.to_string())],
            ),
            Mood::Trouble,
        ),
    }
}

/// What to do on the page of a carrier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steps {
    pub intro: String,
    /// The button that opens the page, which goes with the first step.
    pub open: String,
    pub page: &'static str,
    pub steps: Vec<String>,
    /// What the page calls the things the steps are about.
    pub names: Vec<&'static str>,
    pub notes: Vec<String>,
}

/// The steps that turn on the mails of `carrier`, when they are known.
/// `address` is where it writes to already.
pub fn steps(carrier: &Carrier, address: Option<&str>) -> Option<Steps> {
    let page = carrier.notice_page()?;
    match carrier {
        Carrier::Usps => Some(usps(page, address)),
        _ => None,
    }
}

/// What USPS calls the switch and what is around it. Its page is in English
/// for everybody, so these are not translated.
const SECTION: &str = "Package Notification Options";
const EMAIL: &str = "Email";
const SWITCH: &str = "Delivery Activity";
const SAVE: &str = "Save Preferences";

fn usps(page: &'static str, address: Option<&str>) -> Steps {
    let sign_in = match address {
        Some(address) => fill(
            &gettext(
                "Open USPS and sign in with your own account, or make one there. USPS already writes to {address}, so use this address.",
            ),
            &[("address", address)],
        ),
        None => gettext("Open USPS and sign in with your own account, or make one there."),
    };
    Steps {
        intro: gettext(
            "USPS can mail you the moment a package is delivered, and that mail is how Packages knows. You turn it on once, in your own USPS account.",
        ),
        open: gettext("Open USPS Settings"),
        page,
        steps: vec![
            sign_in,
            fill(
                // Translators: The three are words of USPS's page. {email} is the name of a
                // column of boxes, and {switch} that of a line.
                &gettext("Under {section}, tick {email} beside {switch}."),
                &[("section", SECTION), ("email", EMAIL), ("switch", SWITCH)],
            ),
            fill(
                &gettext(
                    "Check that the email address there is one you have in Penguin Mail, and choose {save}.",
                ),
                &[("save", SAVE)],
            ),
        ],
        names: vec![SECTION, EMAIL, SWITCH, SAVE],
        notes: vec![
            // Translators: Informed Delivery is the name of a service of USPS.
            gettext(
                "If USPS asks you to sign up for Informed Delivery, do that first and open the settings again. It is free, and for homes in the United States.",
            ),
            gettext(
                "You sign in on USPS's own page. Penguin Mail never sees your password or your USPS account.",
            ),
        ],
    }
}

/// What to say once the person went through the steps.
pub fn done(carrier: &Carrier) -> String {
    fill(
        &gettext("Set up. The next {carrier} delivery shows whether it works."),
        &[("carrier", carrier.name())],
    )
}

#[cfg(test)]
mod tests {
    use mailrs_domain::booking::Step;
    use mailrs_domain::parcel::{Parcel, Sighting, Tracking};

    use super::*;

    const DAY: i64 = 24 * 3_600_000;

    fn day_of(at: EpochMillis) -> Day {
        Day(at.div_euclid(DAY) as i32)
    }

    /// Thursday.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 17).unwrap()
    }

    fn noon(ago: i64) -> EpochMillis {
        (i64::from(Day::of(today()).0) - ago) * DAY + DAY / 2
    }

    /// A parcel that `carrier` took out for delivery so many days ago.
    fn out(carrier: Carrier, ago: i64) -> (Row, Option<Mail>) {
        let parcel = Parcel::new(&Sighting {
            tracking: Some(Tracking {
                number: "9400100000000000000006".into(),
                carrier: Some(carrier),
            }),
            step: Some(Step::OutForDelivery),
            ..Sighting::new("shop.example", noon(ago))
        });
        let row = Row {
            id: ago,
            parcel,
            hidden: false,
            told: None,
        };
        (row, None)
    }

    fn known(notices: Notices) -> Vec<(Carrier, Notices)> {
        vec![(Carrier::Usps, notices)]
    }

    fn offered(rows: &[(Row, Option<Mail>)], notices: Notices) -> Option<String> {
        offer(rows, &known(notices), today(), day_of).map(|offer| offer.title)
    }

    #[test]
    fn the_offer_stands_where_a_parcel_went_by_without_word() {
        let new = Notices::default();
        let can = Some("USPS can tell you when a package is delivered".to_string());
        assert_eq!(offered(&[], new), None);
        assert_eq!(offered(&[out(Carrier::Usps, 0)], new), None, "it may come");
        assert_eq!(offered(&[out(Carrier::Ups, 2)], new), None);
        let gone = [out(Carrier::Ups, 2), out(Carrier::Usps, 2)];
        assert_eq!(offered(&gone, new), can);
        let declined = Notices {
            declined: true,
            ..new
        };
        assert_eq!(offered(&gone, declined), None);
    }

    #[test]
    fn the_offer_goes_with_the_steps_and_comes_back_when_they_did_not_help() {
        let asked = |ago| Notices {
            asked: Some(noon(ago)),
            ..Notices::default()
        };
        let gone = [out(Carrier::Usps, 2)];
        assert_eq!(offered(&gone, asked(1)), None);
        assert_eq!(
            offered(&gone, asked(4)).as_deref(),
            Some("USPS did not tell you of these deliveries")
        );
        let works = Notices {
            last: Some(noon(3)),
            ..asked(4)
        };
        assert_eq!(offered(&gone, works), None);
    }

    #[test]
    fn a_line_says_how_things_stand() {
        let says = |coming| line(&Carrier::Usps, coming, today(), day_of);
        assert_eq!(
            says(Coming::Awaited(noon(0))),
            (
                "Set up today. The next delivery shows whether it works.".into(),
                Mood::Plain
            )
        );
        assert_eq!(
            says(Coming::On(noon(1))),
            (
                "Connected. The last delivery mail came yesterday.".into(),
                Mood::Good
            )
        );
        let (words, mood) = says(Coming::Missing(1));
        assert!(words.starts_with("No delivery mail came for 1 package."));
        assert_eq!(mood, Mood::Trouble);
        assert!(says(Coming::Off).0.starts_with("USPS mails you when"));
    }

    #[test]
    fn every_carrier_that_has_to_be_asked_has_its_steps() {
        for carrier in Carrier::with_notices() {
            for address in [None, Some("dana@example.com")] {
                let steps = steps(&carrier, address).expect("steps");
                assert_eq!(Some(steps.page), carrier.notice_page());
                assert!(steps.steps.len() > 1);
                let named = steps.steps[0].contains("dana@example.com");
                assert_eq!(named, address.is_some());
            }
        }
        assert_eq!(steps(&Carrier::RoyalMail, None), None);
    }

    #[test]
    fn the_address_is_the_one_the_carrier_writes_to() {
        let conn = mailrs_store::open_in_memory().unwrap();
        let of = |carrier| standing(&conn, &carrier, today(), day_of).unwrap();
        let nothing = Standing {
            coming: Coming::Off,
            address: None,
        };
        assert_eq!(of(Carrier::Usps), nothing);
        store::asked_for_notices(&conn, &Carrier::Usps, noon(0)).unwrap();
        assert_eq!(of(Carrier::Usps).coming, Coming::Awaited(noon(0)));
        assert_eq!(
            load(&conn).unwrap()[0].1,
            Notices {
                asked: Some(noon(0)),
                ..Notices::default()
            }
        );
    }
}
