//! The name a person reads for the app. Upstream builds say Penguin Mail.
//! A downstream build can name itself once, at start, before any window
//! opens: every translated sentence, the first-run band and the page the
//! browser shows after sign-in then use its name instead.
//!
//! The sentences keep upstream's name in their msgids, so the catalogues
//! stay shared with upstream; the name is swapped after translation, in
//! [`crate::translate`]. Languages that inflect the name, such as Turkish
//! suffixes or Korean particles, need endings that fit the new name, which
//! the brand lists as [`Brand::forms`]. A sentence that sends a person to
//! upstream's releases sends them to the build's own.

use std::sync::OnceLock;

/// The name upstream's sentences and lettering carry.
pub const UPSTREAM_NAME: &str = "Penguin Mail";

/// Upstream's releases, as its sentences name them: a host and a path.
pub const UPSTREAM_RELEASES: &str = "github.com/c9dev/penguin-mail/releases";

/// Upstream's website.
pub const UPSTREAM_WEBSITE: &str = "https://penguin-mail.com";

/// A downstream build's own name and lettering.
#[derive(Debug)]
pub struct Brand {
    /// The name as a person reads it, in every language.
    pub name: &'static str,
    /// The name as outlines, an `<svg class="wordmark">` drawn as
    /// `wordmark.svg` is, for the page the browser shows after sign-in.
    pub wordmark: &'static str,
    /// Inflected forms of upstream's name and the same forms of this one,
    /// one per line as `upstream form<TAB>this form`. Lines starting with
    /// `#` are notes. A form is swapped only where it ends a word; every
    /// other mention takes the plain name.
    pub forms: &'static str,
    /// Where this build's releases are, written as [`UPSTREAM_RELEASES`]
    /// is, which it replaces in every translated sentence.
    pub releases: &'static str,
    /// The build's website, which it gives the servers it registers with.
    pub website: &'static str,
}

static BRAND: OnceLock<Brand> = OnceLock::new();

/// Names the app for the rest of the run. Call it before the first word is
/// translated. The first call wins; a later one changes nothing and
/// returns false.
pub fn set(brand: Brand) -> bool {
    BRAND.set(brand).is_ok()
}

/// The app's name: the build's own, or upstream's.
pub fn name() -> &'static str {
    BRAND.get().map_or(UPSTREAM_NAME, |brand| brand.name)
}

/// The app's website: the build's own, or upstream's.
pub fn website() -> &'static str {
    BRAND.get().map_or(UPSTREAM_WEBSITE, |brand| brand.website)
}

/// The build's own lettering, when it named itself.
pub(crate) fn wordmark() -> Option<&'static str> {
    BRAND.get().map(|brand| brand.wordmark)
}

/// `text` with upstream's name swapped for the build's own, when it has
/// one.
pub fn renamed(text: String) -> String {
    match BRAND.get() {
        Some(brand) => relinked(rename(text, brand.name, brand.forms), brand.releases),
        None => text,
    }
}

/// `text` with upstream's releases swapped for `releases`.
pub fn relinked(text: String, releases: &str) -> String {
    if text.contains(UPSTREAM_RELEASES) {
        text.replace(UPSTREAM_RELEASES, releases)
    } else {
        text
    }
}

/// The `(upstream, own)` pairs in a [`Brand::forms`] table.
pub fn forms(table: &str) -> impl Iterator<Item = (&str, &str)> {
    table
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('\t'))
}

/// `text` with every inflected form in `table` swapped first, then every
/// plain mention of upstream's name.
pub fn rename(text: String, name: &str, table: &str) -> String {
    if !text.contains(UPSTREAM_NAME) {
        return text;
    }
    let mut text = text;
    for (upstream, own) in forms(table) {
        if text.contains(upstream) {
            text = replace_words(&text, upstream, own);
        }
    }
    text.replace(UPSTREAM_NAME, name)
}

/// `text` with each `from` that ends a word swapped for `to`. A match that
/// runs on into a letter or a digit is part of a longer word and stays, so
/// a Turkish `'i` never takes the start of `'in`.
fn replace_words(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        let after = &rest[at + from.len()..];
        out.push_str(&rest[..at]);
        if after.chars().next().is_some_and(char::is_alphanumeric) {
            out.push_str(from);
        } else {
            out.push_str(to);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMS: &str = "# a note\nPenguin Mail'in\tMailbox'un\nPenguin Mail'i\tMailbox'u\n\
                         Penguin Mail이\tMailbox가\nPenguin Mails\tMailbox'\n";

    fn named(text: &str) -> String {
        rename(text.to_string(), "Mailbox", FORMS)
    }

    #[test]
    fn a_named_build_takes_every_plain_mention() {
        assert_eq!(
            named("About Penguin Mail. Penguin Mail's settings."),
            "About Mailbox. Mailbox's settings."
        );
    }

    #[test]
    fn text_without_the_name_is_left_alone() {
        assert_eq!(named("Archive"), "Archive");
    }

    #[test]
    fn a_named_build_sends_people_to_its_own_releases() {
        let ours = "github.com/norvi/mailbox/releases";
        assert_eq!(
            relinked(
                "Get a release from github.com/c9dev/penguin-mail/releases.".to_string(),
                ours
            ),
            "Get a release from github.com/norvi/mailbox/releases."
        );
        assert_eq!(
            relinked("See github.com/c9dev/penguin-mail".to_string(), ours),
            "See github.com/c9dev/penguin-mail",
            "only the releases page is swapped"
        );
    }

    #[test]
    fn an_inflected_form_takes_the_new_names_ending() {
        assert_eq!(named("Penguin Mail'in ayarları"), "Mailbox'un ayarları");
        assert_eq!(named("Penguin Mail'i aç"), "Mailbox'u aç");
        assert_eq!(named("Penguin Mail이 열립니다"), "Mailbox가 열립니다");
        assert_eq!(
            named("Penguin Mails eigene Liste"),
            "Mailbox' eigene Liste"
        );
    }

    #[test]
    fn a_form_inside_a_longer_word_is_not_taken() {
        // 'i is the start of 'inkini here, which the table does not list,
        // so only the plain name changes.
        assert_eq!(named("Penguin Mail'inkini"), "Mailbox'inkini");
        assert_eq!(named("Penguin Mail이다"), "Mailbox이다");
    }

    #[test]
    fn notes_and_malformed_lines_are_skipped() {
        let pairs: Vec<_> = forms("# x\tnot a form\nno tab here\nA\tB\n").collect();
        assert_eq!(pairs, [("A", "B")]);
    }
}
