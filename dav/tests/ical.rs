//! A VCALENDAR resource read into Penguin Mail's events, and written back
//! with only the edited lines changed.

use mailrs_dav::ical::{
    answer, answer_occurrence, answer_scheduled, cancel_occurrence, read_resource, write_event,
    write_event_notifying,
};
use mailrs_domain::calendar::{Event, Notify, Reminder, ReminderMethod, Status};
use mailrs_domain::invitation::Answer;

const ME: &[String] = &[];
const NOW: i64 = 1_790_000_000_000;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path)
        .unwrap()
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
}

fn me() -> Vec<String> {
    vec!["me@fastmail.com".to_string()]
}

/// 2026-10-05 09:30 in Lisbon, which is 08:30 UTC under summer time.
const MONDAY_0930: i64 = 1_791_189_000_000;

#[test]
fn a_series_reads_as_its_master_and_its_changed_occurrence() {
    let read = read_resource(
        &fixture("google-series.ics"),
        "/cal/work/",
        "/cal/work/standup.ics",
        "\"7\"",
        &me(),
    )
    .unwrap();
    assert_eq!(read.series.as_deref(), Some("standup"));
    let master = &read.events[0];
    assert_eq!(master.id, "standup");
    assert_eq!(master.uid, "standup-2026@google.com");
    assert_eq!(master.etag, "\"7\"");
    assert_eq!(master.calendar, "/cal/work/");
    assert_eq!(master.start, MONDAY_0930);
    assert_eq!(master.end - master.start, 15 * 60_000);
    assert_eq!(master.zone, "Europe/Lisbon");
    assert_eq!(master.place, "Room 4, second floor");
    assert_eq!(master.rules.len(), 2, "{:?}", master.rules);
    assert!(master.rules[0].starts_with("RRULE:FREQ=WEEKLY"));
    assert!(master.rules[1].starts_with("EXDATE;TZID=Europe/Lisbon:20261012T093000"));
    assert_eq!(master.my_answer, None, "NEEDS-ACTION is no answer yet");
    assert_eq!(master.organizer.as_deref(), Some("ann@example.com"));
    assert_eq!(
        master.reminders,
        Some(vec![Reminder {
            minutes: 10,
            method: ReminderMethod::Notification
        }])
    );
    let moved = &read.events[1];
    assert_eq!(moved.series.as_deref(), Some("standup"));
    assert_eq!(moved.original_start, Some(MONDAY_0930 + 2 * 24 * 3_600_000));
    assert_eq!(moved.id, "standup_20261007T083000Z");
    assert_eq!(moved.my_answer, Some(Answer::Yes));
}

#[test]
fn an_all_day_apple_event_is_free_private_and_two_days_long() {
    let read = read_resource(
        &fixture("apple-event.ics"),
        "/cal/home/",
        "/cal/home/9A4C.ics",
        "e1",
        ME,
    )
    .unwrap();
    let trip = &read.events[0];
    assert!(trip.all_day);
    assert_eq!(trip.zone, "UTC");
    assert_eq!(trip.end - trip.start, 2 * 24 * 3_600_000);
    assert!(!trip.busy);
    assert!(trip.private);
    assert_eq!(read.series, None);
}

#[test]
fn a_windows_zone_name_resolves_by_its_offsets() {
    let read = read_resource(&fixture("windows-zone.ics"), "/c/", "/c/w.ics", "e", ME).unwrap();
    let event = &read.events[0];
    // 14:00 at +02:00 on 20 October 2026.
    assert_eq!(event.start, 1_792_497_600_000);
    assert!(event.zone.starts_with("Europe/"), "{}", event.zone);
}

#[test]
fn an_edit_keeps_every_line_it_did_not_touch() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/cal/work/", "/cal/work/standup.ics", "\"7\"", &me()).unwrap();
    let mut master = read.events[0].clone();
    master.title = "Standup (short)".into();
    let written = write_event(Some(&text), &master, &me(), NOW).unwrap();
    for kept in [
        "X-WR-CALNAME:Work",
        "X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij",
        "X-NUM-GUESTS=0",
        "X-WR-ALARMUID:1C3E0D6B-7F6A-4C1E-9A2B-3F1E8C9D0A11",
        "RECURRENCE-ID;TZID=Europe/Lisbon:20261007T093000",
        "SUMMARY:Standup\\, moved",
    ] {
        assert!(written.contains(kept), "lost {kept}:\n{written}");
    }
    assert!(written.contains("SUMMARY:Standup (short)"));
    assert_eq!(
        written.matches("BEGIN:VALARM").count(),
        1,
        "an unchanged reminder is not rewritten"
    );
    let again = read_resource(
        &written,
        "/cal/work/",
        "/cal/work/standup.ics",
        "\"8\"",
        &me(),
    )
    .unwrap();
    assert_eq!(again.events[0].title, "Standup (short)");
    assert_eq!(again.events[0].rules, read.events[0].rules);
}

