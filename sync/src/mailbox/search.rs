//! Relevance for the ordinary mail search field.
//!
//! A typed search (free text, no operators) is ranked by what the search
//! index says about each message, fused by reciprocal rank: where its
//! words fall (BM25 over subject, people and body), how close it is in
//! meaning, whether it sits near a calendar event the words name, and
//! whether the words name its sender or a recipient. Each signal adds
//! `weight / (K + rank)`, so one strong signal or several weaker ones lift
//! a message, and no single list can bury the others. Mail the server
//! found that the index has never seen counts as a middling word match.

use std::collections::{HashMap, HashSet};

use mailrs_domain::query::{Query, Term, is_free_text, names_person};
use mailrs_domain::{AccountId, EpochMillis, MessageMeta, Role, ThreadSummary};

use super::summarize_search;
use crate::SearchQuery;

/// A provider's bare-word search can omit recipients. Ask for both
/// directions as well as the ordinary word so sent mail can rank too.
pub(super) fn for_provider(text: &str) -> SearchQuery {
    let word = text.trim();
    if is_free_text(word) && word.split_whitespace().count() == 1 {
        let tree = Query::Or(vec![
            Query::term(Term::Words(word.to_owned())),
            Query::term(Term::From(word.to_owned())),
            Query::term(Term::To(word.to_owned())),
        ]);
        return SearchQuery::Native(mailrs_gmail::query::print(&tree));
    }
    SearchQuery::Native(text.to_owned())
}

/// Whether search by meaning joins a search: free text that is not an
/// address. A quoted phrase or a search operator keeps the results on
/// those terms. A single word asks too, but [`meaning_floor`] holds it
/// to closer matches.
pub(super) fn asks_for_meaning(text: &str) -> bool {
    is_free_text(text) && !text.contains('@') && text.trim().chars().count() >= 3
}

/// The least cosine a message's closest passage needs to count as close
/// in meaning. One word says less about what it means than a phrase, so
/// a single word must sit closer. Calibrated on a test machine's mail store
/// against BGE Small (see `docs/search.md`).
pub(super) fn meaning_floor(text: &str) -> f32 {
    match text.split_whitespace().count() {
        0 | 1 => SINGLE_WORD_FLOOR,
        _ => PHRASE_FLOOR,
    }
}

/// The floor for a phrase, which the private mail search measured: on 26
/// live queries unrelated mail scored at most 0.59.
pub(super) const PHRASE_FLOOR: f32 = 0.60;
/// The floor for a single word.
pub(super) const SINGLE_WORD_FLOOR: f32 = 0.61;
/// The floor near a calendar event the words name: the event already
/// says what the mail around it is about.
pub(super) const OCCASION_FLOOR: f32 = 0.55;

/// Damping in the fused rank: the first place of a list counts
/// `1 / (K + 1)`, so a list's top few matter and its tail fades.
const K: f64 = 10.0;
const WORDS: f64 = 1.0;
const MEANING: f64 = 0.8;
const OCCASION: f64 = 0.7;
/// A sender or recipient the words name, as one first place.
const PERSON: f64 = 1.0 / (K + 1.0);
/// What a server match the index has never seen counts for: about a
/// tenth place among word matches.
const SERVER: f64 = WORDS / (K + 10.0);
/// A small lift for newer mail among otherwise equal matches.
const RECENCY: f64 = 0.004;
const DAY: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

type Key = (AccountId, String);

/// What the search index says about one typed search, by message.
#[derive(Debug, Default, Clone)]
pub(super) struct Evidence {
    /// The rank of each message among the word matches, first is 0.
    pub words: HashMap<Key, usize>,
    /// The rank of each message among the matches by meaning.
    pub meaning: HashMap<Key, usize>,
    /// The rank of each message among the mail around the calendar
    /// events the words name.
    pub occasion: HashMap<Key, usize>,
    /// Messages the evidence names that the listing may not hold, read
    /// from the store or fetched from the server.
    pub found: Vec<MessageMeta>,
}

impl Evidence {
    /// The score of one message by its words alone.
    fn word_score(&self, hit: &MessageMeta) -> f64 {
        match self.words.get(&(hit.account_id, hit.id.clone())) {
            Some(rank) => WORDS / (K + 1.0 + *rank as f64),
            None => SERVER,
        }
    }

