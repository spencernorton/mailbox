//! Mail older than the sync window, read into the search index a page at a
//! time so search covers the whole mailbox, not only what the store holds.

use mailrs_store::search;

use super::AccountSync;
use crate::{BackendError, SyncError};

impl AccountSync {
    /// Reads one page of the account's older mail into the search index
    /// and says whether more waits. A server that cannot page its mail
    /// with words, or a store that keeps all mail, has nothing to read.
    /// A cursor the server no longer takes starts again from the newest;
    /// what the index already holds is skipped.
    pub(crate) async fn older_mail_step(&self) -> Result<bool, SyncError> {
        if self.mail.capabilities().local_mailboxes {
            return Ok(false);
        }
        let account_id = self.account_id;
        let (cursor, done) = self
            .db
            .read(move |c| search::history(c, account_id))
            .await?;
        if done {
            return Ok(false);
        }
        let page = match self
            .mail
            .older_mail(self.window_days, cursor.as_deref())
            .await
        {
            Ok(page) => page,
            Err(BackendError::Unsupported) => {
                self.db
                    .write(move |c| search::set_history(c, account_id, None, true))
                    .await?;
                return Ok(false);
            }
            Err(BackendError::StateLost) => {
                self.db
                    .write(move |c| search::set_history(c, account_id, None, false))
                    .await?;
                return Ok(true);
            }
            Err(err) => return Err(err.into()),
        };
        let more = page.next.is_some();
        self.db
            .write(move |c| {
                search::add_kept(c, account_id, &page.mail)?;
                search::set_history(c, account_id, page.next.as_deref(), page.next.is_none())
            })
            .await?;
        self.index_took_words();
        Ok(more)
    }
}
