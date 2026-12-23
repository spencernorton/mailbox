use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("corrupt value in {column}: {value}")]
    Corrupt { column: &'static str, value: String },
    #[error("the database worker stopped")]
    Closed,
    /// A message tried to take the row of one the server holds, by naming
    /// the same draft. The hold has to be called back first, or the server
    /// sends the message as well.
    #[error("the server holds this message until it is called back")]
    Held,
    #[error("could not copy the mail store before updating it: {0}")]
    SafetyCopy(String),
    /// The store file is empty but a copy taken before a migration lies
    /// beside it, so the empty file is not a new store.
    #[error("the mail store is empty, but {} lies beside it and may hold the mail; to use that copy, give it the empty store's name, and to start afresh, move it elsewhere", .copy.display())]
    EmptyBesideCopy { copy: PathBuf },
    /// A migration failed. The store is as it was before, or, where another
    /// program has it open, holds the steps that went through, and the next
    /// opening goes on from there.
    #[error("could not update the mail store to version {version}; a copy from before is at {}: {reason}", .kept.display())]
    Migration {
        version: usize,
        kept: PathBuf,
        reason: String,
    },
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;
