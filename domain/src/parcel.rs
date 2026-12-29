//! Parcels on their way to the person: what one mail says about a parcel,
//! a [`Sighting`], and what the mails about it add up to, a [`Parcel`].
//!
//! Shops tell of a parcel by their order number and carriers by a tracking
//! number. A tracking number names one parcel alone. An order number does
//! not, since an order can come in several boxes, so it joins a mail to a
//! parcel only when nothing better does.
//!
//! Only a parcel with a tracking number can be followed. When a shop's mail
//! leaves the number out, the page its link opens may know it: [`page`] has
//! the rules for reading that one. Nothing here asks a carrier anything.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::EpochMillis;
use crate::booking::{Day, HttpsUrl, Step, registrable};

pub mod carrier;
pub mod notices;
pub mod page;
mod read;
pub mod when;

pub use carrier::{Carrier, Tracking};
pub use notices::{Coming, Notices};
pub use read::{Letter, left_out, likely, marked, over_https, read, sender};
pub use when::Due;

/// What stands in a parcel's way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    /// It comes later than the sender first said.
    Delayed,
    /// The carrier came and could not hand it over.
    Attempted,
    /// It goes back to its sender.
    Returned,
    /// The order was called off before it shipped.
    Cancelled,
}

/// What one mail says about one parcel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    /// Who wrote it, as [`sender`] tells: the domain that signed the mail.
    /// A shop's order numbers mean something only within it.
    pub sender: String,
    pub tracking: Option<Tracking>,
    pub order: Option<String>,
    /// The carrier, when the mail names one and no number.
    pub carrier: Option<Carrier>,
    pub shop: Option<String>,
    /// What is in it, as the shop calls it.
    pub title: Option<String>,
    /// How many things are in it.
    pub count: Option<u16>,
    /// Who sent it, in the carrier's words, when no shop has written.
    pub shipper: Option<String>,
    /// How far it is, when the mail says so. "Your package is delayed"
    /// does not.
    pub step: Option<Step>,
    pub trouble: Option<Trouble>,
    pub due: Option<Due>,
    /// Where it was left, in the mail's words.
    pub place: Option<String>,
    /// The shop's own page about the shipment.
    pub track: Option<HttpsUrl>,
    /// The person sent it, so its delivery is somebody else's news.
    pub outgoing: bool,
    /// The date of the mail.
    pub at: EpochMillis,
}

impl Sighting {
    /// A mail that has said nothing yet.
    pub fn new(sender: &str, at: EpochMillis) -> Sighting {
        Sighting {
            sender: sender.to_string(),
            tracking: None,
            order: None,
            carrier: None,
            shop: None,
            title: None,
            count: None,
            shipper: None,
            step: None,
            trouble: None,
            due: None,
            place: None,
            track: None,
            outgoing: false,
            at,
        }
    }

    /// The key that names this parcel and no other.
    pub fn strong(&self) -> Option<String> {
        self.tracking.as_ref().map(Tracking::key)
    }

    /// The key it shares with every parcel of its order. Many shops count
    /// their orders from one, and anybody may write a number into a mail, so
    /// an order is one only in the mail of the shop it was placed with.
    pub fn weak(&self) -> Option<String> {
        let order = self.order.as_ref()?.to_ascii_uppercase();
        Some(format!("order:{}:{order}", self.sender))
    }
}

/// A parcel, as every mail about it so far describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parcel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shop: Option<String>,
    /// The sender of the shop's mail, as [`Sighting::sender`] has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seller: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipper: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carrier: Option<Carrier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<HttpsUrl>,
    /// The looks at the page behind `track` that brought no number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked: Option<Looked>,
    pub step: Step,
    /// The date of the first mail to report each step, in step order.
    pub steps: Vec<(Step, EpochMillis)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<Due>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outgoing: bool,
    /// The person said it came, no mail did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_hand: bool,
    /// The date of the mail in which the carrier itself said that it came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<EpochMillis>,
    /// The date of the newest mail about it.
    pub said_at: EpochMillis,
}

/// How often the shop's page was read for the tracking number in vain, and
/// when last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    pub tries: u8,
    pub at: EpochMillis,
}

/// The hours to wait after each look at the shop's page before the next.
/// Its site may be down, or the label too new. After the last it is left
/// alone.
const LOOK_AGAIN: [i64; 3] = [1, 6, 24];

