//! A message from the composer to the server, where a fault on the way
//! could lose it, send it twice or send words the person did not mean.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use mailrs_domain::{AccountId, Target};
use mailrs_gmail::GmailError;
use mailrs_imap::ImapError;
use mailrs_store::Db;
use mailrs_store::outbox::{self, Queued};

use super::{Connected, Harness, harness, imap_harness};
use crate::{AccountSync, Outbox, Posted, now_millis};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn over(sync: &Arc<AccountSync>, account: AccountId, db: &Db) -> Outbox<Connected> {
    let connected = HashMap::from([(account, Arc::clone(sync))]);
    Outbox::new(Arc::new(Connected(connected)), db.clone())
}

/// A message as the app builds it, with a `Message-ID` of its own.
fn message(account_id: AccountId, words: &str) -> Queued {
    let id = words.replace(' ', "-");
    Queued {
        account_id,
        subject: "Monday".into(),
        recipients: "ann@example.com".into(),
        send_at: now_millis(),
        raw: Some(
            format!(
                "From: me@example.com\r\nTo: ann@example.com\r\n\
                 Message-ID: <{id}@example.com>\r\nSubject: Monday\r\n\r\n{words}"
            )
            .into_bytes(),
        ),
        ..Queued::default()
    }
}

fn at(mut message: Queued, send_at: i64) -> Queued {
    message.send_at = send_at;
    message
}

fn waits(posted: Posted) -> i64 {
    match posted {
        Posted::Waiting(id) => id,
        other => panic!("it waits: {other:?}"),
    }
}

async fn rows(db: &Db) -> Vec<Queued> {
    db.read(outbox::list).await.unwrap()
}

/// A Send Later message whose hour met an expired sign-in: the Outbox gave
/// up on it, and its draft is still in Drafts.
async fn given_up(h: &Harness, outbox: &Outbox<Connected>) -> Queued {
    let hour = now_millis() + 60_000;
    let later = at(message(h.account_id, "first words"), hour);
    waits(outbox.schedule(later).await.unwrap());
    h.fake.fail_next(GmailError::NeedsReauth);
    let drained = outbox.send_due(hour + 1).await.unwrap();
    assert_eq!(drained.stuck.len(), 1);
    rows(&h.db).await.remove(0)
}

/// The composer saves a message to Drafts by itself, so nearly every message
/// that goes to Send Later has a draft.
#[tokio::test]
async fn send_later_takes_a_message_that_was_saved_first() {
    let h = harness().await;
    let i = imap_harness().await;
    i.bootstrap().await;
    for (sync, account, db) in [
        (&h.sync, h.account_id, &h.db),
        (&i.sync, i.account_id, &i.db),
    ] {
        let outbox = over(sync, account, db);
        let half = message(account, "the fin").raw.unwrap();
        let saved = sync.save_draft(half, None, None).await.unwrap();
        let mut later = at(message(account, "the finished words"), now_millis() + DAY);
        later.draft_id = Some(saved.draft_id);
        let id = waits(outbox.schedule(later).await.unwrap());

        // The person opens it and picks another time.
        let row = outbox.find(id).await.unwrap().unwrap();
        outbox.reopen_held(id).await.unwrap();
        let mut again = at(message(account, "the last words"), now_millis() + 2 * DAY);
        again.draft_id = row.draft_id;
        waits(outbox.schedule(again).await.unwrap());
        assert_eq!(rows(db).await.len(), 1, "one message, at its new time");
    }
}

/// Fifty tries at a message refused for good say nothing about the one the
/// person writes over it.
#[tokio::test]
async fn a_message_sent_over_one_the_outbox_gave_up_on_gets_its_own_tries() {
    let h = harness().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let row = given_up(&h, &outbox).await;
    let mut again = message(h.account_id, "final words");
    again.draft_id = row.draft_id;
    h.fake.fail_next(GmailError::Network("offline".into()));
    waits(outbox.post(again).await.unwrap());
    let sent = outbox.send_due(now_millis() + DAY).await.unwrap().sent;
    assert_eq!(sent.len(), 1);
}

