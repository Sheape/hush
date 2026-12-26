//! Snapshots, catching up, transcripts and search.

use crate::{CATCH_UP_ITEMS, Error, Result, Store, decode, usage};
use hush_core::{
    event::{Event, Sequenced},
    ids::*,
    state::State,
    transcript::Item,
};
use hush_protocol::SearchHit;
use rusqlite::{Connection, params};

impl Store {
    /// A random id made with the database.
    pub fn id(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("SELECT id FROM meta", [], |r| r.get(0))?)
    }

    /// The current state without transcripts, and the `seq` it is current to.
    pub fn snapshot(&self) -> Result<(u64, State)> {
        let (seq, _) = position(&self.conn)?;
        let mut state = State::default();
        // In insertion order, because `State::limits` is a list and clients build
        // theirs in that order.
        let mut stmt = self
            .conn
            .prepare_cached("SELECT event, kind, id FROM entities ORDER BY rowid")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (kind, id): (String, String) = (row.get(1)?, row.get(2)?);
            let event: Event = decode(text(row, 0)?, || format!("stored {kind} {id}"))?;
            state
                .apply(event)
                .expect("only item deltas can diverge, and entities are never those");
        }
        state.usage = usage::totals(&self.conn)?;
        Ok((seq, state))
    }

    /// What a client that has everything up to `seq` still needs. `None` means it
    /// must take a [`Store::snapshot`]: the log no longer reaches back that far, or
    /// `seq` is from another database.
    ///
    /// Items come as whole values under the `seq` of their latest change, so the
    /// numbers may have gaps; see the crate documentation. An item whose text grew
    /// since event `seq` is included even if nothing else happened, because the
    /// client may have missed some of that text.
    pub fn events_since(&self, seq: u64) -> Result<Option<Vec<Sequenced>>> {
        let (head, floor) = position(&self.conn)?;
        if seq < floor || seq > head {
            return Ok(None);
        }
        let changed = self
            .conn
            .prepare_cached(
                "SELECT n, max(seq) FROM (
                     SELECT n, seq FROM items WHERE seq > ?1
                     UNION ALL SELECT item, seq FROM chunks WHERE seq >= ?1
                 ) GROUP BY n LIMIT ?2",
            )?
            .query_map(params![seq, CATCH_UP_ITEMS + 1], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<Result<Vec<(i64, u64)>, _>>()?;
        if changed.len() > CATCH_UP_ITEMS {
            return Ok(None);
        }

        let mut events = vec![];
        for (n, seq) in changed {
            let item = load_item(&self.conn, n)?;
            events.push(Sequenced {
                seq,
                event: Event::Item { item },
            });
        }
        let mut stmt = self
            .conn
            .prepare_cached("SELECT event, seq FROM log WHERE seq > ?1")?;
        let mut rows = stmt.query([seq])?;
        while let Some(row) = rows.next()? {
            let seq = row.get(1)?;
            let event = decode(text(row, 0)?, || format!("logged event {seq}"))?;
            events.push(Sequenced { seq, event });
        }
        events.sort_by_key(|e| e.seq);
        Ok(Some(events))
    }

    pub fn item(&self, thread: ThreadId, id: ItemId) -> Result<Option<Item>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT n FROM items WHERE thread = ?1 AND id = ?2")?;
        let mut rows = stmt.query(params![thread.to_string(), id.to_string()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        load_item(&self.conn, row.get(0)?).map(Some)
    }

    /// Up to `limit` items of a thread, in id order: the newest ones, or the newest
    /// ones older than `before`. For the next page, pass the first id of this one.
    pub fn transcript(
        &self,
        thread: ThreadId,
        before: Option<ItemId>,
        limit: usize,
    ) -> Result<Vec<Item>> {
        let mut page = self
            .conn
            .prepare_cached(
                "SELECT n FROM items WHERE thread = ?1 AND (?2 IS NULL OR id < ?2)
                 ORDER BY id DESC LIMIT ?3",
            )?
            .query_map(
                params![thread.to_string(), before.map(|b| b.to_string()), limit],
                |r| r.get(0),
            )?
            .map(|n| load_item(&self.conn, n?))
            .collect::<Result<Vec<_>>>()?;
        page.reverse();
        Ok(page)
    }

    /// Prompts and finished assistant text containing every word of `text`, best
    /// match first. The last word also matches longer words, for searching while
    /// typing. The snippet is plain text around the match, cut with `…`.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let Some(query) = literal_query(text) else {
            return Ok(vec![]);
        };
        self.conn
            .prepare_cached(
                "SELECT i.thread, i.id, snippet(search, 0, '', '', '…', 24)
                 FROM search JOIN items i ON i.n = search.rowid
                 WHERE search MATCH ?1 ORDER BY rank LIMIT ?2",
            )?
            .query_map(params![query, limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .map(|row| {
                let (thread, item, snippet): (String, String, String) = row?;
                Ok(SearchHit {
                    thread: id("thread id", &thread)?,
                    item: id("item id", &item)?,
                    snippet,
                })
            })
            .collect()
    }
}

/// Words of a search that count. FTS5 takes many seconds over a pasted document.
const SEARCH_WORDS: usize = 64;

/// `text` as FTS5 string literals, in which only the quote is special. `None` if
/// there is nothing to look for. FTS5 stops reading at a NUL, so control characters
/// separate words like spaces do.
fn literal_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .take(SEARCH_WORDS)
        .map(|w| format!("\"{}\"", w.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" ") + "*")
}

/// The last `seq` handed out, and the newest one the log no longer has.
pub(crate) fn position(conn: &Connection) -> Result<(u64, u64)> {
    Ok(conn
        .prepare_cached("SELECT seq, log_floor FROM meta")?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?)
}

/// Items that are streaming or whose tool call is running, oldest first.
pub(crate) fn open_items(conn: &Connection) -> Result<Vec<Item>> {
    conn.prepare("SELECT n FROM items WHERE open ORDER BY n")?
        .query_map([], |r| r.get(0))?
        .map(|n| load_item(conn, n?))
        .collect()
}

/// An item with the text streamed since it was last written whole.
fn load_item(conn: &Connection, n: i64) -> Result<Item> {
    let mut stmt = conn.prepare_cached("SELECT json FROM items WHERE n = ?1")?;
    let mut rows = stmt.query([n])?;
    let row = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    let mut item: Item = decode(text(row, 0)?, || format!("stored item number {n}"))?;

    if let Some(body) = item.body.stream_text_mut() {
        let mut stmt =
            conn.prepare_cached("SELECT text FROM chunks WHERE item = ?1 ORDER BY text_end")?;
        let mut rows = stmt.query([n])?;
        while let Some(row) = rows.next()? {
            body.push_str(text(row, 0)?);
        }
    }
    Ok(item)
}

/// Borrow a text column, sparing a copy of what can be large.
fn text<'a>(row: &'a rusqlite::Row<'_>, column: usize) -> Result<&'a str> {
    let value = row.get_ref(column)?;
    Ok(value.as_str().map_err(rusqlite::Error::from)?)
}

pub(crate) fn id<T: std::str::FromStr>(what: &'static str, value: &str) -> Result<T> {
    value.parse().map_err(|_| Error::Unknown {
        what,
        value: value.into(),
    })
}
