//! Whether a carrier writes to the person when it has brought a parcel.
//!
//! Some do so only once the person asks for it, in an account of their own
//! with the carrier. USPS signs everybody who has one up for mails about the
//! day a parcel is due, and nobody for the one that says it came. Nobody
//! here can look into that account, so what the mail shows is all there is
//! to go by.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::{Carrier, Group, Parcel};
use crate::EpochMillis;
use crate::booking::{Day, Step};

/// The carriers that write about a delivery once the person asks for it,
/// and the page to ask on. It has the person sign in first, or make an
/// account, and comes back to the switches after that.
const ASKED_ON: [(Carrier, &str); 1] = [(
    Carrier::Usps,
    "https://informeddelivery.usps.com/portal/settings/",
)];

/// How many parcels in a row may come without a word from a carrier that
/// has written before. One is an accident.
const BY_ACCIDENT: usize = 1;

impl Carrier {
    /// The carriers whose mails about deliveries the person turns on.
    pub fn with_notices() -> impl Iterator<Item = Carrier> {
        ASKED_ON.into_iter().map(|(carrier, _)| carrier)
    }

    /// The carrier's own page to turn its mails about deliveries on.
    pub fn notice_page(&self) -> Option<&'static str> {
        ASKED_ON
            .iter()
            .find(|(carrier, _)| carrier == self)
            .map(|(_, page)| *page)
    }
}

impl Parcel {
    /// The date of the mail in which `carrier` said that it brought this to
    /// the person.
    pub fn reported_by(&self, carrier: &Carrier) -> Option<EpochMillis> {
        let theirs = self.carrier.as_ref() == Some(carrier) && !self.outgoing;
        self.reported.filter(|_| theirs)
    }
}

/// What is known of a carrier's mails about deliveries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notices {
    /// The date of the last mail in which the carrier said that a parcel
    /// came. The parcels tell it, so it goes when they do.
    #[serde(skip)]
    pub last: Option<EpochMillis>,
    /// When the person last went through the steps that turn them on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<EpochMillis>,
    /// The person put the offer of those steps away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declined: bool,
}

/// Whether they come, as far as the mail shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Coming {
    /// None ever came, and the person has not turned them on.
    #[default]
    Off,
    /// The person turned them on at this time, and nothing has been
    /// delivered since that would show whether it worked.
    Awaited(EpochMillis),
    /// The last one came at this time.
    On(EpochMillis),
    /// So many parcels are over without one since they were turned on, or
    /// since the last came.
    Missing(usize),
}

impl Notices {
    /// Whether the mails of `carrier` come, by the `parcels` it brings.
    /// `day_of` tells the local day of an instant.
    pub fn coming<'a>(
        &self,
        carrier: &Carrier,
        parcels: impl IntoIterator<Item = &'a Parcel>,
        today: NaiveDate,
        day_of: impl Fn(EpochMillis) -> Day,
    ) -> Coming {
        let Some(since) = self.asked.max(self.last) else {
            return Coming::Off;
        };
        // One has come since the person last turned them on.
        let proven = self.last == Some(since);
        // On the day they were turned on the parcel may have come first, and
        // today its mail may still come.
        let (first, last) = (day_of(since).0 + 1, Day::of(today).0 - 1);
        let missing = parcels
            .into_iter()
            .filter(|parcel| {
                // Also one that the shop or the person said has come.
                let over = matches!(
                    parcel.group(today, &day_of),
                    Some(Group::Silent | Group::Delivered)
                );
                // It may have come before the day it was due, and the person
                // may have said so later.
                let day = parcel.last_day(&day_of);
                let came = parcel.reached(Step::Delivered).map_or(day, &day_of);
                over && parcel.carrier.as_ref() == Some(carrier)
                    && parcel.reported.is_none()
                    && (first..=last).contains(&day.min(came).0)
            })
            .count();
        match proven {
            true if missing > BY_ACCIDENT => Coming::Missing(missing),
            true => Coming::On(since),
            false if missing > 0 => Coming::Missing(missing),
            false => Coming::Awaited(since),
        }
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    pub fn from_json(json: &str) -> Option<Notices> {
        serde_json::from_str(json).ok()
    }
}