/// Days after the one it was due that a parcel nobody reported as
/// delivered still counts as on its way.
const SILENCE: i32 = 3;
/// The same after it was ready to be picked up, since shops and post
/// offices hold a parcel for about a week.
const SILENCE_PICKUP: i32 = 7;
/// The same after its last mail, for a parcel whose mails named no day.
const SILENCE_UNDATED: i32 = 21;
/// Days a parcel is kept after it came.
const KEPT_DELIVERED: i32 = 14;
/// Days it stays on the page after its mails fell silent.
const SHOWN_SILENT: i32 = 14;

/// Where a parcel stands on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// Out for delivery, waiting to be picked up, or due today.
    Today,
    /// On its way, or ordered and not yet sent.
    Coming,
    /// Its day has passed and no mail said that it came.
    Silent,
    Delivered,
}

impl Parcel {
    pub fn new(seen: &Sighting) -> Parcel {
        // A mail that names a parcel without saying how far it is, such as
        // one about a delay, is about one that has left the shop.
        let step = seen.step.unwrap_or(match seen.tracking {
            None => Step::Ordered,
            Some(_) => Step::Shipped,
        });
        let mut parcel = Parcel {
            shop: None,
            seller: None,
            title: None,
            count: None,
            shipper: None,
            carrier: None,
            tracking: None,
            order: None,
            track: None,
            looked: None,
            step,
            steps: Vec::new(),
            trouble: None,
            due: None,
            place: None,
            outgoing: false,
            by_hand: false,
            reported: None,
            said_at: EpochMillis::MIN,
        };
        parcel.take(seen);
        parcel
    }

    /// Adds what one more mail says. The newest mail decides how far the
    /// parcel is; an older one, read late, only fills in what is missing. So
    /// does a second reading of the same mail, whose words follow its
    /// markup, but for a step further on or a trouble only the words tell.
    pub fn take(&mut self, seen: &Sighting) {
        let newer = seen.at > self.said_at;
        let same = seen.at == self.said_at;
        let fill = |mine: &mut Option<String>, said: &Option<String>, newer: bool| {
            if said.is_some() && (newer || mine.is_none()) {
                mine.clone_from(said);
            }
        };
        // Whoever knows a tracking number can write about it, so another
        // sender adds what is missing and changes nothing the shop said.
        let own = self.seller.as_ref().is_none_or(|own| *own == seen.sender);
        // The mail about the whole order names every item of it, and the
        // one about this shipment names the ones inside.
        let closer =
            own && newer && (seen.step != Some(Step::Ordered) || self.step == Step::Ordered);
        fill(&mut self.title, &seen.title, closer);
        if seen.count.is_some() && (closer || self.count.is_none()) {
            self.count = seen.count;
        }
        if self.shop.is_none() && seen.shop.is_some() {
            self.shop.clone_from(&seen.shop);
            self.seller = Some(seen.sender.clone());
        }
        fill(&mut self.shipper, &seen.shipper, false);
        fill(&mut self.order, &seen.order, false);
        if let Some(tracking) = &seen.tracking {
            if self.tracking.is_none() {
                self.tracking = Some(tracking.number.clone());
            }
            if tracking.carrier.is_some() && self.tracking.as_ref() == Some(&tracking.number) {
                self.carrier.clone_from(&tracking.carrier);
            }
        }
        if self.carrier.is_none() {
            self.carrier.clone_from(&seen.carrier);
        }
        let site = |page: &Option<HttpsUrl>| page.as_ref().and_then(|p| registrable(p.host()));
        let fits = own && seen.track.is_some() || site(&seen.track) == site(&self.track);
        if (self.track.is_none() || newer && fits) && self.track != seen.track {
            self.track.clone_from(&seen.track);
            // Nobody has looked at this one yet.
            self.looked = None;
        }
        fill(&mut self.place, &seen.place, newer);
        self.outgoing |= seen.outgoing;
        if let Some(step) = seen.step {
            self.note(step, seen.at);
            // A van that did not make it brings the parcel back to where it
            // was, so a newer mail may take a step back, but never to
            // before it was sent, and never from delivered.
            let back = step == Step::Ordered && self.step > Step::Ordered;
            let counts = match newer {
                true => !back && self.step != Step::Delivered,
                false => same && step > self.step,
            };
            if step == Step::Delivered || counts {
                self.step = step;
            }
            let carrier = Carrier::of_domain(&seen.sender);
            if step == Step::Delivered && carrier.is_some() && carrier == self.carrier {
                self.reported = self.reported.max(Some(seen.at));
            }
        }
        // Only the shop calls an order off.
        let trouble = seen
            .trouble
            .filter(|trouble| own || *trouble != Trouble::Cancelled);
        if newer {
            self.trouble = trouble;
            // A delay without a new day leaves none to go by.
            if seen.due.is_some() || trouble == Some(Trouble::Delayed) {
                self.due = seen.due;
            }
            self.said_at = seen.at;
        } else if same {
            self.trouble = self.trouble.or(trouble);
            self.due = match (self.due, seen.due) {
                // The words may know the hours of the day the markup gives.
                (Some(mine), Some(said))
                    if (mine.first, mine.last) == (said.first, said.last) && said.by.is_some() =>
                {
                    Some(said)
                }
                (mine, said) => mine.or(said),
            };
        } else if self.due.is_none() && self.trouble != Some(Trouble::Delayed) {
            self.due = seen.due;
        }
        if self.step == Step::Delivered {
            self.trouble = None;
        }
    }

