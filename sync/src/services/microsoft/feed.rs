//! The change feed: each synced folder's delta link, as JSON in the
//! account's sync state. A delta entry is the message as it stands, so each
//! becomes a gain of every place and mark it has and a loss of every mark it
//! lacks. A move shows as a removal in one folder and an addition in
//! another under the same id; a removal with no addition beside it is
//! asked about, since the message may have moved to a folder this look did
//! not read.
//!
//! Multiple due folders are read together through Graph `$batch` so a
//! multi-folder look pays one HTTP round-trip per 20 folders instead of one
//! per folder. Between full sweeps, a single lightweight `mailFolders` count
//! probe catches arrivals in non-Inbox folders (such as Exchange-rule-filed
//! mail) ahead of the periodic sweep.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use mailrs_domain::mailbox::keyword::{FLAGGED, SEEN};
use mailrs_domain::{Membership, Role, category};
use mailrs_graph::{DeltaQuery, GraphError, Message};
use serde::{Deserialize, Serialize};

use super::{GraphApi, Microsoft, backend, tag_id, window_since};
use crate::BackendError;
use crate::services::{Changes, RemoteChange, SyncState};

/// The most delta pages one look reads from one folder: a thousand
/// messages, after which the next look carries on from the link.
const PAGES_PER_LOOK: usize = 20;

/// Where each synced folder's delta stands.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct MicrosoftState {
    #[serde(default)]
    pub folders: BTreeMap<String, String>,
    /// The window, in days, the folders' rounds started over. A delta
    /// link keeps the window it began with, so a round started for 30 days
    /// never reports a change to older mail; `None` in a state from before
    /// this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<i64>,
    /// The Inbox cursor has no date filter. Older states lack this flag
    /// and need a fresh round to repair the marks of retained old mail.
    #[serde(default)]
    pub whole_inbox: bool,
    /// The unfiltered repair runs beside the old live feed, so pending
    /// removals and arrivals still reach the store while it pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_repair: Option<Left>,
    /// Each folder's total and unread count at the last listing, kept so a
    /// restart can tell which folders changed while the app was closed.
    #[serde(default)]
    pub counts: BTreeMap<String, (u64, u64)>,
    /// The folders a person opened. A folder read once because its counts
    /// changed has a link in `folders` too, and is not one of them. `None`
    /// in a state from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followed: Option<BTreeSet<String>>,
}

impl MicrosoftState {
    fn read(state: &SyncState) -> Result<MicrosoftState, BackendError> {
        serde_json::from_str(state.as_str()).map_err(|_| BackendError::StateLost)
    }

    fn written(&self) -> SyncState {
        SyncState::new(serde_json::to_string(self).unwrap_or_default())
    }
}

/// Where a folder's read stopped.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Left {
    /// The round ended; the next look starts a new one from here.
    Delta(String),
    /// Pages remain; the next look carries on from here.
    Next(String),
}

impl Left {
    fn link(self) -> String {
        match self {
            Left::Delta(link) | Left::Next(link) => link,
        }
    }
}

/// Active per-folder cursor during a batched multi-folder delta sweep.
struct ActiveFolder {
    folder: String,
    link: Option<String>,
    to_the_end: bool,
    pages: usize,
}

/// Outcome of reading a folder batch.
struct BatchRead {
    finished: Vec<(String, Left)>,
    gone: Vec<String>,
}

impl<G: GraphApi> Microsoft<G> {
    /// The window's start as Graph reads a time. All mail starts at the
    /// epoch, since a delta round needs a start to filter on.
    pub(super) fn window_start(&self) -> String {
        window_since(self.settings().window_days).unwrap_or_else(|| "1970-01-01T00:00:00Z".into())
    }

    /// Restores any previously followed non-role folders recorded in the
    /// persisted sync state so custom folders keep syncing across restarts.
    /// An older state names them by their links alone.
    fn restore_followed(&self, state: &MicrosoftState) {
        let mut known = self.known();
        let linked = || state.folders.keys().cloned().collect();
        for folder_id in &state.followed.clone().unwrap_or_else(linked) {
            let is_role = known.roles.values().any(|role_id| role_id == folder_id);
            if !is_role && known.names.contains_key(folder_id) {
                known.followed.insert(folder_id.clone());
            }
        }
    }

