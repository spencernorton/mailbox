//! The search index: one document per message the store has held, with
//! its subject, its people and its text in an FTS5 table ranked by BM25,
//! and its passage vectors for search by meaning ([`crate::embeddings`]).
//!
//! Triggers keep it in step with `messages` and `bodies` (schema version
//! 72), so no write path has to remember it. A body's text stays in the
//! index after the body cache lets the body go, and a document whose
//! message left the store because the sync window moved on stays too,
//! marked kept ([`keep_thread`]): search goes on finding old mail, and a
//! hit on it is fetched from the server again when it is listed. Mail a
//! server no longer holds, and mail a person erased, leaves the index with
//! its message.

use std::collections::HashSet;

use mailrs_domain::{AccountId, Address, EpochMillis, MessageMeta};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use crate::Result;

/// The SQL function that gives the words of a message's people, for the
/// index's `people` column: `penguin_people(from_name, from_addr,
/// to_addrs, cc_addrs)`.
pub const PEOPLE: &str = "penguin_people";

/// The SQL function that gives a body's words for the index's `body`
/// column: `penguin_mail_text(text, html)`.
pub const MAIL_TEXT: &str = "penguin_mail_text";

/// The most of a body's text the index keeps. A newsletter's words past
/// this are rarely what anyone searches for, and the cap bounds the store.
const MAX_BODY_CHARS: usize = 64 * 1024;

/// Words too common to tell mail apart. A search made only of them keeps
/// them, so "to do" still finds something.
const STOP_WORDS: [&str; 72] = [
    "a", "about", "after", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be",
    "been", "but", "by", "can", "could", "did", "do", "does", "for", "from", "get", "got", "had",
    "has", "have", "how", "i", "if", "in", "into", "is", "it", "its", "me", "my", "no", "not",
    "of", "on", "or", "our", "out", "so", "that", "the", "their", "them", "there", "these", "they",
    "this", "those", "to", "up", "us", "was", "we", "were", "what", "when", "where", "which",
    "who", "why", "will", "with", "would", "you", "your",
];

/// The words of a message's people as the index holds them: each name
/// and address, which the tokenizer splits at `@` and `.`, so a search for
/// a company finds mail from its domain.
pub fn people(
    from_name: Option<&str>,
    from_addr: Option<&str>,
    to_addrs: &str,
    cc_addrs: &str,
) -> String {
    let mut out = String::new();
    let mut add = |part: &str| {
        let part = part.trim();
        if !part.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(part);
        }
    };
    add(from_name.unwrap_or_default());
    add(from_addr.unwrap_or_default());
    for list in [to_addrs, cc_addrs] {
        for address in serde_json::from_str::<Vec<Address>>(list).unwrap_or_default() {
            add(address.name.as_deref().unwrap_or_default());
            add(&address.email);
        }
    }
    out
}

/// A body's words for the index: its text part, or the words of its HTML
/// when it has none, cut to [`MAX_BODY_CHARS`].
pub fn mail_text(text: Option<&str>, html: Option<&str>) -> String {
    let words = match text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => text.to_string(),
        None => html
            .map(mailrs_mime::html::html_to_text)
            .unwrap_or_default(),
    };
    match words.char_indices().nth(MAX_BODY_CHARS) {
        Some((at, _)) => words[..at].to_string(),
        None => words,
    }
}

/// The words of a typed search the index looks for: folded, split at
/// spaces and at the punctuation around a word, the common words dropped
/// unless nothing else is left. Punctuation inside a word ("t-mobile",
/// "lowe's", "amazon.com") keeps it one term, which [`expression`] looks
/// for as its parts in a row or written as one word; split apart, "t"
/// would be dropped as too short and "t-mobile" would find every mail
/// saying "mobile".
pub fn terms(text: &str) -> Vec<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && !JOINERS.contains(&c))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let kept: Vec<String> = words
        .iter()
        .filter(|w| is_joined(w) || (!STOP_WORDS.contains(&w.as_str()) && w.chars().count() > 1))
        .cloned()
        .collect();
    let mut seen = HashSet::new();
    let chosen = if kept.is_empty() { words } else { kept };
    chosen
        .into_iter()
        .filter(|w| seen.insert(w.clone()))
        .collect()
}

/// The punctuation that joins the parts of one word rather than parting
/// two: hyphens, apostrophes, the dots and @ of an address or a domain,
/// and the ampersand and plus of names such as "AT&T" and "Disney+".
const JOINERS: [char; 8] = ['-', '\'', '\u{2019}', '.', '@', '_', '&', '+'];