    /// The fused score of one message for `text`, folded to lower case.
    fn score(&self, hit: &MessageMeta, text: &str, now: EpochMillis) -> f64 {
        let key = (hit.account_id, hit.id.clone());
        let rank = |ranks: &HashMap<Key, usize>, weight: f64| {
            ranks
                .get(&key)
                .map_or(0.0, |rank| weight / (K + 1.0 + *rank as f64))
        };
        let words = match self.words.get(&key) {
            Some(rank) => WORDS / (K + 1.0 + *rank as f64),
            // The server matched words the index has not seen.
            None if !self.meaning.contains_key(&key) && !self.occasion.contains_key(&key) => SERVER,
            None => 0.0,
        };
        let person = names_one_of(hit, text);
        let age_days = ((now - hit.date).max(0) as f64) / DAY;
        words
            + rank(&self.meaning, MEANING)
            + rank(&self.occasion, OCCASION)
            + if person { PERSON } else { 0.0 }
            + RECENCY * (-age_days / 180.0).exp()
    }
}

type RowKey<'a> = (AccountId, &'a str);

fn hit_key(hit: &MessageMeta, grouped: bool) -> RowKey<'_> {
    (
        hit.account_id,
        if grouped { &hit.thread_id } else { &hit.id },
    )
}

fn row_key(row: &ThreadSummary) -> RowKey<'_> {
    (row.account_id, row.message_id.as_deref().unwrap_or(&row.id))
}

/// Whether the words name one of the message's people. `text` is folded
/// to lower case.
fn names_one_of(hit: &MessageMeta, text: &str) -> bool {
    hit.from
        .iter()
        .chain(&hit.to)
        .chain(&hit.cc)
        .any(|a| names_person(a, text))
}

/// The rows for a search's hits, best first. With no free text to rank
/// for they stay newest first. Words that name someone in the hits make a
/// people search: that person's mail comes first, newest first, then the
/// other word matches by score, and nothing joins by meaning or by an
/// event alone, which would only guess at what a name is about.
/// Otherwise each row ranks by its best message's fused score, and the
/// messages the evidence found join the hits.
pub(super) fn ranked_rows(
    mut hits: Vec<MessageMeta>,
    grouped: bool,
    text: Option<&str>,
    evidence: Option<&Evidence>,
) -> Vec<ThreadSummary> {
    let Some(text) = text else {
        return summarize_search(hits, grouped);
    };
    let text = text.trim().to_lowercase();
    let empty = Evidence::default();
    let evidence = evidence.unwrap_or(&empty);
    let people_search = hits.iter().any(|hit| names_one_of(hit, &text));
    if !people_search {
        let mut held: HashSet<(AccountId, String)> =
            hits.iter().map(|h| (h.account_id, h.id.clone())).collect();
        for meta in &evidence.found {
            if held.insert((meta.account_id, meta.id.clone())) {
                hits.push(meta.clone());
            }
        }
    }
    // Free text never names the Junk or the Trash, so as in a Gmail search
    // their mail stays out, whichever server or index found it.
    hits.retain(|hit| !hit.in_role(Role::Junk) && !hit.in_role(Role::Trash));
    let now = crate::now_millis();
    let mut best: HashMap<(AccountId, String), f64> = HashMap::new();
    for hit in &hits {
        let score = match (people_search, names_one_of(hit, &text)) {
            // Equal, so the stable sort below keeps them newest first.
            (true, true) => PEOPLE_FIRST,
            (true, false) => evidence.word_score(hit),
            (false, _) => evidence.score(hit, &text, now),
        };
        let (account, id) = hit_key(hit, grouped);
        let held = best.entry((account, id.to_string())).or_insert(score);
        *held = held.max(score);
    }
    let mut rows = summarize_search(hits, grouped);
    // A stable sort keeps newest first among equal scores.
    rows.sort_by(|a, b| {
        let score = |row: &ThreadSummary| {
            let (account, id) = row_key(row);
            best.get(&(account, id.to_string())).copied().unwrap_or(0.0)
        };
        score(b).total_cmp(&score(a))
    });
    rows
}

/// What a message the words name the people of scores in a people
/// search: above anything else, equal among themselves.
const PEOPLE_FIRST: f64 = 1000.0;

#[cfg(test)]
mod tests {
    use super::*;
    use mailrs_domain::Address;

    fn meta(id: &str, from: &str, date: EpochMillis) -> MessageMeta {
        MessageMeta {
            account_id: 1,
            id: id.into(),
            thread_id: format!("t-{id}"),
            from: Some(Address {
                name: None,
                email: from.into(),
            }),
            subject: id.into(),
            date,
            ..crate::tests::meta_for_rules()
        }
    }