    fn map_graph_err(&self, err: GraphError) -> BackendError {
        if matches!(err, GraphError::Throttled { .. }) {
            self.note_throttled();
        }
        backend(err)
    }

    pub(super) async fn feed(&self, since: Option<&SyncState>) -> Result<Changes, BackendError> {
        let state = since.map(MicrosoftState::read).transpose()?;
        if let Some(state) = &state {
            let listed = self.known().listed;
            if !listed {
                // After a restart the saved counts are what the first
                // listing compares with, so mail a rule filed while the
                // app was closed still arrives.
                {
                    let mut known = self.known();
                    for (id, (total, unread)) in &state.counts {
                        known.totals.insert(id.clone(), *total);
                        known.unreads.insert(id.clone(), *unread);
                    }
                }
                self.list_mailboxes().await?;
            } else if self.relist_due() {
                // The folder counts say which other folders got mail. A
                // failed listing leaves the last known folders and counts,
                // so the Inbox and the role folders are still read.
                if let Err(err) = self.list_mailboxes().await {
                    tracing::warn!(%err, "listing the folders failed; using the last listing");
                }
            }
            self.restore_followed(state);
        }
        let synced = self.synced().await?;
        let Some(mut state) = state else {
            let out = self.feed_start(synced).await?;
            self.note_poll_ok();
            return Ok(out);
        };
        let inbox = self.known().roles.get(&Role::Inbox).cloned();
        let repairing = inbox.as_deref().filter(|_| !state.whole_inbox);
        let mut repair_changes = Vec::new();
        let repaired = if let Some(folder) = repairing {
            let (mut removed, mut present) = (Vec::new(), Vec::new());
            let left = self
                .read_folder(
                    folder,
                    state.inbox_repair.take().map(Left::link),
                    &mut removed,
                    &mut present,
                )
                .await?;
            repair_changes = self
                .changes_from(removed, present)
                .await?
                .into_iter()
                .map(|change| match change {
                    RemoteChange::Gained {
                        id, memberships, ..
                    } => RemoteChange::Refresh { id, memberships },
                    other => other,
                })
                .collect();
            Some(left)
        } else {
            None
        };
        // The window changed since the rounds began: they start again over
        // the window now kept, so later looks report changes to the mail it
        // newly reaches. They start before this look reads the old rounds,
        // so mail arriving meanwhile is in the old rounds' changes or the
        // new rounds' next ones. The windowed folders' old rounds are
        // read to their ends before their links go. The Inbox keeps its
        // unfiltered round.
        let days = self.settings().window_days;
        let restarted = match state.days {
            Some(began) if crate::window_reach(began) != crate::window_reach(days) => {
                tracing::info!("the window changed; starting each folder's delta again");
                let windowed = synced
                    .iter()
                    .filter(|folder| Some(*folder) != inbox.as_ref())
                    .cloned()
                    .collect();
                Some(self.feed_start(windowed).await?.state)
            }
            _ => None,
        };
        let due = match restarted {
            Some(_) => super::cadence::Due {
                folders: synced.clone(),
                slow: true,
                probe_counts: false,
                requested: self.known().full_check_requested,
            },
            None => self.due(synced.clone()),
        };
        let mut due_folders = due.folders;
        let mut probed_counts: Vec<(String, u64, u64)> = Vec::new();
        if due.probe_counts {
            match self.graph().folders(None, None).await {
                Ok(page) => {
                    let known = self.known();
                    for folder in page.value {
                        if !synced.contains(&folder.id) || Some(&folder.id) == inbox.as_ref() {
                            continue;
                        }
                        let changed = known.totals.get(&folder.id)
                            != Some(&folder.total_item_count)
                            || known.unreads.get(&folder.id) != Some(&folder.unread_item_count);
                        if changed {
                            probed_counts.push((
                                folder.id.clone(),
                                folder.total_item_count,
                                folder.unread_item_count,
                            ));
                            if !due_folders.contains(&folder.id) {
                                due_folders.push(folder.id);
                            }
                        }
                    }
                }
                // As with the listing above, the Inbox is still read.
                Err(err) => {
                    tracing::warn!(%err, "counting the folders failed; looking at the Inbox alone");
                }
            }
        }
        let (mut removed, mut present) = (Vec::new(), Vec::new());
        let mut inbox_caught_up = false;
        let mut read_to_the_end = Vec::new();
        let mut active = Vec::with_capacity(due_folders.len());
        for folder in due_folders {
            let start = state.folders.get(&folder).cloned();
            if repairing.is_some() && Some(&folder) == inbox.as_ref() && start.is_none() {
                inbox_caught_up = true;
                continue;
            }
            let to_the_end =
                restarted.is_some() && start.is_some() && Some(&folder) != inbox.as_ref();
            active.push(ActiveFolder {
                folder,
                link: start,
                to_the_end,
                pages: 0,
            });
        }
        let batch = self
            .read_folders_batched(active, inbox.as_deref(), &mut removed, &mut present)
            .await?;
        for (folder, left) in batch.finished {
            if Some(&folder) == inbox.as_ref() {
                inbox_caught_up = matches!(left, Left::Delta(_));
            }
            if matches!(left, Left::Delta(_)) {
                read_to_the_end.push(folder.clone());
            }
            state.folders.insert(folder, left.link());
        }
        // A folder deleted elsewhere: stop following it and list the folders
        // again, so the store drops it.
        if !batch.gone.is_empty() {
            tracing::warn!(
                count = batch.gone.len(),
                "a synced folder is gone; no longer following it"
            );
            {
                let mut known = self.known();
                for folder in &batch.gone {
                    state.folders.remove(folder);
                    known.followed.remove(folder);
                    known.moved.remove(folder);
                }
            }
            self.list_mailboxes().await?;
        }
        if let Some(repaired) = repaired {
            match repaired {
                Left::Delta(link) if inbox_caught_up => {
                    if let Some(inbox) = &inbox {
                        state.folders.insert(inbox.clone(), link);
                    }
                    state.whole_inbox = true;
                }
                left => state.inbox_repair = Some(left),
            }
        }
        // Replay the live feed after the repair, so a newer mark or move
        // takes precedence over the snapshot on the same look. Mark the slow
        // poll / count probe done only after `changes_from` succeeds; otherwise
        // a failure there drops the unsaved delta links while skipping the
        // non-Inbox folders on retry.
        let mut changes = repair_changes;
        changes.extend(self.changes_from(removed, present).await?);
        // A folder marked by its counts is read once; a later change to
        // them marks it again.
        self.known().moved.retain(|f| !read_to_the_end.contains(f));
        if due.slow {
            self.slow_poll_done(due.requested);
        } else if due.probe_counts {
            if !probed_counts.is_empty() {
                let mut known = self.known();
                for (id, total, unread) in probed_counts {
                    known.totals.insert(id.clone(), total);
                    known.unreads.insert(id, unread);
                }
            }
            self.count_probe_done();
        }
        self.note_poll_ok();
        let state = match restarted {
            Some(restarted) => {
                let mut restarted = MicrosoftState::read(&restarted)?;
                // The Inbox has no window filter. Keep its progress,
                // including a repair round that still has pages to read.
                if let Some(inbox) = inbox
                    && let Some(link) = state.folders.remove(&inbox)
                {
                    restarted.folders.insert(inbox, link);
                }
                restarted.whole_inbox = state.whole_inbox;
                restarted.inbox_repair = state.inbox_repair;
                restarted.counts = self.counts();
                restarted.followed = Some(self.known().followed.clone());
                restarted.written()
            }
            None => {
                state.days = Some(days);
                state.counts = self.counts();
                state.followed = Some(self.known().followed.clone());
                state.written()
            }
        };
        Ok(Changes { changes, state })
    }

