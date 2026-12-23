use mailrs_domain::mailbox::keyword::{FLAGGED, SEEN};
use mailrs_domain::{ChangeEvent, MailboxKind, Role, category};

use super::outlook;
use crate::fake::FakeMail;
use crate::{MailBackend, now_millis};

fn fresh() -> FakeMail {
    FakeMail {
        at: now_millis(),
        ..FakeMail::default()
    }
}

#[tokio::test]
async fn folders_come_with_their_roles_and_tags_come_as_tags() {
    let h = outlook().await;
    h.fake.add_category("Red", "preset0");
    let trips = h.fake.add_folder("Trips", None);
    let listed = h.sync.services().mail.mailboxes().await.unwrap();
    let inbox = listed.iter().find(|m| m.role == Some(Role::Inbox)).unwrap();
    assert_eq!(inbox.kind, MailboxKind::System);
    let trips = listed.iter().find(|m| m.id == trips).unwrap();
    assert_eq!(
        (trips.kind, trips.name.as_str()),
        (MailboxKind::Folder, "Trips")
    );
    let red = listed.iter().find(|m| m.id == "category:Red").unwrap();
    assert_eq!(red.kind, MailboxKind::Tag);
    assert!(red.color.is_some());
}

#[tokio::test]
async fn new_mail_arrives_with_its_marks_and_is_announced() {
    let h = outlook().await;
    h.fake.add_category("Red", "preset0");
    h.bootstrap_all().await;
    let inbox = h.fake.folder_id("inbox");
    let id = h.fake.deliver(&inbox, fresh());
    h.fake.mark(&id, None, Some(true));
    h.fake.tag(&id, &["Red"]);
    h.fake.classify(&id, true);
    h.look().await;
    let held = h.held(&id).await;
    assert!(
        held.mailboxes.contains(&inbox) && held.mailboxes.contains(&"category:Red".to_string())
    );
    assert_eq!(held.keywords, [FLAGGED]);
    assert_eq!(held.categories, [category::OTHER]);
    assert!(h.drain().iter().any(|e| matches!(e, ChangeEvent::NewMail { message_ids, .. } if message_ids == std::slice::from_ref(&id))));
}

#[tokio::test]
async fn a_move_between_synced_folders_keeps_the_stored_message() {
    let h = outlook().await;
    let (inbox, archive) = (h.fake.folder_id("inbox"), h.fake.folder_id("archive"));
    let id = h.fake.deliver(&inbox, fresh());
    h.fake.tag(&id, &["Red"]);
    h.bootstrap_all().await;
    assert!(h.stored(&id).await);
    h.fake.move_message(&id, &archive);
    h.look().await;
    assert!(h.stored(&id).await, "the same id, never deleted");
    let held = h.held(&id).await;
    assert!(
        held.mailboxes.contains(&archive) && !held.mailboxes.contains(&inbox),
        "{held:?}"
    );
    assert!(
        held.mailboxes.contains(&"category:Red".to_string()),
        "the tag stays"
    );
    assert!(
        !h.drain()
            .iter()
            .any(|e| matches!(e, ChangeEvent::NewMail { .. })),
        "a move is not new mail"
    );
}

#[tokio::test]
async fn a_move_to_an_unsynced_folder_keeps_the_message() {
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let trips = h.fake.add_folder("Trips", None);
    let id = h.fake.deliver(&inbox, fresh());
    h.bootstrap_all().await;
    h.fake.move_message(&id, &trips);
    h.look().await;
    assert!(h.stored(&id).await);
    assert_eq!(h.held(&id).await.mailboxes, [trips]);
}

#[tokio::test]
async fn mail_erased_elsewhere_leaves_the_store() {
    let h = outlook().await;
    let id = h.fake.deliver(&h.fake.folder_id("inbox"), fresh());
    h.bootstrap_all().await;
    h.fake.delete(&id);
    h.look().await;
    assert!(!h.stored(&id).await);
}

/// While the window is open, a look between slow polls reads the Inbox
/// alone; Check for Mail reads every synced folder at once, so mail
/// erased elsewhere from the Archive leaves the list then, not five
/// minutes later.
#[tokio::test]
async fn check_for_mail_reads_every_folder_before_the_slow_poll_is_due() {
    let h = outlook().await;
    h.sync.services().mail.set_window_open(true);
    let id = h.fake.deliver(&h.fake.folder_id("archive"), fresh());
    h.bootstrap_all().await;
    h.look().await;
    h.fake.delete(&id);
    h.look().await;
    assert!(h.stored(&id).await, "the Archive waits for the slow poll");

    h.sync.services().mail.check_now();
    h.look().await;

    assert!(!h.stored(&id).await);
}