/// The parts of a term between the punctuation inside it.
fn parts(term: &str) -> Vec<&str> {
    term.split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Whether a term is parts joined by punctuation, such as "t-mobile".
fn is_joined(term: &str) -> bool {
    parts(term).len() > 1
}

/// The start the word forms of `word` share, so a search in the plural
/// or the past tense finds the other forms too: "receipts" finds
/// "receipt", "flights" "flight", "cancelled" "canceled" and
/// "cancellation", "shipped" "shipping". The plain form already finds the
/// others, since every term matches the words that start with it. Only
/// endings come off, so the stem is always the start of the word; a word
/// under five letters, one holding anything but plain letters, and the
/// few words an ending would turn into another word stay whole.
pub fn stem(word: &str) -> &str {
    const WHOLE: [&str; 18] = [
        "anything",
        "ceiling",
        "darling",
        "during",
        "evening",
        "everything",
        "hundred",
        "morning",
        "nothing",
        "pudding",
        "something",
        "spring",
        "sterling",
        "string",
        "united",
        "wedding",
        "wicked",
        "naked",
    ];
    if word.len() < 5 || !word.bytes().all(|b| b.is_ascii_lowercase()) || WHOLE.contains(&word) {
        return word;
    }
    let cut = |ending: usize, least: usize| {
        let base = &word[..word.len() - ending];
        (base.len() >= least).then_some(base)
    };
    let base = if word.ends_with("ies") {
        cut(3, 4).or_else(|| cut(1, 4))
    } else if ["sses", "xes", "ches", "shes", "zzes"]
        .iter()
        .any(|e| word.ends_with(e))
    {
        cut(2, 3)
    } else if word.ends_with("ing") {
        cut(3, 4).map(single)
    } else if word.ends_with("ed") {
        cut(2, 4).map(single)
    } else if word.ends_with('s') && !["ss", "us", "is"].iter().any(|e| word.ends_with(e)) {
        cut(1, 4)
    } else {
        None
    };
    base.unwrap_or(word)
}

/// A stem whose last consonant was doubled before an ending, taken back
/// to one: "shipp" to "ship", "cancell" to "cancel". Short stems such as
/// "bill" keep theirs, and so does "s", as in "pass".
fn single(base: &str) -> &str {
    let b = base.as_bytes();
    let n = b.len();
    if n >= 5 && b[n - 1] == b[n - 2] && !b"aeious".contains(&b[n - 1]) {
        &base[..n - 1]
    } else {
        base
    }
}

/// A word or a phrase as FTS5 reads it, quoted so no word reads as an
/// operator, matching words that start with its last word.
fn starting(words: &str) -> String {
    format!("{}*", exactly(words))
}

/// A word or a phrase as FTS5 reads it, quoted, matching only itself.
fn exactly(words: &str) -> String {
    format!("\"{}\"", words.replace('"', "\"\""))
}

/// An FTS5 expression asking for every term (`all`) or any of them. A
/// term matches the words that start with its stem, so "madeira" finds
/// "Madeiran" and "receipts" finds "receipt"; a joined term matches its
/// parts in a row or its parts written as one word, so "t-mobile" finds
/// "T-Mobile" and "tmobile".
fn expression(terms: &[String], all: bool) -> String {
    let quoted: Vec<String> = terms
        .iter()
        .map(|t| match parts(t).as_slice() {
            [] => starting(t),
            [one] => starting(stem(one)),
            // A last part of one letter, the "s" of "lowe's", is whole:
            // as a start it would match any word after "lowe".
            several if several.last().is_some_and(|p| p.chars().count() == 1) => format!(
                "({} OR {})",
                exactly(&several.join(" ")),
                starting(&several.concat())
            ),
            several => format!(
                "({} OR {})",
                starting(&several.join(" ")),
                starting(&several.concat())
            ),
        })
        .collect();
    quoted.join(if all { " AND " } else { " OR " })
}

/// `terms` with each one the index holds no word for at all replaced by
/// the nearest word it holds ([`nearest_word`]), so a slip of the keys
/// still finds the mail. A term it holds stays as it is.
pub fn corrected(conn: &Connection, terms: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(terms.len());
    for term in terms {
        let near = if is_joined(term) || holds_word_starting(conn, stem(term))? {
            None
        } else {
            nearest_word(conn, term)?
        };
        out.push(near.unwrap_or_else(|| term.clone()));
    }
    Ok(out)
}

/// Whether the index holds a word starting with `start`, asked of FTS5
/// itself so its folding applies: "liberté" is held as "liberte", which a
/// look in `search_words` for "liberté" would miss.
fn holds_word_starting(conn: &Connection, start: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM search_text WHERE search_text MATCH ?1 LIMIT 1")?
        .query_row(params![starting(start)], |_| Ok(()))
        .optional()?
        .is_some())
}

/// The word of the index nearest to `term`, which the index does not
/// hold: one letter wrong, missing, extra or two swapped, or two such
/// slips in a word of seven letters or more, the closest winning and then
/// the one most mail holds. Only words that start with the same letter
/// and that two or more messages hold count, which keeps out the odd
/// token a newsletter's markup leaves. A term under five letters, or one
/// holding anything but letters, has too many neighbours to guess from.
fn nearest_word(conn: &Connection, term: &str) -> Result<Option<String>> {
    let letters: Vec<char> = term.chars().collect();
    if letters.len() < 5 || !letters.iter().all(|c| c.is_alphabetic()) {
        return Ok(None);
    }
    let slips = if letters.len() >= 7 { 2 } else { 1 };
    let first = letters[0];
    let after = char::from_u32(first as u32 + 1).unwrap_or(char::MAX);
    let mut stmt = conn.prepare_cached(
        "SELECT term, doc FROM search_words
         WHERE term >= ?1 AND term < ?2 AND length(term) BETWEEN ?3 AND ?4 AND doc >= 2",
    )?;
    let rows = stmt.query_map(
        params![
            first.to_string(),
            after.to_string(),
            (letters.len() - slips) as i64,
            (letters.len() + slips) as i64
        ],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    )?;
    let mut best: Option<(usize, i64, String)> = None;
    for row in rows {
        let (word, docs) = row?;
        let distance = slips_between(&letters, &word.chars().collect::<Vec<_>>());
        if distance == 0 || distance > slips {
            continue;
        }
        let better = best
            .as_ref()
            .is_none_or(|(d, n, _)| distance < *d || (distance == *d && docs > *n));
        if better {
            best = Some((distance, docs, word));
        }
    }
    Ok(best.map(|(_, _, word)| word))
}