    fn counts(&self) -> BTreeMap<String, (u64, u64)> {
        let known = self.known();
        known
            .totals
            .iter()
            .map(|(id, total)| {
                (
                    id.clone(),
                    (*total, known.unreads.get(id).copied().unwrap_or(0)),
                )
            })
            .collect()
    }

    /// Where every synced folder stands now, with no changes: each first
    /// round read to its end and thrown away but its link, batched across
    /// folders so bootstrap pays minimal round-trips.
    async fn feed_start(&self, synced: Vec<String>) -> Result<Changes, BackendError> {
        let mut state = MicrosoftState {
            days: Some(self.settings().window_days),
            whole_inbox: true,
            counts: self.counts(),
            followed: Some(self.known().followed.clone()),
            ..MicrosoftState::default()
        };
        let inbox = self.known().roles.get(&Role::Inbox).cloned();
        let active: Vec<ActiveFolder> = synced
            .into_iter()
            .map(|folder| ActiveFolder {
                folder,
                link: None,
                to_the_end: true,
                pages: 0,
            })
            .collect();
        let (mut removed, mut present) = (Vec::new(), Vec::new());
        let batch = self
            .read_folders_batched(active, inbox.as_deref(), &mut removed, &mut present)
            .await?;
        for (folder, left) in batch.finished {
            state.folders.insert(folder, left.link());
        }
        Ok(Changes {
            changes: Vec::new(),
            state: state.written(),
        })
    }