/// When resolving an unpaired removal fails during a slow poll, the slow
/// poll stays due so the very next retry reads the non-Inbox folders again
/// instead of silently skipping them for five minutes.
#[tokio::test]
async fn a_failed_slow_poll_lookup_retries_every_folder_on_the_next_look() {
    let h = outlook().await;
    h.sync.services().mail.set_window_open(true);
    let junk = h.fake.folder_id("junkemail");
    let id = h.fake.deliver(&junk, fresh());
    h.bootstrap_all().await;
    h.look().await;
    assert!(h.stored(&id).await);

    h.fake.delete(&id);
    h.fake.with(|s| {
        s.fail_next_messages = Some(mailrs_graph::GraphError::Network("transient".into()));
    });
    h.sync.services().mail.check_now();
    assert!(h.sync.look_for_mail().await.is_err());
    assert!(h.stored(&id).await, "the failed look did not commit");

    // Without another check_now(), the retry must still poll Junk Email and
    // apply the removal once the lookup succeeds.
    h.look().await;
    assert!(!h.stored(&id).await);
}

#[tokio::test]
async fn marks_changed_elsewhere_come_back_whole() {
    let h = outlook().await;
    h.fake.add_category("Red", "preset0");
    let id = h.fake.deliver(&h.fake.folder_id("inbox"), fresh());
    h.fake.tag(&id, &["Red"]);
    h.fake.mark(&id, None, Some(true));
    h.bootstrap_all().await;
    h.fake.tag(&id, &[]);
    h.fake.mark(&id, Some(true), Some(false));
    h.look().await;
    let held = h.held(&id).await;
    assert_eq!(held.keywords, [SEEN]);
    assert!(!held.mailboxes.contains(&"category:Red".to_string()));
}

#[tokio::test]
async fn a_refused_delta_link_lists_the_mail_again_under_the_same_ids() {
    let h = outlook().await;
    h.fake.add_category("Red", "preset0");
    let id = h.fake.deliver(&h.fake.folder_id("inbox"), fresh());
    h.fake.tag(&id, &["Red"]);
    h.bootstrap_all().await;
    h.fake.expire_links();
    h.look().await;
    assert!(h.stored(&id).await, "listed again under the id it had");
    assert!(
        h.held(&id)
            .await
            .mailboxes
            .contains(&"category:Red".to_string()),
        "the tag stays"
    );
    // The feed has its place back: the next look answers from new links.
    h.fake.mark(&id, Some(true), None);
    h.look().await;
    assert_eq!(
        h.held(&id).await.keywords,
        [mailrs_domain::mailbox::keyword::SEEN]
    );
}

/// An Inbox past the most ids a listing returns leaves the hourly check
/// nothing to compare, rather than fetching every message past the cut
/// again each hour.
#[tokio::test]
async fn an_inbox_too_large_to_list_is_not_compared() {
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let old = h.fake.deliver(
        &inbox,
        FakeMail {
            at: now_millis() - 86_400_000,
            ..FakeMail::default()
        },
    );
    h.bootstrap_all().await;
    assert!(h.stored(&old).await);
    for i in 0..20_000 {
        h.fake.deliver(
            &inbox,
            FakeMail {
                at: now_millis() - i,
                ..FakeMail::default()
            },
        );
    }
    let before = h.fake.with(|s| s.meta_fetches.len());
    h.sync.reconcile_inbox().await.unwrap();
    assert_eq!(
        h.fake.with(|s| s.meta_fetches.len()),
        before,
        "nothing fetched again"
    );
}