#[test]
fn a_new_changed_occurrence_joins_the_resource_under_its_recurrence_id() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/cal/work/", "/cal/work/standup.ics", "\"7\"", &me()).unwrap();
    let master = &read.events[0];
    let original = master.start + 7 * 24 * 3_600_000 + 2 * 24 * 3_600_000; // Wednesday 14 October
    let mut moved = master.clone();
    moved.rules.clear();
    moved.series = Some(master.id.clone());
    moved.original_start = Some(original);
    moved.start = original + 3_600_000;
    moved.end = moved.start + 15 * 60_000;
    let written = write_event(Some(&text), &moved, &me(), NOW).unwrap();
    assert!(
        written.contains("RECURRENCE-ID;TZID=Europe/Lisbon:20261014T093000"),
        "{written}"
    );
    let again = read_resource(
        &written,
        "/cal/work/",
        "/cal/work/standup.ics",
        "\"8\"",
        &me(),
    )
    .unwrap();
    assert_eq!(again.events.len(), 3);
}

#[test]
fn a_new_event_is_a_whole_calendar_with_its_zone() {
    let mut event = mailrs_domain::calendar::Event {
        calendar: "/cal/work/".into(),
        id: "pmabc".into(),
        uid: "pmabc@penguin-mail".into(),
        start: MONDAY_0930,
        end: MONDAY_0930 + 3_600_000,
        zone: "Europe/Lisbon".into(),
        title: "Lunch".into(),
        busy: true,
        status: Status::Confirmed,
        ..Default::default()
    };
    event.reminders = Some(vec![Reminder {
        minutes: 5,
        method: ReminderMethod::Notification,
    }]);
    let written = write_event(None, &event, &me(), NOW).unwrap();
    assert!(written.starts_with("BEGIN:VCALENDAR\r\n"));
    assert!(written.contains("PRODID:-//Penguin Mail//EN"));
    assert!(
        written.contains("BEGIN:VTIMEZONE"),
        "a TZID the file names gets its VTIMEZONE"
    );
    assert!(written.contains("DTSTART;TZID=Europe/Lisbon:20261005T093000"));
    assert!(written.contains("TRIGGER:-PT5M"));
    let read = read_resource(&written, "/cal/work/", "/cal/work/pmabc.ics", "e", &me()).unwrap();
    assert_eq!(read.events[0].start, MONDAY_0930);
}

#[test]
fn notes_typed_with_a_link_go_in_as_plain_lines() {
    let typed = "Room\nJoin the meeting: https://zoom.us/j/1";
    let event = mailrs_domain::calendar::Event {
        calendar: "/cal/work/".into(),
        id: "pmabc".into(),
        uid: "pmabc@penguin-mail".into(),
        start: MONDAY_0930,
        end: MONDAY_0930 + 3_600_000,
        zone: "UTC".into(),
        title: "Call".into(),
        busy: true,
        description: mailrs_mime::notes::html(typed),
        ..Default::default()
    };
    let written = write_event(None, &event, &me(), NOW).unwrap();
    assert!(!written.contains("<a "), "{written}");
    let read = read_resource(&written, "/cal/work/", "/cal/work/pmabc.ics", "e", &me()).unwrap();
    let copy = read.events[0].clone();
    assert_eq!(copy.description, typed);
    // The copy as read changes nothing, so the file is written as it was.
    assert_eq!(
        write_event(Some(&written), &copy, &me(), NOW + 60_000).unwrap(),
        written
    );
    // An edit of the notes goes in as lines too.
    let edited = mailrs_domain::calendar::Event {
        description: mailrs_mime::notes::html("Room 4\nhttps://zoom.us/j/2"),
        ..copy.clone()
    };
    let again = write_event(Some(&written), &edited, &me(), NOW + 60_000).unwrap();
    assert!(!again.contains("<a "), "{again}");
    let read = read_resource(&again, "/cal/work/", "/cal/work/pmabc.ics", "e", &me()).unwrap();
    assert_eq!(read.events[0].description, "Room 4\nhttps://zoom.us/j/2");
    // Another client's text that only looks like markup goes in as it came.
    let outlook = "Join<https://teams.microsoft.com/l/meetup-join/x>";
    let pasted = mailrs_domain::calendar::Event {
        description: outlook.into(),
        ..copy
    };
    let again = write_event(Some(&written), &pasted, &me(), NOW + 60_000).unwrap();
    let read = read_resource(&again, "/cal/work/", "/cal/work/pmabc.ics", "e", &me()).unwrap();
    assert_eq!(read.events[0].description, outlook);
}

