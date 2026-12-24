//! Search results join stored mail and open through the same account.

use std::collections::HashMap;
use std::sync::Arc;

use mailrs_domain::{Account, AccountState, Provider};
use mailrs_store::messages;

use super::{Outlook, outlook};
use crate::fake::FakeMail;
use crate::tests::Connected;
use crate::{Loaded, Mailbox, Mailboxes, Scope, SearchQuery, View, now_millis};

const DAY: i64 = 86_400_000;

#[tokio::test]
async fn recipient_lookup_can_copy_an_address_from_older_mail() {
    let h = outlook().await;
    let archive = h.fake.folder_id("archive");
    let old = h.fake.deliver(
        &archive,
        FakeMail {
            from: ("Abby Example", "abby@example.test"),
            at: now_millis() - 100 * DAY,
            ..FakeMail::default()
        },
    );
    h.fake.deliver(
        &archive,
        FakeMail {
            from: ("Other person", "other@example.test"),
            subject: "Abby is coming",
            at: now_millis() - DAY,
            ..FakeMail::default()
        },
    );
    h.bootstrap_all().await;
    assert!(!h.stored(&old).await);
    let book = crate::ContactBook::new(
        Arc::new(Connected(HashMap::from([(
            h.account_id,
            Arc::clone(&h.sync),
        )]))),
        h.db.clone(),
        Default::default(),
    );
    let account = Account {
        mail_off: false,
        id: h.account_id,
        email: "me@outlook.com".into(),
        state: AccountState::Ok,
        provider: Provider::Microsoft,
        provider_name: None,
    };
    let found = book.find_in_mail(&[account], "Abby").await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].email, "abby@example.test");
    assert_eq!(found[0].name.as_deref(), Some("Abby Example"));
    assert!(
        !h.stored(&old).await,
        "looking up an address never imports the message"
    );
}

async fn searched_mail(rest_ids: bool) -> (Outlook, Vec<String>) {
    let h = outlook().await;
    let archive = h.fake.folder_id("archive");
    let ids = [5, 100]
        .into_iter()
        .map(|days| {
            h.fake.deliver(
                &archive,
                FakeMail {
                    at: now_millis() - days * DAY,
                    ..FakeMail::default()
                },
            )
        })
        .collect::<Vec<_>>();
    h.bootstrap_all().await;
    assert!(h.stored(&ids[0]).await);
    assert!(!h.stored(&ids[1]).await);
    h.fake.with(|s| s.search_rest_ids = rest_ids);
    (h, ids)
}

#[tokio::test]
async fn search_joins_rest_ids_to_the_stored_immutable_ids() {
    let (h, mut expected) = searched_mail(true).await;
    let found = h
        .sync
        .search_listing(&SearchQuery::Native("from:ann@example.com".into()), 100)
        .await
        .unwrap();
    let mut ids = h
        .sync
        .metadata_of(&found.refs)
        .await
        .unwrap()
        .into_iter()
        .map(|message| message.id)
        .collect::<Vec<_>>();
    ids.sort();
    expected.sort();
    assert_eq!(ids, expected, "each matching message appears once");
}

#[tokio::test]
async fn search_metadata_outside_the_window_belongs_to_its_account() {
    let (h, _) = searched_mail(false).await;
    let found = h
        .sync
        .search_listing(&SearchQuery::Native("from:ann@example.com".into()), 100)
        .await
        .unwrap();
    let metas = h.sync.metadata_of(&found.refs).await.unwrap();
    assert_eq!(metas.len(), 2);
    for meta in metas {
        assert_eq!(
            meta.account_id, h.account_id,
            "{} lost its account",
            meta.id
        );
    }
}