/// The letters to change, add, drop or swap with a neighbour to turn `a`
/// into `b` (optimal string alignment distance).
fn slips_between(a: &[char], b: &[char]) -> usize {
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[n][m]
}

/// One document the index found.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub message_id: String,
    pub thread_id: String,
    pub date: EpochMillis,
    /// Higher is better; only comparable within one answer.
    pub score: f64,
    /// Whether the message is still in the store; a kept document's
    /// message is fetched from the server to be listed.
    pub stored: bool,
}

/// A stretch of time, in epoch milliseconds, both ends included.
pub type Span = (EpochMillis, EpochMillis);

/// The account's documents holding `terms`, best first by BM25 with the
/// subject weighing most and the body least, at most `limit`. Documents
/// holding every term come first; when there are fewer than `limit` of
/// those, documents holding some of them follow. `within` keeps only mail
/// dated inside that span. Mail stored in the Junk or the Trash stays
/// out, as in a Gmail search.
pub fn lexical(
    conn: &Connection,
    account_id: AccountId,
    terms: &[String],
    within: Option<Span>,
    limit: usize,
) -> Result<Vec<Hit>> {
    lexical_in(conn, account_id, None, terms, within, limit)
}

/// [`lexical`] over the people column alone: mail from or to whoever
/// `terms` name.
pub fn by_people(
    conn: &Connection,
    account_id: AccountId,
    phrases: &[String],
    within: Option<Span>,
    limit: usize,
) -> Result<Vec<Hit>> {
    if phrases.is_empty() {
        return Ok(Vec::new());
    }
    let any: Vec<String> = phrases
        .iter()
        .map(|p| {
            let words: Vec<String> = terms(p);
            format!("\"{}\"", words.join(" ").replace('"', "\"\""))
        })
        .filter(|p| p != "\"\"")
        .collect();
    if any.is_empty() {
        return Ok(Vec::new());
    }
    run(
        conn,
        account_id,
        &format!("people : ({})", any.join(" OR ")),
        within,
        limit,
    )
}

fn lexical_in(
    conn: &Connection,
    account_id: AccountId,
    column: Option<&str>,
    terms: &[String],
    within: Option<Span>,
    limit: usize,
) -> Result<Vec<Hit>> {
    if terms.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let terms = &corrected(conn, terms)?;
    let scoped = |expr: String| match column {
        Some(column) => format!("{column} : ({expr})"),
        None => expr,
    };
    let mut hits = run(
        conn,
        account_id,
        &scoped(expression(terms, true)),
        within,
        limit,
    )?;
    if hits.len() < limit && terms.len() > 1 {
        let held: HashSet<String> = hits.iter().map(|h| h.message_id.clone()).collect();
        // Every hit holding some terms ranks under every hit holding all.
        let floor = hits.iter().map(|h| h.score).fold(f64::INFINITY, f64::min);
        let more = run(
            conn,
            account_id,
            &scoped(expression(terms, false)),
            within,
            limit,
        )?;
        let top = more
            .iter()
            .map(|h| h.score)
            .fold(f64::NEG_INFINITY, f64::max);
        for mut hit in more {
            if hits.len() >= limit {
                break;
            }
            if held.contains(&hit.message_id) {
                continue;
            }
            if floor.is_finite() {
                hit.score = floor - (top - hit.score) - 1e-6;
            }
            hits.push(hit);
        }
    }
    Ok(hits)
}

