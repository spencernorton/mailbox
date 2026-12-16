//! Passage vectors for search by meaning, kept with the search index's
//! documents ([`crate::search`]), so they outlive the message cache as
//! the documents do. Vectors are the embedding model's dimension, stored as
//! little-endian `f32` blobs; ranking is a brute-force cosine scan,
//! which is honest at the size of one person's store (tens of thousands
//! of passages) and needs no vector index to stay correct.

use std::collections::HashMap;

use mailrs_domain::AccountId;
use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

/// The dimension of the vectors this table holds (bge-small).
pub const DIM: usize = 384;

fn encode(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn decode(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}

/// Cosine similarity of two vectors; 0 when either has no length.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    dot / (na.sqrt() * nb.sqrt())
}

/// Replaces every passage vector of one message. Each vector must have
/// [`DIM`] components; the embedder L2-normalizes them, though ranking
/// does not rely on it. A message the index does not hold gets none.
pub fn put(
    conn: &Connection,
    account_id: AccountId,
    message_id: &str,
    vectors: &[Vec<f32>],
) -> Result<()> {
    let doc: Option<i64> = conn
        .prepare_cached("SELECT doc FROM search_docs WHERE account_id = ?1 AND message_id = ?2")?
        .query_row(params![account_id, message_id], |row| row.get(0))
        .optional()?;
    match doc {
        Some(doc) => put_doc(conn, doc, vectors),
        None => Ok(()),
    }
}

/// Stores the vectors made from `words`, unless the document has changed
/// or gone while they were made: then they describe words it no longer
/// holds, and it waits in the backlog again. Says whether they were stored.
pub fn put_words(conn: &Connection, words: &Words, vectors: &[Vec<f32>]) -> Result<bool> {
    let current: Option<(String, String, String)> = conn
        .prepare_cached("SELECT subject, people, body FROM search_text WHERE rowid = ?1")?
        .query_row(params![words.doc], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    let same = current.is_some_and(|(subject, people, body)| {
        subject == words.subject && people == words.people && body == words.body
    });
    if same {
        put_doc(conn, words.doc, vectors)?;
    }
    Ok(same)
}

/// Replaces every passage vector of one document of the search index.
pub fn put_doc(conn: &Connection, doc: i64, vectors: &[Vec<f32>]) -> Result<()> {
    conn.prepare_cached("DELETE FROM search_vectors WHERE doc = ?1")?
        .execute(params![doc])?;
    let mut stmt = conn
        .prepare_cached("INSERT INTO search_vectors (doc, passage, vector) VALUES (?1, ?2, ?3)")?;
    for (passage, vector) in vectors.iter().enumerate() {
        debug_assert_eq!(vector.len(), DIM);
        if vector.len() != DIM {
            continue;
        }
        stmt.execute(params![doc, passage as i64, encode(vector)])?;
    }
    Ok(())
}

/// What a document of the index says, for its passages: its subject, its
/// people (sender first) and its words, the body's or, before a body
/// arrived, the preview's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub doc: i64,
    pub subject: String,
    pub people: String,
    pub body: String,
}