/// The parcels of `carrier` on the page that nobody reported as delivered.
pub fn silent<'a>(
    carrier: &Carrier,
    parcels: impl IntoIterator<Item = &'a Parcel>,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> impl Iterator<Item = &'a Parcel> {
    parcels.into_iter().filter(move |parcel| {
        parcel.carrier.as_ref() == Some(carrier)
            && parcel.group(today, &day_of) == Some(Group::Silent)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parcel::{Due, Sighting, Tracking};

    const DAY: EpochMillis = 24 * 60 * 60 * 1000;

    fn day_of(at: EpochMillis) -> Day {
        Day(at.div_euclid(DAY) as i32)
    }

    /// Noon of the day `ago` days before the 100th, which is today here.
    fn noon(ago: i64) -> EpochMillis {
        (100 - ago) * DAY + DAY / 2
    }

    fn today() -> NaiveDate {
        Day(100).date().unwrap()
    }

    /// A parcel that `carrier` took out for delivery so many days ago and
    /// has not written about since.
    fn out(carrier: Carrier, ago: i64) -> Parcel {
        let day = day_of(noon(ago));
        Parcel::new(&Sighting {
            tracking: Some(Tracking {
                number: "9400100000000000000006".into(),
                carrier: Some(carrier),
            }),
            step: Some(Step::OutForDelivery),
            due: Some(Due {
                first: day,
                last: day,
                from: None,
                by: None,
            }),
            ..Sighting::new("usps.com", noon(ago))
        })
    }

    fn coming(notices: Notices, ago: &[i64]) -> Coming {
        let parcels: Vec<Parcel> = ago.iter().map(|ago| out(Carrier::Usps, *ago)).collect();
        notices.coming(&Carrier::Usps, &parcels, today(), day_of)
    }

    fn asked(ago: i64) -> Notices {
        Notices {
            asked: Some(noon(ago)),
            ..Notices::default()
        }
    }

    fn wrote(ago: i64) -> Notices {
        Notices {
            last: Some(noon(ago)),
            ..Notices::default()
        }
    }

    #[test]
    fn every_carrier_that_has_to_be_asked_has_a_page_of_its_own_for_it() {
        for carrier in Carrier::with_notices() {
            let page = carrier.notice_page().expect("a page");
            let page = crate::booking::HttpsUrl::parse(page).expect("an https link");
            assert_eq!(
                crate::booking::registrable(page.host()).as_deref(),
                carrier.domain(),
            );
        }
        assert_eq!(Carrier::RoyalMail.notice_page(), None);
        assert_eq!(Carrier::Other("Usps".into()).notice_page(), None);
    }

    #[test]
    fn nobody_knows_of_mails_that_never_came() {
        assert_eq!(coming(Notices::default(), &[]), Coming::Off);
        assert_eq!(coming(Notices::default(), &[1, 2, 3]), Coming::Off);
    }

    #[test]
    fn the_first_parcel_after_the_steps_shows_whether_they_worked() {
        assert_eq!(coming(asked(4), &[]), Coming::Awaited(noon(4)));
        // Those it left out before, or on that very day, prove nothing.
        assert_eq!(coming(asked(4), &[9, 6, 4]), Coming::Awaited(noon(4)));
        assert_eq!(coming(asked(4), &[9, 6, 4, 2]), Coming::Missing(1));
        let works = Notices {
            last: Some(noon(2)),
            ..asked(4)
        };
        assert_eq!(coming(works, &[6, 2]), Coming::On(noon(2)));
    }

    #[test]
    fn one_delivery_without_a_word_is_an_accident_and_two_are_not() {
        assert_eq!(coming(wrote(8), &[]), Coming::On(noon(8)));
        assert_eq!(coming(wrote(8), &[5]), Coming::On(noon(8)));
        assert_eq!(coming(wrote(8), &[5, 3]), Coming::Missing(2));
        // The next one that comes settles it.
        assert_eq!(coming(wrote(1), &[5, 3]), Coming::On(noon(1)));
        // So does going through the steps again.
        let again = Notices {
            asked: Some(noon(1)),
            ..wrote(8)
        };
        assert_eq!(coming(again, &[5, 3]), Coming::Awaited(noon(1)));
    }

    #[test]
    fn a_delivery_the_carrier_left_to_others_to_report_counts_too() {
        let came = |sender: &str, ago| {
            let mut parcel = out(Carrier::Usps, ago);
            parcel.take(&Sighting {
                step: Some(Step::Delivered),
                ..Sighting::new(sender, noon(ago) + 1)
            });
            parcel
        };
        let after = |parcel: &Parcel| asked(4).coming(&Carrier::Usps, [parcel], today(), day_of);
        assert_eq!(after(&came("shop.example", 2)), Coming::Missing(1));
        assert_eq!(after(&came("shop.example", 0)), Coming::Awaited(noon(4)));
        let told = came("usps.com", 2);
        assert_eq!(after(&told), Coming::Awaited(noon(4)));
        assert_eq!(told.reported_by(&Carrier::Usps), Some(noon(2) + 1));
        assert_eq!(told.reported_by(&Carrier::Ups), None);
        // What another carrier says of it is no word from this one.
        assert_eq!(after(&came("ups.com", 2)), Coming::Missing(1));

        // One that came before the steps, and before the day it was due.
        let mut early = came("shop.example", 6);
        early.due = out(Carrier::Usps, 2).due;
        assert_eq!(after(&early), Coming::Awaited(noon(4)));

        // By the day it was due and not by the one the person said so.
        let mut mine = out(Carrier::Usps, 2);
        mine.received(noon(0));
        assert_eq!(after(&mine), Coming::Missing(1));
        let mut before = out(Carrier::Usps, 6);
        before.received(noon(1));
        assert_eq!(after(&before), Coming::Awaited(noon(4)));
    }

    #[test]
    fn only_the_carriers_own_overdue_parcels_count() {
        let due_today = out(Carrier::Usps, 0);
        let another = out(Carrier::Ups, 2);
        let parcels = [due_today, another];
        assert_eq!(
            asked(4).coming(&Carrier::Usps, &parcels, today(), day_of),
            Coming::Awaited(noon(4))
        );
        assert_eq!(
            asked(4).coming(&Carrier::Ups, &parcels, today(), day_of),
            Coming::Missing(1)
        );
    }

    #[test]
    fn the_store_gets_back_what_it_was_given() {
        let declined = Notices {
            declined: true,
            ..asked(3)
        };
        for notices in [Notices::default(), asked(3), declined] {
            let json = notices.to_json().unwrap();
            assert_eq!(Notices::from_json(&json), Some(notices));
        }
        // The parcels have that one.
        assert_eq!(wrote(3).to_json().as_deref(), Some("{}"));
        assert_eq!(Notices::from_json("400"), None);
    }
}