    /// Reads one or more folders using batched Graph delta calls. When only
    /// one folder is active (the common fast Inbox tick), `message_deltas`
    /// issues a direct GET with zero `$batch` overhead.
    async fn read_folders_batched(
        &self,
        mut active: Vec<ActiveFolder>,
        inbox: Option<&str>,
        removed: &mut Vec<(String, String)>,
        present: &mut Vec<(String, Message)>,
    ) -> Result<BatchRead, BackendError> {
        let since = self.window_start();
        let mut finished = Vec::with_capacity(active.len());
        let mut gone = Vec::new();
        while !active.is_empty() {
            let queries: Vec<DeltaQuery> = active
                .iter()
                .map(|entry| {
                    let is_inbox = inbox.is_some_and(|id| id == entry.folder);
                    DeltaQuery {
                        folder: entry.folder.clone(),
                        link: entry.link.clone(),
                        received_since: (entry.link.is_none() && !is_inbox).then(|| since.clone()),
                    }
                })
                .collect();
            let answers = self
                .graph()
                .message_deltas(&queries)
                .await
                .map_err(|err| self.map_graph_err(err))?;
            let mut next_round = Vec::new();
            for (mut entry, answer) in active.into_iter().zip(answers) {
                match answer {
                    Ok(page) => {
                        for message in page.value {
                            match message.removed.is_some() {
                                true => removed.push((entry.folder.clone(), message.id)),
                                false => present.push((entry.folder.clone(), message)),
                            }
                        }
                        entry.pages += 1;
                        match (page.next_link, page.delta_link) {
                            (Some(next), _) => {
                                if !entry.to_the_end && entry.pages >= PAGES_PER_LOOK {
                                    finished.push((entry.folder, Left::Next(next)));
                                } else {
                                    entry.link = Some(next);
                                    next_round.push(entry);
                                }
                            }
                            (None, Some(delta)) => {
                                finished.push((entry.folder, Left::Delta(delta)));
                            }
                            (None, None) => return Err(BackendError::StateLost),
                        }
                    }
                    Err(GraphError::NotFound) if inbox != Some(entry.folder.as_str()) => {
                        gone.push(entry.folder);
                    }
                    Err(err) => return Err(self.map_graph_err(err)),
                }
            }
            active = next_round;
        }
        Ok(BatchRead { finished, gone })
    }

    /// Reads `folder` from `start` for at most [`PAGES_PER_LOOK`] pages.
    /// Used by the legacy unfiltered Inbox repair path.
    async fn read_folder(
        &self,
        folder: &str,
        start: Option<String>,
        removed: &mut Vec<(String, String)>,
        present: &mut Vec<(String, Message)>,
    ) -> Result<Left, BackendError> {
        let since = self.window_start();
        let is_inbox = self
            .known()
            .roles
            .get(&Role::Inbox)
            .is_some_and(|id| id == folder);
        let received_since = (!is_inbox).then_some(since.as_str());
        let mut link = start;
        for _ in 0..PAGES_PER_LOOK {
            let page = self
                .graph()
                .message_delta(folder, link.as_deref(), received_since)
                .await
                .map_err(|err| self.map_graph_err(err))?;
            for message in page.value {
                match message.removed.is_some() {
                    true => removed.push((folder.to_string(), message.id)),
                    false => present.push((folder.to_string(), message)),
                }
            }
            match (page.next_link, page.delta_link) {
                (Some(next), _) => link = Some(next),
                (None, Some(delta)) => return Ok(Left::Delta(delta)),
                (None, None) => return Err(BackendError::StateLost),
            }
        }
        link.map(Left::Next).ok_or(BackendError::StateLost)
    }

