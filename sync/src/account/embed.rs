//! The background embedding step: one waiting document per pass.

use mailrs_store::embeddings;

use super::AccountSync;
use crate::SyncError;
use crate::embed::{Embedder, passages};

impl AccountSync {
    /// Embeds one waiting document of the search index, newest first, and
    /// says whether more wait. One at a time, like body prefetch, so
    /// foreground work takes the machine first; the engine's pacing spaces
    /// the steps. With no embedder this is always at rest.
    pub(crate) async fn embed_step(
        &self,
        embedder: Option<&dyn Embedder>,
    ) -> Result<bool, SyncError> {
        let Some(embedder) = embedder else {
            return Ok(false);
        };
        let changes = self.index_changes();
        if self.embed_rest.holds(changes) {
            return Ok(false);
        }
        let account_id = self.account_id;
        let waiting = self
            .db
            .read(move |c| embeddings::pending(c, account_id, 2))
            .await?;
        let Some(words) = waiting.first().cloned() else {
            self.embed_rest.begin(changes);
            return Ok(false);
        };
        let more = waiting.len() > 1;
        let texts = passages(&words.subject, &words.people, &words.body);
        // A model that will not run (not downloaded yet, no room for it)
        // rests the backlog instead of failing the account's loop; the
        // next pass tries again and search stays keyword-only meanwhile.
        let vectors = match embedder.embed(&texts) {
            Ok(vectors) => vectors,
            Err(err) => {
                tracing::warn!(account = account_id, %err, "could not embed mail for search");
                return Ok(false);
            }
        };
        // Words that changed while the model ran are embedded again later.
        self.db
            .write(move |c| embeddings::put_words(c, &words, &vectors))
            .await?;
        Ok(more)
    }
}
