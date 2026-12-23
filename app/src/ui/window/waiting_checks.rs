//! Checks on a message that waits in Send Later while a real composer opens
//! it, over the throwaway demo store. Run from `checks::run`.

use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use mailrs_client::settings::{Change, UndoSend};
use mailrs_domain::Target;
use mailrs_store::outbox::{self, Queued};
use mailrs_sync::{Posted, now_millis};

use super::checks::wait_for;
use super::{MainWindow, Reveal};
use crate::app::App;
use crate::ui::composer::{Composer, fixes};

const HOUR: i64 = 3_600_000;

pub(super) async fn run(app: &Rc<App>, win: &Rc<MainWindow>) {
    half_written_words_do_not_go_at_the_hour(app, win).await;
    another_sender_takes_the_message_out_of_send_later(app, win).await;
    after_an_undo_the_title_promises_no_hour(app, win).await;
    a_draft_with_a_window_open_gets_no_second_one(app, win).await;
    a_draft_saved_from_another_account_leaves_send_later(app, win).await;
    a_message_in_the_outbox_opens_from_drafts(app, win).await;
    a_message_the_store_could_not_try_waits(app, win).await;
    // Last, since it sends whatever waits, and the demo's Gmail then gives
    // the next draft the id of one that went.
    a_message_that_would_not_open_still_goes(app, win).await;
}

fn raw(subject: &str, rest: &str) -> String {
    let id = subject.to_lowercase().replace(' ', "-");
    format!(
        "From: dana@example.com\r\nTo: ana@example.com\r\nSubject: {subject}\r\n\
         Message-ID: <{id}@example.com>\r\n{rest}"
    )
}

/// Shows the conversation `thread` of the demo's first account once the
/// store holds its draft.
async fn show(win: &Rc<MainWindow>, thread: String) {
    for _ in 0..100 {
        let key = thread.clone();
        let held = win
            .core
            .read(move |c| mailrs_store::messages::thread_messages(c, 1, &key))
            .await;
        if held.is_ok_and(|messages| !messages.is_empty()) {
            break;
        }
        win.core.poke(1);
        gtk::glib::timeout_future(Duration::from_millis(100)).await;
    }
    win.reveal(1, thread.clone(), Reveal::Read);
    let target = Target::thread(1, thread);
    let read = || {
        win.conversation.is_showing(&target)
            && win
                .conversation
                .find(|open| (!open.messages.is_empty()).then_some(()))
                .is_some()
    };
    assert!(wait_for(read).await, "the draft is on screen");
}

/// Schedules `raw` for `hour` and shows its draft.
async fn scheduled(win: &Rc<MainWindow>, raw: String, hour: i64) -> Queued {
    let item = Queued {
        account_id: 1,
        recipients: "ana@example.com".into(),
        send_at: hour,
        raw: Some(raw.clone().into_bytes()),
        ..Queued::default()
    };
    let outbox = win.core.outbox();
    let posted = win.core.call(async move { outbox.schedule(item).await });
    let Ok(Posted::Waiting(id)) = posted.await else {
        panic!("it waits");
    };
    let row = row(win, id).await.expect("the row");
    // The demo's Gmail answers with a message built from the list row; the
    // real one answers with these bytes.
    if let (Some(gmail), Some(id)) = (win.core.demo_gmail(1), row.message_id.clone()) {
        gmail.with(|s| s.raws.insert(id, raw.into_bytes()));
    }
    show(win, row.thread_id.clone().expect("Gmail holds a draft")).await;
    row
}

async fn row(win: &Rc<MainWindow>, id: i64) -> Option<Queued> {
    let found = win.core.read(move |c| outbox::find(c, id)).await;
    found.expect("the store answers")
}

/// Edit Draft on what is on screen, and the composer it opens.
async fn opened(app: &Rc<App>, win: &Rc<MainWindow>) -> Rc<Composer> {
    let before = app.open_composers().len();
    win.edit_draft_from(&win.conversation);
    assert!(
        wait_for(|| app.open_composers().len() > before).await,
        "the composer opens"
    );
    app.open_composers().pop().expect("a composer")
}

async fn half_written_words_do_not_go_at_the_hour(app: &Rc<App>, win: &Rc<MainWindow>) {
    let words = raw("The offer", "\r\nThe finished words.\r\n");
    let waiting = scheduled(win, words, now_millis() + HOUR).await;
    let c = opened(app, win).await;
    fixes::write(&c, "The fini and then I was called aw");
    fixes::autosave_now(&c);
    assert!(wait_for(|| !c.is_busy()).await);
    let after = row(win, waiting.id).await.expect("still in Send Later");
    assert_eq!(
        after.message_id, waiting.message_id,
        "the draft was saved over"
    );
    assert!(c.would_ask(), "closing asks about the new words");

    // Saved by hand, they are what goes, and what Edit in the Outbox opens
    // should they not go.
    fixes::save(&c);
    assert!(wait_for(|| !c.is_busy()).await);
    let saved = row(win, waiting.id).await.expect("still in Send Later");
    assert_ne!(saved.message_id, waiting.message_id);
    assert!(saved.composer.contains("called aw"), "{}", saved.composer);
    c.window().destroy();
}

