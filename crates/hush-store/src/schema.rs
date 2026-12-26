//! The database schema, as a list of steps that only ever grows.
//!
//! To change the schema, append a step. Never edit one that has shipped: databases
//! that already ran it will not run it again. SQLite's `user_version` holds the
//! number of steps a database has had.

use crate::{Error, Result};
use rusqlite::{Connection, TransactionBehavior};

const MIGRATIONS: &[&str] = &[
    // 1
    "
    -- One row: this database's own id, the last seq handed out, and the newest seq
    -- missing from `log`.
    CREATE TABLE meta (
        id        TEXT NOT NULL,
        seq       INTEGER NOT NULL,
        log_floor INTEGER NOT NULL
    ) STRICT;
    INSERT INTO meta VALUES (lower(hex(randomblob(16))), 0, 0);

    -- Everything in `State` except usage and transcripts. `event` is the upsert
    -- event that last set the entity.
    CREATE TABLE entities (
        kind  TEXT NOT NULL,
        id    TEXT NOT NULL,
        event TEXT NOT NULL,
        UNIQUE (kind, id)
    ) STRICT;

    -- Recent events, except those about items: `items.seq` and `chunks.seq` say
    -- when an item last changed.
    CREATE TABLE log (seq INTEGER PRIMARY KEY, event TEXT NOT NULL) STRICT;

    CREATE TABLE items (
        n        INTEGER PRIMARY KEY,
        thread   TEXT NOT NULL,
        id       TEXT NOT NULL,
        seq      INTEGER NOT NULL,
        -- Bytes of streamable text in `json`. NULL when this kind never streams.
        text_len INTEGER,
        -- Streaming, or a tool call still running.
        open     INTEGER NOT NULL,
        json     TEXT NOT NULL,
        UNIQUE (thread, id)
    ) STRICT;
    CREATE INDEX items_by_seq ON items (seq);
    CREATE INDEX items_open ON items (n) WHERE open;

    -- Text streamed since the item's `json` was written. `text_end` is the length
    -- in bytes of the item's whole text up to and including this chunk. `seq` is
    -- the last one handed out before it, since text takes none itself.
    CREATE TABLE chunks (
        item     INTEGER NOT NULL,
        text_end INTEGER NOT NULL,
        seq      INTEGER NOT NULL,
        text     TEXT NOT NULL,
        PRIMARY KEY (item, text_end)
    ) STRICT, WITHOUT ROWID;

    -- Finished prompts and assistant text. The rowid is `items.n`.
    CREATE VIRTUAL TABLE search USING fts5 (text, tokenize = 'unicode61 remove_diacritics 2');

    CREATE TABLE usage (
        agent       TEXT NOT NULL,
        key         TEXT NOT NULL,
        thread      TEXT NOT NULL,
        project     TEXT NOT NULL,
        machine     TEXT NOT NULL,
        turn        TEXT,
        harness     TEXT NOT NULL,
        model       TEXT NOT NULL,
        at          INTEGER NOT NULL,
        input       INTEGER NOT NULL,
        cache_read  INTEGER NOT NULL,
        cache_write INTEGER NOT NULL,
        output      INTEGER NOT NULL,
        reasoning   INTEGER NOT NULL,
        -- Both NULL when the record has no price.
        micro_usd   INTEGER,
        estimated   INTEGER,
        on_plan     INTEGER,
        PRIMARY KEY (agent, key)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX usage_by_time ON usage (at);
    ",
    // 2: messages in an agent's queue have an id, by which they can be taken back. The log
    // still has them without, so clients that would catch up from it start afresh.
    "
    CREATE TEMP TABLE nameless AS
        SELECT DISTINCT e.id FROM entities e, json_each(e.event, '$.agent.queued') m
        WHERE e.kind = 'agent' AND m.value ->> '$.id' IS NULL;
    UPDATE entities SET event = json_set(event, '$.agent.queued', json((
        SELECT json_group_array(json_insert(m.value, '$.id', lower(hex(randomblob(16)))))
        FROM json_each(event, '$.agent.queued') m)))
        WHERE kind = 'agent' AND id IN (SELECT id FROM nameless);
    UPDATE meta SET seq = seq + 1, log_floor = seq + 1 WHERE EXISTS (SELECT 1 FROM nameless);
    DELETE FROM log WHERE EXISTS (SELECT 1 FROM nameless);
    DROP TABLE nameless;
    ",
    // 3
    "
    CREATE TABLE pages (
        thread     TEXT NOT NULL,
        revision   INTEGER NOT NULL,
        agent      TEXT,
        updated_at INTEGER NOT NULL,
        markdown   TEXT NOT NULL,
        PRIMARY KEY (thread, revision)
    ) STRICT;
    ",
    // 4: a NULL attachment is an unfinished upload, an expiry of zero awaits unlinking.
    "
    CREATE TABLE page_media (
        id         TEXT PRIMARY KEY,
        thread     TEXT NOT NULL,
        len        INTEGER NOT NULL,
        attachment TEXT,
        revision   INTEGER,
        expires    INTEGER
    ) STRICT;
    CREATE INDEX media_by_thread ON page_media (thread, revision);
    CREATE INDEX media_by_expiry ON page_media (expires) WHERE expires IS NOT NULL;
    ",
];

pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    run(conn, MIGRATIONS)
}

