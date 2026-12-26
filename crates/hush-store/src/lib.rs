mod commit;
mod page;
mod page_media;
mod read;
mod schema;
mod usage;

pub use commit::Recovery;

use hush_core::ids::{ItemId, ThreadId};
#[cfg(doc)]
use hush_core::state::State;
use rusqlite::{Connection, ErrorCode};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const LOG_KEEP: u64 = 5_000;
pub const CATCH_UP_ITEMS: usize = 1_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{} is in use by another process; is a hush daemon already running?", .0.display())]
    AlreadyOpen(PathBuf),
    #[error(
        "the database has version {found} but this hush only knows up to {supported}; update hush"
    )]
    TooNew { found: usize, supported: usize },
    #[error("thread {0} does not exist")]
    UnknownThread(ThreadId),
    #[error("that page revision no longer exists")]
    UnknownRevision,
    #[error("that attachment is not available in this thread")]
    UnknownAttachment,
    #[error("the page has changed since it was opened")]
    OutdatedPage,
    #[error("the page exceeds 256 KiB")]
    PageTooLarge,
    #[error("the agent does not belong to this thread")]
    InvalidPageAgent,
    #[error("streamed text does not fit item {0}")]
    BadDelta(ItemId),
    #[error("cannot convert {what}: {source}")]
    Json {
        what: String,
        source: serde_json::Error,
    },
    #[error("the database holds an unknown {what}: `{value}`")]
    Unknown { what: &'static str, value: String },
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
pub struct Store {
    conn: Connection,
    synced: Instant,
    syncing: bool,
    unpruned: u64,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let opened = Connection::open(path)
            .map_err(Error::from)
            .and_then(Self::start);
        opened.map_err(|e| match e {
            Error::Sqlite(e) if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                Error::AlreadyOpen(path.into())
            }
            e => e,
        })
    }

    pub fn in_memory() -> Result<Self> {
        Self::start(Connection::open_in_memory()?)
    }

    fn start(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_millis(100))?;
        conn.set_prepared_statement_cache_capacity(64);
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        schema::migrate(&mut conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "checkpoint_fullfsync", true)?;
        Ok(Self {
            conn,
            synced: Instant::now(),
            syncing: true,
            unpruned: LOG_KEEP,
        })
    }
}

fn encode(what: &str, value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|source| Error::Json {
        what: what.into(),
        source,
    })
}

fn decode<T: serde::de::DeserializeOwned>(json: &str, what: impl FnOnce() -> String) -> Result<T> {
    serde_json::from_str(json).map_err(|source| Error::Json {
        what: what(),
        source,
    })
}
