//! Everything that changes the database.

use crate::{Error, LOG_KEEP, Result, Store, encode, read, usage};
use hush_core::{
    agent::AgentStatus,
    event::{Event, Sequenced},
    ids::*,
    time::Timestamp,
    transcript::{Item, ItemBody, ToolStatus},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fmt::Display,
    time::{Duration, Instant},
};

/// How long streamed text may wait before a commit forces it to disk.
const SYNC_EVERY: Duration = Duration::from_secs(1);
/// Prune in batches, so that most commits do not pay for it.
const PRUNE_EVERY: u64 = LOG_KEEP / 10;

impl Store {
    /// Store `events` in order, all or nothing, and return them numbered.
    ///
    /// Broadcast the result, not what was passed in. The `total` of each
    /// [`Event::Usage`] has become the sum over the agent's stored records, and limit
    /// windows whose percentage is not a number are gone, since JSON cannot hold
    /// them. Streaming text takes no number: an [`Event::ItemDelta`] comes back in
    /// its place with the `seq` of the event before it.
    ///
    /// Events that belong to a thread are refused with [`Error::UnknownThread`] if
    /// it does not exist, so an agent that outlives its deleted thread cannot bring
    /// parts of it back.
    pub fn commit(&mut self, events: Vec<Event>) -> Result<Vec<Sequenced>> {
        if events.is_empty() {
            return Ok(vec![]);
        }
        let only_text = events.iter().all(|e| matches!(e, Event::ItemDelta { .. }));
        self.set_syncing(!only_text || self.synced.elapsed() >= SYNC_EVERY)?;

        let tx = self.conn.transaction()?;
        let (mut seq, _) = read::position(&tx)?;
        let mut done = Vec::with_capacity(events.len());
        let mut logged = 0;
        for mut event in events {
            if !matches!(event, Event::ItemDelta { .. }) {
                seq += 1;
            }
            logged += u64::from(write(&tx, seq, &mut event)?);
            done.push(Sequenced { seq, event });
        }
        tx.prepare_cached("UPDATE meta SET seq = ?1")?
            .execute([seq])?;
        let prune = self.unpruned + logged >= PRUNE_EVERY;
        if prune {
            prune_log(&tx)?;
        }
        tx.commit()?;

        self.unpruned = if prune { 0 } else { self.unpruned + logged };
        if self.syncing {
            self.synced = Instant::now();
        }
        Ok(done)
    }

    /// Call once when the daemon starts: no harness survived the last one, so
    /// nothing is running, waiting or streaming any more. Returns the changes as
    /// ordinary committed events, none if the last daemon left nothing unfinished.
    ///
    /// Every open request is closed, since nobody is left to receive the answer.
    /// Leases and jobs are left to the daemon, which can ask the machines. So are
    /// orphaned processes: this clears `Agent::process`, so take those from
    /// [`Store::snapshot`] beforehand.
    pub fn recover(&mut self) -> Result<Vec<Sequenced>> {
        let (_, state) = self.snapshot()?;
        let mut events = vec![];
        for mut agent in state.agents.into_values() {
            if agent.status.is_active() {
                agent.status = AgentStatus::Interrupted;
                agent.activity = None;
                agent.process = None;
                agent.updated_at = Timestamp::now();
                events.push(Event::Agent { agent });
            }
        }
        events.extend(state.requests.into_values().map(|r| Event::RequestClosed {
            request: r.id,
            thread: r.thread,
        }));
        for mut item in read::open_items(&self.conn)? {
            item.streaming = false;
            if let ItemBody::Tool(call) = &mut item.body
                && call.status == ToolStatus::Running
            {
                call.status = ToolStatus::Cancelled;
            }
            events.push(Event::Item { item });
        }
        self.commit(events)
    }

    fn set_syncing(&mut self, on: bool) -> Result<()> {
        if on != self.syncing {
            let mode = if on { "FULL" } else { "NORMAL" };
            self.conn.pragma_update(None, "synchronous", mode)?;
            self.syncing = on;
        }
        Ok(())
    }
}

/// Store one event. Returns whether it went into the log.
fn write(tx: &Connection, seq: u64, event: &mut Event) -> Result<bool> {
    let thread = match event {
        Event::Agent { agent } => Some(agent.thread),
        Event::Item { item } => Some(item.thread),
        Event::RequestOpened { request } => Some(request.thread),
        Event::Task { task } => Some(task.thread),
        Event::Usage { record, .. } => Some(record.thread),
        _ => None,
    };
    if let Some(thread) = thread
        && !thread_exists(tx, thread)?
    {
        return Err(Error::UnknownThread(thread));
    }

    match event {
        Event::Item { item } => {
            put_item(tx, seq, item)?;
            return Ok(false);
        }
        Event::ItemDelta {
            item,
            thread,
            offset,
            text,
        } => {
            append_text(tx, seq, *item, *thread, *offset, text)?;
            return Ok(false);
        }
        Event::Usage { record, total } => *total = usage::put(tx, record)?,
        Event::Limits { limits } => limits.windows.retain(|w| w.used_percent.is_finite()),
        _ => {}
    }

    let json = encode("event", event)?;
    match event {
        Event::Project { project } => put(tx, "project", project.id, &json)?,
        Event::Thread { thread } => put(tx, "thread", thread.id, &json)?,
        Event::ThreadDeleted { thread } => delete_thread(tx, *thread)?,
        Event::Agent { agent } => put(tx, "agent", agent.id, &json)?,
        Event::RequestOpened { request } => put(tx, "request", request.id, &json)?,
        Event::RequestClosed { request, .. } => remove(tx, "request", request)?,
        Event::Task { task } => put(tx, "task", task.id, &json)?,
        Event::Machine { machine } => put(tx, "machine", machine.id, &json)?,
        Event::MachineRemoved { machine } => {
            remove(tx, "machine", &machine)?;
            tx.execute(
                "DELETE FROM entities
                 WHERE ?1 IN (event ->> '$.lease.machine', event ->> '$.limits.machine')",
                [machine.to_string()],
            )?;
        }
        Event::Lease { lease } => put(tx, "lease", lease.id, &json)?,
        Event::LeaseReleased { lease } => remove(tx, "lease", lease)?,
        Event::Job { job } => put(tx, "job", job.id, &json)?,
        Event::JobRemoved { job } => remove(tx, "job", job)?,
        // There is only the latest.
        Event::Sync { .. } => put(tx, "sync", "run", &json)?,
        Event::Limits { limits } => {
            let key = (limits.harness, limits.machine, &limits.account);
            put(tx, "limits", encode("limits key", &key)?, &json)?
        }
        Event::Usage { .. } | Event::Item { .. } | Event::ItemDelta { .. } => {}
    }
    tx.prepare_cached("INSERT INTO log (seq, event) VALUES (?1, ?2)")?
        .execute(params![seq, json])?;
    Ok(true)
}