#[test]
fn notes_typed_with_words_in_brackets_read_back_as_typed() {
    for typed in [
        "Agenda <TBD>",
        "Tags: a<b>c",
        "Dial-in: <number>",
        "<your name here>",
        "x<y",
        "Call Ana <ana@example.com>\nBring <laptop>",
    ] {
        let event = mailrs_domain::calendar::Event {
            calendar: "/cal/work/".into(),
            id: "pmabc".into(),
            uid: "pmabc@penguin-mail".into(),
            start: MONDAY_0930,
            end: MONDAY_0930 + 3_600_000,
            zone: "UTC".into(),
            title: "Call".into(),
            busy: true,
            description: mailrs_mime::notes::html(typed),
            ..Default::default()
        };
        let written = write_event(None, &event, &me(), NOW).unwrap();
        let read =
            read_resource(&written, "/cal/work/", "/cal/work/pmabc.ics", "e", &me()).unwrap();
        // What the editor, the popover and the assistant show.
        let shown = mailrs_mime::notes::text(&read.events[0].description);
        assert_eq!(shown, typed, "{written}");
    }
}

#[test]
fn another_clients_plain_notes_stay_as_they_are_through_an_edit() {
    let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\n\
                UID:other@example.org\r\nDTSTAMP:20260901T000000Z\r\n\
                DTSTART:20261005T083000Z\r\nDTEND:20261005T093000Z\r\nSUMMARY:Call\r\n\
                DESCRIPTION:Map: https://maps.example/?q=Lisbon&region=eu\\nReply by Friday <y\r\n\
                END:VEVENT\r\nEND:VCALENDAR\r\n";
    let notes = "Map: https://maps.example/?q=Lisbon&region=eu\nReply by Friday <y";
    let read = read_resource(file, "/cal/work/", "/cal/work/o.ics", "e", &me()).unwrap();
    let renamed = mailrs_domain::calendar::Event {
        title: "Call, moved".into(),
        ..read.events[0].clone()
    };
    let written = write_event(Some(file), &renamed, &me(), NOW).unwrap();
    let read = read_resource(&written, "/cal/work/", "/cal/work/o.ics", "e", &me()).unwrap();
    assert_eq!(read.events[0].description, notes, "{written}");
}

#[test]
fn another_clients_html_notes_stay_byte_for_byte_through_a_move_or_a_rename() {
    let mut rewritten = Vec::new();
    for description in [
        "Agenda<br>Room 2",
        "<a href=\"https://x.example\">Agenda</a>",
        "Tom &amp; Ana",
    ] {
        let line = format!("DESCRIPTION:{}\r\n", description.replace(';', "\\;"));
        let file = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\n\
             UID:other@example.org\r\nDTSTAMP:20260901T000000Z\r\n\
             DTSTART:20261005T083000Z\r\nDTEND:20261005T093000Z\r\nSUMMARY:Call\r\n\
             {line}END:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let read = read_resource(&file, "/cal/work/", "/cal/work/o.ics", "e", &me()).unwrap();
        let copy = read.events[0].clone();
        assert_eq!(copy.description, description);
        let moved = mailrs_domain::calendar::Event {
            start: copy.start + 3_600_000,
            end: copy.end + 3_600_000,
            ..copy.clone()
        };
        let renamed = mailrs_domain::calendar::Event {
            title: "Call, renamed".into(),
            ..copy
        };
        for (edit, event) in [("moved", moved), ("renamed", renamed)] {
            let written = write_event(Some(&file), &event, &me(), NOW).unwrap();
            if !written.contains(&line) {
                rewritten.push(format!("{description:?} {edit}:\n{written}"));
            }
        }
    }
    assert!(rewritten.is_empty(), "{}", rewritten.join("\n"));
}