#[tokio::test]
async fn cached_and_older_search_results_open_without_duplicate_rows() {
    let (h, ids) = searched_mail(true).await;
    let lists = Mailboxes::new(
        Arc::new(Connected(HashMap::from([(
            h.account_id,
            Arc::clone(&h.sync),
        )]))),
        h.db.clone(),
    );
    let scope = Scope::of_mail_accounts(&[Account {
        mail_off: false,
        id: h.account_id,
        email: "me@outlook.com".into(),
        state: AccountState::Ok,
        provider: Provider::Microsoft,
        provider_name: None,
    }]);
    let mailbox = Mailbox::Search {
        query: "from:ann@example.com".into(),
        account_id: Some(h.account_id),
    };
    for threading in [true, false] {
        let listing = lists
            .list(
                &mailbox,
                &scope,
                &View {
                    threading,
                    ..View::default()
                },
                Loaded::nothing(),
            )
            .await
            .unwrap();
        assert_eq!(listing.rows.len(), 2, "one row per matching message");
        for row in listing.rows {
            assert_eq!(row.account_id, h.account_id);
            assert_eq!(row.message_count, 1);
            h.sync.ensure_thread(&row.id).await.unwrap();
            let account = row.account_id;
            let thread = row.id.clone();
            let opened =
                h.db.read(move |c| messages::thread_messages(c, account, &thread))
                    .await
                    .unwrap();
            assert_eq!(opened.len(), 1);
            assert!(ids.contains(&opened[0].id));
            assert!(h.sync.body(&opened[0].id).await.unwrap().text.is_some());
        }
    }
}

#[tokio::test]
async fn search_pages_show_each_match_once_in_both_views() {
    let h = outlook().await;
    let archive = h.fake.folder_id("archive");
    let at = now_millis();
    let expected = (0..31)
        .map(|index| {
            h.fake.deliver(
                &archive,
                FakeMail {
                    at: at
                        - if index == 30 {
                            100 * DAY
                        } else {
                            DAY + index * 1000
                        },
                    ..FakeMail::default()
                },
            )
        })
        .collect::<Vec<_>>();
    h.bootstrap_all().await;
    h.fake.with(|s| s.search_rest_ids = true);
    let scope = Scope::of_mail_accounts(&[Account {
        mail_off: false,
        id: h.account_id,
        email: "me@outlook.com".into(),
        state: AccountState::Ok,
        provider: Provider::Microsoft,
        provider_name: None,
    }]);
    let mailbox = Mailbox::Search {
        query: "from:ann@example.com".into(),
        account_id: Some(h.account_id),
    };
    for threading in [false, true] {
        let lists = Mailboxes::new(
            Arc::new(Connected(HashMap::from([(
                h.account_id,
                Arc::clone(&h.sync),
            )]))),
            h.db.clone(),
        );
        let view = View {
            threading,
            ..View::default()
        };
        let mut rows = Vec::new();
        for page_number in 0..10 {
            let page = lists
                .list(&mailbox, &scope, &view, Loaded::rows(&rows))
                .await
                .unwrap();
            let more = page.more;
            assert!(rows.len() + page.rows.len() <= 31, "search repeats rows");
            rows.extend(page.rows);
            if !more {
                break;
            }
            assert!(page_number < 9, "search pagination never finishes");
        }
        let ids = rows
            .iter()
            .map(|r| r.preview_message_id.clone().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            ids, expected,
            "every matching message appears once, newest first"
        );
        assert!(rows.iter().all(|r| r.message_count == 1));
        let reloaded = lists
            .list(&mailbox, &scope, &view, Loaded::nothing())
            .await
            .unwrap();
        assert_eq!(reloaded.rows.len(), 31);
        assert!(reloaded.rows.iter().all(|r| r.message_count == 1));
    }
}

/// Mail in the window whose body never came is found by words past its
/// preview once its text is read, and its text is asked for once a run.
#[tokio::test]
async fn recent_mail_held_by_its_preview_takes_its_words() {
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let recent = h.fake.deliver(
        &inbox,
        FakeMail {
            subject: "Plans",
            text: concat!(
                "We will talk it through on the call this week, once everyone is back. ",
                "We will talk it through on the call this week, once everyone is back. ",
                "We will talk it through on the call this week, once everyone is back. ",
                "We will talk it through on the call this week, once everyone is back. ",
                "In the end we stay in Sintra."
            ),
            at: now_millis() - DAY,
            ..FakeMail::default()
        },
    );
    h.bootstrap_all().await;
    assert!(h.stored(&recent).await);
    let account = h.account_id;
    let find = || async {
        let terms = mailrs_store::search::terms("sintra");
        h.db.read(move |c| mailrs_store::search::lexical(c, account, &terms, None, 10))
            .await
            .unwrap()
            .into_iter()
            .map(|hit| hit.message_id)
            .collect::<Vec<_>>()
    };
    assert!(find().await.is_empty(), "the preview stops before the word");
    while h.sync.recent_words_step().await.unwrap() {}
    assert_eq!(find().await, [recent]);
    let asked = h.fake.with(|s| s.text_fetches.len());
    assert!(asked > 0);
    assert!(!h.sync.recent_words_step().await.unwrap());
    assert_eq!(
        h.fake.with(|s| s.text_fetches.len()),
        asked,
        "asked for once"
    );
}

