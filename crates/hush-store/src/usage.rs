//! Usage records and the sums over them.

use crate::{Error, Result, Store, read::id};
use hush_core::{
    harness::HarnessKind,
    ids::*,
    usage::{CostBasis, Tokens, UsageRecord, UsageTotal},
};
use hush_protocol::usage::{Group, Query, Row};
use rusqlite::{Connection, params};
use std::collections::BTreeMap;

/// [`UsageTotal::add`] in SQL. A test holds the two together.
const TOTAL: &str = "
    coalesce(sum(input), 0), coalesce(sum(cache_read), 0), coalesce(sum(cache_write), 0),
    coalesce(sum(output), 0), coalesce(sum(reasoning), 0), coalesce(sum(micro_usd), 0),
    coalesce(max(estimated), 0),
    coalesce(max(micro_usd IS NULL AND input + cache_read + cache_write + output > 0), 0)";

/// Read [`TOTAL`] from the columns starting at `at`.
fn total(row: &rusqlite::Row, at: usize) -> rusqlite::Result<UsageTotal> {
    Ok(UsageTotal {
        tokens: Tokens {
            input: row.get(at)?,
            cache_read: row.get(at + 1)?,
            cache_write: row.get(at + 2)?,
            output: row.get(at + 3)?,
            reasoning: row.get(at + 4)?,
        },
        micro_usd: row.get(at + 5)?,
        estimated: row.get(at + 6)?,
        unpriced: row.get(at + 7)?,
    })
}

impl Store {
    /// Totals of the records from `query.from` up to but not including `query.to`,
    /// ordered by the groups as [`Row`] lists them. Groups without records are
    /// absent. Deleted threads and their agents still count.
    pub fn usage(&self, query: &Query) -> Result<Vec<Row>> {
        let day = format!("date(at / 1000 + {}, 'unixepoch')", query.utc_offset_secs);
        let column = |group, sql| {
            if query.by.contains(&group) {
                sql
            } else {
                "NULL"
            }
        };
        let sql = format!(
            "SELECT {}, {}, {}, {}, {}, {}, {}, {}, {TOTAL} FROM usage
             WHERE at >= ?1 AND at < ?2
                 AND (?3 IS NULL OR project = ?3) AND (?4 IS NULL OR thread = ?4)
             GROUP BY 1, 2, 3, 4, 5, 6, 7, 8 ORDER BY 1, 2, 3, 4, 5, 6, 7, 8",
            column(Group::Day, &day),
            column(Group::Harness, "harness"),
            column(Group::Model, "model"),
            column(Group::Project, "project"),
            column(Group::Machine, "machine"),
            column(Group::Thread, "thread"),
            column(Group::Agent, "agent"),
            column(Group::OnPlan, "on_plan"),
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(params![
            query.from.0,
            query.to.0,
            query.project.map(|p| p.to_string()),
            query.thread.map(|t| t.to_string()),
        ])?;
        let mut out = vec![];
        while let Some(row) = rows.next()? {
            let text = |i| row.get::<_, Option<String>>(i);
            out.push(Row {
                day: text(0)?,
                harness: text(1)?.map(|s| harness(&s)).transpose()?,
                model: text(2)?,
                project: text(3)?.map(|s| id("project id", &s)).transpose()?,
                machine: text(4)?.map(|s| id("machine id", &s)).transpose()?,
                thread: text(5)?.map(|s| id("thread id", &s)).transpose()?,
                agent: text(6)?.map(|s| id("agent id", &s)).transpose()?,
                on_plan: row.get(7)?,
                total: total(row, 8)?,
            });
        }
        Ok(out)
    }
}

/// Store a record, replacing the one with the same key, and return the agent's
/// total with it.
pub(crate) fn put(tx: &Connection, r: &UsageRecord) -> Result<UsageTotal> {
    let agent = r.agent.to_string();
    tx.prepare_cached(
        "INSERT OR REPLACE INTO usage (agent, key, thread, project, machine, turn, harness,
             model, at, input, cache_read, cache_write, output, reasoning,
             micro_usd, estimated, on_plan)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
    )?
    .execute(params![
        agent,
        r.key,
        r.thread.to_string(),
        r.project.to_string(),
        r.machine.to_string(),
        r.turn.map(|t| t.to_string()),
        r.harness.slug(),
        r.model,
        r.at.0,
        r.tokens.input,
        r.tokens.cache_read,
        r.tokens.cache_write,
        r.tokens.output,
        r.tokens.reasoning,
        r.cost.map(|c| c.micro_usd),
        r.cost.map(|c| c.basis == CostBasis::Estimated),
        r.on_plan,
    ])?;
    let sql = format!("SELECT {TOTAL} FROM usage WHERE agent = ?1");
    Ok(tx
        .prepare_cached(&sql)?
        .query_row([agent], |row| total(row, 0))?)
}

/// Totals of every agent that has records and whose thread still exists.
pub(crate) fn totals(conn: &Connection) -> Result<BTreeMap<AgentId, UsageTotal>> {
    let sql = format!(
        "SELECT agent, {TOTAL} FROM usage
         WHERE thread IN (SELECT id FROM entities WHERE kind = 'thread') GROUP BY agent"
    );
    conn.prepare_cached(&sql)?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, total(row, 1)?)))?
        .map(|row| {
            let (agent, total) = row?;
            Ok((id("agent id", &agent)?, total))
        })
        .collect()
}

fn harness(slug: &str) -> Result<HarnessKind> {
    HarnessKind::ALL
        .into_iter()
        .find(|h| h.slug() == slug)
        .ok_or_else(|| Error::Unknown {
            what: "harness",
            value: slug.into(),
        })
}