    /// Joins another record of the same parcel into this one.
    pub fn absorb(&mut self, other: &Parcel) {
        let tracking = other.tracking.as_ref().map(|number| Tracking {
            number: number.clone(),
            carrier: other.carrier.clone(),
        });
        self.take(&Sighting {
            tracking,
            order: other.order.clone(),
            carrier: other.carrier.clone(),
            shop: other.shop.clone(),
            title: other.title.clone(),
            count: other.count,
            shipper: other.shipper.clone(),
            step: Some(other.step),
            trouble: other.trouble,
            due: other.due,
            place: other.place.clone(),
            track: other.track.clone(),
            outgoing: other.outgoing,
            ..Sighting::new(other.seller.as_deref().unwrap_or_default(), other.said_at)
        });
        for (step, at) in &other.steps {
            self.note(*step, *at);
        }
        self.by_hand |= other.by_hand;
        self.reported = self.reported.max(other.reported);
    }

    /// Records that a mail of `at` reported `step`.
    fn note(&mut self, step: Step, at: EpochMillis) {
        match self.steps.iter_mut().find(|(known, _)| *known == step) {
            Some((_, first)) => *first = at.min(*first),
            None => {
                self.steps.push((step, at));
                self.steps.sort_by_key(|(step, _)| *step);
            }
        }
    }

    /// The person says that it came.
    pub fn received(&mut self, now: EpochMillis) {
        self.note(Step::Delivered, now);
        self.step = Step::Delivered;
        self.trouble = None;
        self.by_hand = true;
    }

    /// Takes [`Parcel::received`] back.
    pub fn not_received(&mut self) {
        if self.by_hand {
            self.by_hand = false;
            self.steps.retain(|(step, _)| *step != Step::Delivered);
            self.step = self.steps.last().map_or(Step::Shipped, |(step, _)| *step);
        }
    }

    /// When the mail that reported `step` was sent.
    pub fn reached(&self, step: Step) -> Option<EpochMillis> {
        self.steps
            .iter()
            .find(|(known, _)| *known == step)
            .map(|(_, at)| *at)
    }

    /// Where to follow it: the carrier's own page about its number, or
    /// else the shop's page about the shipment.
    pub fn page(&self) -> Option<HttpsUrl> {
        let carrier = || self.carrier.as_ref()?.page(self.tracking.as_ref()?);
        carrier().or_else(|| self.track.clone())
    }

    /// Whether the person waits for it: they do not send it, and nobody
    /// called it off.
    pub fn is_expected(&self) -> bool {
        !self.outgoing && self.trouble != Some(Trouble::Cancelled)
    }

    /// Whether it came so long ago that nobody looks for it any more.
    /// `day_of` tells the local day of an instant.
    pub fn is_done(&self, today: NaiveDate, day_of: impl Fn(EpochMillis) -> Day) -> bool {
        let came = self.reached(Step::Delivered).unwrap_or(self.said_at);
        self.step == Step::Delivered && Day::of(today).0 - day_of(came).0 >= KEPT_DELIVERED
    }

    /// The page to look for its number on: the one the shop links to, while
    /// the number is all that keeps the parcel off the page and the last
    /// look was long enough ago. Before it is sent it has none, and a sender
    /// that is left out is not asked, also when an older build kept its mail.
    pub fn to_look_at(
        &self,
        now: EpochMillis,
        today: NaiveDate,
        day_of: impl Fn(EpochMillis) -> Day,
    ) -> Option<&HttpsUrl> {
        let sent = self.step > Step::Ordered;
        let lacks = sent && self.tracking.is_none() && self.standing(today, day_of).is_some();
        let again = self.looked.is_none_or(|looked| {
            let wait = usize::from(looked.tries).checked_sub(1);
            let hours = wait.and_then(|wait| LOOK_AGAIN.get(wait));
            hours.is_some_and(|hours| now - looked.at >= hours * 60 * 60 * 1000)
        });
        let out = self.seller.as_deref().is_some_and(left_out);
        self.track.as_ref().filter(|_| lacks && again && !out)
    }