/// Both steps of the index's backlog read all of it to find nothing, so
/// once they have, they rest: words taken out behind their back stay out
/// until new mail, or a body that arrives, has them look again.
#[tokio::test]
async fn a_finished_backlog_rests_until_there_is_more() {
    struct Counted(std::sync::atomic::AtomicUsize);
    impl crate::embed::Embedder for Counted {
        fn embed(&self, passages: &[String]) -> Result<Vec<Vec<f32>>, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let vector = vec![0.0; mailrs_store::embeddings::DIM];
            Ok(vec![vector; passages.len()])
        }
    }
    let embedder = Counted(0.into());
    let embedded = || embedder.0.load(std::sync::atomic::Ordering::Relaxed);
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let deliver = |subject: &'static str| {
        h.fake.deliver(
            &inbox,
            FakeMail {
                subject,
                at: now_millis() - DAY,
                ..FakeMail::default()
            },
        )
    };
    let settle = || async {
        while h.sync.recent_words_step().await.unwrap() {}
        while h.sync.embed_step(Some(&embedder)).await.unwrap() {}
        assert!(!h.sync.embed_step(Some(&embedder)).await.unwrap());
    };
    let first = deliver("First");
    h.bootstrap_all().await;
    settle().await;
    assert_eq!(embedded(), 1);

    let forget = |c: &rusqlite::Connection| Ok(c.execute("DELETE FROM search_vectors", [])?);
    h.db.write(forget).await.unwrap();
    settle().await;
    assert_eq!(embedded(), 1, "nothing said there was more to do");

    h.sync.body(&first).await.unwrap();
    settle().await;
    assert_eq!(embedded(), 2, "a body arrived");

    let asked = h.fake.with(|s| s.text_fetches.len());
    deliver("Second");
    h.look().await;
    settle().await;
    assert_eq!(embedded(), 3, "new mail arrived");
    assert!(h.fake.with(|s| s.text_fetches.len()) > asked);
}

/// A message Graph refuses on its own, or holds back in quarantine, keeps
/// its preview, and neither holds up the other messages of its page nor is
/// asked for again.
#[tokio::test]
async fn one_refused_message_does_not_hold_up_the_rest() {
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let long = |word: &'static str| -> &'static str {
        Box::leak(
            format!("{} {word}.", "Notes from the planning call. ".repeat(10)).into_boxed_str(),
        )
    };
    let refused = h.fake.deliver(
        &inbox,
        FakeMail {
            subject: "Refused",
            text: long("Sintra"),
            at: now_millis() - DAY,
            ..FakeMail::default()
        },
    );
    let fine = h.fake.deliver(
        &inbox,
        FakeMail {
            subject: "Fine",
            text: long("Cascais"),
            at: now_millis() - 2 * DAY,
            ..FakeMail::default()
        },
    );
    let held_back = h.fake.deliver(
        &inbox,
        FakeMail {
            subject: "Held back",
            text: long("Evora"),
            at: now_millis() - 3 * DAY,
            ..FakeMail::default()
        },
    );
    h.fake
        .with(|s| s.refused_texts.insert(refused.clone(), 400));
    h.bootstrap_all().await;
    h.fake.forbid(&held_back);
    let account = h.account_id;
    let find = |word: &'static str| {
        let db = h.db.clone();
        async move {
            let terms = mailrs_store::search::terms(word);
            db.read(move |c| mailrs_store::search::lexical(c, account, &terms, None, 10))
                .await
                .unwrap()
                .into_iter()
                .map(|hit| hit.message_id)
                .collect::<Vec<_>>()
        }
    };
    let mut steps = 0;
    while h.sync.recent_words_step().await.unwrap() {
        steps += 1;
        assert!(steps < 5, "the refused message stalls the step");
    }
    assert_eq!(find("cascais").await, [fine]);
    assert!(find("sintra").await.is_empty());
    assert!(find("evora").await.is_empty());
    let asked = h.fake.with(|s| s.text_fetches.len());
    assert!(!h.sync.recent_words_step().await.unwrap());
    assert_eq!(h.fake.with(|s| s.text_fetches.len()), asked);
}

