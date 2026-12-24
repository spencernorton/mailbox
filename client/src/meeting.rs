//! Which video call an event joins, read from its links alone. Pure: no
//! GTK and no settings, so every surface that shows Join agrees.

use mailrs_domain::calendar::Event;
use mailrs_domain::invitation::Invitation;

/// Longer than any meeting link a service hands out.
const MAX_LINK: usize = 2048;

struct Service {
    /// Brands, so not translated.
    name: &'static str,
    hosts: &'static [&'static str],
    /// Path prefixes a meeting link has on a host that serves more than
    /// meetings; empty for any path.
    paths: &'static [&'static str],
}

// shortcut: seven services, fixed; add a row when people ask for one (plugins add links, not hosts).
const SERVICES: &[Service] = &[
    Service {
        name: "Google Meet",
        hosts: &["meet.google.com"],
        paths: &[],
    },
    Service {
        name: "Microsoft Teams",
        hosts: &["teams.microsoft.com", "teams.live.com"],
        paths: &["/l/meetup-join/", "/meet/"],
    },
    Service {
        name: "Zoom",
        hosts: &["zoom.us", "zoomgov.com"],
        // A meeting, its host's start link, a personal room, a webinar and
        // the web client; not a series' .ics download or a support page.
        paths: &["/j/", "/my/", "/s/", "/w/", "/wc/"],
    },
    Service {
        name: "Webex",
        hosts: &["webex.com"],
        paths: &[],
    },
    Service {
        name: "GoTo Meeting",
        hosts: &["gotomeeting.com", "gotomeet.me", "meet.goto.com"],
        paths: &[],
    },
    Service {
        name: "Jitsi Meet",
        hosts: &["meet.jit.si", "8x8.vc"],
        paths: &[],
    },
    Service {
        name: "Whereby",
        hosts: &["whereby.com"],
        paths: &[],
    },
];

/// The link an event's Join opens, and the service it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Join {
    pub url: String,
    /// `None` for a conference link on a host the list does not know.
    pub service: Option<&'static str>,
}

/// The call `event` joins, if any: see [`join_of`].
pub fn join(event: &Event) -> Option<Join> {
    join_of(
        event.conference.as_deref(),
        &event.place,
        &event.description,
    )
}

/// The event's conference link on any https host, as the provider set
/// it; else the first link to a known service in the place, then in the
/// notes. A link on another host there stays a plain link: a place is
/// often a map, and the notes link to anything.
pub fn join_of(conference: Option<&str>, place: &str, notes: &str) -> Option<Join> {
    if let Some(url) = conference.and_then(checked) {
        return Some(Join {
            service: service_of(&url),
            url,
        });
    }
    links(place).chain(links(notes)).find_map(|link| {
        let service = service_of(link)?;
        let url = checked(&link.replace("&amp;", "&"))?;
        Some(Join {
            url,
            service: Some(service),
        })
    })
}

/// `events` as they go into a calendar, each keeping its call link only on
/// a known service. In the calendar the link is Join, which opens it
/// without the checks a link in the mail gets, so the card's rule for its
/// own Join holds there too.
pub fn importable(mut events: Vec<Invitation>) -> Vec<Invitation> {
    for event in &mut events {
        event.conference = event
            .conference
            .take()
            .filter(|link| service_of(link).is_some());
    }
    events
}

/// The known service `link` is a meeting of. A link to a service's home
/// page, or a Teams chat or file, is no meeting.
pub fn service_of(link: &str) -> Option<&'static str> {
    let url = url::Url::parse(link).ok()?;
    if url.scheme() != "https" || url.path().len() <= 1 {
        return None;
    }
    // The parser has already lowered the case of an https host.
    let host = url.host_str()?;
    let on = |h: &str| {
        host.strip_suffix(h)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    SERVICES
        .iter()
        .find(|s| {
            s.hosts.iter().any(|h| on(h))
                && (s.paths.is_empty() || s.paths.iter().any(|p| url.path().starts_with(p)))
        })
        .map(|s| s.name)
}

/// `link` as a link Join may open: https, with a host and no user name
/// or password in it, and not absurdly long.
pub fn checked(link: &str) -> Option<String> {
    let link = link.trim();
    if link.len() > MAX_LINK {
        return None;
    }
    let url = url::Url::parse(link).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}