    /// Records a look at the shop's page that brought no number. When it
    /// was the `last`, no other follows.
    pub fn looked(&mut self, now: EpochMillis, last: bool) {
        let tries = self.looked.map_or(0, |looked| looked.tries);
        self.looked = Some(Looked {
            tries: match last {
                true => u8::MAX,
                false => tries.saturating_add(1),
            },
            at: now,
        });
    }

    /// Lets go of what it was, who sent it and where it was left, and keeps
    /// the number, so that a late mail about it does not start it again.
    pub fn forget(&mut self) {
        self.shop = None;
        self.seller = None;
        self.title = None;
        self.count = None;
        self.shipper = None;
        self.order = None;
        self.track = None;
        self.looked = None;
        self.due = None;
        self.place = None;
        self.steps.retain(|(step, _)| *step == Step::Delivered);
    }

    /// Where it stands on the page on `today`, or `None` when it has no
    /// place there: without a tracking number, which leaves nothing to
    /// follow it by, sent by the person, called off, or long done with.
    /// `day_of` tells the local day of an instant.
    pub fn group(&self, today: NaiveDate, day_of: impl Fn(EpochMillis) -> Day) -> Option<Group> {
        self.tracking.as_ref()?;
        self.standing(today, day_of)
    }

    /// The same, whether it has a number or not.
    fn standing(&self, today: NaiveDate, day_of: impl Fn(EpochMillis) -> Day) -> Option<Group> {
        if !self.is_expected() || self.is_done(today, &day_of) {
            return None;
        }
        if self.step == Step::Delivered {
            return Some(Group::Delivered);
        }
        let today = Day::of(today);
        let patience = match (self.step, self.due) {
            // A van is back by the evening, and not every carrier writes
            // when it has delivered.
            (Step::OutForDelivery, _) => 0,
            (Step::ReadyForPickup, _) => SILENCE_PICKUP,
            (_, Some(_)) => SILENCE,
            (_, None) => SILENCE_UNDATED,
        };
        let silent = today.0 - self.last_day(day_of).0;
        if silent > patience + SHOWN_SILENT {
            return None;
        }
        if silent > patience {
            return Some(Group::Silent);
        }
        let out = matches!(self.step, Step::OutForDelivery | Step::ReadyForPickup);
        let due_today = self
            .due
            .is_some_and(|due| due.first == due.last && due.last == today);
        Some(match out || due_today {
            true => Group::Today,
            false => Group::Coming,
        })
    }

    /// The last day anything was to be heard of it: the one it was due, or
    /// that of its last mail. A new mail about a late parcel keeps it,
    /// though its day is past.
    fn last_day(&self, day_of: impl Fn(EpochMillis) -> Day) -> Day {
        let said = day_of(self.said_at);
        match (self.step, self.due) {
            // It waits where it is, whatever day the van was to come.
            (Step::ReadyForPickup, _) | (_, None) => said,
            (_, Some(due)) => due.last.max(said),
        }
    }

    /// The one day it is due.
    fn day(&self) -> Option<Day> {
        self.due
            .filter(|due| due.first == due.last)
            .map(|due| due.last)
    }

    /// The shop told of it and named the carrier, but gave no number.
    fn numberless(&self) -> bool {
        self.shop.is_some() && self.carrier.is_some() && self.tracking.is_none()
    }

    /// Only the carrier has written about it, so nothing says what it is.
    fn shopless(&self) -> bool {
        self.shop.is_none() && self.order.is_none() && self.tracking.is_some()
    }

    /// Whether a shop's parcel and a carrier's may be one: the same carrier
    /// brings both on the same day, and each lacks what the other has. eBay
    /// names the carrier and never the number, and USPS writes about every
    /// parcel to an address without knowing what is in it.
    pub fn may_be(&self, other: &Parcel) -> bool {
        let halves = self.numberless() && other.shopless() || self.shopless() && other.numberless();
        let awaited =
            |parcel: &Parcel| !parcel.outgoing && parcel.trouble != Some(Trouble::Cancelled);
        halves
            && awaited(self)
            && awaited(other)
            && self.carrier == other.carrier
            && self.day().is_some()
            && self.day() == other.day()
    }

