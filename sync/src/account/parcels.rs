//! Reading shipping mail for parcels as it arrives, on this computer and
//! with no model. The rules are `mailrs_domain::parcel`'s, and nothing here
//! asks a carrier anything.
//!
//! It goes as the reading for bookings does: after a tick the newest likely
//! messages that no read has finished are fetched, a few at a time, and
//! filed oldest first. Mail in the Trash is read too, since many people
//! throw a shipping mail out as soon as they have seen it.

use std::sync::atomic::{AtomicI64, Ordering};

use chrono::TimeZone;
use mailrs_domain::booking::{self, Mail, from_things};
use mailrs_domain::parcel::{self, Letter, Sighting};
use mailrs_domain::{ChangeEvent, EpochMillis, MessageBody, MessageMeta};
use mailrs_store::{accounts, messages, parcels};

use super::AccountSync;
use crate::{BackendError, SyncError, now_millis};

/// Since when this run reads arriving mail for parcels, or 0 while it does
/// not, which is whether the Packages plugin is on.
static TRACKING: AtomicI64 = AtomicI64::new(0);

/// Hands over the plugin's switch, from the preferences.
pub fn set_tracking(on: bool) {
    if on {
        // Left alone when it was on already.
        let _ = TRACKING.compare_exchange(0, now_millis(), Ordering::Relaxed, Ordering::Relaxed);
    } else {
        TRACKING.store(0, Ordering::Relaxed);
    }
}

fn tracking() -> Option<EpochMillis> {
    Some(TRACKING.load(Ordering::Relaxed)).filter(|since| *since != 0)
}

/// How far back the first look goes. Most parcels take less.
const REACH: i64 = 45 * 24 * 60 * 60 * 1000;
/// The newest messages one tick looks over.
const SCAN: usize = 300;
/// Bodies one tick fetches for reading.
const FETCHES: usize = 20;
/// Failed fetches before a message is given up on.
const TRIES: i64 = 3;

/// The local date of an instant.
fn date_of(at: EpochMillis) -> chrono::NaiveDate {
    chrono::Local
        .timestamp_millis_opt(at)
        .earliest()
        .map_or_else(chrono::NaiveDate::default, |at| at.date_naive())
}

/// The local day of an instant, as [`parcel::Parcel::group`] asks for it.
pub fn day(at: EpochMillis) -> booking::Day {
    booking::Day::of(date_of(at))
}

/// Whether a message may be about a parcel. Subjects the booking reader
/// knows count too, since a shop may mark its mail up in a language these
/// rules do not read.
fn likely(from: &str, subject: &str, own: &[String]) -> bool {
    if own.iter().any(|own| own.eq_ignore_ascii_case(from)) || parcel::left_out(from) {
        return false;
    }
    parcel::likely(from, subject)
        || booking::likely(
            &booking::Meta {
                from,
                subject,
                own,
                roles: &[],
            },
            &[],
        )
}

/// What a message says about parcels: its markup first and its words after
/// it, since they know a day and an hour the markup may leave out. The text
/// part of some mail leaves out the number, the day or the place, and that
/// of other mail only says that there is HTML, so both parts are read.
fn sightings(meta: &MessageMeta, body: &MessageBody, mail: &Mail) -> Vec<Sighting> {
    let html = body.html.as_deref();
    let marked: Vec<Sighting> = html
        .map(|html| from_things(&mailrs_mime::markup::things(html), mail))
        .unwrap_or_default()
        .iter()
        .flat_map(parcel::marked)
        .collect();
    let links = html.map(mailrs_mime::markup::links).unwrap_or_default();
    let from = meta.from.as_ref();
    let address = from.map_or("", |a| a.email.as_str());
    let name = from.and_then(|a| a.name.as_deref()).unwrap_or_default();
    let read = |text: &str| {
        parcel::read(
            &Letter {
                from: address,
                from_name: name,
                subject: &meta.subject,
                text,
                links: &links,
                sent: date_of(meta.date),
                at: meta.date,
            },
            mail,
        )
    };
    let text = body.text.as_deref().map(read).unwrap_or_default();
    let html = html
        .map(|html| read(&mailrs_mime::html::html_to_text(html)))
        .unwrap_or_default();
    let mut found = together(marked, text, html);
    let sender = parcel::sender(mail, address, name);
    for seen in &mut found {
        seen.sender.clone_from(&sender);
    }
    found
}

