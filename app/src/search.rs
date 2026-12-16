//! Suggestions while typing a search, as Apple Mail offers them.

pub mod typing;

use mailrs_store::contacts::Suggestion as Person;

use crate::contacts::suggest;
use mailrs_domain::translate::{fill, gettext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What the list shows.
    pub label: String,
    /// The whole search to run when picked.
    pub query: String,
    /// The address shown and copied for a person.
    pub address: Option<String>,
}

/// Suggestions for the word being typed at the end of `text`: the subject,
/// people involved in the mail, and labels it could name.
pub fn suggestions(text: &str, contacts: &[Person], labels: &[String]) -> Vec<Suggestion> {
    if text.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    let start = text.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let (head, word) = (&text[..start], &text[start..]);
    if word.len() < 2 || word.contains(':') {
        return Vec::new();
    }
    let with = |term: String| format!("{head}{term}");
    // The query beside each label is Gmail's search language and stays
    // as Gmail spells it.
    let mut out = Vec::new();
    let mut people = suggest(contacts, text, &[], 4, None);
    let head = if people.is_empty() {
        people = suggest(contacts, word, &[], 4, None);
        head
    } else {
        ""
    };
    for person in &people {
        let email = &person.email;
        out.push(Suggestion {
            label: person.display().to_owned(),
            query: format!("{head}{{from:{email} to:{email}}}"),
            address: Some(email.clone()),
        });
    }
    out.push(Suggestion {
        label: fill(&gettext("Subject contains “{words}”"), &[("words", word)]),
        query: with(format!("subject:{word}")),
        address: None,
    });
    let lower = word.to_lowercase();
    for label in labels
        .iter()
        .filter(|l| l.to_lowercase().contains(&lower))
        .take(3)
    {
        let slug: String = label
            .to_lowercase()
            .chars()
            .map(|c| {
                if c.is_whitespace() || c == '/' {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        out.push(Suggestion {
            label: fill(
                &gettext("In {label}"),
                &[("label", &label.replace('/', " › "))],
            ),
            query: with(format!("label:{slug}")),
            address: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_word_becomes_subject_people_and_labels() {
        let contacts = [Person {
            name: Some("Ann Lee".into()),
            email: "ann@example.com".into(),
            organization: None,
            photo_file: None,
            accounts: vec![1],
            score: 3,
            last_seen: 0,
        }];
        let labels = ["Work/Annual".to_string(), "Travel".to_string()];
        let found = suggestions("invoice an", &contacts, &labels);
        let queries: Vec<&str> = found.iter().map(|s| s.query.as_str()).collect();
        assert_eq!(
            queries,
            [
                "invoice {from:ann@example.com to:ann@example.com}",
                "invoice subject:an",
                "invoice label:work-annual",
            ]
        );
        assert_eq!(found[0].label, "Ann Lee");
        assert_eq!(found[0].address.as_deref(), Some("ann@example.com"));
        assert_eq!(found[1].address, None);
        assert_eq!(
            suggestions("Ann Lee", &contacts, &labels)[0].query,
            "{from:ann@example.com to:ann@example.com}"
        );
        assert!(suggestions("invoice ", &contacts, &labels).is_empty());
        assert!(suggestions("from:an", &contacts, &labels).is_empty());
        assert!(suggestions("a", &contacts, &labels).is_empty());
    }
}