/// One occurrence of another app's series, moved here, gets a VEVENT of
/// its own that copies the series' notes as they are; notes typed for it
/// still go in as lines.
#[test]
fn a_moved_occurrence_keeps_another_clients_html_notes_byte_for_byte() {
    for description in [
        "Agenda<br>Room 2",
        "<a href=\"https://x.example\">Agenda</a>",
        "Tom &amp; Ana",
    ] {
        let file = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\n\
             UID:other@example.org\r\nDTSTAMP:20260901T000000Z\r\n\
             DTSTART:20261005T083000Z\r\nDTEND:20261005T093000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\n\
             SUMMARY:Call\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            description.replace(';', "\\;")
        );
        let read = read_resource(&file, "/cal/work/", "/cal/work/o.ics", "e", &me()).unwrap();
        let series = read.events[0].clone();
        let original = series.start + 24 * 3_600_000;
        let moved = mailrs_domain::calendar::Event {
            rules: Vec::new(),
            series: Some(series.id.clone()),
            original_start: Some(original),
            start: original + 3_600_000,
            end: original + 2 * 3_600_000,
            ..series
        };
        let notes_of = |event: &mailrs_domain::calendar::Event| {
            let written = write_event(Some(&file), event, &me(), NOW).unwrap();
            let again = read_resource(&written, "/cal/work/", "/cal/work/o.ics", "e", &me())
                .unwrap()
                .events;
            again
                .into_iter()
                .find(|e| e.original_start == Some(original))
                .unwrap()
                .description
        };
        assert_eq!(notes_of(&moved), description);
        let typed = mailrs_domain::calendar::Event {
            description: mailrs_mime::notes::html("Agenda\nRoom 3"),
            ..moved
        };
        assert_eq!(notes_of(&typed), "Agenda\nRoom 3");
    }
}

#[test]
fn cancelling_an_occurrence_adds_an_exdate_and_drops_its_change() {
    let text = fixture("google-series.ics");
    let moved_original = MONDAY_0930 + 2 * 24 * 3_600_000;
    let written = cancel_occurrence(&text, moved_original, NOW)
        .unwrap()
        .expect("the series stays");
    assert!(
        written.contains("EXDATE;TZID=Europe/Lisbon:20261007T093000"),
        "{written}"
    );
    assert!(!written.contains("RECURRENCE-ID"));
}

#[test]
fn an_answer_marks_my_attendee_and_keeps_the_server_quiet() {
    let text = fixture("google-series.ics");
    let written = answer(&text, &me(), Answer::No, NOW)
        .unwrap()
        .expect("I am a guest");
    assert!(written.contains("PARTSTAT=DECLINED"), "{written}");
    assert!(written.contains("SCHEDULE-AGENT=CLIENT"));
    assert!(
        written.contains("PARTSTAT=ACCEPTED:mailto:ann@example.com"),
        "Ann's answer stays hers"
    );
    assert_eq!(
        answer(&text, &["nobody@example.com".to_string()], Answer::Yes, NOW).unwrap(),
        None
    );
}

#[test]
fn an_occurrence_answer_marks_only_that_occurrence() {
    let text = fixture("google-series.ics");
    let moved_original = MONDAY_0930 + 2 * 24 * 3_600_000;
    let written = answer_occurrence(&text, &me(), Answer::No, moved_original, NOW, false)
        .unwrap()
        .expect("I am a guest");
    let read = read_resource(&written, "/cal/work/", "/cal/work/standup.ics", "e", &me()).unwrap();
    assert_eq!(
        read.events.len(),
        2,
        "the changed occurrence is answered in place"
    );
    assert_eq!(
        read.events[0].my_answer, None,
        "the series stays unanswered"
    );
    assert_eq!(read.events[1].my_answer, Some(Answer::No));
    let week_later = MONDAY_0930 + 14 * 24 * 3_600_000;
    let written = answer_occurrence(&text, &me(), Answer::Yes, week_later, NOW, false)
        .unwrap()
        .expect("I am a guest");
    assert!(
        written.contains("RECURRENCE-ID;TZID=Europe/Lisbon:20261019T093000"),
        "{written}"
    );
    let read = read_resource(&written, "/cal/work/", "/cal/work/standup.ics", "e", &me()).unwrap();
    let new = read
        .events
        .iter()
        .find(|e| e.original_start == Some(week_later))
        .expect("an occurrence made from the series");
    assert_eq!(
        (new.start, new.end - new.start, new.my_answer),
        (week_later, 15 * 60_000, Some(Answer::Yes))
    );
    assert!(new.rules.is_empty(), "{:?}", new.rules);
    assert_eq!(read.events[0].my_answer, None);
}

