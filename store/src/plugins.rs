//! Persistent storage shared by built-in and external plugins:
//! `plugin_items`, the cross-account mail items tracked inside a plugin's
//! sidebar folder, each with a status, a short summary, an optional action
//! URL and JSON metadata. The `plugin_kv` table is unused; it stays because
//! migrations only append.

use mailrs_domain::{AccountId, EpochMillis};
use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

/// One mail item tracked by a plugin folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginItem {
    pub plugin_id: String,
    pub folder_id: String,
    pub account_id: AccountId,
    pub thread_id: String,
    pub message_id: Option<String>,
    pub status: String,
    pub summary: String,
    pub detail_url: Option<String>,
    pub metadata_json: String,
    pub created_at: EpochMillis,
    pub updated_at: EpochMillis,
}

/// Inserts or updates a tracked item for `(plugin_id, folder_id, account_id, thread_id)`.
pub fn upsert_item(conn: &Connection, item: &PluginItem) -> Result<()> {
    conn.execute(
        "INSERT INTO plugin_items          (plugin_id, folder_id, account_id, thread_id, message_id, status, summary, detail_url, metadata_json, created_at, updated_at)          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)          ON CONFLICT (plugin_id, folder_id, account_id, thread_id) DO UPDATE SET              message_id = COALESCE(excluded.message_id, plugin_items.message_id),              status = excluded.status,              summary = excluded.summary,              detail_url = excluded.detail_url,              metadata_json = excluded.metadata_json,              updated_at = excluded.updated_at",
        params![
            item.plugin_id,
            item.folder_id,
            item.account_id,
            item.thread_id,
            item.message_id,
            item.status,
            item.summary,
            item.detail_url,
            item.metadata_json,
            item.created_at,
            item.updated_at,
        ],
    )?;
    Ok(())
}

/// Removes one tracked item from a plugin folder.
pub fn remove_item(
    conn: &Connection,
    plugin_id: &str,
    folder_id: &str,
    account_id: AccountId,
    thread_id: &str,
) -> Result<()> {
    conn.execute(
        "DELETE FROM plugin_items WHERE plugin_id = ?1 AND folder_id = ?2 AND account_id = ?3 AND thread_id = ?4",
        params![plugin_id, folder_id, account_id, thread_id],
    )?;
    Ok(())
}

/// Fails, with `summary`, every item of `plugin_id` still at "processing",
/// and answers how many. Run once as the app starts, for a plugin whose
/// runs end with the process: each such item is one a quit or a crash cut
/// off.
pub fn fail_unfinished(conn: &Connection, plugin_id: &str, summary: &str) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE plugin_items SET status = 'failed', summary = ?2 \
         WHERE plugin_id = ?1 AND status = 'processing'",
        params![plugin_id, summary],
    )?)
}

/// Reads one tracked item for `(plugin_id, folder_id, account_id, thread_id)`.
pub fn get_item(
    conn: &Connection,
    plugin_id: &str,
    folder_id: &str,
    account_id: AccountId,
    thread_id: &str,
) -> Result<Option<PluginItem>> {
    Ok(conn
        .query_row(
            "SELECT plugin_id, folder_id, account_id, thread_id, message_id, status, summary, detail_url, metadata_json, created_at, updated_at              FROM plugin_items              WHERE plugin_id = ?1 AND folder_id = ?2 AND account_id = ?3 AND thread_id = ?4",
            params![plugin_id, folder_id, account_id, thread_id],
            row_to_item,
        )
        .optional()?)
}