/// Makes one account of what the markup of a mail says and what its words
/// do, which a mail in two parts holds twice.
fn together(marked: Vec<Sighting>, text: Vec<Sighting>, html: Vec<Sighting>) -> Vec<Sighting> {
    let numbers = |seen: &[Sighting]| -> Vec<String> {
        let numbers = seen.iter().filter_map(|seen| seen.tracking.as_ref());
        numbers.map(|tracking| tracking.number.clone()).collect()
    };
    let named = |seen: &Sighting| seen.tracking.is_some();
    let mut found = marked;
    if text.is_empty() || !text.iter().any(named) && html.iter().any(named) {
        found.extend(text);
        found.extend(html);
    } else {
        let known = numbers(&text);
        found.extend(text);
        found.extend(html.into_iter().filter_map(|seen| {
            match &seen.tracking {
                Some(tracking) if !known.contains(&tracking.number) => {
                    // Another box, unless it is a number one part cut short.
                    let cut = |known: &String| {
                        known.contains(&tracking.number) || tracking.number.contains(known)
                    };
                    (!known.iter().any(cut)).then_some(seen)
                }
                // The second reading of a parcel only adds details.
                _ => Some(Sighting {
                    step: None,
                    trouble: None,
                    ..seen
                }),
            }
        }));
    }
    // A mail that names one number is about that parcel all through, and
    // not about any other box of the order it names beside it.
    let mut all = found.iter().filter(|seen| named(seen));
    let first = all.next().cloned();
    if let Some(only) = first.filter(|first| all.all(|seen| seen.strong() == first.strong())) {
        for seen in found.iter_mut().filter(|seen| !named(seen)) {
            seen.tracking.clone_from(&only.tracking);
        }
    }
    found
}

impl AccountSync {
    /// Writes down since when the tracker is on, or that it is off, and
    /// answers whether it is on. The notices need the time, so it is written
    /// before the first parcel is.
    async fn follow_switch(&self) -> Result<bool, SyncError> {
        let since = tracking();
        if since.is_some() != self.db.read(parcels::since).await?.is_some() {
            self.db.write(move |c| parcels::set_since(c, since)).await?;
        }
        Ok(since.is_some())
    }

    /// Fetches a message and reads it for parcels, unless that was done
    /// while this waited for its turn.
    async fn read_for_parcels(&self, message_id: &str) -> Result<(), SyncError> {
        let _turn = self.parcels_turn.lock().await;
        let (account_id, id) = (self.account_id, message_id.to_string());
        let read = self
            .db
            .read(move |c| parcels::outcome(c, account_id, &id))
            .await?;
        if read.is_some_and(|(outcome, _)| outcome != "retry") {
            return Ok(());
        }
        let body = self.body_to_read(message_id).await?;
        self.file_parcels(message_id, &body).await
    }

    /// Reads `body` of `message_id` for parcels, files what it says and
    /// records the read, so nobody reads the message twice.
    async fn file_parcels(&self, message_id: &str, body: &MessageBody) -> Result<(), SyncError> {
        let Some((meta, _, mail)) = self.read_context(message_id, body).await? else {
            return Ok(());
        };
        let found = mail
            .map(|mail| sightings(&meta, body, &mail))
            .unwrap_or_default();
        let (account_id, id) = (self.account_id, message_id.to_string());
        let filed = self
            .db
            .write(move |c| {
                let filed = parcels::file(c, account_id, &id, &found)?;
                let outcome = if filed.is_empty() { "none" } else { "filed" };
                parcels::record(c, account_id, &id, outcome, 0, now_millis())?;
                Ok(filed.len())
            })
            .await?;
        if filed > 0 {
            tracing::debug!(account = account_id, filed, "filed parcels from a message");
            self.emit(ChangeEvent::ParcelsChanged);
        }
        Ok(())
    }

