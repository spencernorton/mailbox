//! The words of mail in the sync window that the search index holds only
//! by its preview. A body comes when a message is opened, so until then a
//! search finds a recent message by its subject, its people and its first
//! lines alone; this reads the rest from the server as plain text, a page
//! at a time, newest first.

use std::sync::atomic::Ordering;

use mailrs_store::search;

use super::AccountSync;
use crate::{BackendError, SyncError};

/// How many messages' text one step asks for.
const WORDS_PAGE: usize = 50;

impl AccountSync {
    /// Reads the text of up to [`WORDS_PAGE`] stored messages that the
    /// search index holds only by their preview into the index, and says
    /// whether more may wait. Each message is asked for once a run, so a
    /// message the server answers with no text, or refuses, is not asked
    /// for again until the next. A server that cannot hand over text, or a
    /// store that keeps all mail, has nothing to read.
    pub(crate) async fn recent_words_step(&self) -> Result<bool, SyncError> {
        if self.mail.capabilities().local_mailboxes
            || self.words_unsupported.load(Ordering::Relaxed)
        {
            return Ok(false);
        }
        let changes = self.index_changes();
        if self.words_rest.holds(changes) {
            return Ok(false);
        }
        let account_id = self.account_id;
        let tried = self
            .words_tried
            .lock()
            .expect("words tried poisoned")
            .clone();
        let ids = self
            .db
            .read(move |c| search::wordless(c, account_id, WORDS_PAGE, &tried))
            .await?;
        if ids.is_empty() {
            self.words_rest.begin(changes);
            return Ok(false);
        }
        let texts = match self.mail.texts_of(&ids).await {
            Ok(texts) => texts,
            Err(BackendError::Unsupported) => {
                self.words_unsupported.store(true, Ordering::Relaxed);
                return Ok(false);
            }
            // The sign-in, the network, the server's own trouble or a
            // request to slow down: the engine waits and this page is asked
            // for again.
            Err(err)
                if err.is_transient()
                    || matches!(
                        err,
                        BackendError::NeedsReauth | BackendError::NeedsPermission
                    ) =>
            {
                return Err(err.into());
            }
            // Anything else would refuse this page again each time; its
            // messages keep their previews this run and the next page goes.
            Err(err) => {
                tracing::debug!(account = account_id, %err, "the server gave no text for a page of mail");
                Vec::new()
            }
        };
        self.words_tried
            .lock()
            .expect("words tried poisoned")
            .extend(ids);
        self.db
            .write(move |c| search::set_words(c, account_id, &texts))
            .await?;
        self.index_took_words();
        Ok(true)
    }
}