#[tokio::test]
async fn canceling_one_waiting_reply_leaves_the_others_of_its_conversation() {
    let h = harness().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let reply = |words: &str, send_at| {
        let mut reply = at(message(h.account_id, words), send_at);
        reply.thread_id = Some("t1".into());
        reply
    };
    let now = now_millis();
    let monday = waits(outbox.schedule(reply("monday", now + DAY)).await.unwrap());
    let friday = waits(
        outbox
            .schedule(reply("friday", now + 5 * DAY))
            .await
            .unwrap(),
    );
    let sending = outbox.keep_for_undo(reply("just now", now + 10_000)).await;
    let sending = sending.unwrap().stored().unwrap();

    let row = outbox.find(monday).await.unwrap().unwrap();
    let named = Target {
        account_id: h.account_id,
        thread_id: row.thread_id.unwrap(),
        message_id: row.message_id,
    };
    let canceled = outbox.cancel_scheduled(&[named]).await.unwrap();
    assert_eq!(canceled.in_drafts, 1);
    let mut left: Vec<i64> = rows(&h.db).await.iter().map(|row| row.id).collect();
    left.sort_unstable();
    assert_eq!(left, [friday, sending]);
}

/// A quit gives a send fifteen seconds. Where the app files sent mail
/// itself, the server can have the message long before the copy is filed.
#[tokio::test]
async fn a_quit_while_the_copy_goes_to_sent_does_not_send_it_again() {
    let h = imap_harness().await;
    h.bootstrap().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let kept = outbox.keep_for_undo(message(h.account_id, "once please"));
    let id = kept.await.unwrap().stored().unwrap();
    h.imap
        .fail_on("append Sent", ImapError::Network("slow".into()));
    let hold = h.imap.hold_next_search();
    let quitting = tokio::time::timeout(Duration::from_millis(500), outbox.send_one(id)).await;
    assert!(quitting.is_err(), "the quit gave up waiting");
    drop(hold);
    assert_eq!(h.smtp.sent().len(), 1);

    super::outbox::lapse_claim(&h.db, id).await;
    let next_start = over(&h.sync, h.account_id, &h.db);
    next_start.send_due(now_millis() + 1).await.unwrap();
    assert_eq!(h.smtp.sent().len(), 1);
}

/// The number of a row that is gone goes to the next message, so whatever is
/// left of the last send must not name it.
#[tokio::test]
async fn a_message_sent_while_the_last_ones_copy_is_filed_goes_too() {
    let h = imap_harness().await;
    h.bootstrap().await;
    let outbox = Arc::new(over(&h.sync, h.account_id, &h.db));
    let keep = |words: &'static str| {
        let kept = outbox.keep_for_undo(message(h.account_id, words));
        async move { kept.await.unwrap().stored().unwrap() }
    };
    let first = keep("with a large file").await;
    h.imap
        .fail_on("append Sent", ImapError::Network("slow".into()));
    let hold = h.imap.hold_next_search();
    let sending = {
        let outbox = Arc::clone(&outbox);
        tokio::spawn(async move { outbox.send_one(first).await })
    };
    for _ in 0..500 {
        if outbox.find(first).await.unwrap().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.smtp.sent().len(), 1);

    let second = keep("do not lose me").await;
    let third = keep("never mind").await;
    assert!(outbox.undo(third).await.unwrap(), "nothing is sending it");
    hold.release();
    assert!(matches!(sending.await.unwrap(), Ok(Posted::Sent(_))));
    let sent = outbox.send_one(second).await;
    assert!(matches!(sent, Ok(Posted::Sent(_))), "{sent:?}");
    assert_eq!(h.smtp.sent().len(), 2);
}