    /// The parcel as the store keeps it.
    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    pub fn from_json(json: &str) -> Option<Parcel> {
        serde_json::from_str(json).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: EpochMillis = 60 * 60 * 1000;

    /// The same mail with a tracking number, which puts it on the page.
    fn numbered(step: Step, at: EpochMillis) -> Sighting {
        Sighting {
            tracking: carrier::proven("1Z999AA10123456784"),
            ..mail(step, at)
        }
    }

    /// A mail from the shop about order 1001, sent at `at`.
    fn mail(step: Step, at: EpochMillis) -> Sighting {
        Sighting {
            order: Some("1001".into()),
            shop: Some("Example Shop".into()),
            step: Some(step),
            ..Sighting::new("shop.example", at)
        }
    }

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    fn due(on: u32) -> Option<Due> {
        Some(Due {
            first: Day::of(day(on)),
            last: Day::of(day(on)),
            from: None,
            by: None,
        })
    }

    fn noon(on: u32) -> EpochMillis {
        day(on).and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp() * 1000
    }

    fn group(parcel: &Parcel, on: u32) -> Option<Group> {
        parcel.group(day(on), |at| Day((at / (24 * HOUR)) as i32))
    }

    #[test]
    fn a_number_names_one_parcel_and_an_order_does_not() {
        let mut seen = mail(Step::Shipped, 1);
        assert_eq!(seen.strong(), None);
        assert_eq!(seen.weak().as_deref(), Some("order:shop.example:1001"));
        seen.order = Some("ex-10010001".into());
        assert_eq!(
            seen.weak().as_deref(),
            Some("order:shop.example:EX-10010001"),
            "however long, it is the shop's own"
        );
        seen.tracking = carrier::proven("1Z999AA10123456784");
        assert_eq!(
            seen.strong().as_deref(),
            Some("tracking:1Z999AA10123456784")
        );
    }

    #[test]
    fn the_newest_mail_says_how_far_it_is_and_older_ones_fill_in() {
        let mut parcel = Parcel::new(&mail(Step::OutForDelivery, 50));
        parcel.take(&Sighting {
            title: Some("Desk lamp".into()),
            due: due(17),
            ..mail(Step::Shipped, 20)
        });
        assert_eq!(parcel.step, Step::OutForDelivery);
        assert_eq!(parcel.title.as_deref(), Some("Desk lamp"));
        assert_eq!(parcel.due, due(17));
        assert_eq!(
            parcel.steps,
            [(Step::Shipped, 20), (Step::OutForDelivery, 50)]
        );
        assert_eq!(parcel.said_at, 50);
    }

    #[test]
    fn nothing_undoes_a_delivery() {
        let mut parcel = Parcel::new(&mail(Step::Delivered, 50));
        parcel.take(&mail(Step::Shipped, 60));
        parcel.take(&Sighting {
            step: None,
            trouble: Some(Trouble::Delayed),
            ..mail(Step::Shipped, 70)
        });
        assert_eq!((parcel.step, parcel.trouble), (Step::Delivered, None));
        // Nor does a late read of the mail that told of it come too late.
        let mut late = Parcel::new(&mail(Step::OutForDelivery, 60));
        late.take(&mail(Step::Delivered, 50));
        assert_eq!(late.step, Step::Delivered);
        assert_eq!(late.reached(Step::Delivered), Some(50));
    }

    #[test]
    fn a_van_that_did_not_make_it_takes_the_parcel_back() {
        let mut parcel = Parcel::new(&mail(Step::OutForDelivery, 50));
        parcel.take(&Sighting {
            due: due(18),
            ..mail(Step::Shipped, 60)
        });
        assert_eq!((parcel.step, parcel.due), (Step::Shipped, due(18)));
        parcel.take(&mail(Step::Ordered, 70));
        assert_eq!(parcel.step, Step::Shipped, "never back to the shop");
    }

    /// A shop's markup and its words are two readings of one mail, and the
    /// words may be the vaguer ones.
    #[test]
    fn one_mail_read_twice_keeps_the_most_it_said() {
        let words = mail(Step::Shipped, 50);
        let mut parcel = Parcel::new(&Sighting {
            due: due(17),
            ..mail(Step::OutForDelivery, 50)
        });
        parcel.take(&words);
        assert_eq!((parcel.step, parcel.due), (Step::OutForDelivery, due(17)));

        let hours = Some(Due {
            by: Some(14 * 60),
            ..due(17).unwrap()
        });
        parcel.take(&Sighting {
            due: hours,
            trouble: Some(Trouble::Attempted),
            ..words.clone()
        });
        assert_eq!(parcel.due, hours, "the words know the hour");
        assert_eq!(parcel.trouble, Some(Trouble::Attempted));
        parcel.take(&Sighting {
            due: due(19),
            ..words
        });
        assert_eq!(parcel.due, hours, "the markup knows the day");
        assert_eq!(parcel.trouble, Some(Trouble::Attempted));

        let mut further = Parcel::new(&mail(Step::Shipped, 50));
        further.take(&mail(Step::OutForDelivery, 50));
        assert_eq!(further.step, Step::OutForDelivery);
    }

    #[test]
    fn a_delay_drops_the_day_it_broke_and_a_new_mail_ends_it() {
        let mut parcel = Parcel::new(&Sighting {
            due: due(17),
            ..mail(Step::Shipped, 10)
        });
        parcel.take(&Sighting {
            step: None,
            trouble: Some(Trouble::Delayed),
            ..mail(Step::Shipped, 20)
        });
        assert_eq!(
            (parcel.step, parcel.trouble),
            (Step::Shipped, Some(Trouble::Delayed))
        );
        assert_eq!(parcel.due, None);
        parcel.take(&Sighting {
            due: due(20),
            ..mail(Step::OutForDelivery, 30)
        });
        assert_eq!((parcel.trouble, parcel.due), (None, due(20)));
    }

    #[test]
    fn the_mail_about_the_shipment_names_what_is_in_it() {
        let named = |step, title: &str, count, at| Sighting {
            title: Some(title.into()),
            count: Some(count),
            ..mail(step, at)
        };
        let mut parcel = Parcel::new(&named(Step::Ordered, "Desk lamp, Wool socks", 2, 10));
        parcel.take(&named(Step::Shipped, "Wool socks", 1, 20));
        parcel.take(&named(Step::Ordered, "Desk lamp, Wool socks", 2, 30));
        assert_eq!(parcel.title.as_deref(), Some("Wool socks"));
        assert_eq!(parcel.count, Some(1));
    }

    #[test]
    fn another_sender_adds_to_what_the_shop_said_and_changes_none_of_it() {
        let page = |address: &str| HttpsUrl::parse(address);
        let number = carrier::proven("1Z999AA10123456784");
        let shop = |at, title: &str, track| Sighting {
            tracking: number.clone(),
            title: Some(title.into()),
            track: page(track),
            ..mail(Step::Shipped, at)
        };
        let mut parcel = Parcel::new(&shop(10, "Desk lamp", "https://shop.example/t/1"));
        parcel.take(&Sighting {
            shop: Some("Example Shop Support".into()),
            sender: "other.example".into(),
            step: Some(Step::OutForDelivery),
            trouble: Some(Trouble::Cancelled),
            place: Some("Left at the front door".into()),
            ..shop(20, "Something else", "https://other.example/t/1")
        });
        assert_eq!(parcel.title.as_deref(), Some("Desk lamp"));
        assert_eq!(parcel.shop.as_deref(), Some("Example Shop"));
        assert_eq!(parcel.track, page("https://shop.example/t/1"));
        assert_eq!(parcel.trouble, None, "only the shop calls an order off");
        parcel.take(&Sighting {
            sender: "other.example".into(),
            trouble: Some(Trouble::Cancelled),
            ..shop(20, "Something else", "https://other.example/t/1")
        });
        assert_eq!(parcel.trouble, None, "nor in a mail of the same moment");
        assert_eq!(parcel.step, Step::OutForDelivery);
        assert_eq!(parcel.place.as_deref(), Some("Left at the front door"));
        // The shop may change its mind, whatever it signs this mail with.
        parcel.take(&Sighting {
            shop: Some("Example Shop GmbH".into()),
            trouble: Some(Trouble::Cancelled),
            ..shop(30, "Brass desk lamp", "https://shop.example/t/2")
        });
        assert_eq!(parcel.title.as_deref(), Some("Brass desk lamp"));
        assert_eq!(parcel.track, page("https://shop.example/t/2"));
        assert_eq!(parcel.trouble, Some(Trouble::Cancelled));
    }

    #[test]
    fn two_records_of_one_parcel_become_one() {
        let mut shop = Parcel::new(&mail(Step::Shipped, 10));
        let carrier = Parcel::new(&Sighting {
            tracking: carrier::proven("1Z999AA10123456784"),
            step: Some(Step::Delivered),
            place: Some("Left at the front door".into()),
            ..Sighting::new("ups.com", 40)
        });
        shop.absorb(&carrier);
        assert_eq!(shop.shop.as_deref(), Some("Example Shop"));
        assert_eq!(shop.carrier, Some(Carrier::Ups));
        assert_eq!(shop.steps, [(Step::Shipped, 10), (Step::Delivered, 40)]);
        assert_eq!(
            shop.page().unwrap().as_str(),
            "https://www.ups.com/track?tracknum=1Z999AA10123456784"
        );
    }

    #[test]
    fn a_person_may_say_it_came_and_take_that_back() {
        let mut parcel = Parcel::new(&mail(Step::Shipped, 10));
        parcel.received(90);
        assert_eq!(
            (parcel.step, parcel.reached(Step::Delivered)),
            (Step::Delivered, Some(90))
        );
        parcel.not_received();
        assert_eq!(
            (parcel.step, parcel.reached(Step::Delivered)),
            (Step::Shipped, None)
        );
        let mut told = Parcel::new(&mail(Step::Delivered, 10));
        told.not_received();
        assert_eq!(told.step, Step::Delivered, "a mail said so");
    }

    #[test]
    fn the_page_groups_parcels_by_what_the_day_brings() {
        let shipped = |on, due| {
            Parcel::new(&Sighting {
                due,
                ..numbered(Step::Shipped, noon(on))
            })
        };
        assert_eq!(group(&shipped(10, due(15)), 14), Some(Group::Coming));
        assert_eq!(group(&shipped(10, due(15)), 15), Some(Group::Today));
        assert_eq!(
            group(&shipped(10, due(15)), 17),
            Some(Group::Coming),
            "late"
        );
        assert_eq!(group(&shipped(10, due(15)), 19), Some(Group::Silent));
        assert_eq!(group(&shipped(1, due(2)), 25), None, "long given up");
        assert_eq!(
            group(&shipped(1, None), 20),
            Some(Group::Coming),
            "no day named"
        );
        assert_eq!(
            group(&shipped(18, due(15)), 19),
            Some(Group::Coming),
            "new mail"
        );

        let out = Parcel::new(&numbered(Step::OutForDelivery, noon(15)));
        assert_eq!(group(&out, 15), Some(Group::Today));
        assert_eq!(group(&out, 16), Some(Group::Silent), "not still on the van");
        let waiting = Parcel::new(&numbered(Step::ReadyForPickup, noon(10)));
        assert_eq!(group(&waiting, 17), Some(Group::Today));
        assert_eq!(group(&waiting, 18), Some(Group::Silent), "sent back by now");
    }

    #[test]
    fn a_parcel_without_a_number_waits_for_one_off_the_page() {
        let mut parcel = Parcel::new(&Sighting {
            title: Some("Desk lamp".into()),
            ..mail(Step::Ordered, noon(10))
        });
        assert_eq!(group(&parcel, 10), None);
        parcel.take(&mail(Step::OutForDelivery, noon(12)));
        assert_eq!(group(&parcel, 12), None, "however close it is");
        parcel.take(&numbered(Step::OutForDelivery, noon(12)));
        assert_eq!(group(&parcel, 12), Some(Group::Today));
        assert_eq!(parcel.title.as_deref(), Some("Desk lamp"));
    }

    #[test]
    fn the_shops_page_is_looked_at_a_few_times_for_the_number() {
        let page = |at: &str| HttpsUrl::parse(at);
        let shop = |step, at| Sighting {
            track: page("https://shop.example/t/1"),
            ..mail(step, at)
        };
        let to_look_at = |parcel: &Parcel, now: EpochMillis| {
            let day_of = |at| Day((at / (24 * HOUR)) as i32);
            let today = day_of(now).date().unwrap();
            parcel.to_look_at(now, today, day_of).cloned()
        };
        let mut parcel = Parcel::new(&shop(Step::Ordered, noon(9)));
        assert_eq!(to_look_at(&parcel, noon(9)), None, "it has none yet");
        parcel.take(&shop(Step::Shipped, noon(10)));
        let mut now = noon(10);
        for wait in LOOK_AGAIN {
            assert_eq!(to_look_at(&parcel, now), page("https://shop.example/t/1"));
            parcel.looked(now, false);
            now += wait * HOUR;
            assert_eq!(to_look_at(&parcel, now - 1), None);
        }
        assert!(to_look_at(&parcel, now).is_some());
        parcel.looked(now, false);
        assert_eq!(to_look_at(&parcel, now + 48 * HOUR), None, "no more");

        // A newer mail links to a page nobody has looked at.
        parcel.take(&Sighting {
            track: page("https://parcels.example/t/2"),
            ..mail(Step::OutForDelivery, now + HOUR)
        });
        assert_eq!(
            to_look_at(&parcel, now + HOUR),
            page("https://parcels.example/t/2")
        );
        assert_eq!(to_look_at(&parcel, noon(28)), None, "long given up");
        let mut closed = parcel.clone();
        closed.looked(now + HOUR, true);
        assert_eq!(to_look_at(&closed, now + 48 * HOUR), None, "it stays shut");
        parcel.take(&numbered(Step::OutForDelivery, now + 2 * HOUR));
        assert_eq!(to_look_at(&parcel, now + 2 * HOUR), None, "here it is");

        let mut kept = Parcel::new(&shop(Step::Shipped, noon(10)));
        assert!(to_look_at(&kept, noon(10)).is_some());
        kept.seller = Some("amazon.com".to_string());
        assert_eq!(to_look_at(&kept, noon(10)), None, "left out by now");
    }

    #[test]
    fn two_weeks_after_it_came_a_parcel_is_forgotten() {
        let mut came = Parcel::new(&Sighting {
            title: Some("Desk lamp".into()),
            place: Some("Left at the front door".into()),
            track: HttpsUrl::parse("https://shop.example/t/1"),
            ..numbered(Step::Shipped, noon(1))
        });
        came.take(&numbered(Step::Delivered, noon(3)));
        // Mail that asks how it was does not make the two weeks longer.
        came.take(&numbered(Step::Delivered, noon(9)));
        let done =
            |parcel: &Parcel, on| parcel.is_done(day(on), |at| Day((at / (24 * HOUR)) as i32));
        assert_eq!(group(&came, 16), Some(Group::Delivered));
        assert!(!done(&came, 16));
        assert_eq!(group(&came, 17), None);
        assert!(done(&came, 17));

        came.forget();
        let json = came.to_json().unwrap();
        for gone in ["lamp", "Example", "1001", "door", "shop.example"] {
            assert!(!json.contains(gone), "{gone} in {json}");
        }
        came.take(&numbered(Step::Delivered, noon(20)));
        assert_eq!(group(&came, 20), None, "a late mail does not bring it back");

        let mut by_hand = Parcel::new(&numbered(Step::Shipped, noon(1)));
        by_hand.received(noon(10));
        assert_eq!(group(&by_hand, 23), Some(Group::Delivered));
        assert_eq!(group(&by_hand, 24), None, "from the day the person said so");
    }

    #[test]
    fn a_shop_parcel_and_a_carrier_parcel_of_one_day_may_be_one() {
        let ebay = Parcel::new(&Sighting {
            carrier: Some(Carrier::Usps),
            due: due(14),
            ..mail(Step::Shipped, 10)
        });
        let usps = |day| {
            Parcel::new(&Sighting {
                tracking: carrier::proven("9400100000000000000006"),
                step: Some(Step::Shipped),
                due: due(day),
                ..Sighting::new("usps.com", 20)
            })
        };
        assert!(ebay.may_be(&usps(14)) && usps(14).may_be(&ebay));
        assert!(!ebay.may_be(&usps(15)), "another day");
        assert!(!ebay.may_be(&ebay) && !usps(14).may_be(&usps(14)));
        let other = Parcel {
            carrier: Some(Carrier::Ups),
            ..ebay.clone()
        };
        assert!(!other.may_be(&usps(14)), "another carrier");
        let sold = Parcel {
            outgoing: true,
            ..usps(14)
        };
        assert!(!ebay.may_be(&sold));
        let off = Parcel {
            trouble: Some(Trouble::Cancelled),
            ..ebay.clone()
        };
        assert!(!off.may_be(&usps(14)) && !usps(14).may_be(&off));
        let undated = Parcel { due: None, ..ebay };
        assert!(!undated.may_be(&Parcel {
            due: None,
            ..usps(14)
        }));
    }

    #[test]
    fn a_parcel_the_person_sends_or_called_off_has_no_place() {
        let mut parcel = Parcel::new(&numbered(Step::Shipped, noon(10)));
        parcel.take(&Sighting {
            step: None,
            outgoing: true,
            ..mail(Step::Shipped, noon(9))
        });
        assert_eq!(group(&parcel, 11), None);
        let off = Parcel::new(&Sighting {
            step: None,
            trouble: Some(Trouble::Cancelled),
            ..numbered(Step::Ordered, noon(10))
        });
        assert_eq!(group(&off, 11), None);
    }

    #[test]
    fn a_parcel_survives_the_store() {
        let mut parcel = Parcel::new(&Sighting {
            tracking: Some(Tracking {
                number: "GFUS0100000000001".into(),
                carrier: Some(Carrier::Other("Gofo".into())),
            }),
            due: due(17),
            trouble: Some(Trouble::Attempted),
            ..mail(Step::Shipped, 10)
        });
        parcel.received(20);
        let json = parcel.to_json().unwrap();
        assert_eq!(Parcel::from_json(&json), Some(parcel));
        // A row of an older build has fewer fields.
        assert!(Parcel::from_json(r#"{"step":"shipped","steps":[],"said_at":1}"#).is_some());
        assert!(Parcel::from_json("{}").is_none());
    }
}
