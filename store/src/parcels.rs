//! Parcels read from shipping mail: one row per parcel, the keys mails name
//! it by, the messages it came from, and which messages have been read for
//! parcels at all.
//!
//! A parcel is the person's, whichever account its mails came to, and it
//! stays when they are deleted. The body is the parcel as JSON.

use chrono::NaiveDate;
use mailrs_domain::booking::{Day, HttpsUrl, Step, registrable};
use mailrs_domain::parcel::{self, Carrier, Group, Notices, Parcel, Sighting, Tracking};
use mailrs_domain::{AccountId, Address, EpochMillis};
use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

/// How long a parcel stays after its last mail. Longer than the page shows
/// it, so a late mail about it finds it rather than starting it again.
const KEEP_FOR: i64 = 120 * 24 * 60 * 60 * 1000;

/// How long a record of a read stays: past the reach of the arrival scan.
const READ_KEPT: i64 = 60 * 24 * 60 * 60 * 1000;

/// The id of the Packages plugin, under which `plugin_kv` keeps the
/// tracker's own state.
pub const PLUGIN: &str = "packages";
const SINCE: &str = "since";
/// What the person did about the mails a carrier sends of deliveries, by
/// the carrier's name.
const NOTICES: &str = "notices:";

/// Every parcel, also those that left the page.
const ALL: &str = "SELECT id, body, hidden, told FROM parcels";

/// How many of the newest shipping mails are looked at for the address a
/// carrier writes to.
const WRITTEN: i64 = 500;

/// A stored parcel.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: i64,
    pub parcel: Parcel,
    /// The person took it off the page.
    pub hidden: bool,
    /// The last step a notification told of.
    pub told: Option<Step>,
}

fn step_text(step: Step) -> &'static str {
    match step {
        Step::Ordered => "ordered",
        Step::Shipped => "shipped",
        Step::OutForDelivery => "out_for_delivery",
        Step::ReadyForPickup => "ready_for_pickup",
        Step::Delivered => "delivered",
    }
}

fn step_of(text: &str) -> Option<Step> {
    [
        Step::Ordered,
        Step::Shipped,
        Step::OutForDelivery,
        Step::ReadyForPickup,
        Step::Delivered,
    ]
    .into_iter()
    .find(|step| step_text(*step) == text)
}

type Stored = (i64, String, bool, Option<String>);

fn stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

/// A body this build cannot read, from a newer or older one, is skipped.
fn parse((id, body, hidden, told): Stored) -> Option<Row> {
    Some(Row {
        id,
        parcel: Parcel::from_json(&body)?,
        hidden,
        told: told.as_deref().and_then(step_of),
    })
}

/// One parcel by its row id.
pub fn get(conn: &Connection, id: i64) -> Result<Option<Row>> {
    let found = conn
        .prepare_cached("SELECT id, body, hidden, told FROM parcels WHERE id = ?1")?
        .query_row(params![id], stored)
        .optional()?;
    Ok(found.and_then(parse))
}

/// Every parcel nobody took off the page, the one with the newest mail
/// first. There are a few hundred at most, and only the reader of the body
/// can tell which the page shows.
pub fn list(conn: &Connection) -> Result<Vec<Row>> {
    rows(
        conn,
        "SELECT id, body, hidden, told FROM parcels WHERE hidden = 0 ORDER BY said_at DESC, id DESC",
    )
}

fn rows(conn: &Connection, query: &str) -> Result<Vec<Row>> {
    let mut stmt = conn.prepare_cached(query)?;
    let rows = stmt.query_map([], stored)?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(parse)
        .collect())
}