/// The line drops after the last byte. This server files no sent mail, so
/// nothing can tell whether the message went, and no try goes by itself.
#[tokio::test]
async fn a_message_whose_answer_was_lost_waits_for_the_person() {
    let h = imap_harness().await;
    h.bootstrap().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let lost = || ImapError::Unconfirmed("the line dropped".into());
    h.smtp.fail_next(lost());
    let posted = outbox.post(message(h.account_id, "once please")).await;
    let Posted::Unsure(id, said) = posted.unwrap() else {
        panic!("the person decides");
    };
    outbox.try_now().await.unwrap();
    let pass = outbox.send_due(now_millis() + 30 * DAY).await.unwrap();
    assert!(pass.sent.is_empty());
    assert_eq!(h.smtp.sent().len(), 1);
    let row = outbox.find(id).await.unwrap().unwrap();
    assert_eq!(row.problem, Some(said), "the Outbox says why it waits");

    // At its hour it goes the same way, and the person hears of it.
    let hour = now_millis() + 60_000;
    let later = at(message(h.account_id, "on monday"), hour);
    waits(outbox.schedule(later).await.unwrap());
    h.smtp.fail_next(lost());
    let drained = outbox.send_due(hour + 1).await.unwrap();
    assert_eq!(drained.stuck.len(), 1);
    outbox.send_due(hour + DAY).await.unwrap();
    assert_eq!(h.smtp.sent().len(), 2);

    // Send Now is the person's word for it.
    assert!(matches!(outbox.send_one(id).await, Ok(Posted::Sent(_))));
}

/// The line dropped after Gmail took it, so it waits in the Outbox.
#[tokio::test]
async fn edit_and_delete_find_a_message_that_went_out_after_all() {
    let h = harness().await;
    h.fake.keep_sent_copies(h.account_id);
    let outbox = over(&h.sync, h.account_id, &h.db);
    for words in ["to edit", "to delete"] {
        let mut item = message(h.account_id, words);
        let saved = h.sync.save_draft(item.raw.clone().unwrap(), None, None);
        item.draft_id = Some(saved.await.unwrap().draft_id);
        h.fake
            .with(|s| s.lost.push_back(GmailError::Network("reset".into())));
        let id = waits(outbox.post(item).await.unwrap());
        let taken = match words {
            "to edit" => outbox.take_for_edit(id).await,
            _ => outbox.drop_one(id).await,
        };
        assert!(taken.is_err(), "{words}: it is in Sent");
        assert_eq!(outbox.find(id).await.unwrap(), None);
        let left = h.fake.with(|s| s.drafts.len());
        assert_eq!(left, 0, "{words}: it still shows in Drafts");
    }
}