fn run(
    conn: &Connection,
    account_id: AccountId,
    expression: &str,
    within: Option<Span>,
    limit: usize,
) -> Result<Vec<Hit>> {
    let (from, to) = within.unwrap_or((EpochMillis::MIN, EpochMillis::MAX));
    let mut stmt = conn.prepare_cached(
        "SELECT d.message_id, d.thread_id, d.date, -bm25(search_text, 10.0, 5.0, 1.0) AS score,
                EXISTS (SELECT 1 FROM messages m WHERE m.account_id = d.account_id AND m.id = d.message_id)
         FROM search_text
         JOIN search_docs d ON d.doc = search_text.rowid
         WHERE search_text MATCH ?1 AND d.account_id = ?2 AND d.date BETWEEN ?3 AND ?4
           AND NOT EXISTS (
               SELECT 1 FROM message_mailboxes l JOIN mailboxes b ON b.key = l.mailbox
               WHERE l.account_id = d.account_id AND l.message_id = d.message_id
                 AND b.role IN ('junk', 'trash'))
         ORDER BY score DESC, d.date DESC
         LIMIT ?5",
    )?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![expression, account_id, from, to, limit], |row| {
        Ok(Hit {
            message_id: row.get(0)?,
            thread_id: row.get(1)?,
            date: row.get(2)?,
            score: row.get(3)?,
            stored: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Marks the documents of a thread kept, so they stay in the index when
/// the thread leaves the store because the sync window moved on.
pub fn keep_thread(conn: &Connection, account_id: AccountId, thread_id: &str) -> Result<()> {
    // Mail in the Junk or the Trash is not kept: once its message goes,
    // nothing would say where it was, and search would find it again.
    conn.prepare_cached(
        "UPDATE search_docs SET kept = 1 WHERE account_id = ?1 AND thread_id = ?2
           AND NOT EXISTS (
               SELECT 1 FROM message_mailboxes l JOIN mailboxes b ON b.key = l.mailbox
               WHERE l.account_id = search_docs.account_id
                 AND l.message_id = search_docs.message_id
                 AND b.role IN ('junk', 'trash'))",
    )?
    .execute(params![account_id, thread_id])?;
    Ok(())
}

/// Adds mail the store does not hold to the index, kept, with its words:
/// a message's metadata and its body's text. Mail the index already holds
/// is left as it is. Returns how many were new.
pub fn add_kept(
    conn: &Connection,
    account_id: AccountId,
    mail: &[(MessageMeta, String)],
) -> Result<usize> {
    let mut doc = conn.prepare_cached(
        "INSERT INTO search_docs (account_id, message_id, thread_id, date, kept) VALUES (?1, ?2, ?3, ?4, 1)
         ON CONFLICT (account_id, message_id) DO NOTHING",
    )?;
    let mut text = conn.prepare_cached(
        "INSERT INTO search_text (rowid, subject, people, body) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut added = 0;
    for (meta, words) in mail {
        if doc.execute(params![account_id, meta.id, meta.thread_id, meta.date])? == 0 {
            continue;
        }
        let to = serde_json::to_string(&meta.to).unwrap_or_default();
        let cc = serde_json::to_string(&meta.cc).unwrap_or_default();
        let (name, email) = meta.from.as_ref().map_or((None, None), |a| {
            (a.name.as_deref(), Some(a.email.as_str()))
        });
        let body = match mail_text(Some(words), None) {
            words if words.is_empty() => meta.snippet.clone(),
            words => words,
        };
        text.execute(params![
            conn.last_insert_rowid(),
            meta.subject,
            people(name, email, &to, &cc),
            body
        ])?;
        added += 1;
    }
    Ok(added)
}

/// Stored messages whose words the index holds only by their preview,
/// because no body has come for them, newest first, at most `limit`,
/// leaving out `skip`. Mail in the Junk, the Trash or the Drafts stays
/// out: search leaves it out anyway.
pub fn wordless(
    conn: &Connection,
    account_id: AccountId,
    limit: usize,
    skip: &HashSet<String>,
) -> Result<Vec<String>> {
    let wanted = i64::try_from(limit.saturating_add(skip.len())).unwrap_or(i64::MAX);
    let ids = conn
        .prepare_cached(
            "SELECT d.message_id FROM search_docs d
             JOIN search_text t ON t.rowid = d.doc
             JOIN messages m ON m.account_id = d.account_id AND m.id = d.message_id
             WHERE d.account_id = ?1 AND d.kept = 0 AND t.body = m.snippet
               AND NOT EXISTS (
                   SELECT 1 FROM bodies y
                   WHERE y.account_id = d.account_id AND y.message_id = d.message_id)
               AND NOT EXISTS (
                   SELECT 1 FROM message_mailboxes l JOIN mailboxes b ON b.key = l.mailbox
                   WHERE l.account_id = d.account_id AND l.message_id = d.message_id
                     AND b.role IN ('junk', 'trash', 'drafts'))
             ORDER BY d.date DESC
             LIMIT ?2",
        )?
        .query_map(params![account_id, wanted], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids
        .into_iter()
        .filter(|id| !skip.contains(id))
        .take(limit)
        .collect())
}

/// Puts the words of stored messages in the index in place of their
/// previews, from each message's text as `(id, text)`, and lets their
/// passage vectors go so they are embedded again with the words. A body
/// that came meanwhile has brought its own words and stays. Returns how
/// many messages changed.
pub fn set_words(
    conn: &Connection,
    account_id: AccountId,
    texts: &[(String, String)],
) -> Result<usize> {
    let mut update = conn.prepare_cached(
        "UPDATE search_text SET body = ?3
         WHERE rowid = (SELECT doc FROM search_docs WHERE account_id = ?1 AND message_id = ?2 AND kept = 0)
           AND body = (SELECT snippet FROM messages WHERE account_id = ?1 AND id = ?2)
           AND body <> ?3",
    )?;
    let mut unembed = conn.prepare_cached(
        "DELETE FROM search_vectors
         WHERE doc = (SELECT doc FROM search_docs WHERE account_id = ?1 AND message_id = ?2)",
    )?;
    let mut changed = 0;
    for (id, text) in texts {
        let words = mail_text(Some(text), None);
        if words.trim().is_empty() {
            continue;
        }
        if update.execute(params![account_id, id, words])? > 0 {
            unembed.execute(params![account_id, id])?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Where the index stands in an account's older mail: the next page's
/// cursor, and whether it has read to the end.
pub fn history(conn: &Connection, account_id: AccountId) -> Result<(Option<String>, bool)> {
    Ok(conn
        .prepare_cached("SELECT cursor, done FROM search_history WHERE account_id = ?1")?
        .query_row(params![account_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?
        .unwrap_or((None, false)))
}

/// Records where the index stands in an account's older mail.
pub fn set_history(
    conn: &Connection,
    account_id: AccountId,
    cursor: Option<&str>,
    done: bool,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO search_history (account_id, cursor, done) VALUES (?1, ?2, ?3)
         ON CONFLICT (account_id) DO UPDATE SET cursor = excluded.cursor, done = excluded.done",
    )?
    .execute(params![account_id, cursor, done])?;
    Ok(())
}

/// Takes kept documents out of the index: the server no longer had their
/// mail when a search went to fetch it.
pub fn forget(conn: &Connection, account_id: AccountId, message_ids: &[String]) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "DELETE FROM search_docs WHERE account_id = ?1 AND message_id = ?2 AND kept = 1",
    )?;
    for id in message_ids {
        stmt.execute(params![account_id, id])?;
    }
    Ok(())
}

/// The thread of each of these documents the index holds, as
/// `(message id, thread id)`.
pub fn threads_of(
    conn: &Connection,
    account_id: AccountId,
    message_ids: &[String],
) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT message_id, thread_id FROM search_docs WHERE account_id = ?1 AND message_id = ?2",
    )?;
    let mut out = Vec::with_capacity(message_ids.len());
    for id in message_ids {
        let found = stmt
            .query_map(params![account_id, id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        out.extend(found);
    }
    Ok(out)
}

/// A calendar event a search's words name, as context for the mail
/// around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occasion {
    pub account_id: AccountId,
    pub title: String,
    /// Its location's words, which mail about it tends to use.
    pub place: String,
    pub starts_at: EpochMillis,
    pub ends_at: EpochMillis,
    /// The addresses of its organizer and guests other than the person.
    pub people: Vec<String>,
}

/// The events whose title, place or notes hold the search's terms, each
/// by its stem ([`stem`]) so "flights" finds "Flight to Funchal", newest
/// first, at most `limit`. One or two terms must all be there; of more,
/// any two. Declined and cancelled events count: a trip planned and
/// called off is still what the mail around it is about.
pub fn occasions(conn: &Connection, terms: &[String], limit: usize) -> Result<Vec<Occasion>> {
    if terms.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let fold = crate::query::FOLD;
    let notes = crate::calendar::NOTES_TEXT;
    let hits: Vec<String> = terms
        .iter()
        .enumerate()
        .map(|(i, _)| {
            format!(
                "(instr({fold}(e.title), ?{n}) > 0 OR instr({fold}(e.place), ?{n}) > 0 \
                 OR instr({fold}({notes}(e.description)), ?{n}) > 0)",
                n = i + 1
            )
        })
        .collect();
    let needed = if terms.len() <= 2 { terms.len() } else { 2 };
    let sql = format!(
        "SELECT e.account_id, e.calendar, e.id, e.title, e.place, e.starts_at, e.ends_at
         FROM events e
         WHERE ({}) >= {needed}
         ORDER BY e.starts_at DESC
         LIMIT {limit}",
        hits.join(" + ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let found = stmt
        .query_map(params_from_iter(terms.iter().map(|t| stem(t))), |row| {
            Ok((
                row.get::<_, AccountId>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, EpochMillis>(5)?,
                row.get::<_, EpochMillis>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut guests = conn.prepare_cached(
        "SELECT email FROM event_guests WHERE account_id = ?1 AND calendar = ?2 AND event = ?3 AND me = 0",
    )?;
    let mut out = Vec::with_capacity(found.len());
    let mut seen = HashSet::new();
    for (account_id, calendar, id, title, place, starts_at, ends_at) in found {
        // A repeating event's occurrences are one occasion for this.
        if !seen.insert((account_id, title.to_lowercase(), starts_at / DAY)) {
            continue;
        }
        let people = guests
            .query_map(params![account_id, calendar, id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.push(Occasion {
            account_id,
            title,
            place,
            starts_at,
            ends_at,
            people,
        });
    }
    Ok(out)
}

const DAY: EpochMillis = 24 * 60 * 60 * 1000;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::open_connection;

    fn store() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_connection(&dir.path().join("mail.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts (id, email, added_at) VALUES (1, 'me@example.com', 0);",
        )
        .unwrap();
        (dir, conn)
    }

    fn message(conn: &Connection, id: &str, subject: &str, from: &str, date: i64) {
        conn.execute(
            "INSERT INTO messages (account_id, id, thread_id, from_name, from_addr, to_addrs, cc_addrs, subject, date, snippet, size, has_attachments, sync_gen) \
             VALUES (1, ?1, ?2, NULL, ?3, '[{\"name\":\"Dana Reyes\",\"email\":\"dana@example.com\"}]', '[]', ?4, ?5, '', 0, 0, 1)",
            params![id, format!("t-{id}"), from, subject, date],
        )
        .unwrap();
    }

    fn body(conn: &Connection, id: &str, text: Option<&str>, html: Option<&str>) {
        conn.execute(
            "INSERT INTO bodies (account_id, message_id, html, text, size, fetched_at, accessed_at) VALUES (1, ?1, ?2, ?3, 0, 0, 0)",
            params![id, html, text],
        )
        .unwrap();
    }

    fn ids(hits: &[Hit]) -> Vec<&str> {
        hits.iter().map(|h| h.message_id.as_str()).collect()
    }

    #[test]
    fn terms_drop_common_words_unless_nothing_else_is_left() {
        assert_eq!(terms("Where did we stay in Madeira?"), ["stay", "madeira"]);
        assert_eq!(terms("to do"), ["to", "do"]);
        assert_eq!(terms("Café  café"), ["café"]);
        assert!(terms("  ").is_empty());
    }

    #[test]
    fn punctuation_inside_a_word_keeps_it_one_term() {
        assert_eq!(terms("T-Mobile bill"), ["t-mobile", "bill"]);
        assert_eq!(terms("Lowe\u{2019}s receipt"), ["lowe\u{2019}s", "receipt"]);
        assert_eq!(terms("e-mail from amazon.com?"), ["e-mail", "amazon.com"]);
        assert_eq!(
            terms("hotel/flight, (madeira)"),
            ["hotel", "flight", "madeira"]
        );
        assert_eq!(terms("a-b"), ["a-b"], "a joined word is never too short");
    }

    #[test]
    fn a_plural_or_a_past_tense_comes_to_the_start_its_forms_share() {
        for (word, start) in [
            ("receipts", "receipt"),
            ("flights", "flight"),
            ("statements", "statement"),
            ("companies", "compan"),
            ("cookies", "cook"),
            ("boxes", "box"),
            ("addresses", "address"),
            ("cancelled", "cancel"),
            ("canceled", "cancel"),
            ("shipped", "ship"),
            ("shipping", "ship"),
            ("booking", "book"),
            ("scheduled", "schedul"),
            ("billing", "bill"),
            ("passed", "pass"),
        ] {
            assert_eq!(stem(word), start, "{word}");
        }
        for whole in [
            "status", "analysis", "news", "glass", "evening", "united", "café", "madeira",
            "t-mobile",
        ] {
            assert_eq!(stem(whole), whole);
        }
    }

    #[test]
    fn a_search_in_the_plural_finds_the_singular() {
        let (_dir, conn) = store();
        message(
            &conn,
            "one",
            "Your receipt from Apple",
            "apple@example.com",
            100,
        );
        message(
            &conn,
            "flight",
            "Check in for your flight",
            "air@example.com",
            200,
        );
        message(
            &conn,
            "other",
            "Recipes for the week",
            "food@example.com",
            300,
        );
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("receipts"), None, 10).unwrap()),
            ["one"]
        );
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("flights"), None, 10).unwrap()),
            ["flight"]
        );
    }

    fn sorted(hits: &[Hit]) -> Vec<&str> {
        let mut found = ids(hits);
        found.sort_unstable();
        found
    }

    #[test]
    fn a_joined_word_finds_its_parts_in_a_row_or_as_one_word() {
        let (_dir, conn) = store();
        message(
            &conn,
            "bill",
            "Your T-Mobile bill",
            "billing@example.com",
            100,
        );
        message(&conn, "joined", "Welcome", "tmobile@example.com", 200);
        message(&conn, "app", "Mobile app update", "news@example.com", 300);
        message(&conn, "apart", "T is for mobile", "news@example.com", 400);
        let hits = lexical(&conn, 1, &terms("t-mobile"), None, 10).unwrap();
        assert_eq!(sorted(&hits), ["bill", "joined"]);
        message(
            &conn,
            "store",
            "Your Lowe's receipt",
            "lowes@example.com",
            500,
        );
        message(&conn, "said", "Lowe said yes", "news@example.com", 600);
        let hits = lexical(&conn, 1, &terms("lowe's"), None, 10).unwrap();
        assert_eq!(sorted(&hits), ["store"]);
    }

    #[test]
    fn a_slip_of_the_keys_finds_the_word_the_index_holds() {
        let (_dir, conn) = store();
        message(&conn, "m1", "Fidelity statement", "fid@example.com", 100);
        message(&conn, "m2", "Your Fidelity account", "fid@example.com", 200);
        message(&conn, "m3", "Fidelis care update", "care@example.com", 300);
        let hits = lexical(&conn, 1, &terms("fidelty"), None, 10).unwrap();
        assert_eq!(
            sorted(&hits),
            ["m1", "m2"],
            "a word one message holds is too little to guess from"
        );
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("fidelis"), None, 10).unwrap()),
            ["m3"],
            "a word the index holds is searched as typed"
        );
        assert!(
            lexical(&conn, 1, &terms("zzzzzz"), None, 10)
                .unwrap()
                .is_empty()
        );
        message(&conn, "fr", "Liberté", "fr@example.com", 400);
        message(&conn, "en1", "Liberty", "en@example.com", 500);
        message(&conn, "en2", "Liberty bell", "en@example.com", 600);
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("liberté"), None, 10).unwrap()),
            ["fr"],
            "an accented word the index holds folded is no slip"
        );
        assert_eq!(slips_between(&['a', 'b'], &['b', 'a']), 1);
        assert_eq!(slips_between(&['a', 'b', 'c'], &['a', 'c']), 1);
    }

    #[test]
    fn people_reads_names_and_addresses_from_every_list() {
        let words = people(
            Some("Ann"),
            Some("ann@example.com"),
            r#"[{"name":"Bo","email":"bo@example.com"}]"#,
            r#"[{"name":null,"email":"cy@example.org"}]"#,
        );
        assert_eq!(
            words,
            "Ann ann@example.com Bo bo@example.com cy@example.org"
        );
        assert_eq!(people(None, None, "not json", "[]"), "");
    }

    #[test]
    fn mail_text_prefers_the_text_part_and_reads_html_otherwise() {
        assert_eq!(mail_text(Some("Plain"), Some("<p>Rich</p>")), "Plain");
        assert_eq!(
            mail_text(Some("  "), Some("<p>Rich <b>words</b></p>")),
            "Rich words"
        );
        assert_eq!(mail_text(None, None), "");
        assert_eq!(
            mail_text(Some(&"x".repeat(MAX_BODY_CHARS + 10)), None).len(),
            MAX_BODY_CHARS
        );
    }

    #[test]
    fn the_index_ranks_the_subject_over_the_body_and_finds_word_starts() {
        let (_dir, conn) = store();
        message(&conn, "body", "Weekly notes", "ann@example.com", 300);
        body(
            &conn,
            "body",
            None,
            Some("<p>We talked about Madeira briefly.</p>"),
        );
        message(
            &conn,
            "subject",
            "Madeiran ferry itinerary",
            "ann@example.com",
            100,
        );
        message(&conn, "none", "Lunch", "ann@example.com", 200);
        let hits = lexical(&conn, 1, &terms("madeira"), None, 10).unwrap();
        assert_eq!(ids(&hits), ["subject", "body"]);
        assert!(hits.iter().all(|h| h.stored));
    }

    #[test]
    fn every_term_ranks_before_some_terms() {
        let (_dir, conn) = store();
        message(&conn, "both", "Madeira trip plan", "ann@example.com", 100);
        message(&conn, "one", "Trip trip trip", "ann@example.com", 300);
        let hits = lexical(&conn, 1, &terms("madeira trip"), None, 10).unwrap();
        assert_eq!(ids(&hits), ["both", "one"]);
        assert!(hits[0].score > hits[1].score);
    }

    #[test]
    fn people_and_their_domains_are_searchable() {
        let (_dir, conn) = store();
        message(
            &conn,
            "airline",
            "Your booking",
            "deals@lusaair.example",
            100,
        );
        message(&conn, "dana", "Notes", "ann@example.com", 200);
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("lusa"), None, 10).unwrap()),
            ["airline"]
        );
        assert_eq!(
            ids(&by_people(&conn, 1, &["dana@example.com".into()], None, 10).unwrap()),
            ["dana", "airline"]
        );
        assert_eq!(
            ids(&by_people(&conn, 1, &["dana@example.com".into()], Some((150, 250)), 10).unwrap()),
            ["dana"]
        );
    }

    #[test]
    fn a_body_s_words_outlive_the_body_cache_and_kept_mail_outlives_the_window() {
        let (_dir, conn) = store();
        message(&conn, "m1", "Notes", "ann@example.com", 100);
        body(&conn, "m1", Some("The veranda faces the ocean"), None);
        conn.execute("DELETE FROM bodies WHERE message_id = 'm1'", [])
            .unwrap();
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("veranda"), None, 10).unwrap()),
            ["m1"]
        );
        // A thread the window lets go stays findable, marked as not stored.
        keep_thread(&conn, 1, "t-m1").unwrap();
        conn.execute("DELETE FROM messages WHERE id = 'm1'", [])
            .unwrap();
        let hits = lexical(&conn, 1, &terms("veranda"), None, 10).unwrap();
        assert_eq!(ids(&hits), ["m1"]);
        assert!(!hits[0].stored);
        // Stored again, it is the same document, words and all.
        message(&conn, "m1", "Notes again", "ann@example.com", 100);
        let hits = lexical(&conn, 1, &terms("veranda"), None, 10).unwrap();
        assert!(hits[0].stored);
        // Mail that is simply deleted leaves the index.
        conn.execute("DELETE FROM messages WHERE id = 'm1'", [])
            .unwrap();
        assert!(
            lexical(&conn, 1, &terms("veranda"), None, 10)
                .unwrap()
                .is_empty()
        );
        // So does a kept document the server no longer has.
        message(&conn, "m2", "Veranda", "ann@example.com", 100);
        keep_thread(&conn, 1, "t-m2").unwrap();
        conn.execute("DELETE FROM messages WHERE id = 'm2'", [])
            .unwrap();
        forget(&conn, 1, &["m2".into()]).unwrap();
        assert!(
            lexical(&conn, 1, &terms("veranda"), None, 10)
                .unwrap()
                .is_empty()
        );
        let left: i64 = conn
            .query_row("SELECT count(*) FROM search_text", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn older_mail_joins_kept_and_mail_already_indexed_stays_as_it_is() {
        let (_dir, conn) = store();
        message(&conn, "m1", "Stored subject", "ann@example.com", 300);
        let old = |id: &str, subject: &str| MessageMeta {
            account_id: 1,
            id: id.into(),
            thread_id: format!("t-{id}"),
            subject: subject.into(),
            date: 10,
            rfc822_msgid: None,
            from: Some(Address {
                name: Some("Rita's".into()),
                email: "reservations@ritas.example".into(),
            }),
            to: Vec::new(),
            cc: Vec::new(),
            snippet: String::new(),
            size: 0,
            has_attachments: false,
            held: mailrs_domain::Memberships::default(),
            roles: Vec::new(),
            list_unsubscribe: None,
            one_click: false,
        };
        let added = add_kept(
            &conn,
            1,
            &[
                (old("m1", "Ignored"), "ignored words".into()),
                (old("old", "Dinner"), "Table for two at sunset".into()),
            ],
        )
        .unwrap();
        assert_eq!(added, 1);
        let hits = lexical(&conn, 1, &terms("sunset"), None, 10).unwrap();
        assert_eq!(ids(&hits), ["old"]);
        assert!(!hits[0].stored);
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("ritas"), None, 10).unwrap()),
            ["old"]
        );
        assert!(
            lexical(&conn, 1, &terms("ignored"), None, 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(history(&conn, 1).unwrap(), (None, false));
        set_history(&conn, 1, Some("next"), false).unwrap();
        set_history(&conn, 1, None, true).unwrap();
        assert_eq!(history(&conn, 1).unwrap(), (None, true));
    }

    #[test]
    fn mail_held_only_by_its_preview_takes_its_words_and_is_embedded_again() {
        let (_dir, conn) = store();
        let preview = |id: &str, snippet: &str, date: i64| {
            message(&conn, id, "Trip notes", "ann@example.com", date);
            conn.execute(
                "UPDATE messages SET snippet = ?2 WHERE id = ?1",
                params![id, snippet],
            )
            .unwrap();
            conn.execute(
                "UPDATE search_text SET body = ?2 WHERE rowid = (SELECT doc FROM search_docs WHERE message_id = ?1)",
                params![id, snippet],
            )
            .unwrap();
        };
        preview("old", "Flights are booked.", 100);
        preview("new", "See you soon.", 300);
        message(&conn, "opened", "Opened", "bo@example.com", 200);
        body(&conn, "opened", Some("Already has its words"), None);
        let doc: i64 = conn
            .query_row(
                "SELECT doc FROM search_docs WHERE message_id = 'old'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO search_vectors (doc, passage, vector) VALUES (?1, 0, x'00')",
            params![doc],
        )
        .unwrap();

        assert_eq!(
            wordless(&conn, 1, 10, &HashSet::new()).unwrap(),
            ["new", "old"]
        );
        let skip = HashSet::from(["new".to_string()]);
        assert_eq!(wordless(&conn, 1, 10, &skip).unwrap(), ["old"]);
        assert!(
            lexical(&conn, 1, &terms("sintra"), None, 10)
                .unwrap()
                .is_empty()
        );

        let texts = [
            (
                "old".to_string(),
                "Flights are booked. We stay in Sintra.".to_string(),
            ),
            ("opened".to_string(), "Other words".to_string()),
            ("new".to_string(), "  ".to_string()),
        ];
        assert_eq!(set_words(&conn, 1, &texts).unwrap(), 1);
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("sintra"), None, 10).unwrap()),
            ["old"]
        );
        let vectors: i64 = conn
            .query_row("SELECT count(*) FROM search_vectors", [], |r| r.get(0))
            .unwrap();
        assert_eq!(vectors, 0, "embedded again with its words");
        assert_eq!(wordless(&conn, 1, 10, &HashSet::new()).unwrap(), ["new"]);
        assert!(
            lexical(&conn, 1, &terms("other"), None, 10)
                .unwrap()
                .is_empty(),
            "a body's own words stay"
        );
    }

    /// Mail in the Trash when the window lets its thread go leaves the
    /// index with it, since nothing would keep it out of results after.
    #[test]
    fn a_thread_in_the_trash_is_not_kept() {
        let (_dir, conn) = store();
        conn.execute_batch(
            "INSERT INTO mailboxes (account_id, id, name, role, kind, named) VALUES (1, 'bin', 'Trash', 'trash', 'folder', 1);",
        )
        .unwrap();
        message(&conn, "m1", "Veranda plans", "ann@example.com", 100);
        conn.execute(
            "INSERT INTO message_mailboxes (account_id, message_id, mailbox) \
             SELECT 1, 'm1', key FROM mailboxes WHERE id = 'bin'",
            [],
        )
        .unwrap();
        keep_thread(&conn, 1, "t-m1").unwrap();
        conn.execute("DELETE FROM messages WHERE id = 'm1'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT count(*) FROM search_docs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_operator_in_a_word_is_only_a_word() {
        let (_dir, conn) = store();
        message(
            &conn,
            "m1",
            "NEAR AND OR \"quoted\"",
            "ann@example.com",
            100,
        );
        assert_eq!(
            ids(&lexical(&conn, 1, &terms("NEAR \"quoted"), None, 10).unwrap()),
            ["m1"]
        );
    }

    #[test]
    fn occasions_find_events_by_title_place_or_notes_with_their_guests() {
        let (_dir, conn) = store();
        conn.execute_batch(
            "INSERT INTO calendars (account_id, id, name, color, access, zone, is_primary) VALUES (1, 'c', 'Cal', '#000', 'owner', 'UTC', 1);",
        )
        .unwrap();
        let event = |id: &str, title: &str, place: &str, notes: &str, start: i64| {
            conn.execute(
                "INSERT INTO events (account_id, calendar, id, uid, etag, starts_at, ends_at, zone, all_day, title, place, description, busy, status, private) \
                 VALUES (1, 'c', ?1, ?1, '', ?2, ?3, 'UTC', 1, ?4, ?5, ?6, 1, 'confirmed', 0)",
                params![id, start, start + DAY, title, place, notes],
            )
            .unwrap();
        };
        event("e1", "Trip", "Funchal, Madeira", "", 1000);
        event("e2", "Dentist", "Main St", "", 2000);
        event(
            "e3",
            "Packing",
            "",
            "<p>Bring things for <b>Madeira</b></p>",
            3000,
        );
        conn.execute(
            "INSERT INTO event_guests (account_id, calendar, event, email, name, answer, organizer, me) VALUES (1, 'c', 'e1', 'dana@example.com', 'Dana', NULL, 1, 0), (1, 'c', 'e1', 'me@example.com', NULL, NULL, 0, 1)",
            [],
        )
        .unwrap();
        let found = occasions(&conn, &terms("madeira"), 10).unwrap();
        let titles: Vec<&str> = found.iter().map(|o| o.title.as_str()).collect();
        assert_eq!(titles, ["Packing", "Trip"]);
        assert_eq!(found[1].people, ["dana@example.com"]);
        assert!(
            occasions(&conn, &terms("madeira dentist"), 10)
                .unwrap()
                .is_empty()
        );
    }
}