fn run(conn: &mut Connection, steps: &[&str]) -> Result<()> {
    let found: usize = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if found > steps.len() {
        return Err(Error::TooNew {
            found,
            supported: steps.len(),
        });
    }
    for (i, step) in steps.iter().enumerate().skip(found) {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        tx.execute_batch(step)?;
        tx.pragma_update(None, "user_version", i + 1)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use hush_core::event::Event;

    /// As version 1 wrote it, with only the fields every project has.
    const PROJECT: &str = r#"{"type":"project","project":{
        "id":"019b5000-0000-7000-8000-000000000001","name":"hush","path":"/src/hush",
        "created_at":1}}"#;

    /// Writes with version 1's SQL alone, so this keeps testing real version 1
    /// files after later steps are added.
    #[test]
    fn a_version_1_file_opens_with_its_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hush.db");
        let event: Event = serde_json::from_str(PROJECT).unwrap();
        let Event::Project { project } = &event else {
            unreachable!()
        };

        let mut old = Connection::open(&path).unwrap();
        run(&mut old, &MIGRATIONS[..1]).unwrap();
        old.execute(
            "INSERT INTO entities VALUES ('project', ?1, ?2)",
            (project.id.to_string(), PROJECT),
        )
        .unwrap();
        old.execute("INSERT INTO log VALUES (1, ?1)", [PROJECT])
            .unwrap();
        old.execute("UPDATE meta SET seq = 1", []).unwrap();
        drop(old);

        let store = Store::open(&path).unwrap();
        let (seq, state) = store.snapshot().unwrap();
        assert_eq!(seq, 1);
        assert_eq!(&state.projects[&project.id], project);
        assert_eq!(store.events_since(0).unwrap().unwrap()[0].event, event);
    }

    /// Without ids of their own, they would get another one each time they are read.
    #[test]
    fn messages_queued_in_a_version_1_file_get_ids_that_stay() {
        const AGENT: &str = r#"{"type":"agent","agent":{
            "id":"019b5000-0000-7000-8000-000000000003",
            "thread":"019b5000-0000-7000-8000-000000000002","parent":null,"origin":"thread",
            "persona":{"name":"Ada","avatar_seed":18446744073709551615},"role":"Lead",
            "spec":{"harness":"codex"},"status":"stopped",
            "machine":"019b5000-0000-7000-8000-000000000004","cwd":"/src",
            "queued":[{"from":null,"text":"a \"b\" \u00e9\n","images":["/i.png"]},
                {"from":null,"text":"second"}],
            "created_at":1,"updated_at":1}}"#;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hush.db");
        let mut old = Connection::open(&path).unwrap();
        run(&mut old, &MIGRATIONS[..1]).unwrap();
        let id = "019b5000-0000-7000-8000-000000000003";
        old.execute("INSERT INTO entities VALUES ('agent', ?1, ?2)", [id, AGENT])
            .unwrap();
        old.execute("INSERT INTO log VALUES (1, ?1)", [AGENT])
            .unwrap();
        old.execute("UPDATE meta SET seq = 1", []).unwrap();
        drop(old);

        let read = || {
            let store = Store::open(&path).unwrap();
            assert!(
                store.events_since(1).unwrap().is_none(),
                "a client kept other ids"
            );
            store
                .snapshot()
                .unwrap()
                .1
                .agents
                .into_values()
                .next()
                .unwrap()
        };
        let agent = read();
        assert_eq!(agent, read());
        let Event::Agent { agent: mut before } = serde_json::from_str(AGENT).unwrap() else {
            unreachable!()
        };
        assert_ne!(agent.queued[0].id, agent.queued[1].id);
        for (old, new) in before.queued.iter_mut().zip(&agent.queued) {
            old.id = new.id;
        }
        assert_eq!(agent, before);
    }

    #[test]
    fn only_missing_steps_run_and_a_failed_step_leaves_nothing() {
        let mut conn = Connection::open_in_memory().unwrap();
        let v1 = "CREATE TABLE t (a); INSERT INTO t VALUES (1);";
        run(&mut conn, &[v1]).unwrap();
        assert!(run(&mut conn, &[v1, "DELETE FROM t; nonsense"]).is_err());
        run(&mut conn, &[v1, "ALTER TABLE t ADD COLUMN b DEFAULT 2"]).unwrap();
        let row: (i64, i64) = conn
            .query_row("SELECT a, b FROM t", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(row, (1, 2));
    }

    #[test]
    fn a_newer_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hush.db");
        drop(Store::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        drop(conn);

        let error = Store::open(&path).unwrap_err();
        assert!(matches!(error, Error::TooNew { found: 99, .. }), "{error}");
    }
}
