use crate::{Error, Result, Store, commit::thread_exists, decode, encode, read::id};
use hush_core::{
    ids::{AttachmentId, ThreadId},
    time::Timestamp,
};
use hush_protocol::page::{
    Attachment, HISTORY_LIMIT, MAX_ATTACHMENTS, MAX_THREAD_BYTES, attachment_ids,
};
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) fn retain(tx: &Connection, thread: &str, revision: u64, markdown: &str) -> Result<()> {
    let now = Timestamp::now().0;
    let mut keep = tx.prepare_cached(
        "UPDATE page_media SET revision = ?3, expires = NULL WHERE thread = ?1 AND id = ?2
         AND attachment IS NOT NULL AND (expires IS NULL OR expires > ?4)",
    )?;
    for id in attachment_ids(markdown) {
        if keep.execute(params![thread, id.to_string(), revision, now])? == 0 {
            return Err(Error::UnknownAttachment);
        }
    }
    // Only the newest reference matters: history always drops its oldest revision.
    if revision > HISTORY_LIMIT as u64 {
        tx.execute(
            "UPDATE page_media SET expires = 0 WHERE thread = ?1 AND revision <= ?2",
            params![thread, revision - HISTORY_LIMIT as u64],
        )?;
    }
    Ok(())
}

impl Store {
    pub fn reserve_attachment(&mut self, thread: ThreadId, file: &Attachment) -> Result<bool> {
        if !thread_exists(&self.conn, thread)? {
            return Err(Error::UnknownThread(thread));
        }
        self.set_syncing(true)?;
        Ok(self.conn.execute(
            "INSERT INTO page_media(id, thread, len)
             SELECT ?1, ?2, ?3 FROM (SELECT count(*) AS n, coalesce(sum(len), 0) AS used
                FROM page_media WHERE thread = ?2) WHERE n < ?4 AND used + ?3 <= ?5",
            params![
                file.id.to_string(),
                thread.to_string(),
                file.len,
                MAX_ATTACHMENTS,
                MAX_THREAD_BYTES
            ],
        )? == 1)
    }

    pub fn finish_attachment(
        &mut self,
        thread: ThreadId,
        file: &Attachment,
        expires: Timestamp,
    ) -> Result<()> {
        self.set_syncing(true)?;
        let n = self.conn.execute(
            "UPDATE page_media SET attachment = ?3, expires = ?4
             WHERE thread = ?1 AND id = ?2 AND attachment IS NULL AND expires IS NULL",
            params![
                thread.to_string(),
                file.id.to_string(),
                encode("attachment", file)?,
                expires.0
            ],
        )?;
        if n == 0 {
            return Err(Error::UnknownAttachment);
        }
        Ok(())
    }

    pub fn page_attachment(&self, thread: ThreadId, file: AttachmentId) -> Result<Attachment> {
        let json: String = self
            .conn
            .query_row(
                "SELECT attachment FROM page_media WHERE thread = ?1 AND id = ?2
             AND attachment IS NOT NULL AND (expires IS NULL OR expires > ?3)",
                params![thread.to_string(), file.to_string(), Timestamp::now().0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::UnknownAttachment)?;
        decode(&json, || format!("attachment {file}"))
    }

    pub fn abandon_upload(&self, file: AttachmentId) -> Result<()> {
        self.conn.execute(
            "UPDATE page_media SET expires = 0 WHERE id = ?1 AND attachment IS NULL",
            [file.to_string()],
        )?;
        Ok(())
    }

    pub fn expired_attachments(&self, restarting: bool) -> Result<Vec<AttachmentId>> {
        if restarting {
            self.conn.execute(
                "UPDATE page_media SET expires = 0 WHERE attachment IS NULL",
                [],
            )?;
        }
        self.conn.execute(
            "UPDATE page_media SET expires = 0 WHERE expires > 0 AND expires <= ?1",
            [Timestamp::now().0],
        )?;
        self.conn
            .prepare_cached("SELECT id FROM page_media WHERE expires = 0 LIMIT 256")?
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| id("attachment id", &row?))
            .collect()
    }

    pub fn removed_attachments(&mut self, files: &[AttachmentId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for file in files {
            tx.prepare_cached("DELETE FROM page_media WHERE expires = 0 AND id = ?1")?
                .execute([file.to_string()])?;
        }
        tx.commit()?;
        Ok(())
    }
}