    /// Reads the newest likely messages nobody has read for parcels yet.
    /// Returns whether more wait.
    pub(crate) async fn parcels_step(&self) -> Result<bool, SyncError> {
        let on = self.follow_switch().await?;
        // Offline fetches fail for no fault of the message, so they are not
        // counted: wait for the network.
        let local = self.mail.capabilities().local_mailboxes;
        if !on || (!local && !self.network_available()) {
            return Ok(false);
        }
        let account_id = self.account_id;
        let since = now_millis() - REACH;
        let (account, candidates) = self
            .db
            .read(move |c| {
                Ok((
                    accounts::account(c, account_id)?,
                    parcels::candidates(c, account_id, since, SCAN)?,
                ))
            })
            .await?;
        let Some(account) = account else {
            return Ok(false);
        };
        let full = candidates.len() == SCAN;
        let own = [account.email.clone()];
        let (mut todo, other): (Vec<_>, Vec<_>) = candidates
            .into_iter()
            .partition(|c| likely(&c.from, &c.subject, &own));
        if !other.is_empty() {
            self.db
                .write(move |c| {
                    for message in &other {
                        parcels::record(c, account_id, &message.id, "skip", 0, now_millis())?;
                    }
                    Ok(())
                })
                .await?;
        }
        let more = full || todo.len() > FETCHES;
        todo.truncate(FETCHES);
        // Oldest first, so a later mail finds the parcel an earlier one made.
        todo.sort_by_key(|candidate| candidate.date);
        for candidate in todo {
            match self.read_for_parcels(&candidate.id).await {
                Ok(()) => {}
                Err(SyncError::Store(err)) => return Err(err.into()),
                Err(SyncError::Backend(
                    err @ (BackendError::NeedsReauth | BackendError::NeedsPermission),
                )) => return Err(err.into()),
                Err(err) => {
                    // A failure counts as a try, transient or not, so a body
                    // that will not come cannot hold the step up for ever.
                    let tries = candidate.tries + 1;
                    tracing::warn!(account = account_id, %err, tries, "could not fetch a body to read for parcels");
                    let outcome = if tries >= TRIES { "failed" } else { "retry" };
                    let id = candidate.id;
                    self.db
                        .write(move |c| {
                            parcels::record(c, account_id, &id, outcome, tries, now_millis())
                        })
                        .await?;
                    // The server is struggling: leave the rest for the next
                    // tick, and do not ask for it at once.
                    if matches!(&err, SyncError::Backend(e) if e.is_transient()) {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(more)
    }

    /// The parcels a message that has just arrived is about, read now when
    /// the arrival step has not come to it. A parcel's own notification
    /// then takes the place of the mail's.
    pub async fn parcels_in(&self, message_id: &str) -> Result<Vec<i64>, SyncError> {
        if !self.follow_switch().await? {
            return Ok(Vec::new());
        }
        let (account_id, id) = (self.account_id, message_id.to_string());
        let (account, meta) = self
            .db
            .read(move |c| {
                Ok((
                    accounts::account(c, account_id)?,
                    messages::by_ids(c, account_id, std::slice::from_ref(&id))?.pop(),
                ))
            })
            .await?;
        let (Some(account), Some(meta)) = (account, meta) else {
            return Ok(Vec::new());
        };
        let from = meta.from.as_ref().map_or("", |a| a.email.as_str());
        if likely(from, &meta.subject, &[account.email]) {
            self.read_for_parcels(message_id).await?;
        }
        let id = message_id.to_string();
        Ok(self
            .db
            .read(move |c| parcels::of_message(c, account_id, &id))
            .await?)
    }

    /// Drops what the store keeps for parcels past their time.
    pub(crate) async fn prune_parcels(&self, now: EpochMillis) -> Result<(), SyncError> {
        let today = date_of(now);
        self.db
            .write(move |c| parcels::prune(c, now, today, day))
            .await?;
        Ok(())
    }
}