/// Lists tracked items in `(plugin_id, folder_id)` whose conversation is
/// stored, finished ones too, in the order a thread list shows them, so a
/// page of the folder can merge them with its linked folder's threads.
pub fn list_items(
    conn: &Connection,
    plugin_id: &str,
    folder_id: &str,
    limit: i64,
) -> Result<Vec<PluginItem>> {
    let mut stmt = conn.prepare_cached(
        "SELECT p.plugin_id, p.folder_id, p.account_id, p.thread_id, p.message_id, p.status, \
         p.summary, p.detail_url, p.metadata_json, p.created_at, p.updated_at \
         FROM plugin_items p JOIN threads t ON t.account_id = p.account_id AND t.id = p.thread_id \
         WHERE p.plugin_id = ?1 AND p.folder_id = ?2 \
         ORDER BY t.last_message_at DESC, t.account_id, t.id LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![plugin_id, folder_id, limit], row_to_item)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The conversations a plugin folder lists: its items whose conversation
/// is stored, and every account's visible folder or label named `linked`
/// outside the Trash and Spam, each conversation once. `open_only` counts
/// what the badge does, only the items that still expect attention or are
/// in progress and are outside the Trash and Spam too.
pub fn count_folder(
    conn: &Connection,
    plugin_id: &str,
    folder_id: &str,
    linked: Option<&str>,
    open_only: bool,
) -> Result<i64> {
    Ok(conn
        .prepare_cached(&count_sql(open_only))?
        .query_row(params![plugin_id, folder_id, linked], |row| row.get(0))?)
}

/// [`count_folder`]'s query. A NULL `?3` names no mailbox, so the second
/// half counts nothing.
fn count_sql(open_only: bool) -> String {
    // In the text, not bound, so a finished item is dropped before its
    // conversation's row is read: the badge is counted on every change.
    let open = if open_only {
        " AND p.status NOT IN ('unsubscribed', 'done', 'dismissed') AND t.listed = 1"
    } else {
        ""
    };
    format!(
        "SELECT COUNT(*) FROM ( \
         SELECT p.account_id, p.thread_id FROM plugin_items p \
         JOIN threads t ON t.account_id = p.account_id AND t.id = p.thread_id \
         WHERE p.plugin_id = ?1 AND p.folder_id = ?2{open} \
         UNION \
         SELECT l.account_id, l.thread_id FROM mailboxes b \
         CROSS JOIN thread_mailboxes l ON l.mailbox = b.key \
         WHERE b.named = 1 AND b.hidden = 0 AND b.kind IN ('folder', 'label') \
         AND lower(b.name) = lower(trim(?3)) AND l.listed = 1)"
    )
}

fn row_to_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<PluginItem> {
    Ok(PluginItem {
        plugin_id: row.get(0)?,
        folder_id: row.get(1)?,
        account_id: row.get(2)?,
        thread_id: row.get(3)?,
        message_id: row.get(4)?,
        status: row.get(5)?,
        summary: row.get(6)?,
        detail_url: row.get(7)?,
        metadata_json: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts, open_in_memory};

    #[test]
    fn items_upsert_and_cascade_on_account_delete() {
        let conn = open_in_memory().unwrap();
        let a1 = accounts::insert_account(&conn, "a@example.com", 1).unwrap();
        let a2 = accounts::insert_account(&conn, "b@example.com", 2).unwrap();

        let item1 = PluginItem {
            plugin_id: "auto-unsubscribe".into(),
            folder_id: "queue".into(),
            account_id: a1,
            thread_id: "t1".into(),
            message_id: Some("m1".into()),
            status: "processing".into(),
            summary: "Unsubscribing…".into(),
            detail_url: None,
            metadata_json: "{}".into(),
            created_at: 100,
            updated_at: 100,
        };
        let item2 = PluginItem {
            plugin_id: "auto-unsubscribe".into(),
            folder_id: "queue".into(),
            account_id: a2,
            thread_id: "t2".into(),
            message_id: Some("m2".into()),
            status: "unsubscribed".into(),
            summary: "Unsubscribed · One-Click".into(),
            detail_url: None,
            metadata_json: "{}".into(),
            created_at: 200,
            updated_at: 200,
        };
        upsert_item(&conn, &item1).unwrap();
        upsert_item(&conn, &item2).unwrap();

        let updated = PluginItem {
            status: "needs_review".into(),
            summary: "Needs manual confirmation".into(),
            detail_url: Some("https://list.example/unsub".into()),
            updated_at: 300,
            ..item1.clone()
        };
        upsert_item(&conn, &updated).unwrap();
        let read = get_item(&conn, "auto-unsubscribe", "queue", a1, "t1")
            .unwrap()
            .unwrap();
        assert_eq!(read.status, "needs_review");
        assert_eq!(read.detail_url.as_deref(), Some("https://list.example/unsub"));
        assert_eq!(read.created_at, 100);

        accounts::delete_account(&conn, a1).unwrap();
        assert!(
            get_item(&conn, "auto-unsubscribe", "queue", a1, "t1")
                .unwrap()
                .is_none()
        );
        assert!(
            get_item(&conn, "auto-unsubscribe", "queue", a2, "t2")
                .unwrap()
                .is_some()
        );
    }

    /// Only the plugin's own items still at "processing" fail, and only
    /// their status and summary change.
    #[test]
    fn unfinished_items_of_the_plugin_fail_and_nothing_else_moves() {
        let conn = open_in_memory().unwrap();
        let a = accounts::insert_account(&conn, "a@example.com", 1).unwrap();
        let item = |plugin_id: &str, thread_id: &str, status: &str| PluginItem {
            plugin_id: plugin_id.into(),
            folder_id: "queue".into(),
            account_id: a,
            thread_id: thread_id.into(),
            message_id: Some(format!("m-{thread_id}")),
            status: status.into(),
            summary: "Unsubscribing…".into(),
            detail_url: Some("https://list.example/unsub".into()),
            metadata_json: r#"{"n":1}"#.into(),
            created_at: 100,
            updated_at: 200,
        };
        let cut_off = item("auto-unsubscribe", "t1", "processing");
        let finished = item("auto-unsubscribe", "t2", "unsubscribed");
        let scripts_own = item("script", "t3", "processing");
        for stored in [&cut_off, &finished, &scripts_own] {
            upsert_item(&conn, stored).unwrap();
        }

        let failed = fail_unfinished(&conn, "auto-unsubscribe", "Stopped before it finished");
        assert_eq!(failed.unwrap(), 1);

        let read = |it: &PluginItem| {
            get_item(&conn, &it.plugin_id, &it.folder_id, a, &it.thread_id)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            read(&cut_off),
            PluginItem {
                status: "failed".into(),
                summary: "Stopped before it finished".into(),
                ..cut_off.clone()
            }
        );
        assert_eq!(read(&finished), finished);
        assert_eq!(read(&scripts_own), scripts_own);
    }

    /// The badge is counted on every change, so a folder's finished
    /// history must not cost it a read of each item's conversation: it
    /// takes the same steps whether those conversations are stored or not.
    #[test]
    fn the_badge_reads_no_finished_items_conversation() {
        let badge = |finished_stored: bool| {
            let conn = open_in_memory().unwrap();
            let a = accounts::insert_account(&conn, "a@example.com", 1).unwrap();
            for n in 0..400 {
                let (thread, open) = (format!("t{n}"), n % 100 == 0);
                let status = if open { "queued" } else { "unsubscribed" };
                if open || finished_stored {
                    conn.execute(
                        "INSERT INTO threads (account_id, id, last_message_at, subject, snippet, \
                         from_display, message_count, unread, starred, has_attachments) \
                         VALUES (?1, ?2, ?3, '', '', '', 1, 0, 0, 0)",
                        params![a, thread, n],
                    )
                    .unwrap();
                }
                upsert_item(
                    &conn,
                    &PluginItem {
                        plugin_id: "auto-unsubscribe".into(),
                        folder_id: "queue".into(),
                        account_id: a,
                        thread_id: thread,
                        message_id: None,
                        status: status.into(),
                        summary: String::new(),
                        detail_url: None,
                        metadata_json: "{}".into(),
                        created_at: n,
                        updated_at: n,
                    },
                )
                .unwrap();
            }
            let counted = count_folder(&conn, "auto-unsubscribe", "queue", None, true).unwrap();
            // The statement count_folder ran stays in the cache.
            let stmt = conn.prepare_cached(&count_sql(true)).unwrap();
            (counted, stmt.get_status(rusqlite::StatementStatus::VmStep))
        };
        let (stored, missing) = (badge(true), badge(false));
        assert_eq!(stored.0, 4);
        assert_eq!(
            stored, missing,
            "(count, steps) with and without the finished conversations"
        );
    }
}