async fn a_draft_saved_from_another_account_leaves_send_later(app: &Rc<App>, win: &Rc<MainWindow>) {
    let words = raw("Two senders", "\r\nThe old words.\r\n");
    let waiting = scheduled(win, words, now_millis() + HOUR).await;
    let c = opened(app, win).await;
    fixes::pick_other_account(&c, 1);
    fixes::write(&c, "The new words.");
    fixes::save(&c);
    assert!(wait_for(|| !c.is_busy()).await);
    let left = row(win, waiting.id).await;
    assert_eq!(left, None, "the first account sends the old words");
    assert_eq!(fixes::subtitle(&c), "", "the title still names the hour");
    c.window().destroy();
}

/// Send met no network, so the message waits in the Outbox, and Drafts lists
/// what it had saved of itself by then.
async fn a_message_in_the_outbox_opens_from_drafts(app: &Rc<App>, win: &Rc<MainWindow>) {
    let delay = app.settings().undo_send;
    app.change_settings(Change::UndoSend(UndoSend::Off));
    let gmail = win.core.demo_gmail(1).expect("a demo Gmail");
    let mut draft = app.blank_draft(1);
    draft.to = mailrs_client::compose::parse_recipients("ana@example.com");
    draft.subject = "No network".into();
    let c = app
        .open_composer(draft, crate::app::Signature::AsWritten)
        .expect("a composer");
    fixes::write(&c, "The first words.");
    fixes::autosave_now(&c);
    assert!(wait_for(|| !c.is_busy()).await);
    let saved = fixes::saved_as(&c, 1).expect("it saved itself");
    gmail.fail_call(
        "users.messages.send",
        0,
        mailrs_gmail::GmailError::Network("no route to host".into()),
    );
    fixes::write(&c, "The first words. And the rest.");
    fixes::send(&c);
    drop(c);
    let mut waiting = None;
    for _ in 0..100 {
        let rows = win.core.read(outbox::list).await.expect("the store");
        waiting = rows
            .into_iter()
            .find(|row| row.subject == "No network" && row.problem.is_some());
        if waiting.is_some() {
            break;
        }
        gtk::glib::timeout_future(Duration::from_millis(50)).await;
    }
    let waiting = waiting.expect("it is in the Outbox").id;
    app.change_settings(Change::UndoSend(delay));
    let thread = gmail.with(|s| s.messages[&s.draft_messages[&saved]].thread_id.clone());
    show(win, thread).await;

    // It opens as it would go, and closing it changes nothing.
    let c = opened(app, win).await;
    assert_eq!(fixes::subtitle(&c), "", "it has a next try, not an hour");
    assert!(
        fixes::words(&c).contains("the rest"),
        "an older save opened"
    );
    assert!(!c.would_ask());
    c.window().close();
    let closed = Rc::downgrade(&c);
    drop(c);
    assert!(wait_for(|| closed.upgrade().is_none()).await);
    assert!(row(win, waiting).await.is_some(), "it left the Outbox");

    // Saved, it is a draft like any other, which saves itself.
    let c = opened(app, win).await;
    fixes::write(&c, "The first words. Wait, I am not su");
    fixes::save(&c);
    assert!(wait_for(|| !c.is_busy()).await);
    let left = row(win, waiting).await;
    assert_eq!(left, None, "the next try sends half a sentence");
    fixes::write(&c, "The first words. Wait, I am not sure.");
    fixes::autosave_now(&c);
    assert!(c.is_busy(), "it no longer saves itself");
    assert!(wait_for(|| !c.is_busy()).await);
    c.window().destroy();
}

/// A disk that is full just then: the row stays for the next pass, so the
/// message does not open again as one that was not sent.
async fn a_message_the_store_could_not_try_waits(app: &Rc<App>, win: &Rc<MainWindow>) {
    let delay = app.settings().undo_send;
    app.change_settings(Change::UndoSend(UndoSend::Off));
    let refuse = "CREATE TRIGGER full BEFORE INSERT ON outbox_claims \
        BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;";
    let written = win.core.write(move |c| Ok(c.execute_batch(refuse)?)).await;
    written.expect("the store takes the trigger");
    let mut draft = app.blank_draft(1);
    draft.to = mailrs_client::compose::parse_recipients("ana@example.com");
    draft.subject = "A full disk".into();
    draft.markdown = "Please go.".into();
    let c = app
        .open_composer(draft, crate::app::Signature::AsWritten)
        .expect("a composer");
    let open = app.open_composers().len();
    fixes::send(&c);
    drop(c);
    assert!(wait_for(|| app.open_composers().len() < open).await);
    gtk::glib::timeout_future(Duration::from_millis(1_000)).await;
    let again = app.open_composers().len() >= open;
    let written = win
        .core
        .write(|c| Ok(c.execute_batch("DROP TRIGGER full")?))
        .await;
    written.expect("the trigger goes");
    app.change_settings(Change::UndoSend(delay));
    assert!(!again, "it opened again, and the next pass sends it too");
    let rows = win
        .core
        .read(outbox::list)
        .await
        .expect("the store answers");
    assert!(rows.iter().any(|row| row.subject == "A full disk"));
}