#[test]
fn the_sequence_and_the_attachments_are_read() {
    let text = fixture("google-series.ics").replace(
        "SEQUENCE:2\r\n",
        "SEQUENCE:2\r\nATTACH;FMTTYPE=application/pdf;FILENAME=agenda.pdf:https://files.example.com/agenda.pdf\r\n",
    );
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    assert_eq!(read.events[0].sequence, 2);
    let files = read.events[0].attachments.as_ref().expect("read, so Some");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file_url, "https://files.example.com/agenda.pdf");
    assert_eq!(files[0].mime_type, "application/pdf");
    assert_eq!(files[0].title, "agenda.pdf");
    let none = read_resource(&fixture("apple-event.ics"), "/c/", "/c/a.ics", "e", ME).unwrap();
    assert_eq!(none.events[0].attachments, Some(vec![]));
}

#[test]
fn an_edit_leaves_attach_lines_as_the_server_sent_them() {
    let text = fixture("google-series.ics").replace(
        "SEQUENCE:2\r\n",
        "SEQUENCE:2\r\nATTACH;FMTTYPE=application/pdf:https://files.example.com/agenda.pdf\r\n",
    );
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let mut master = read.events[0].clone();
    master.title = "Changed".into();
    let written = write_event(Some(&text), &master, &me(), NOW).unwrap();
    assert!(
        written.contains("ATTACH;FMTTYPE=application/pdf:https://files.example.com/agenda.pdf"),
        "{written}"
    );
}

#[test]
fn telling_nobody_marks_every_attendee_client_scheduled() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let mut master = read.events[0].clone();
    master.title = "Changed".into();
    let quiet = write_event_notifying(Some(&text), &master, &me(), NOW, Notify::Nobody).unwrap();
    assert_eq!(quiet.matches("SCHEDULE-AGENT=CLIENT").count(), 2, "{quiet}");
    let loud = write_event_notifying(Some(&text), &master, &me(), NOW, Notify::Guests).unwrap();
    assert!(!loud.contains("SCHEDULE-AGENT"), "{loud}");
}

/// A quiet change marks the guests `SCHEDULE-AGENT=CLIENT`. A later change
/// that tells them must clear it, or the server tells nobody.
#[test]
fn a_loud_change_after_a_quiet_one_clears_the_mark() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let mut master = read.events[0].clone();
    master.reminders = Some(vec![]);
    let quiet = write_event_notifying(Some(&text), &master, &me(), NOW, Notify::Nobody).unwrap();
    assert!(quiet.contains("SCHEDULE-AGENT=CLIENT"), "{quiet}");
    let again = read_resource(&quiet, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let mut moved = again.events[0].clone();
    moved.start += 3_600_000;
    moved.end += 3_600_000;
    let loud = write_event_notifying(Some(&quiet), &moved, &me(), NOW, Notify::Guests).unwrap();
    assert!(!loud.contains("SCHEDULE-AGENT"), "{loud}");
}

/// A day changed for the first time starts as the series: the guests keep
/// their answers, the organizer stays, and the lines nobody here reads stay.
#[test]
fn a_new_changed_occurrence_keeps_what_the_series_holds() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let master = &read.events[0];
    let original = MONDAY_0930 + 14 * 86_400_000;
    let one = Event {
        original_start: Some(original),
        start: original,
        end: original + 15 * 60_000,
        title: "Standup, long".into(),
        ..master.clone()
    };
    let written = write_event_notifying(Some(&text), &one, &me(), NOW, Notify::Guests).unwrap();
    assert_eq!(
        written
            .matches("ORGANIZER;CN=Ann:mailto:ann@example.com")
            .count(),
        3,
        "{written}"
    );
    assert!(
        !written.contains("ORGANIZER:mailto:me@fastmail.com"),
        "{written}"
    );
    assert_eq!(
        written
            .matches("PARTSTAT=ACCEPTED:mailto:ann@example.com")
            .count(),
        2,
        "{written}"
    );
    assert_eq!(
        written.matches("X-GOOGLE-CONFERENCE").count(),
        2,
        "{written}"
    );
    assert_eq!(written.matches("BEGIN:VALARM").count(), 2, "{written}");
}