/// A cut window listing would read as mail gone to a relist that sweeps
/// what it lacks.
#[tokio::test]
async fn a_window_too_large_to_list_is_refused_rather_than_cut() {
    use crate::MailBackend;
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    for i in 0..20_001 {
        h.fake.deliver(
            &inbox,
            FakeMail {
                at: now_millis() - i,
                ..FakeMail::default()
            },
        );
    }
    h.sync.services().mail.mailboxes().await.unwrap();
    let listed = h.sync.services().mail.window_ids(30, None).await;
    assert!(
        matches!(listed, Err(crate::BackendError::Unsupported)),
        "{:?}",
        listed.map(|l| l.len())
    );
    let mut cursor = None;
    let mut ids = std::collections::BTreeSet::new();
    loop {
        let page = h
            .sync
            .services()
            .mail
            .mailbox_page(&inbox, cursor.as_deref(), 1000)
            .await
            .unwrap();
        for hit in page.refs {
            assert!(ids.insert(hit.id), "a page repeated a message");
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids.len(),
        20_001,
        "explicit mailbox pages have no window cap"
    );
}

#[tokio::test]
async fn mailbox_pages_keep_old_trash_and_refuse_expired_cursors() {
    let h = outlook().await;
    let trash = h.fake.folder_id("deleteditems");
    let inbox = h.fake.folder_id("inbox");
    for _ in 0..3 {
        h.fake.deliver(
            &trash,
            FakeMail {
                at: 1,
                ..FakeMail::default()
            },
        );
    }
    h.fake.deliver(&inbox, fresh());
    let mail = &h.sync.services().mail;
    let first = mail.mailbox_page(&trash, None, 2).await.unwrap();
    assert_eq!(first.refs.len(), 2);
    let second = mail
        .mailbox_page(&trash, first.next.as_deref(), 2)
        .await
        .unwrap();
    assert_eq!(second.refs.len(), 1);
    assert!(second.next.is_none());
    for (folder, cursor) in [(&inbox, first.next.as_deref()), (&trash, Some("expired"))] {
        assert!(matches!(
            mail.mailbox_page(folder, cursor, 2).await,
            Err(crate::BackendError::StateLost)
        ));
    }
    h.fake.refuse(
        crate::fake::Area::Mail,
        mailrs_graph::GraphError::SyncStateLost,
    );
    assert!(matches!(
        mail.mailbox_page(&trash, first.next.as_deref(), 2).await,
        Err(crate::BackendError::StateLost)
    ));
}

#[tokio::test]
async fn a_long_backlog_carries_on_at_the_next_look() {
    let h = outlook().await;
    h.bootstrap_all().await;
    let inbox = h.fake.folder_id("inbox");
    let ids: Vec<String> = (0..1100)
        .map(|i| {
            h.fake.deliver(
                &inbox,
                FakeMail {
                    at: now_millis() - i,
                    ..FakeMail::default()
                },
            )
        })
        .collect();
    h.look().await;
    let first = futures::future::join_all(ids.iter().map(|id| h.stored(id)))
        .await
        .iter()
        .filter(|s| **s)
        .count();
    assert_eq!(first, 1000, "one look reads twenty pages of fifty");
    h.look().await;
    let all = futures::future::join_all(ids.iter().map(|id| h.stored(id)))
        .await
        .iter()
        .all(|s| *s);
    assert!(all);
}

#[tokio::test]
async fn metadata_reads_graphs_fields_into_the_store_shape() {
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let id = h.fake.deliver(
        &inbox,
        FakeMail {
            subject: "Lunch",
            conversation: Some("conv-7"),
            ..fresh()
        },
    );
    h.fake.with(|s| {
        s.messages
            .get_mut(&id)
            .unwrap()
            .message
            .internet_message_headers = Some(vec![mailrs_graph::Header {
            name: "List-Unsubscribe".into(),
            value: "<https://news.example/u>".into(),
        }]);
    });
    let found = h
        .sync
        .services()
        .mail
        .fetch(vec![crate::Want::message(&id)])
        .await
        .unwrap();
    let meta = &found.metas[0];
    assert_eq!(meta.thread_id, "conv-7");
    assert_eq!(meta.subject, "Lunch");
    assert!(
        meta.rfc822_msgid
            .as_deref()
            .is_some_and(|m| !m.starts_with('<'))
    );
    assert!(meta.size > 0);
    assert_eq!(meta.roles, [Role::Inbox]);
    assert_eq!(
        meta.list_unsubscribe.as_deref(),
        Some("<https://news.example/u>")
    );
}

#[tokio::test]
async fn a_preview_with_line_breaks_is_stored_as_one_line() {
    // Graph's bodyPreview keeps the body's line breaks and blank lines;
    // the list row clamps a preview to two lines only within one
    // paragraph, so a preview with breaks filled the row.
    let h = outlook().await;
    let id = h.fake.deliver(
        &h.fake.folder_id("inbox"),
        FakeMail {
            subject: "Apps",
            ..fresh()
        },
    );
    h.fake.with(|s| {
        s.messages.get_mut(&id).unwrap().message.body_preview =
            Some("Microsoft account\r\nNew app(s) have access\r\n\r\n  Manage your apps".into());
    });
    let found = h
        .sync
        .services()
        .mail
        .fetch(vec![crate::Want::message(&id)])
        .await
        .unwrap();
    assert_eq!(
        found.metas[0].snippet,
        "Microsoft account New app(s) have access Manage your apps"
    );
}

#[tokio::test]
async fn a_large_message_reads_by_its_structure_with_part_paths() {
    let h = outlook().await;
    let id = h.fake.deliver(
        &h.fake.folder_id("inbox"),
        FakeMail {
            files: vec![("plan.pdf", "application/pdf", b"%PDF-1.7".to_vec())],
            ..fresh()
        },
    );
    let mail = &h.sync.services().mail;
    let parts = mail.fetch_structure(&id).await.unwrap();
    assert_eq!(parts.root.children[0].path, "1");
    assert!(
        parts.root.children[0].data.is_some(),
        "the text comes along"
    );
    let file = &parts.root.children[1];
    assert_eq!(
        (file.path.as_str(), file.filename.as_deref()),
        ("2", Some("plan.pdf"))
    );
    assert!(file.data.is_none(), "a file waits until it is opened");
    assert_eq!(mail.fetch_part(&id, "2").await.unwrap(), b"%PDF-1.7");
}

#[tokio::test]
async fn a_large_message_keeps_the_address_its_sender_asked_replies_to_go_to() {
    let h = outlook().await;
    let id = h.fake.deliver(
        &h.fake.folder_id("inbox"),
        FakeMail {
            reply_to: Some("customer@example.org"),
            ..fresh()
        },
    );
    let parts = h.sync.services().mail.fetch_structure(&id).await.unwrap();
    let reply_to = mailrs_mime::body(&parts).provenance.reply_to.unwrap();
    assert_eq!(reply_to.len(), 1);
    assert_eq!(reply_to[0].email, "customer@example.org");
}

/// A body read by its structure, as the prefetch and the code reader ask
/// for it, still says which checks the message passed and how to leave
/// its list.
#[tokio::test]
async fn a_message_read_by_its_structure_keeps_what_its_headers_say() {
    let h = outlook().await;
    let id = h.fake.deliver(
        &h.fake.folder_id("inbox"),
        FakeMail {
            reply_to: Some("customer@example.org"),
            ..fresh()
        },
    );
    let header = |name: &str, value: &str| mailrs_graph::Header {
        name: name.into(),
        value: value.into(),
    };
    h.fake.with(|s| {
        s.messages
            .get_mut(&id)
            .unwrap()
            .message
            .internet_message_headers = Some(vec![
            header(
                "Authentication-Results",
                "spf=pass (sender IP is 192.0.2.1)\r\n smtp.mailfrom=example.com; dkim=pass\r\n (signature was verified) header.d=example.com;dmarc=pass",
            ),
            header("List-Unsubscribe", "<https://news.example/u>"),
            header("List-Unsubscribe-Post", "List-Unsubscribe=One-Click"),
            header("Reply-To", "=?utf-8?q?Someone?= <written@example.org>"),
        ]);
    });
    let parts = h.sync.services().mail.fetch_structure(&id).await.unwrap();
    let body = mailrs_mime::body(&parts);
    assert_eq!(body.provenance.signed_by.as_deref(), Some("example.com"));
    assert_eq!(
        body.list_unsubscribe.as_deref(),
        Some("<https://news.example/u>")
    );
    assert!(body.one_click_unsubscribe);
    let reply_to = body.provenance.reply_to.unwrap();
    assert_eq!(reply_to.len(), 1);
    assert_eq!(reply_to[0].email, "customer@example.org");
}

#[tokio::test]
async fn the_grant_decides_what_is_withheld() {
    let h = outlook().await;
    assert!(h.sync.services().withheld().is_empty());
    h.fake.withhold("Calendars.ReadWrite");
    assert!(h.sync.services().withheld().calendar);
}

#[tokio::test]
async fn a_microsoft_account_offers_folders_tags_and_focus() {
    let h = outlook().await;
    let offers = h.sync.services().offers();
    assert!(!offers.labels && offers.tags && offers.focused && !offers.categories);
    assert!(offers.calendar && offers.contacts && offers.rules && offers.auto_reply);
    assert!(!offers.event_files && !offers.moves_events && offers.calendar_list);
}

#[tokio::test]
async fn fast_poll_cadence_scales_on_throttle_and_recovers() {
    use std::time::Duration;
    let h = outlook().await;
    h.sync.services().mail.set_window_open(true);
    assert_eq!(
        h.sync.services().mail.poll_interval(),
        Some(Duration::from_secs(5)),
        "open window polls Inbox every 5 seconds"
    );
    h.sync.services().mail.set_window_open(false);
    assert_eq!(
        h.sync.services().mail.poll_interval(),
        Some(Duration::from_secs(15)),
        "tray mode polls Inbox every 15 seconds rather than 15 minutes"
    );
    h.sync.services().mail.set_window_open(true);
    h.bootstrap_all().await;
    h.fake.refuse(
        crate::fake::Area::Mail,
        mailrs_graph::GraphError::Throttled { retry_after: None },
    );
    assert!(h.sync.incremental().await.is_err());
    assert_eq!(
        h.sync.services().mail.poll_interval(),
        Some(Duration::from_secs(10)),
        "throttle backs off active polling smoothly"
    );
    h.fake.with(|s| {
        s.refused.remove(&crate::fake::Area::Mail);
    });
    h.look().await;
    assert_eq!(
        h.sync.services().mail.poll_interval(),
        Some(Duration::from_secs(5)),
        "a clean poll restores fast polling"
    );
}

#[tokio::test]
async fn count_probe_catches_rule_filed_non_inbox_mail_before_slow_poll() {
    let h = outlook().await;
    h.sync.services().mail.set_window_open(true);
    let news = h.fake.add_folder("Newsletters", None);
    h.bootstrap_all().await;
    assert!(h.sync.services().mail.follow(&news));
    h.look().await;
    // Deliver directly into Newsletters (as an Exchange rule does), bypassing Inbox.
    let id = h.fake.deliver(&news, fresh());
    // Immediate look before the 15s count probe skips Newsletters.
    h.look().await;
    assert!(!h.stored(&id).await);
    // Once the count probe is due, the single mailFolders count check detects
    // the moved item count and pulls the new message right away.
    let crate::AnyMail::Microsoft(ms) = &h.sync.services().mail else {
        panic!("expected Microsoft backend");
    };
    ms.expire_count_probe();
    h.look().await;
    assert!(
        h.stored(&id).await,
        "count probe catches non-Inbox arrival without waiting for slow poll"
    );
}

#[tokio::test]
async fn followed_custom_folders_survive_restart_via_sync_state() {
    let h = outlook().await;
    let news = h.fake.add_folder("Newsletters", None);
    h.bootstrap_all().await;
    assert!(h.sync.services().mail.follow(&news));
    h.look().await;
    // Simulate a fresh process restart by recreating the Microsoft services
    // over the same database and FakeGraph.
    let services = crate::AccountServices::microsoft(
        std::sync::Arc::clone(&h.fake),
        crate::MicrosoftSettings {
            shared: false,
            address: "me@example.com".into(),
            provider_name: "Microsoft 365".into(),
            window_days: crate::DEFAULT_WINDOW_DAYS,
        },
    );
    let sync = crate::AccountSync::new(
        h.account_id,
        services,
        h.db.clone(),
        async_channel::unbounded().0,
    );
    let id = h.fake.deliver(&news, fresh());
    sync.incremental().await.unwrap();
    assert!(
        h.stored(&id).await,
        "custom folder persisted in sync_state keeps syncing after restart"
    );
}

#[tokio::test]
async fn follow_mailbox_downloads_and_follows_custom_folder_on_microsoft() {
    let h = outlook().await;
    let queue = h.fake.add_folder("Unsubscribe Queue", None);
    let existing = h.fake.deliver(&queue, fresh());
    h.bootstrap_all().await;

    h.sync
        .follow_mailbox(&queue)
        .await
        .expect("follow_mailbox works for Microsoft custom folders");
    assert!(
        h.stored(&existing).await,
        "follow_mailbox downloads existing messages in the custom folder"
    );

    let later = h.fake.deliver(&queue, fresh());
    h.look().await;
    assert!(
        h.stored(&later).await,
        "follow_mailbox registers the folder for subsequent delta syncs"
    );
}