/// A server error leaves the messages to be asked for again once the
/// server is back, rather than with their previews for the rest of the run.
#[tokio::test]
async fn a_server_error_leaves_the_text_to_be_read_later() {
    let h = outlook().await;
    let inbox = h.fake.folder_id("inbox");
    let text: &'static str = Box::leak(
        format!("{} Tavira.", "Notes from the planning call. ".repeat(10)).into_boxed_str(),
    );
    let message = h.fake.deliver(
        &inbox,
        FakeMail {
            subject: "Later",
            text,
            at: now_millis() - DAY,
            ..FakeMail::default()
        },
    );
    h.bootstrap_all().await;
    h.fake
        .with(|s| s.refused_texts.insert(message.clone(), 503));
    assert!(h.sync.recent_words_step().await.is_err());
    h.fake.with(|s| s.refused_texts.clear());
    while h.sync.recent_words_step().await.unwrap() {}
    let account = h.account_id;
    let terms = mailrs_store::search::terms("tavira");
    let hits =
        h.db.read(move |c| mailrs_store::search::lexical(c, account, &terms, None, 10))
            .await
            .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message_id, message);
}

/// Mail older than the window, which the store never held, goes into the
/// search index with its words, the Trash's mail staying out; a search
/// for words only its body holds finds it, and the listing fetches it.
#[tokio::test]
async fn older_mail_joins_the_search_index_and_a_search_finds_it() {
    let h = outlook().await;
    let archive = h.fake.folder_id("archive");
    let trash = h.fake.folder_id("deleteditems");
    let old = h.fake.deliver(
        &archive,
        FakeMail {
            subject: "Itinerary",
            text: "Snorkeling at Arrabida Bay on Tuesday.",
            at: now_millis() - 400 * DAY,
            ..FakeMail::default()
        },
    );
    let binned = h.fake.deliver(
        &trash,
        FakeMail {
            subject: "Arrabida coupon",
            text: "Arrabida Bay deals",
            at: now_millis() - 300 * DAY,
            ..FakeMail::default()
        },
    );
    h.bootstrap_all().await;
    assert!(!h.stored(&old).await);
    while h.sync.older_mail_step().await.unwrap() {}
    assert!(
        !h.sync.older_mail_step().await.unwrap(),
        "read to the end once"
    );
    let account = h.account_id;
    let terms = mailrs_store::search::terms("arrabida");
    let hits =
        h.db.read(move |c| mailrs_store::search::lexical(c, account, &terms, None, 10))
            .await
            .unwrap();
    let ids: Vec<&str> = hits.iter().map(|hit| hit.message_id.as_str()).collect();
    assert_eq!(ids, [old.as_str()], "the Trash's {binned} stays out");
    assert!(!hits[0].stored);

    let lists = Mailboxes::new(
        Arc::new(Connected(HashMap::from([(
            h.account_id,
            Arc::clone(&h.sync),
        )]))),
        h.db.clone(),
    );
    let scope = Scope::of_mail_accounts(&[Account {
        mail_off: false,
        id: h.account_id,
        email: "me@outlook.com".into(),
        state: AccountState::Ok,
        provider: Provider::Microsoft,
        provider_name: None,
    }]);
    let mailbox = Mailbox::Search {
        query: "snorkeling".into(),
        account_id: None,
    };
    let listing = lists
        .list(&mailbox, &scope, &View::default(), Loaded::nothing())
        .await
        .unwrap();
    let found: Vec<&str> = listing
        .rows
        .iter()
        .map(|row| row.message_id.as_deref().unwrap_or(&row.id))
        .collect();
    assert!(
        listing.rows.iter().any(|row| row.subject == "Itinerary"),
        "{found:?}"
    );
}