/// Moving the series moves its changed days with it, or each would name a
/// time the series no longer makes and show beside a fresh occurrence.
#[test]
fn moving_a_series_moves_the_recurrence_ids_of_its_changed_days() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let mut master = read.events[0].clone();
    master.start += 3_600_000;
    master.end += 3_600_000;
    let written = write_event_notifying(Some(&text), &master, &me(), NOW, Notify::Guests).unwrap();
    assert!(
        written.contains("RECURRENCE-ID;TZID=Europe/Lisbon:20261007T103000"),
        "{written}"
    );
    assert!(
        !written.contains("RECURRENCE-ID;TZID=Europe/Lisbon:20261007T093000"),
        "{written}"
    );
}

#[test]
fn an_answer_for_a_scheduling_server_leaves_the_scheduling_to_it() {
    let text = fixture("google-series.ics");
    let written = answer_scheduled(&text, &me(), Answer::Yes, NOW, true)
        .unwrap()
        .expect("I am a guest");
    assert!(written.contains("PARTSTAT=ACCEPTED"), "{written}");
    assert!(!written.contains("SCHEDULE-AGENT"), "{written}");
}

#[test]
fn an_edit_by_the_organizer_raises_the_sequence() {
    let text = fixture("google-series.ics");
    let ann = vec!["ann@example.com".to_string()];
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &ann).unwrap();
    let mut master = read.events[0].clone();
    master.title = "Standup (short)".into();
    let written = write_event(Some(&text), &master, &ann, NOW).unwrap();
    assert_eq!(written.matches("SEQUENCE:2").count(), 0, "{written}");
    assert_eq!(written.matches("SEQUENCE:3").count(), 2, "{written}");
}

#[test]
fn an_edit_by_a_guest_keeps_the_organizer_sequence() {
    let text = fixture("google-series.ics");
    let read = read_resource(&text, "/c/", "/c/standup.ics", "e", &me()).unwrap();
    let mut master = read.events[0].clone();
    master.title = "Standup (short)".into();
    let written = write_event(Some(&text), &master, &me(), NOW).unwrap();
    assert!(written.contains("SUMMARY:Standup (short)"), "{written}");
    assert_eq!(written.matches("SEQUENCE:2").count(), 1, "{written}");
    assert_eq!(written.matches("SEQUENCE:3").count(), 1, "{written}");
}

#[test]
fn an_answer_keeps_the_organizer_sequence() {
    let text = fixture("google-series.ics");
    let written = answer_scheduled(&text, &me(), Answer::Yes, NOW, true)
        .unwrap()
        .expect("I am a guest");
    assert_eq!(written.matches("SEQUENCE:2").count(), 1, "{written}");
    assert_eq!(written.matches("SEQUENCE:3").count(), 1, "{written}");
    assert!(!written.contains("SEQUENCE:4"), "{written}");
}

#[test]
fn an_edit_to_an_event_without_guests_raises_the_sequence() {
    let text = fixture("apple-event.ics");
    let read = read_resource(&text, "/c/", "/c/a.ics", "e", ME).unwrap();
    let mut event = read.events[0].clone();
    event.title = "Renamed".into();
    let written = write_event(Some(&text), &event, ME, NOW).unwrap();
    let before = read.events[0].sequence;
    let after = read_resource(&written, "/c/", "/c/a.ics", "e", ME)
        .unwrap()
        .events[0]
        .sequence;
    assert_eq!(after, before + 1, "{written}");
}

#[test]
fn an_outlook_exdate_in_a_windows_zone_keeps_the_series_repeating() {
    let text = fixture("windows-zone.ics").replace(
        "SUMMARY:Call\r\n",
        "SUMMARY:Call\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nEXDATE;TZID=\"W. Europe Standard Time\":20261027T140000\r\n",
    );
    let read = read_resource(&text, "/c/", "/c/w.ics", "e", ME).unwrap();
    let event = &read.events[0];
    assert!(
        event.rules[1].starts_with(&format!("EXDATE;TZID={}:", event.zone)),
        "{:?}",
        event.rules
    );
    let week = 7 * 24 * 3_600_000;
    let shown = mailrs_domain::calendar::expand(event, event.start, event.start + 5 * week);
    assert_eq!(shown.len(), 3, "four weeks less the one skipped: {shown:?}");
}