/// How many parcels the page lists under Today, for the count beside its
/// row. `day_of` tells the local day of an instant.
pub fn count_today(
    conn: &Connection,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> Result<i64> {
    let rows = list(conn)?;
    let due = rows
        .iter()
        .filter(|row| row.parcel.group(today, &day_of) == Some(Group::Today))
        .count();
    Ok(due as i64)
}

fn save(conn: &Connection, id: Option<i64>, parcel: &Parcel) -> Result<Option<i64>> {
    let Some(body) = parcel.to_json() else {
        return Ok(None);
    };
    match id {
        Some(id) => {
            conn.prepare_cached("UPDATE parcels SET body = ?2, said_at = ?3 WHERE id = ?1")?
                .execute(params![id, body, parcel.said_at])?;
            Ok(Some(id))
        }
        None => {
            conn.prepare_cached("INSERT INTO parcels (body, said_at) VALUES (?1, ?2)")?
                .execute(params![body, parcel.said_at])?;
            Ok(Some(conn.last_insert_rowid()))
        }
    }
}

/// The parcels `key` names.
fn named(conn: &Connection, key: &str) -> Result<Vec<i64>> {
    let mut ask = conn.prepare_cached("SELECT parcel_id FROM parcel_keys WHERE key = ?1")?;
    let ids = ask.query_map(params![key], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// The parcels of the order `weak` names, and whether each has a key of
/// its own.
fn of_order(conn: &Connection, weak: &str) -> Result<Vec<(i64, bool)>> {
    let mut ask = conn.prepare_cached(
        "SELECT k.parcel_id, EXISTS (SELECT 1 FROM parcel_keys s \
                                     WHERE s.parcel_id = k.parcel_id AND s.strong = 1) \
         FROM parcel_keys k WHERE k.key = ?1 ORDER BY k.parcel_id",
    )?;
    let rows = ask.query_map(params![weak], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The parcel of an order that a mail naming only the order is about: the
/// only one, or else the one furthest on its way that has not come yet.
fn likeliest(conn: &Connection, order: &[(i64, bool)]) -> Result<Option<i64>> {
    if let [(only, _)] = order {
        return Ok(Some(*only));
    }
    let mut rows = Vec::new();
    for (id, _) in order {
        rows.extend(get(conn, *id)?);
    }
    let open = rows
        .iter()
        .filter(|row| row.parcel.step != Step::Delivered)
        // The first of the furthest: `max_by_key` would take the last.
        .rev()
        .max_by_key(|row| row.parcel.step);
    Ok(open.or(rows.last()).map(|row| row.id))
}

/// Files what one message says, and answers the parcels it is about.
///
/// A parcel is found by the keys that are its own. A mail that brings the
/// first such key of an order takes over the parcel the order's earlier
/// mails made, and every further box of the order is a parcel of its own.
pub fn file(
    conn: &Connection,
    account_id: AccountId,
    message_id: &str,
    found: &[Sighting],
) -> Result<Vec<i64>> {
    let mut filed = Vec::new();
    for seen in found {
        let strong = seen.strong();
        let mut ids = match &strong {
            Some(key) => named(conn, key)?,
            None => Vec::new(),
        };
        if let Some(weak) = seen.weak() {
            let order = of_order(conn, &weak)?;
            ids.extend(match strong {
                None => likeliest(conn, &order)?,
                // The parcel this order had before its boxes had numbers.
                Some(_) => order.iter().find(|(_, own)| !own).map(|(id, _)| *id),
            });
        }
        let Some((id, parcel)) = unite(conn, ids, seen)? else {
            continue;
        };
        conn.prepare_cached(
            "INSERT OR REPLACE INTO parcel_messages (parcel_id, account_id, message_id, date) \
             VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![id, account_id, message_id, seen.at])?;
        let id = pair(conn, id, &parcel)?;
        if !filed.contains(&id) {
            filed.push(id);
        }
    }
    Ok(filed)
}

/// Makes one parcel of all that `ids` names, or a new one when that is none,
/// and adds what `seen` says of it. Answers its id and the parcel.
fn unite(conn: &Connection, mut ids: Vec<i64>, seen: &Sighting) -> Result<Option<(i64, Parcel)>> {
    ids.sort_unstable();
    ids.dedup();
    let mut rows = Vec::new();
    for id in ids {
        rows.extend(get(conn, id)?);
    }
    let hidden = off_the_page(&rows);
    let mut rows = rows.into_iter();
    let kept = rows.next();
    let id = kept.as_ref().map(|row| row.id);
    let mut parcel = match kept {
        Some(row) => {
            let mut parcel = row.parcel;
            for other in rows {
                parcel.absorb(&other.parcel);
                join(conn, row.id, &other)?;
                set_hidden(conn, row.id, hidden)?;
            }
            parcel.take(seen);
            parcel
        }
        None => Parcel::new(seen),
    };
    if parcel.outgoing {
        // Nobody waits for it, so it keeps nothing about where it goes.
        parcel.place = None;
    }
    let Some(id) = save(conn, id, &parcel)? else {
        return Ok(None);
    };
    let mut key = conn.prepare_cached(
        "INSERT OR IGNORE INTO parcel_keys (key, parcel_id, strong) VALUES (?1, ?2, ?3)",
    )?;
    for (name, strong) in [(seen.strong(), true), (seen.weak(), false)] {
        if let Some(name) = name {
            key.execute(params![name, id, strong])?;
        }
    }
    Ok(Some((id, parcel)))
}

/// Whether the parcel that `rows` turn out to be is off the page. The page
/// shows none without a number, so when some have one, theirs is the word.
fn off_the_page(rows: &[Row]) -> bool {
    let numbered = rows.iter().any(|row| row.parcel.tracking.is_some());
    rows.iter()
        .filter(|row| !numbered || row.parcel.tracking.is_some())
        .all(|row| row.hidden)
}

/// The parcels that lack only a tracking number, each with the page of its
/// shop to look for one on.
pub fn to_look_at(
    conn: &Connection,
    now: EpochMillis,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> Result<Vec<(i64, HttpsUrl)>> {
    Ok(list(conn)?
        .iter()
        .filter_map(|row| Some((row.id, row.parcel.to_look_at(now, today, &day_of)?.clone())))
        .collect())
}

/// What a look at the shop's page brought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Found(Tracking),
    /// No number, but there may be one later.
    Nothing,
    /// It opens to nobody who has not signed in.
    Closed,
}

/// Files what a look at `page` brought for parcel `id`, and answers whether
/// that was its number. A mail may have come while somebody looked and told
/// the number, or of another page, and then the look was for nothing.
pub fn looked(
    conn: &Connection,
    id: i64,
    page: &HttpsUrl,
    look: &Look,
    now: EpochMillis,
) -> Result<bool> {
    let Some(mut row) = get(conn, id)? else {
        return Ok(false);
    };
    if row.parcel.tracking.is_some() || row.parcel.track.as_ref() != Some(page) {
        return Ok(false);
    }
    let Look::Found(tracking) = look else {
        row.parcel.looked(now, *look == Look::Closed);
        save(conn, Some(id), &row.parcel)?;
        return Ok(false);
    };
    // The shop's word and no more: nothing here is news of the parcel.
    let seller = row.parcel.seller.as_deref().unwrap_or_default();
    let seen = Sighting {
        tracking: Some(tracking.clone()),
        ..Sighting::new(seller, row.parcel.said_at)
    };
    // The carrier may have written about it under this number already.
    let mut ids = named(conn, &tracking.key())?;
    ids.push(id);
    Ok(unite(conn, ids, &seen)?.is_some())
}

/// Joins parcel `id` with the one that has its other half, when it is the
/// only one that may be and nothing else lays claim to it. One the person
/// took off the page stays as it is. Answers the id of the parcel that
/// stays.
fn pair(conn: &Connection, id: i64, parcel: &Parcel) -> Result<i64> {
    let rows = list(conn)?;
    if !rows.iter().any(|row| row.id == id) {
        return Ok(id);
    }
    let mut partners = rows
        .iter()
        .filter(|row| row.id != id && parcel.may_be(&row.parcel));
    let (Some(partner), None) = (partners.next(), partners.next()) else {
        return Ok(id);
    };
    let rival = rows
        .iter()
        .any(|row| row.id != id && row.id != partner.id && partner.parcel.may_be(&row.parcel));
    if rival {
        return Ok(id);
    }
    let Some(mine) = get(conn, id)? else {
        return Ok(id);
    };
    let (kept, gone) = match id < partner.id {
        true => (&mine, partner),
        false => (partner, &mine),
    };
    let mut parcel = kept.parcel.clone();
    parcel.absorb(&gone.parcel);
    join(conn, kept.id, gone)?;
    save(conn, Some(kept.id), &parcel)?;
    Ok(kept.id)
}

/// Moves the keys and messages of `other` to parcel `id` and drops it.
fn join(conn: &Connection, id: i64, other: &Row) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO parcel_keys (key, parcel_id, strong) \
         SELECT key, ?1, strong FROM parcel_keys WHERE parcel_id = ?2",
        params![id, other.id],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO parcel_messages (parcel_id, account_id, message_id, date) \
         SELECT ?1, account_id, message_id, date FROM parcel_messages WHERE parcel_id = ?2",
        params![id, other.id],
    )?;
    if let Some(step) = other.told {
        told(conn, id, step)?;
    }
    conn.execute("DELETE FROM parcels WHERE id = ?1", params![other.id])?;
    Ok(())
}

/// Records that a notification told of `step`. It never goes back, so a
/// parcel that sets out twice is announced once.
pub fn told(conn: &Connection, id: i64, step: Step) -> Result<()> {
    if get(conn, id)?.is_some_and(|row| row.told < Some(step)) {
        conn.execute(
            "UPDATE parcels SET told = ?2 WHERE id = ?1",
            params![id, step_text(step)],
        )?;
    }
    Ok(())
}

/// Takes a parcel off the page, or puts it back.
pub fn set_hidden(conn: &Connection, id: i64, hidden: bool) -> Result<()> {
    conn.execute(
        "UPDATE parcels SET hidden = ?2 WHERE id = ?1",
        params![id, hidden],
    )?;
    Ok(())
}

/// Writes down that the person says a parcel came, or takes that back.
pub fn set_received(conn: &Connection, id: i64, received: bool, now: EpochMillis) -> Result<()> {
    let Some(mut row) = get(conn, id)? else {
        return Ok(());
    };
    match received {
        true => row.parcel.received(now),
        false => row.parcel.not_received(),
    }
    save(conn, Some(id), &row.parcel)?;
    Ok(())
}

/// The newest mail about a parcel that is still stored: its account, its
/// thread and itself.
pub fn mail_of(conn: &Connection, id: i64) -> Result<Option<(AccountId, String, String)>> {
    Ok(conn
        .prepare_cached(
            "SELECT m.account_id, m.thread_id, m.id FROM parcel_messages x \
             JOIN messages m ON m.account_id = x.account_id AND m.id = x.message_id \
             WHERE x.parcel_id = ?1 ORDER BY x.date DESC, m.id DESC LIMIT 1",
        )?
        .query_row(params![id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?)
}

/// The parcels a message is about.
pub fn of_message(conn: &Connection, account_id: AccountId, message_id: &str) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare_cached(
        "SELECT parcel_id FROM parcel_messages WHERE account_id = ?1 AND message_id = ?2 \
         ORDER BY parcel_id",
    )?;
    let rows = stmt.query_map(params![account_id, message_id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The parcels this message is about.
pub fn rows_of_message(
    conn: &Connection,
    account_id: AccountId,
    message_id: &str,
) -> Result<Vec<Row>> {
    let ids = of_message(conn, account_id, message_id)?;
    ids.into_iter()
        .filter_map(|id| get(conn, id).transpose())
        .collect()
}

/// What the last read of this message found, and how many tries it took.
pub fn outcome(
    conn: &Connection,
    account_id: AccountId,
    message_id: &str,
) -> Result<Option<(String, i64)>> {
    Ok(conn
        .prepare_cached(
            "SELECT outcome, tries FROM parcel_reads WHERE account_id = ?1 AND message_id = ?2",
        )?
        .query_row(params![account_id, message_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?)
}

pub fn record(
    conn: &Connection,
    account_id: AccountId,
    message_id: &str,
    outcome: &str,
    tries: i64,
    now: EpochMillis,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO parcel_reads (account_id, message_id, outcome, tries, read_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO UPDATE SET outcome = excluded.outcome, \
         tries = excluded.tries, read_at = excluded.read_at",
    )?
    .execute(params![account_id, message_id, outcome, tries, now])?;
    Ok(())
}

/// A message nobody has read for parcels yet, as the store knows it
/// without its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub from: String,
    pub subject: String,
    pub date: EpochMillis,
    pub tries: i64,
}

/// The candidates of an account, newest first. It names its index, since
/// the engine asks at every tick and the planner would rather go over all
/// the mail of the account than over that of the last weeks.
const CANDIDATES: &str = "SELECT m.id, COALESCE(m.from_addr, ''), m.subject, m.date, COALESCE(r.tries, 0) \
     FROM messages m INDEXED BY messages_by_order \
     LEFT JOIN parcel_reads r ON r.account_id = m.account_id AND r.message_id = m.id \
     WHERE m.account_id = ?1 AND m.date >= ?2 AND COALESCE(r.outcome, 'retry') = 'retry' \
       AND NOT EXISTS (SELECT 1 FROM message_mailboxes l JOIN mailboxes b ON b.key = l.mailbox \
                       WHERE l.account_id = m.account_id AND l.message_id = m.id \
                         AND b.role IN ('junk', 'sent', 'drafts')) \
     ORDER BY m.date DESC, m.id DESC LIMIT ?3";

/// The newest `scan` messages since `since` with no finished read. Mail in
/// the Trash counts: a parcel is no less on its way when its mail has been
/// thrown out. Junk, sent mail and drafts do not.
pub fn candidates(
    conn: &Connection,
    account_id: AccountId,
    since: EpochMillis,
    scan: usize,
) -> Result<Vec<Candidate>> {
    let mut stmt = conn.prepare_cached(CANDIDATES)?;
    let scan = i64::try_from(scan).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![account_id, since, scan], |row| {
        Ok(Candidate {
            id: row.get(0)?,
            from: row.get(1)?,
            subject: row.get(2)?,
            date: row.get(3)?,
            tries: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What is known of the mails `carrier` sends about deliveries. Parcels
/// that left the page count as long as they are kept.
pub fn notices(conn: &Connection, carrier: &Carrier) -> Result<Notices> {
    let all = rows(conn, ALL)?;
    let reported = all.iter().filter_map(|row| row.parcel.reported_by(carrier));
    let kept = kept(conn, &notices_key(carrier))?;
    Ok(Notices {
        last: reported.max(),
        ..kept
            .and_then(|json| Notices::from_json(&json))
            .unwrap_or_default()
    })
}

fn notices_key(carrier: &Carrier) -> String {
    format!("{NOTICES}{}", carrier.name())
}

fn save_notices(conn: &Connection, carrier: &Carrier, known: &Notices) -> Result<()> {
    if let Some(json) = known.to_json() {
        conn.prepare_cached(
            "INSERT INTO plugin_kv (plugin_id, key, value_json, updated_at) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO UPDATE SET \
             value_json = excluded.value_json, updated_at = excluded.updated_at",
        )?
        .execute(params![
            PLUGIN,
            notices_key(carrier),
            json,
            known.asked.unwrap_or_default()
        ])?;
    }
    Ok(())
}

/// Writes down that the person has just turned on the mails `carrier`
/// sends about deliveries.
pub fn asked_for_notices(conn: &Connection, carrier: &Carrier, now: EpochMillis) -> Result<()> {
    let known = Notices {
        asked: Some(now),
        declined: false,
        ..notices(conn, carrier)?
    };
    save_notices(conn, carrier, &known)
}

/// Puts the offer to turn them on away, or brings it back.
pub fn decline_notices(conn: &Connection, carrier: &Carrier, declined: bool) -> Result<()> {
    let known = Notices {
        declined,
        ..notices(conn, carrier)?
    };
    save_notices(conn, carrier, &known)
}

/// The address `carrier` writes to about parcels for the person, by the
/// newest such mail. It is the one the mail is for, which is not that of the
/// account when an alias or another mailbox passes it on.
pub fn written_to(conn: &Connection, carrier: &Carrier) -> Result<Option<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT COALESCE(m.from_addr, ''), m.to_addrs, a.email, p.body FROM parcel_messages x \
         JOIN parcels p ON p.id = x.parcel_id \
         JOIN messages m ON m.account_id = x.account_id AND m.id = x.message_id \
         JOIN accounts a ON a.id = x.account_id \
         ORDER BY x.date DESC LIMIT ?1",
    )?;
    let mut rows = stmt.query(params![WRITTEN])?;
    while let Some(row) = rows.next()? {
        let (from, to): (String, String) = (row.get(0)?, row.get(1)?);
        let (account, body): (String, String) = (row.get(2)?, row.get(3)?);
        let sender = registrable(&from).and_then(|domain| Carrier::of_domain(&domain));
        let sent = Parcel::from_json(&body).is_none_or(|parcel| parcel.outgoing);
        if sender.as_ref() != Some(carrier) || sent {
            continue;
        }
        let to: Vec<Address> = serde_json::from_str(&to).unwrap_or_default();
        return Ok(Some(match <[Address; 1]>::try_from(to) {
            Ok([to]) if to.email.contains('@') => to.email,
            _ => account,
        }));
    }
    Ok(None)
}

/// A value the tracker keeps beside the parcels.
fn kept(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT value_json FROM plugin_kv WHERE plugin_id = ?1 AND key = ?2")?
        .query_row(params![PLUGIN, key], |row| row.get(0))
        .optional()?)
}

/// When the tracker was turned on, and nothing while it is off. What
/// happened before that is on the page and in no notification.
pub fn since(conn: &Connection) -> Result<Option<EpochMillis>> {
    Ok(kept(conn, SINCE)?.and_then(|text| text.parse().ok()))
}

/// Marks the tracker as on from `since`, unless it was already, or as off.
pub fn set_since(conn: &Connection, since: Option<EpochMillis>) -> Result<()> {
    match since {
        Some(at) => conn.execute(
            "INSERT OR IGNORE INTO plugin_kv (plugin_id, key, value_json, updated_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![PLUGIN, SINCE, at.to_string(), at],
        )?,
        None => conn.execute(
            "DELETE FROM plugin_kv WHERE plugin_id = ?1 AND key = ?2",
            params![PLUGIN, SINCE],
        )?,
    };
    Ok(())
}

/// Drops parcels whose last mail is long past, and the read records the
/// scan no longer needs. A parcel that came two weeks ago is forgotten: its
/// number alone stays behind, off the page, so that a mail that asks how it
/// was finds it and does not start it again.
pub fn prune(
    conn: &Connection,
    now: EpochMillis,
    today: NaiveDate,
    day_of: impl Fn(EpochMillis) -> Day,
) -> Result<()> {
    conn.execute(
        "DELETE FROM parcels WHERE said_at < ?1",
        params![now - KEEP_FOR],
    )?;
    conn.execute(
        "DELETE FROM parcel_reads WHERE read_at < ?1 AND NOT EXISTS \
         (SELECT 1 FROM messages m WHERE m.account_id = parcel_reads.account_id \
          AND m.id = parcel_reads.message_id AND m.date >= ?1)",
        params![now - READ_KEPT],
    )?;
    for mut row in rows(conn, ALL)? {
        // An older build read the mail of senders this one leaves out.
        if row.parcel.seller.as_deref().is_some_and(parcel::left_out) {
            conn.execute("DELETE FROM parcels WHERE id = ?1", params![row.id])?;
        } else if row.parcel.is_done(today, &day_of) {
            forget(conn, &mut row)?;
        }
    }
    Ok(())
}

/// Leaves of a parcel what tells a late mail that it is over.
fn forget(conn: &Connection, row: &mut Row) -> Result<()> {
    let before = row.parcel.clone();
    row.parcel.forget();
    if row.parcel != before {
        save(conn, Some(row.id), &row.parcel)?;
        conn.execute(
            "DELETE FROM parcel_keys WHERE parcel_id = ?1 AND strong = 0",
            params![row.id],
        )?;
    }
    if !row.hidden {
        set_hidden(conn, row.id, true)?;
    }
    Ok(())
}
