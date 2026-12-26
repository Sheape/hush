//! The daemon's persistence: one SQLite file, one writer, plain SQL.
//!
//! # What is stored
//!
//! Clients replicate by whole-value upserts, so the store keeps the *current* value
//! of everything plus enough recent history for a client to catch up:
//!
//! - `entities` holds, for each project, thread, agent and so on, the event that
//!   last set it. A snapshot is those events folded with [`State::apply`], the same
//!   function clients use, so the two cannot disagree.
//! - `log` holds recent events for [`Store::metadata_since`] and [`Store::events_since`],
//!   bounded to [`LOG_KEEP`] rows.
//! - `items` and `chunks` hold transcripts, `search` their full-text index.
//! - `usage` holds one row per usage record, kept even when its thread is deleted.
//!   Totals are always summed from it.
//!
//! Every event takes the next `seq`, logged or not, except streaming text.
//!
//! # Streaming text
//!
//! Text arrives many times a second per agent, so a delta neither rewrites its
//! item, nor enters the log, nor takes a `seq`. It becomes one small row in
//! `chunks`; reading an item appends its chunks to the stored JSON; the next `Item`
//! upsert replaces the JSON and deletes the chunks.
//!
//! Item upserts stay out of the log for the same reason: they can be large and
//! repeat what `items` holds. An item instead remembers the `seq` at which it last
//! changed, and a chunk the `seq` it followed. Catching up sends each item that
//! changed once, as it is now. So a replay skips an item's intermediate values and
//! has gaps in its numbering, but folding it always ends at the current state.
//!
//! # Durability
//!
//! Each commit is one SQLite transaction, so a crash leaves all of it or none. If
//! only the process dies, nothing committed is lost. For a power cut, commits wait
//! for the disk, except that commits of only text do so at most once a second:
//! they can lose about the last second of text and nothing else. On macOS the drive
//! may keep what it was told to write in its own cache for a few seconds, and hush
//! does not wait for that: it would hold up everything else on each commit. So after
//! a power cut a `seq` may be given out again, and clients must not catch up across
//! a restart of the daemon.
//!
//! # One daemon per file
//!
//! The connection holds SQLite's exclusive lock until it closes. A second
//! [`Store::open`] fails with [`Error::AlreadyOpen`], and so does the `sqlite3`
//! shell: stop the daemon, or copy the file and its `-wal`, to look inside.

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

/// Events kept for clients to catch up from.
pub const LOG_KEEP: u64 = 5_000;
/// [`Store::events_since`] gives up after this many items. Connections that reopen
/// their threads use [`Store::metadata_since`] and skip items altogether.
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
    /// The item is missing, is of a kind without streaming text, or its stored text
    /// is shorter than the delta's offset.
    #[error("streamed text does not fit item {0}")]
    BadDelta(ItemId),
    #[error("cannot convert {what}: {source}")]
    Json {
        what: String,
        source: serde_json::Error,
    },
    /// A stored value this version does not know.
    #[error("the database holds an unknown {what}: `{value}`")]
    Unknown { what: &'static str, value: String },
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
pub struct Store {
    conn: Connection,
    /// When a commit last waited for the disk.
    synced: Instant,
    /// Whether commits currently wait for the disk (`PRAGMA synchronous`).
    syncing: bool,
    /// Log rows added since the log was last pruned.
    unpruned: u64,
}

impl Store {
    /// Open the database at `path`, creating or migrating it as needed. The
    /// directory must exist.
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
        // Set before the first read, so that read takes the lock and keeps it.
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        schema::migrate(&mut conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        // On macOS a plain fsync may leave data in the drive's cache. Checkpoints
        // are rare enough to pay for the real thing, and they must not be reordered.
        conn.pragma_update(None, "checkpoint_fullfsync", true)?;
        Ok(Self {
            conn,
            synced: Instant::now(),
            syncing: true,
            // Unknown, so have the first commit prune.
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