/// Its hour comes while it is open. The person is not done, saves it as a
/// draft and closes the window.
#[tokio::test]
async fn a_message_saved_after_its_hour_stays_a_draft() {
    let h = harness().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let hour = now_millis() + 50;
    let later = at(message(h.account_id, "the first version"), hour);
    let id = waits(outbox.schedule(later).await.unwrap());
    let draft = outbox.find(id).await.unwrap().unwrap().draft_id;
    outbox.reopen_held(id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;

    let half = b"Subject: Monday\r\n\r\nDear Ann, I am not su".to_vec();
    let saved = h.sync.save_draft(half, None, draft.clone()).await.unwrap();
    let left = outbox.draft_saved(h.account_id, draft, saved, false).await;
    assert!(left.unwrap(), "it left Send Later");
    outbox.close_composer(id);
    outbox.send_due(hour + DAY).await.unwrap();
    assert!(h.fake.with(|s| s.sent.is_empty()));
}

/// A message in the Outbox is due for its next try, which is no hour the
/// person chose: a save of its draft gives the next try the new words.
#[tokio::test]
async fn a_failed_message_takes_the_words_saved_over_its_draft() {
    let h = harness().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let row = given_up(&h, &outbox).await;
    let new = b"Subject: Monday\r\n\r\nthe corrected words".to_vec();
    let draft = row.draft_id.clone();
    let saved = h.sync.save_draft(new, None, draft.clone()).await.unwrap();
    let message_id = saved.message_id.clone();
    let left = outbox.draft_saved(h.account_id, draft, saved, false).await;
    assert!(!left.unwrap());
    let now = outbox.find(row.id).await.unwrap().unwrap();
    assert_eq!(now.message_id, Some(message_id));
}

/// Its first try met no network. The person opens it from Drafts, where it
/// shows as well, and saves half a sentence: its next try sends neither
/// that nor, for a signed message, the words from before.
#[tokio::test]
async fn a_failed_message_saved_from_an_open_window_stays_a_draft() {
    for protected in [false, true] {
        let h = harness().await;
        let outbox = over(&h.sync, h.account_id, &h.db);
        let hour = now_millis() + 60_000;
        let later = at(message(h.account_id, "first words"), hour);
        let id = waits(outbox.schedule(later).await.unwrap());
        h.fake.fail_next(GmailError::Network("no route".into()));
        outbox.send_due(hour + 1).await.unwrap();
        let draft = outbox.find(id).await.unwrap().unwrap().draft_id;
        outbox.reopen_held(id).await.unwrap();

        let half = b"Subject: Monday\r\n\r\nDear Ann, I am not su".to_vec();
        let saved = h.sync.save_draft(half, None, draft.clone()).await.unwrap();
        let left = outbox.draft_saved(h.account_id, draft, saved, protected);
        assert!(left.await.unwrap(), "it left the Outbox");
        outbox.close_composer(id);
        outbox.send_due(hour + DAY).await.unwrap();
        assert!(h.fake.with(|s| s.sent.is_empty()), "signed: {protected}");
    }
}

/// From names another account now, so the message goes from there. The
/// window may be gone by the time the outbox hears of it.
#[tokio::test]
async fn another_sender_takes_a_failed_message_out_but_not_one_just_sent() {
    let h = harness().await;
    let outbox = over(&h.sync, h.account_id, &h.db);
    let draft = given_up(&h, &outbox).await.draft_id.unwrap();
    assert!(outbox.unschedule(h.account_id, draft).await.unwrap());
    assert!(rows(&h.db).await.is_empty());

    let mut sent = message(h.account_id, "on its way");
    sent.draft_id = Some("d1".into());
    outbox.keep_for_undo(sent).await.unwrap();
    let taken = outbox.unschedule(h.account_id, "d1".into()).await;
    assert!(!taken.unwrap(), "a late save took back what was sent");
    let id = rows(&h.db).await[0].id;
    let opened = outbox.reopen_held(id).await;
    assert!(opened.is_err(), "it opens while it is about to go");
}

/// The server takes its time over a message. Edit Draft does not open it
/// meanwhile, and a quit waits for it and for its copy in Sent.
#[tokio::test]
async fn a_message_on_its_way_stays_shut_and_holds_up_a_quit() {
    let h = imap_harness().await;
    h.bootstrap().await;
    let outbox = Arc::new(over(&h.sync, h.account_id, &h.db));
    let mut answer = h.smtp.hold();
    let sending = {
        let (outbox, item) = (Arc::clone(&outbox), message(h.account_id, "once please"));
        tokio::spawn(async move { outbox.post(item).await })
    };
    answer.entered().await;
    let id = rows(&h.db).await[0].id;
    assert!(outbox.reopen_held(id).await.is_err());

    let mut quitting = std::pin::pin!(outbox.send_all_now(now_millis()));
    let left = tokio::time::timeout(Duration::from_millis(200), &mut quitting).await;
    assert!(left.is_err(), "the app left with the message on its way");
    answer.release();
    quitting.await.unwrap();
    let raw = message(h.account_id, "once please").raw.unwrap();
    assert!(h.sync.sent_copy(&raw).await.unwrap().is_some());
    assert!(matches!(sending.await.unwrap(), Ok(Posted::Sent(_))));
}