/// The https links written in `text`, plain or as HTML. A link wrapped in
/// another (Google's `/url?q=`, Proofpoint) reads as the wrapper alone:
/// the search goes on after the end of each link, never inside it. A
/// backslash ends one too, as in notes that kept a file's escaped line.
fn links(text: &str) -> impl Iterator<Item = &str> + '_ {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    std::iter::from_fn(move || {
        let start = from + lower[from..].find("https://")?;
        let rest = &text[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\\'))
            .unwrap_or(rest.len());
        from = start + end;
        Some(rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_place(place: &str) -> Option<Join> {
        join_of(None, place, "")
    }

    fn in_notes(notes: &str) -> Option<Join> {
        join_of(None, "", notes)
    }

    fn url_of(join: Option<Join>) -> Option<String> {
        join.map(|j| j.url)
    }

    #[test]
    fn the_conference_wins_over_the_place_and_the_notes() {
        let join = join_of(
            Some("https://meet.google.com/abc-defg-hij"),
            "https://zoom.us/j/1",
            "https://teams.live.com/meet/9876",
        );
        assert_eq!(
            join,
            Some(Join {
                url: "https://meet.google.com/abc-defg-hij".into(),
                service: Some("Google Meet"),
            })
        );
    }

    #[test]
    fn a_conference_on_an_unknown_host_joins_without_a_name() {
        let join = join_of(Some("https://video.example.org/team"), "", "");
        assert_eq!(
            join,
            Some(Join {
                url: "https://video.example.org/team".into(),
                service: None,
            })
        );
    }

    #[test]
    fn a_place_joins_only_a_known_service() {
        assert_eq!(in_place("https://video.example.org/team"), None);
        assert_eq!(
            in_place("https://www.google.com/maps/place/Rua+Augusta+24"),
            None
        );
        assert_eq!(in_place("https://maps.app.goo.gl/x1y2z3"), None);
        let join = in_place("Room 2, https://us02web.zoom.us/j/1").unwrap();
        assert_eq!(join.service, Some("Zoom"));
        assert_eq!(join.url, "https://us02web.zoom.us/j/1");
    }

    #[test]
    fn notes_join_only_a_known_service() {
        assert_eq!(
            in_notes("Agenda and links: https://meet.example.com/client-workshop"),
            None
        );
        let join = in_notes("Dial in at https://acme.webex.com/meet/pr123 please").unwrap();
        assert_eq!(join.service, Some("Webex"));
    }

    #[test]
    fn an_html_link_reads_with_its_ampersands() {
        assert_eq!(
            url_of(in_notes(
                r#"<a href="https://zoom.us/j/1?pwd=a&amp;b=c">Join</a>"#
            )),
            Some("https://zoom.us/j/1?pwd=a&b=c".into())
        );
    }

    #[test]
    fn punctuation_after_a_link_is_not_part_of_it() {
        assert_eq!(
            url_of(in_notes("(see https://zoom.us/j/1).")),
            Some("https://zoom.us/j/1".into())
        );
    }

    #[test]
    fn only_https_links_join() {
        for link in [
            "javascript:alert(1)",
            "http://zoom.us/j/1",
            "file:///etc/passwd",
        ] {
            assert_eq!(checked(link), None, "{link}");
            assert_eq!(join_of(Some(link), link, link), None, "{link}");
        }
    }

    #[test]
    fn a_link_with_a_user_name_does_not_join() {
        assert_eq!(checked("https://user@zoom.us/j/1"), None);
        assert_eq!(in_place("https://user@zoom.us/j/1"), None);
        assert_eq!(join_of(Some("https://user@zoom.us/j/1"), "", ""), None);
    }

    #[test]
    fn a_host_that_only_looks_like_a_service_is_not_one() {
        for link in [
            "https://zoom.us.example.com/j/1",
            "https://notzoom.us/j/1",
            "https://zoom.us/",
            "https://teams.microsoft.com/l/chat/0/x",
        ] {
            assert_eq!(service_of(link), None, "{link}");
            assert_eq!(in_place(link), None, "{link}");
        }
    }

    #[test]
    fn an_invitation_brings_only_a_known_call_link_into_the_calendar() {
        let invitation = |line: &str| {
            let text = [
                "BEGIN:VCALENDAR",
                "METHOD:REQUEST",
                "BEGIN:VEVENT",
                "UID:call@example.org",
                "DTSTART:20261110T100000Z",
                "DTEND:20261110T110000Z",
                "SUMMARY:Call",
                line,
                "END:VEVENT",
                "END:VCALENDAR",
                "",
            ]
            .join("\r\n");
            mailrs_domain::invitation::read(&text).expect("the file holds an event")
        };
        let stranger = invitation("CONFERENCE;VALUE=URI:https://meet.example.org/room");
        assert!(stranger.conference.is_some());
        let added = importable(vec![
            stranger,
            invitation("X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij"),
        ]);
        assert_eq!(added[0].conference, None);
        assert_eq!(
            added[1].conference.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
    }

    #[test]
    fn only_a_zoom_meeting_link_joins_zoom() {
        assert_eq!(
            url_of(in_notes(
                "Weekly: https://us02web.zoom.us/meeting/tZ0o/ics?icsToken=x\n\nJoin Zoom Meeting\nhttps://us02web.zoom.us/j/850?pwd=y"
            )),
            Some("https://us02web.zoom.us/j/850?pwd=y".into())
        );
        for link in [
            "https://zoom.us/download",
            "https://support.zoom.us/hc/en-us",
        ] {
            assert_eq!(service_of(link), None, "{link}");
        }
        assert_eq!(service_of("https://company.zoom.us/my/ana"), Some("Zoom"));
    }

    #[test]
    fn a_teams_meeting_link_names_teams() {
        assert_eq!(
            service_of("https://teams.live.com/meet/9876"),
            Some("Microsoft Teams")
        );
        assert_eq!(
            service_of("https://teams.microsoft.com/l/meetup-join/19%3ameeting"),
            Some("Microsoft Teams")
        );
    }

    #[test]
    fn a_wrapped_link_is_not_unwrapped() {
        // Safelinks encodes the link it wraps.
        assert_eq!(
            in_notes(
                "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fzoom.us%2Fj%2F1&data=x"
            ),
            None
        );
        // Google's redirect and Proofpoint leave it plain.
        assert_eq!(
            in_notes(r#"<a href="https://www.google.com/url?q=https://zoom.us/j/1&amp;sa=D">"#),
            None
        );
        assert_eq!(
            in_notes("https://urldefense.com/v3/__https://zoom.us/j/1__;!!x$"),
            None
        );
        // The link text after a wrapped href is the clean link.
        assert_eq!(
            url_of(in_notes(
                r#"<a href="https://www.google.com/url?q=https://zoom.us/j/1&amp;sa=D">https://zoom.us/j/1</a>"#
            )),
            Some("https://zoom.us/j/1".into())
        );
    }

    #[test]
    fn a_known_link_is_found_in_the_place_or_the_notes() {
        assert_eq!(
            url_of(in_place("https://whereby.com/team")),
            Some("https://whereby.com/team".into())
        );
        let notes =
            "Dial in: https://us02web.zoom.us/j/123?pwd=ab, see you.\nAgenda https://example.com/a";
        assert_eq!(
            url_of(join_of(None, "Room 2", notes)),
            Some("https://us02web.zoom.us/j/123?pwd=ab".into())
        );
        let html =
            r#"<a href="https://teams.microsoft.com/l/meetup-join/19%3a1?a=1&amp;b=2">Join</a>"#;
        assert_eq!(
            url_of(in_notes(html)),
            Some("https://teams.microsoft.com/l/meetup-join/19%3a1?a=1&b=2".into())
        );
        for text in ["HTTPS://Zoom.us/j/1", r"https://zoom.us/j/1\nBring notes"] {
            assert_eq!(
                url_of(in_notes(text)),
                Some("https://zoom.us/j/1".into()),
                "{text}"
            );
        }
    }

    #[test]
    fn a_conference_link_that_is_not_https_is_passed_over_for_the_text() {
        assert_eq!(
            url_of(join_of(Some("javascript:x"), "", "https://zoom.us/j/1")),
            Some("https://zoom.us/j/1".into())
        );
    }

    #[test]
    fn look_alike_and_plain_http_links_get_no_join() {
        for text in [
            "http://zoom.us/j/1",
            "https://zoom.us.example.com/j/1",
            "https://notzoom.us/j/1",
            "https://example.com/?next=https://zoom.us/j/1",
            "zoom.us/j/1",
            "https://user@evil.example/zoom.us",
        ] {
            let found = in_notes(text);
            assert!(found.is_none(), "{text} gave {found:?}");
        }
    }

    #[test]
    fn an_overlong_link_does_not_join() {
        let base = "https://zoom.us/j/";
        let long = format!("{base}{}", "1".repeat(MAX_LINK + 1 - base.len()));
        assert_eq!(long.len(), MAX_LINK + 1);
        assert_eq!(checked(&long), None);
        assert!(checked(&long[..MAX_LINK]).is_some());
    }

    #[test]
    fn every_host_is_written_bare() {
        for service in SERVICES {
            for host in service.hosts {
                assert_eq!(*host, host.to_ascii_lowercase(), "{host}");
                assert!(!host.contains("://"), "{host}");
                assert!(!host.starts_with('.'), "{host}");
            }
        }
    }
}
