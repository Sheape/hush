use crate::{Error, Result, Store, commit::thread_exists, read::id};
use hush_core::{
    ids::{AgentId, ThreadId},
    time::Timestamp,
};
use hush_protocol::page::{HISTORY_LIMIT, MAX_BYTES, Page, Revision};
use rusqlite::{Connection, params};
use std::time::Instant;

impl Store {
    pub fn read_page(&self, thread: ThreadId, revision: Option<u64>) -> Result<Page> {
        if !thread_exists(&self.conn, thread)? {
            return Err(Error::UnknownThread(thread));
        }
        let key = thread.to_string();
        let history = history(&self.conn, &key)?;
        if history.is_empty() && revision.unwrap_or(0) == 0 {
            return Ok(Page::default());
        }
        let selected = history
            .iter()
            .find(|r| revision.is_none_or(|n| n == r.revision))
            .ok_or(Error::UnknownRevision)?;
        let markdown = self.conn.query_row(
            "SELECT markdown FROM pages WHERE thread = ?1 AND revision = ?2",
            params![key, selected.revision],
            |row| row.get(0),
        )?;
        Ok(selected.page(markdown, history))
    }

    pub fn save_page(
        &mut self,
        thread: ThreadId,
        base: u64,
        markdown: String,
        agent: Option<AgentId>,
    ) -> Result<Page> {
        self.set_syncing(true)?;
        let tx = self.conn.transaction()?;
        if !thread_exists(&tx, thread)? {
            return Err(Error::UnknownThread(thread));
        }
        if markdown.len() > MAX_BYTES {
            return Err(Error::PageTooLarge);
        }
        let key = thread.to_string();
        if let Some(agent) = agent
            && !tx
                .prepare_cached(
                    "SELECT 1 FROM entities WHERE kind = 'agent' AND id = ?1
                     AND event ->> '$.agent.thread' = ?2",
                )?
                .exists(params![agent.to_string(), key])?
        {
            return Err(Error::InvalidPageAgent);
        }
        let current: u64 = tx.query_row(
            "SELECT coalesce(max(revision), 0) FROM pages WHERE thread = ?1",
            [&key],
            |row| row.get(0),
        )?;
        if base != current {
            return Err(Error::OutdatedPage);
        }
        let revision = current + 1;
        tx.execute(
            "INSERT INTO pages (thread, revision, agent, updated_at, markdown)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                key,
                revision,
                agent.map(|id| id.to_string()),
                Timestamp::now().0,
                markdown
            ],
        )?;
        if revision > HISTORY_LIMIT as u64 {
            tx.execute(
                "DELETE FROM pages WHERE thread = ?1 AND revision <= ?2",
                params![key, revision - HISTORY_LIMIT as u64],
            )?;
        }
        crate::page_media::retain(&tx, &key, revision, &markdown)?;
        let history = history(&tx, &key)?;
        tx.commit()?;
        self.synced = Instant::now();
        Ok(history[0].page(markdown, history))
    }
}

fn history(conn: &Connection, thread: &str) -> Result<Vec<Revision>> {
    let mut stmt = conn.prepare_cached(
        "SELECT revision, agent, updated_at FROM pages WHERE thread = ?1 ORDER BY revision DESC",
    )?;
    let mut rows = stmt.query([thread])?;
    let mut history = Vec::new();
    while let Some(row) = rows.next()? {
        let agent: Option<String> = row.get(1)?;
        history.push(Revision {
            revision: row.get(0)?,
            agent: agent.map(|s| id("agent id", &s)).transpose()?,
            updated_at: Timestamp(row.get(2)?),
        });
    }
    Ok(history)
}