    fn order(rows: &[ThreadSummary]) -> Vec<&str> {
        rows.iter().map(|r| r.subject.as_str()).collect()
    }

    fn ranks(ids: &[&str]) -> HashMap<Key, usize> {
        ids.iter()
            .enumerate()
            .map(|(rank, id)| ((1, id.to_string()), rank))
            .collect()
    }

    #[test]
    fn a_single_word_asks_for_meaning_but_must_sit_closer() {
        assert!(asks_for_meaning("Madeira"));
        assert!(asks_for_meaning("trip to madeira"));
        assert!(!asks_for_meaning("ann@example.com"));
        assert!(!asks_for_meaning("\"madeira\""));
        assert!(!asks_for_meaning("from:ann"));
        assert!(!asks_for_meaning("hi"));
        assert!(meaning_floor("Madeira") > meaning_floor("trip to madeira"));
    }

    #[test]
    fn a_name_is_a_people_search_and_meaning_stays_out_of_it() {
        let hits = vec![
            meta("older-from-ann", "ann@example.com", 100),
            meta("mention", "bo@example.com", 300),
            meta("newer-from-ann", "ann@example.com", 200),
        ];
        let evidence = Evidence {
            words: ranks(&["mention", "older-from-ann"]),
            meaning: ranks(&["guess"]),
            found: vec![meta("guess", "cy@example.com", 999)],
            ..Evidence::default()
        };
        let rows = ranked_rows(hits, false, Some("Ann"), Some(&evidence));
        assert_eq!(
            order(&rows),
            ["newer-from-ann", "older-from-ann", "mention"]
        );
    }

    /// Whatever found it, mail in the Junk or the Trash stays out of a
    /// free-text search.
    #[test]
    fn free_text_leaves_the_junk_and_the_trash_out() {
        let mut binned = meta("binned", "bo@example.com", 300);
        binned.roles = vec![Role::Trash];
        let mut junk = meta("junk", "bo@example.com", 200);
        junk.roles = vec![Role::Junk];
        let evidence = Evidence {
            found: vec![junk],
            meaning: ranks(&["junk"]),
            ..Evidence::default()
        };
        let rows = ranked_rows(
            vec![binned, meta("kept", "bo@example.com", 100)],
            false,
            Some("plans"),
            Some(&evidence),
        );
        assert_eq!(order(&rows), ["kept"]);
    }

    #[test]
    fn with_no_evidence_a_person_the_words_name_comes_first() {
        let hits = vec![
            meta("mention", "bo@example.com", 300),
            meta("from-ann", "ann@example.com", 100),
        ];
        let rows = ranked_rows(hits, false, Some("ann"), None);
        assert_eq!(order(&rows), ["from-ann", "mention"]);
    }

    #[test]
    fn signals_add_up_and_the_evidence_brings_its_own_mail() {
        let hits = vec![
            meta("old-booking", "air@example.com", 0),
            meta("newsletter", "news@example.com", 900),
            meta("server-only", "x@example.com", 800),
        ];
        let evidence = Evidence {
            // The newsletter mentions the word more often; the booking is
            // also close in meaning and sits before the trip.
            words: ranks(&["newsletter", "old-booking"]),
            meaning: ranks(&["boarding-pass", "old-booking"]),
            occasion: ranks(&["boarding-pass", "old-booking"]),
            found: vec![meta("boarding-pass", "air@example.com", 10)],
        };
        let rows = ranked_rows(hits, false, Some("madeira"), Some(&evidence));
        assert_eq!(
            order(&rows),
            ["old-booking", "boarding-pass", "newsletter", "server-only"]
        );
    }

    #[test]
    fn a_conversation_ranks_by_its_best_message() {
        let mut reply = meta("reply", "bo@example.com", 500);
        reply.thread_id = "t-first".into();
        let hits = vec![
            meta("first", "bo@example.com", 100),
            reply,
            meta("other", "cy@example.com", 900),
        ];
        let evidence = Evidence {
            words: ranks(&["other", "first"]),
            meaning: ranks(&["first"]),
            ..Evidence::default()
        };
        let rows = ranked_rows(hits, true, Some("plans"), Some(&evidence));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].account_id, 1);
        assert_eq!(rows[0].id, "t-first");
    }
}
