//! Search by meaning: embeddings for the local store, blended into
//! search beside the keyword match. An [`Embedder`] turns passages into
//! vectors (the on-device model in the app, a fake in tests); this
//! module owns the passage split, the background step that works
//! through the backlog, and nothing about any model's internals. Mail
//! never leaves the computer for any of it.

/// Turns text passages into embedding vectors, best first in the same
/// order. Implementations L2-normalize; ranking does not rely on it.
pub trait Embedder: Send + Sync {
    /// One vector per passage, in passage order.
    fn embed(&self, passages: &[String]) -> Result<Vec<Vec<f32>>, String>;

    /// A search phrase can use the model's query instruction without
    /// changing the passages already stored on disk.
    fn embed_query(&self, text: &str) -> Result<Option<Vec<f32>>, String> {
        self.embed(&[text.to_owned()])
            .map(|vectors| vectors.into_iter().next())
    }
}

/// Characters per body passage, about the model's 320-token window in
/// prose, and how far consecutive passages overlap so a thought split
/// across the seam still matches whole in one of them.
const PASSAGE_CHARS: usize = 1200;
const PASSAGE_OVERLAP: usize = 200;

/// How much of a message's people its head passage carries: the sender
/// and the first few recipients, not a mailing list's hundred.
const HEAD_PEOPLE_CHARS: usize = 160;

/// The passages one message is embedded as: its head (subject and
/// people, sender first) first, then its words in overlapping windows.
/// The words are the body's, or the preview's before a body arrived.
pub fn passages(subject: &str, people: &str, words: &str) -> Vec<String> {
    let people = &people[..floor_char_boundary(people, HEAD_PEOPLE_CHARS)];
    let mut out = vec![format!("{subject}\n{people}")];
    let text = words.trim();
    if !text.is_empty() {
        let mut start = 0;
        loop {
            let end = floor_char_boundary(text, (start + PASSAGE_CHARS).min(text.len()));
            out.push(text[start..end].to_string());
            if end == text.len() {
                break;
            }
            start = floor_char_boundary(text, end.saturating_sub(PASSAGE_OVERLAP).max(start + 1));
        }
    }
    out
}

fn floor_char_boundary(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passages_lead_with_the_head_and_window_the_words() {
        let body = "x".repeat(2500);
        let parts = passages("Quarterly report", "Ann ann@example.com", &body);
        assert_eq!(parts[0], "Quarterly report\nAnn ann@example.com");
        assert_eq!(parts.len(), 4); // head + 1200 + 1000-overlap windows
        assert!(parts[1..].iter().all(|p| p.len() <= PASSAGE_CHARS));
        // No words: the head alone still embeds.
        assert_eq!(passages("Subject", "Ann", "  ").len(), 1);
        // A long list of people is cut on a character boundary.
        let many = "é".repeat(200);
        assert!(passages("S", &many, "").first().unwrap().len() <= HEAD_PEOPLE_CHARS + 2);
    }
}