/// One event with `extra` lines in its VEVENT, as a server would send it.
fn with_lines(extra: &str) -> String {
    [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "PRODID:-//Test//EN",
        "BEGIN:VEVENT",
        "UID:t1@example.com",
        "DTSTAMP:20261001T080000Z",
        "DTSTART:20261005T090000Z",
        "DTEND:20261005T093000Z",
        "SUMMARY:Review",
        extra,
        "END:VEVENT",
        "END:VCALENDAR",
        "",
    ]
    .join("\r\n")
}

#[test]
fn a_teams_line_reads_as_the_call_link() {
    let text = with_lines(
        "X-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.microsoft.com/l/meetup-join/19%3ameeting",
    );
    let read = read_resource(&text, "/cal/work/", "/cal/work/t.ics", "\"1\"", &me()).unwrap();
    assert_eq!(
        read.events[0].conference.as_deref(),
        Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting")
    );
}

#[test]
fn conference_wins_over_the_teams_line() {
    let text = with_lines(
        "CONFERENCE;VALUE=URI;FEATURE=VIDEO:https://meet.example.org/room\r\n\
         X-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.microsoft.com/l/meetup-join/19%3ameeting",
    );
    let read = read_resource(&text, "/cal/work/", "/cal/work/t.ics", "\"1\"", &me()).unwrap();
    assert_eq!(
        read.events[0].conference.as_deref(),
        Some("https://meet.example.org/room")
    );
}

fn feed(name: &str) -> mailrs_dav::ical::Feed {
    mailrs_dav::ical::read_feed(&fixture(name), "cal").unwrap()
}

#[test]
fn a_google_holiday_feed_reads_as_all_day_events_under_ids_without_underscores() {
    let feed = feed("google-us-holidays.ics");
    assert_eq!(feed.name.as_deref(), Some("Holidays in United States"));
    assert_eq!(feed.events.len(), 24);
    assert!(feed.events.iter().all(|e| e.all_day));
    assert!(feed.events.iter().all(|e| !e.id.contains('_')));
    assert!(feed.series.is_empty());
    assert_eq!(feed.events[0].title, "Martin Luther King Jr. Day");
}

#[test]
fn a_team_feed_keeps_its_series_exception_exdate_zone_and_refresh() {
    let feed = feed("team-feed.ics");
    assert_eq!(feed.name.as_deref(), Some("Team schedule"));
    assert_eq!(feed.zone.as_deref(), Some("Europe/Lisbon"));
    assert_eq!(feed.refresh, Some(12 * 3600));
    assert_eq!(feed.series, ["standup-1@example.test"]);
    let master = feed
        .events
        .iter()
        .find(|e| e.id == "standup-1@example.test")
        .unwrap();
    assert!(master.rules.iter().any(|r| r.starts_with("RRULE")));
    assert!(master.rules.iter().any(|r| r.starts_with("EXDATE")));
    assert_eq!(master.zone, "Europe/Lisbon");
    let changed: Vec<_> = feed.events.iter().filter(|e| e.series.is_some()).collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].title, "Stand-up (late)");
    assert!(
        feed.events
            .iter()
            .any(|e| e.all_day && e.title == "Offsite")
    );
}

#[test]
fn a_published_ttl_counts_when_no_refresh_interval_is_given() {
    let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-PUBLISHED-TTL:PT24H\r\nEND:VCALENDAR\r\n";
    assert_eq!(
        mailrs_dav::ical::read_feed(text, "c").unwrap().refresh,
        Some(86_400)
    );
}

#[test]
fn a_refresh_interval_too_big_to_count_is_no_interval() {
    let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nREFRESH-INTERVAL;VALUE=DURATION:P9999999999999999D\r\nEND:VCALENDAR\r\n";
    assert_eq!(
        mailrs_dav::ical::read_feed(text, "c").unwrap().refresh,
        None
    );
}

#[test]
fn a_google_feed_in_portuguese_keeps_its_name_and_accents() {
    let feed = feed("google-pt-holidays.ics");
    assert_eq!(feed.name.as_deref(), Some("Feriados em Portugal"));
    assert_eq!(feed.events.len(), 12);
    assert!(feed.events.iter().all(|e| e.all_day && !e.id.contains('_')));
}