/// Its bytes are not at hand and the server does not answer: a toast, and
/// no composer. Its hour comes with the network back.
async fn a_message_that_would_not_open_still_goes(app: &Rc<App>, win: &Rc<MainWindow>) {
    let hour = now_millis() + HOUR;
    let mut large = raw("The plans", "\r\n");
    // Over what the app keeps of raw mail in memory.
    large.extend(std::iter::repeat_n("The plans.\r\n", (17 << 20) / 12));
    let waiting = scheduled(win, large, hour).await;
    let before = app.open_composers().len();
    let gmail = win.core.demo_gmail(1).expect("a demo Gmail");
    gmail.fail_call(
        "users.messages.get",
        0,
        mailrs_gmail::GmailError::Network("the line went away".into()),
    );
    win.edit_draft_from(&win.conversation);
    gtk::glib::timeout_future(Duration::from_millis(1_500)).await;
    assert_eq!(app.open_composers().len(), before, "nothing opened");
    let outbox = win.core.outbox();
    let pass = win
        .core
        .call(async move { outbox.send_due(hour + 1).await });
    let sent = pass.await.expect("the pass runs").sent;
    assert!(
        sent.iter().any(|m| m.id == waiting.id),
        "it goes at its hour"
    );
}

async fn another_sender_takes_the_message_out_of_send_later(app: &Rc<App>, win: &Rc<MainWindow>) {
    let words = raw("One answer", "\r\nThe one answer.\r\n");
    let waiting = scheduled(win, words, now_millis() + HOUR).await;
    let c = opened(app, win).await;
    let open = app.open_composers().len();
    fixes::pick_other_account(&c, 1);
    fixes::send(&c);
    drop(c);
    assert!(
        wait_for(|| app.open_composers().len() < open).await,
        "the message is on its way"
    );
    for _ in 0..100 {
        // The message that goes may have the number of the row that went.
        let left = row(win, waiting.id).await;
        if left.is_none_or(|row| row.draft_id != waiting.draft_id) {
            return;
        }
        gtk::glib::timeout_future(Duration::from_millis(50)).await;
    }
    panic!("the first account still sends it at its hour");
}

async fn after_an_undo_the_title_promises_no_hour(app: &Rc<App>, win: &Rc<MainWindow>) {
    let words = raw("The invoice", "\r\nThe invoice.\r\n");
    scheduled(win, words, now_millis() + HOUR).await;
    let c = opened(app, win).await;
    assert!(!fixes::subtitle(&c).is_empty(), "the title names the hour");
    let before = app.open_composers().len();
    fixes::send(&c);
    drop(c);
    assert!(wait_for(|| app.open_composers().len() < before).await);
    gtk::glib::timeout_future(Duration::from_millis(500)).await;
    win.call_back_send();
    assert!(
        wait_for(|| app.open_composers().len() == before).await,
        "Undo opens the message again"
    );
    let c = app.open_composers().pop().expect("a composer");
    assert_eq!(fixes::subtitle(&c), "", "it is in no queue");
    c.window().destroy();
}

/// A message that saved itself shows in Drafts while its window is open.
async fn a_draft_with_a_window_open_gets_no_second_one(app: &Rc<App>, win: &Rc<MainWindow>) {
    let mut draft = app.blank_draft(1);
    draft.to = mailrs_client::compose::parse_recipients("ana@example.com");
    draft.subject = "Two windows".into();
    let c = app
        .open_composer(draft, crate::app::Signature::AsWritten)
        .expect("a composer");
    fixes::write(&c, "The first words.");
    fixes::autosave_now(&c);
    assert!(wait_for(|| !c.is_busy()).await);
    let saved = fixes::saved_as(&c, 1).expect("it saved itself");
    let gmail = win.core.demo_gmail(1).expect("a demo Gmail");
    let thread = gmail.with(|s| s.messages[&s.draft_messages[&saved]].thread_id.clone());
    show(win, thread).await;
    let before = app.open_composers().len();
    win.edit_draft_from(&win.conversation);
    gtk::glib::timeout_future(Duration::from_millis(1_000)).await;
    assert_eq!(app.open_composers().len(), before);
    c.window().destroy();
}