fn put(tx: &Connection, kind: &str, id: impl Display, event: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO entities (kind, id, event) VALUES (?1, ?2, ?3)
         ON CONFLICT (kind, id) DO UPDATE SET event = excluded.event",
    )?
    .execute(params![kind, id.to_string(), event])?;
    Ok(())
}

fn remove(tx: &Connection, kind: &str, id: impl Display) -> Result<()> {
    tx.prepare_cached("DELETE FROM entities WHERE kind = ?1 AND id = ?2")?
        .execute(params![kind, id.to_string()])?;
    Ok(())
}

/// Usage records stay: the money is spent, and charts must keep saying so.
fn delete_thread(tx: &Connection, thread: ThreadId) -> Result<()> {
    let id = thread.to_string();
    for sql in [
        "DELETE FROM search WHERE rowid IN (SELECT n FROM items WHERE thread = ?1)",
        "DELETE FROM chunks WHERE item IN (SELECT n FROM items WHERE thread = ?1)",
        "DELETE FROM items WHERE thread = ?1",
        "DELETE FROM entities WHERE event ->> '$.lease.agent' IN
             (SELECT id FROM entities WHERE event ->> '$.agent.thread' = ?1)",
        "DELETE FROM entities WHERE ?1 IN (event ->> '$.thread.id', event ->> '$.agent.thread',
             event ->> '$.request.thread', event ->> '$.task.thread')",
    ] {
        tx.execute(sql, [&id])?;
    }
    Ok(())
}

fn thread_exists(tx: &Connection, thread: ThreadId) -> Result<bool> {
    let mut find = tx.prepare_cached("SELECT 1 FROM entities WHERE kind = 'thread' AND id = ?1")?;
    Ok(find.exists([thread.to_string()])?)
}

fn put_item(tx: &Connection, seq: u64, item: &mut Item) -> Result<()> {
    let text_len = item.body.stream_text_mut().map(|t| t.len());
    let running = matches!(&item.body, ItemBody::Tool(c) if c.status == ToolStatus::Running);
    let n: i64 = tx
        .prepare_cached(
            "INSERT INTO items (thread, id, seq, text_len, open, json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (thread, id) DO UPDATE SET seq = excluded.seq,
                 text_len = excluded.text_len, open = excluded.open, json = excluded.json
             RETURNING n",
        )?
        .query_row(
            params![
                item.thread.to_string(),
                item.id.to_string(),
                seq,
                text_len,
                item.streaming || running,
                encode("item", item)?,
            ],
            |r| r.get(0),
        )?;
    tx.prepare_cached("DELETE FROM chunks WHERE item = ?1")?
        .execute([n])?;

    if let ItemBody::Prompt { text, .. } | ItemBody::Text { text } = &item.body {
        tx.prepare_cached("DELETE FROM search WHERE rowid = ?1")?
            .execute([n])?;
        // Text still being written is indexed once, when it is complete.
        if !item.streaming {
            tx.prepare_cached("INSERT INTO search (rowid, text) VALUES (?1, ?2)")?
                .execute(params![n, text])?;
        }
    }
    Ok(())
}

/// The same rules as [`hush_core::state::State::apply`]: text that is already there
/// is skipped, a gap is an error.
fn append_text(
    tx: &Connection,
    seq: u64,
    item: ItemId,
    thread: ThreadId,
    offset: u64,
    text: &str,
) -> Result<()> {
    let found = tx
        .prepare_cached(
            "SELECT n, coalesce((SELECT max(text_end) FROM chunks WHERE item = n), text_len)
             FROM items WHERE thread = ?1 AND id = ?2",
        )?
        .query_row([thread.to_string(), item.to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<u64>>(1)?))
        })
        .optional()?;
    let Some((n, Some(have))) = found else {
        return Err(Error::BadDelta(item));
    };
    let end = offset + text.len() as u64;
    if end <= have {
        return Ok(());
    }
    if offset != have {
        return Err(Error::BadDelta(item));
    }
    tx.prepare_cached("INSERT INTO chunks (item, text_end, seq, text) VALUES (?1, ?2, ?3, ?4)")?
        .execute(params![n, end, seq, text])?;
    Ok(())
}

fn prune_log(tx: &Connection) -> Result<()> {
    let newest_dropped: Option<u64> = tx
        .query_row(
            "SELECT seq FROM log ORDER BY seq DESC LIMIT 1 OFFSET ?1",
            [LOG_KEEP],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(seq) = newest_dropped {
        tx.execute("DELETE FROM log WHERE seq <= ?1", [seq])?;
        tx.execute("UPDATE meta SET log_floor = ?1", [seq])?;
    }
    Ok(())
}
