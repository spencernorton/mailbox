//! Which kinds of entry each provider's calendar can store: out of office
//! and focus time, and the decline choice that goes with them. The window
//! offers a type only where a save can keep it.

use std::sync::Arc;

use mailrs_dav::Kind;
use mailrs_dav::fake::FakeDav;

use crate::fake::{FakeGmail, FakeGraph, FakeImap, FakeSmtp};
use crate::services::CalDav;
use crate::{AccountServices, AnyCalendar, CalendarService, ImapSettings, Offers};

fn google(address: &str) -> Offers {
    let fake = Arc::new(FakeGmail::new());
    fake.with(|s| s.email = address.into());
    AccountServices::google(fake).offers()
}

#[test]
fn a_workspace_account_stores_out_of_office_and_focus_time_with_their_declines() {
    let offers = google("dana@fernwood.example");
    assert!(offers.out_of_office && offers.focus_time && offers.declines);
}

#[test]
fn a_personal_google_account_stores_only_events() {
    for address in [
        "dana@gmail.com",
        "Dana.Reyes@GMAIL.com",
        "old@googlemail.com",
    ] {
        let offers = google(address);
        assert!(
            !offers.out_of_office && !offers.focus_time && !offers.declines,
            "{address}"
        );
    }
}

#[test]
fn a_domain_that_only_ends_like_gmail_is_workspace() {
    assert!(google("dana@notgmail.com").focus_time);
}

#[test]
fn a_microsoft_account_stores_out_of_office_without_focus_time_or_declines() {
    let offers = AccountServices::fake_microsoft(Arc::new(FakeGraph::new())).offers();
    assert!(offers.out_of_office);
    assert!(
        !offers.focus_time,
        "Outlook has no focus time entry to write"
    );
    assert!(
        !offers.declines,
        "showAs keeps no decline choice or message"
    );
}

fn imap_settings(address: &str) -> ImapSettings {
    ImapSettings {
        address: address.into(),
        provider_name: "Fernwood".into(),
        files_sent_mail: true,
        window_days: crate::DEFAULT_WINDOW_DAYS,
        all_folders: false,
    }
}

#[test]
fn a_caldav_account_stores_only_events_whatever_its_address() {
    let (imap, smtp) = (Arc::new(FakeImap::new()), Arc::new(FakeSmtp::new()));
    // An address on its own domain made the old check offer focus time.
    let settings = imap_settings("dana@fernwood.example");
    let services = AccountServices::imap(imap, smtp, settings);
    let mail = services.mail.clone();
    let dav = Arc::new(crate::AnyDav::from(Arc::new(FakeDav::new())));
    let offers = services
        .with_calendar(AnyCalendar::Dav(CalDav::new(dav, mail, vec![])))
        .offers();
    assert!(offers.calendar);
    assert!(!offers.out_of_office && !offers.focus_time && !offers.declines);
}

#[test]
fn only_google_subscribes_to_calendars_by_address_or_adds_holidays() {
    assert!(google("dana@gmail.com").subscriptions);
    let outlook = AccountServices::fake_microsoft(Arc::new(FakeGraph::new())).offers();
    assert!(
        outlook.calendar_list,
        "Outlook makes, renames and deletes calendars"
    );
    assert!(
        !outlook.subscriptions,
        "Graph has no call to subscribe or unsubscribe"
    );
}

#[test]
fn an_account_with_no_calendar_stores_no_types() {
    let offers =
        AccountServices::fake_imap(Arc::new(FakeImap::new()), Arc::new(FakeSmtp::new())).offers();
    assert!(!offers.out_of_office && !offers.focus_time && !offers.declines);
}

/// The call a calendar's own server makes with an event comes with the
/// calendar: Teams on Microsoft 365, and none on Outlook.com, whose list
/// names no Teams, or on CalDAV. Google's list names Meet
/// (`gmail/tests/calendar.rs`).
#[tokio::test]
async fn only_a_calendar_whose_server_makes_calls_offers_one() {
    async fn calls(services: AccountServices) -> Vec<(bool, bool)> {
        let list = services.calendar.unwrap().calendars().await.unwrap();
        list.iter()
            .map(|c| (c.supports_meet, c.supports_teams))
            .collect()
    }
    let microsoft = |provider: &str| {
        let fake = Arc::new(FakeGraph::new());
        fake.with(|s| s.calendars[0].allowed_online_meeting_providers = vec![provider.into()]);
        AccountServices::fake_microsoft(fake)
    };
    assert_eq!(calls(microsoft("teamsForBusiness")).await, [(false, true)]);
    assert_eq!(calls(microsoft("skypeForConsumer")).await, [(false, false)]);
    let (imap, smtp) = (Arc::new(FakeImap::new()), Arc::new(FakeSmtp::new()));
    let services = AccountServices::imap(imap, smtp, imap_settings("dana@fernwood.example"));
    let mail = services.mail.clone();
    let dav = Arc::new(FakeDav::new());
    dav.add_collection("/cal/work/", Kind::Calendar, "Work", None);
    let dav = Arc::new(crate::AnyDav::from(dav));
    let caldav = services.with_calendar(AnyCalendar::Dav(CalDav::new(dav, mail, vec![])));
    assert_eq!(calls(caldav).await, [(false, false)]);
}