/// The account's documents with no vectors yet, newest first: the
/// embedding backlog. At most `limit` of them. Documents whose message
/// left the store with the sync window wait too.
pub fn pending(conn: &Connection, account_id: AccountId, limit: usize) -> Result<Vec<Words>> {
    let mut stmt = conn.prepare_cached(
        "SELECT d.doc, t.subject, t.people, t.body FROM search_docs d \
         JOIN search_text t ON t.rowid = d.doc \
         WHERE d.account_id = ?1 \
           AND NOT EXISTS (SELECT 1 FROM search_vectors v WHERE v.doc = d.doc) \
         ORDER BY d.date DESC, d.doc LIMIT ?2",
    )?;
    let words = stmt
        .query_map(params![account_id, limit as i64], |row| {
            Ok(Words {
                doc: row.get(0)?,
                subject: row.get(1)?,
                people: row.get(2)?,
                body: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(words)
}

/// How many of the account's documents hold vectors.
pub fn embedded_count(conn: &Connection, account_id: AccountId) -> Result<usize> {
    let count: i64 = conn.query_row(
        "SELECT count(DISTINCT v.doc) FROM search_vectors v JOIN search_docs d ON d.doc = v.doc \
         WHERE d.account_id = ?1",
        params![account_id],
        |row| row.get(0),
    )?;
    Ok(count as usize)
}

/// The messages whose passages sit closest to `query`, best first, as
/// (message id, cosine of its closest passage). Only scores at or above
/// `min_score` come back, at most `limit` messages.
pub fn nearest(
    conn: &Connection,
    account_id: AccountId,
    query: &[f32],
    min_score: f32,
    limit: usize,
) -> Result<Vec<(String, f32)>> {
    nearest_within(conn, account_id, query, min_score, limit, None)
}

/// [`nearest`] among mail dated inside `within`, both ends included.
pub fn nearest_within(
    conn: &Connection,
    account_id: AccountId,
    query: &[f32],
    min_score: f32,
    limit: usize,
    within: Option<crate::search::Span>,
) -> Result<Vec<(String, f32)>> {
    let (from, to) = within.unwrap_or((i64::MIN, i64::MAX));
    let mut stmt = conn.prepare_cached(
        "SELECT d.message_id, v.vector FROM search_vectors v JOIN search_docs d ON d.doc = v.doc \
         WHERE d.account_id = ?1 AND d.date BETWEEN ?2 AND ?3",
    )?;
    let rows = stmt.query_map(params![account_id, from, to], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    let mut best: HashMap<String, f32> = HashMap::new();
    for row in rows {
        let (message_id, blob) = row?;
        let score = cosine(query, &decode(&blob));
        if score < min_score {
            continue;
        }
        let held = best.entry(message_id).or_insert(score);
        *held = held.max(score);
    }
    let mut best: Vec<(String, f32)> = best.into_iter().collect();
    best.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    best.truncate(limit);
    Ok(best)
}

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

    fn message(conn: &Connection, id: &str, date: i64) {
        conn.execute(
            "INSERT INTO messages (account_id, id, thread_id, to_addrs, cc_addrs, subject, date, snippet, size, has_attachments, sync_gen) \
             VALUES (1, ?1, ?2, '[]', '[]', ?4, ?3, '', 0, 0, 1)",
            params![id, format!("t-{id}"), date, format!("s-{id}")],
        )
        .unwrap();
    }

    fn vector(hot: usize) -> Vec<f32> {
        let mut v = vec![0.0; DIM];
        v[hot] = 1.0;
        v
    }

    #[test]
    fn pending_lists_unembedded_newest_first_and_clears_as_vectors_land() {
        let (_dir, conn) = store();
        message(&conn, "m1", 100);
        message(&conn, "m2", 200);
        let subjects = |conn: &Connection| -> Vec<String> {
            pending(conn, 1, 10).unwrap().into_iter().map(|w| w.subject).collect()
        };
        assert_eq!(subjects(&conn), ["s-m2", "s-m1"]);
        put(&conn, 1, "m2", &[vector(3)]).unwrap();
        assert_eq!(subjects(&conn), ["s-m1"]);
        assert_eq!(embedded_count(&conn, 1).unwrap(), 1);
        // A body arriving for mail embedded from its head alone puts it
        // back in the backlog, to be embedded with its words.
        conn.execute(
            "INSERT INTO bodies (account_id, message_id, text, size, fetched_at, accessed_at) VALUES (1, 'm2', 'Words', 0, 0, 0)",
            [],
        )
        .unwrap();
        assert_eq!(subjects(&conn), ["s-m2", "s-m1"]);
        let waiting = pending(&conn, 1, 1).unwrap().remove(0);
        assert_eq!(waiting.body, "Words");
        // Mail with a preview, embedded as two passages, is embedded
        // again when its body brings other words; the same words again,
        // as a body fetched after the cache let it go, change nothing.
        put(&conn, 1, "m2", &[vector(3), vector(4)]).unwrap();
        conn.execute("DELETE FROM bodies WHERE message_id = 'm2'", []).unwrap();
        conn.execute(
            "INSERT INTO bodies (account_id, message_id, text, size, fetched_at, accessed_at) VALUES (1, 'm2', 'Words', 0, 0, 0)",
            [],
        )
        .unwrap();
        assert_eq!(subjects(&conn), ["s-m1"], "same words keep their vectors");
        conn.execute("UPDATE bodies SET text = 'Other words' WHERE message_id = 'm2'", [])
            .unwrap();
        assert_eq!(subjects(&conn), ["s-m2", "s-m1"]);
        // Vectors made from words the document no longer holds are not
        // stored; it waits to be embedded again.
        assert!(!put_words(&conn, &waiting, &[vector(5)]).unwrap());
        let fresh = pending(&conn, 1, 1).unwrap().remove(0);
        assert!(put_words(&conn, &fresh, &[vector(5)]).unwrap());
        assert_eq!(subjects(&conn), ["s-m1"]);
    }

    #[test]
    fn nearest_ranks_by_closest_passage_and_honours_the_floor() {
        let (_dir, conn) = store();
        message(&conn, "m1", 100);
        message(&conn, "m2", 200);
        // m1's second passage is the query itself; m2 points elsewhere.
        put(&conn, 1, "m1", &[vector(9), vector(4)]).unwrap();
        put(&conn, 1, "m2", &[vector(9)]).unwrap();
        let hits = nearest(&conn, 1, &vector(4), 0.45, 50).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "m1");
        assert!((hits[0].1 - 1.0).abs() < 1e-6);
        // Replacing a message's vectors replaces them, never appends.
        put(&conn, 1, "m1", &[vector(9)]).unwrap();
        assert!(nearest(&conn, 1, &vector(4), 0.45, 50).unwrap().is_empty());
    }
}