    async fn changes_from(
        &self,
        removed: Vec<(String, String)>,
        present: Vec<(String, Message)>,
    ) -> Result<Vec<RemoteChange>, BackendError> {
        let here: HashSet<&str> = present.iter().map(|(_, m)| m.id.as_str()).collect();
        let mut changes = Vec::new();
        let mut unpaired = Vec::new();
        for (folder, id) in removed {
            match here.contains(id.as_str()) {
                // Moved between two folders this look read.
                true => changes.push(RemoteChange::Lost {
                    id,
                    memberships: vec![Membership::Mailbox(folder)],
                }),
                false => unpaired.push((folder, id)),
            }
        }
        for (folder, message) in &present {
            changes.extend(self.restated(message, folder));
        }
        if unpaired.is_empty() {
            return Ok(changes);
        }
        let ids: Vec<String> = unpaired.iter().map(|(_, id)| id.clone()).collect();
        let answers = self
            .graph()
            .messages(&ids)
            .await
            .map_err(|err| self.map_graph_err(err))?;
        for ((folder, id), answer) in unpaired.into_iter().zip(answers) {
            match answer {
                Ok(message) => {
                    let now_in = message.parent_folder_id.clone().unwrap_or_default();
                    // Still here: it left the round's window, nothing more.
                    if now_in == folder {
                        continue;
                    }
                    // Exchange Online keeps a deleted message in Recoverable
                    // Items, outside the folder tree, and still answers for
                    // it. Nothing reads that folder, so a move there is a
                    // delete. A folder made since the last listing gets its
                    // mail back once a listing names it.
                    if !self.known().names.contains_key(&now_in) {
                        changes.push(RemoteChange::Deleted { id });
                        continue;
                    }
                    changes.push(RemoteChange::Lost {
                        id,
                        memberships: vec![Membership::Mailbox(folder)],
                    });
                    changes.extend(self.restated(&message, &now_in));
                }
                Err(GraphError::NotFound) => changes.push(RemoteChange::Deleted { id }),
                // Quarantined after it was stored: it left the folder that
                // reported it and cannot be read, so the store drops it.
                Err(GraphError::AccessDenied { code }) => {
                    super::fetch::skipped(&code);
                    changes.push(RemoteChange::Deleted { id });
                }
                Err(err) => return Err(self.map_graph_err(err)),
            }
        }
        Ok(changes)
    }

    /// `message` as it stands in `folder`: a gain of the folder and of each
    /// mark it carries, a loss of each mark it lacks.
    fn restated(&self, message: &Message, folder: &str) -> Vec<RemoteChange> {
        let known = self.known();
        let thread_id = message
            .conversation_id
            .clone()
            .unwrap_or_else(|| message.id.clone());
        let mut gained = vec![Membership::Mailbox(folder.to_string())];
        let mut lost = Vec::new();
        let mut mark = |on: bool, membership: Membership| match on {
            true => gained.push(membership),
            false => lost.push(membership),
        };
        mark(
            message.is_read == Some(true),
            Membership::Keyword(SEEN.into()),
        );
        mark(message.is_flagged(), Membership::Keyword(FLAGGED.into()));
        mark(
            message.is_other(),
            Membership::Category(category::OTHER.into()),
        );
        let carried: BTreeSet<&str> = message
            .categories
            .iter()
            .flatten()
            .map(String::as_str)
            .collect();
        for (name, id) in &known.tags {
            mark(
                carried.contains(name.as_str()),
                Membership::Mailbox(id.clone()),
            );
        }
        // A category made since the last listing: the engine sees a
        // mailbox it has not listed and lists them again.
        for name in carried.iter().filter(|n| !known.tags.contains_key(**n)) {
            gained.push(Membership::Mailbox(tag_id(name)));
        }
        let mut changes = vec![RemoteChange::Gained {
            id: message.id.clone(),
            thread_id,
            memberships: gained,
        }];
        if !lost.is_empty() {
            changes.push(RemoteChange::Lost {
                id: message.id.clone(),
                memberships: lost,
            });
        }
        changes
    }
}
