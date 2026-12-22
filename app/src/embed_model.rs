//! The on-device embedding model for search by meaning: BAAI
//! bge-small-en-v1.5, the Norvi searcher's mini model, run here so mail
//! never leaves this computer. Only Norvi builds carry it; every other
//! build answers `None` and search stays keyword-only.

use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "packaging-norvi")]
use std::sync::Mutex;

use mailrs_sync::embed::Embedder;

/// Passages embedded at once. The model's runtime keeps the largest working
/// memory it ever needed, and that grows with this number: one long message
/// embedded in a single call left more than a gigabyte behind.
#[cfg(feature = "packaging-norvi")]
const BATCH: usize = 8;

/// Loads the model from `cache_dir`, downloading it there first when it
/// is absent (about 130 MB, once). Blocking CPU work: callers run it off
/// the async runtime. `None` when this build carries no model or it
/// would not load — search by meaning then simply stays off.
#[cfg(feature = "packaging-norvi")]
pub fn load(cache_dir: PathBuf) -> Option<Arc<dyn Embedder>> {
    match Real::load(cache_dir) {
        Ok(model) => Some(Arc::new(model)),
        Err(err) => {
            tracing::warn!(%err, "the search-by-meaning model would not load");
            None
        }
    }
}

/// Loads the model. This build carries none.
#[cfg(not(feature = "packaging-norvi"))]
pub fn load(_cache_dir: PathBuf) -> Option<Arc<dyn Embedder>> {
    None
}

#[cfg(feature = "packaging-norvi")]
struct Real {
    model: Mutex<fastembed::TextEmbedding>,
}

#[cfg(feature = "packaging-norvi")]
impl Real {
    fn load(cache_dir: PathBuf) -> Result<Self, String> {
        let options = fastembed::InitOptions::new(fastembed::EmbeddingModel::BGESmallENV15)
            .with_cache_dir(cache_dir)
            .with_show_download_progress(false);
        let model = fastembed::TextEmbedding::try_new(options).map_err(|err| err.to_string())?;
        Ok(Real {
            model: Mutex::new(model),
        })
    }
}

#[cfg(feature = "packaging-norvi")]
impl Embedder for Real {
    fn embed(&self, passages: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let model = self.model.lock().expect("embedding model poisoned");
        let mut vectors = Vec::with_capacity(passages.len());
        for batch in passages.chunks(BATCH) {
            let batch = model.embed(batch.to_vec(), None);
            vectors.extend(batch.map_err(|err| err.to_string())?);
        }
        Ok(vectors)
    }

    fn embed_query(&self, text: &str) -> Result<Option<Vec<f32>>, String> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.embed(&[format!(
            "Represent this sentence for searching relevant passages: {text}"
        )])
        .map(|vectors| vectors.into_iter().next())
    }
}

#[cfg(all(test, feature = "packaging-norvi"))]
mod tests {
    use mailrs_sync::embed::Embedder as _;

    /// Loads the real model (downloading it once) and checks its shape.
    /// Ignored by default: it needs the network and about 130 MB.
    #[test]
    #[ignore = "downloads the embedding model"]
    fn the_real_model_ranks_a_paraphrase_ahead_of_unrelated_mail() {
        let temporary = tempfile::tempdir().unwrap();
        let dir = std::env::var_os("MAILRS_TEST_MODEL_CACHE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| temporary.path().to_path_buf());
        let model = super::Real::load(dir).expect("the model loads");
        let vectors = model
            .embed(&[
                "Your hotel reservation is confirmed. The booking is at the Harbor Inn from Monday to Thursday.".into(),
                "The vendor sent its quarterly invoices. Please update the spreadsheet before Friday.".into(),
            ])
            .expect("the passages embed");
        let query = model
            .embed_query("where did we reserve a room for the trip")
            .unwrap()
            .unwrap();
        assert_eq!(query.len(), mailrs_store::embeddings::DIM);
        let [relevant, unrelated] = vectors.as_slice() else {
            panic!("expected two vectors")
        };
        let relevant = mailrs_store::embeddings::cosine(&query, relevant);
        let unrelated = mailrs_store::embeddings::cosine(&query, unrelated);
        assert!(
            relevant >= 0.60 && relevant > unrelated,
            "hotel {relevant:.3}, invoices {unrelated:.3}"
        );
        // More passages than one batch holds: one vector each, in order.
        let passages: Vec<String> = (0..=super::BATCH)
            .map(|n| format!("Invoice number {n}"))
            .collect();
        let vectors = model.embed(&passages).expect("the passages embed");
        assert_eq!(vectors.len(), passages.len());
        let last = model.embed(&passages[super::BATCH..]).unwrap();
        assert_eq!(vectors[super::BATCH..], last);
    }
}
