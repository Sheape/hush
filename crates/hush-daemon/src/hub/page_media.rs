use super::{Answered, ConnId, Hub, client_requests::not_found};
use base64::{Engine, engine::general_purpose::STANDARD};
use hush_core::{
    ids::{AttachmentId, ThreadId},
    time::Timestamp,
};
use hush_protocol::{
    ErrorCode, Failure, Response,
    page::{Attachment, CHUNK_BYTES, MediaKind},
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(15 * 60);
const UNSAVED: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_TRANSFERS: usize = 16;

#[derive(Default)]
pub(super) struct Media {
    uploads: HashMap<AttachmentId, Upload>,
    writing: HashSet<AttachmentId>,
    reads: usize,
    collecting: bool,
    last_check: Option<Instant>,
}

struct Upload {
    thread: ThreadId,
    owner: ConnId,
    attachment: Attachment,
    offset: u64,
    touched: Instant,
}

fn failed(e: impl std::fmt::Display) -> Failure {
    Failure::new(
        ErrorCode::Failed,
        format!("Could not access the attachment: {e}"),
    )
}

fn busy() -> Failure {
    Failure::new(
        ErrorCode::Busy,
        "Wait for another transfer to finish and try again.",
    )
}
fn invalid() -> Failure {
    Failure::new(
        ErrorCode::Invalid,
        "Check the file size and upload it again.",
    )
}

impl Hub {
    pub(super) fn collect_page_media(&mut self, restarting: bool) {
        if self.media.collecting {
            return;
        }
        let mut files = match self.store.expired_attachments(restarting) {
            Ok(files) => files,
            Err(e) => return self.fail(e),
        };
        files.retain(|id| !self.media.writing.contains(id));
        if files.is_empty() {
            return;
        }
        self.media.collecting = true;
        let dir = self.host.data_dir.join("page-media");
        self.spawn_blocking(
            move || {
                files.retain(
                    |id| match private_path(&dir, *id).and_then(fs::remove_file) {
                        Ok(()) => true,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
                        Err(e) => {
                            tracing::warn!(%e, "could not remove a page attachment");
                            false
                        }
                    },
                );
                files
            },
            |hub, removed| {
                hub.media.collecting = false;
                if let Ok(files) = removed
                    && !files.is_empty()
                {
                    if let Err(e) = hub.store.removed_attachments(&files) {
                        return hub.fail(e);
                    }
                    hub.collect_page_media(false);
                }
            },
        );
    }

    pub(super) fn expire_page_media(&mut self) {
        if self
            .media
            .last_check
            .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
        {
            return;
        }
        self.media.last_check = Some(Instant::now());
        self.stop_uploads(|u| u.touched.elapsed() >= IDLE);
        self.collect_page_media(false);
    }

    pub(super) fn drop_thread_media(&mut self, thread: ThreadId) {
        self.media.uploads.retain(|_, u| u.thread != thread);
        self.collect_page_media(false);
    }

    pub(super) fn disconnect_uploads(&mut self, conn: ConnId) {
        self.stop_uploads(|u| u.owner == conn);
    }

    fn stop_uploads(&mut self, stop: impl Fn(&Upload) -> bool) {
        let ids: Vec<_> = self
            .media
            .uploads
            .iter()
            .filter_map(|(id, u)| stop(u).then_some(*id))
            .collect();
        for id in ids {
            self.abandon_upload(id);
        }
    }

    fn abandon_upload(&mut self, id: AttachmentId) {
        self.media.uploads.remove(&id);
        if let Err(e) = self.store.abandon_upload(id) {
            return self.fail(e);
        }
        self.collect_page_media(false);
    }
}

fn private_path(dir: &Path, id: AttachmentId) -> io::Result<std::path::PathBuf> {
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir.join(id.to_string()))
}

impl Hub {
    pub(super) fn start_upload(
        &mut self,
        owner: ConnId,
        thread: ThreadId,
        name: String,
        len: u64,
    ) -> Result<Response, Failure> {
        if !self.state.threads.contains_key(&thread) {
            return Err(not_found("thread"));
        }
        let attachment = Attachment::start(name, len)?;
        if self.media.uploads.len() >= MAX_TRANSFERS {
            return Err(busy());
        }
        if !self
            .store
            .reserve_attachment(thread, &attachment)
            .map_err(failed)?
        {
            return Err(Failure::new(
                ErrorCode::Invalid,
                "This thread has no room for that file.",
            ));
        }
        let id = attachment.id;
        self.media.uploads.insert(
            id,
            Upload {
                thread,
                owner,
                attachment,
                offset: 0,
                touched: Instant::now(),
            },
        );
        Ok(Response::PageUpload { id })
    }

    fn upload(
        &self,
        owner: ConnId,
        thread: ThreadId,
        id: AttachmentId,
    ) -> Result<&Upload, Failure> {
        self.media
            .uploads
            .get(&id)
            .filter(|u| u.owner == owner && u.thread == thread)
            .ok_or_else(|| not_found("upload"))
    }

    pub(super) fn cancel_upload(
        &mut self,
        owner: ConnId,
        thread: ThreadId,
        id: AttachmentId,
    ) -> Result<Response, Failure> {
        self.upload(owner, thread, id)?;
        self.abandon_upload(id);
        Ok(Response::Done)
    }

    pub(super) fn upload_chunk(
        &mut self,
        owner: ConnId,
        thread: ThreadId,
        id: AttachmentId,
        offset: u64,
        data: String,
        reply: Answered,
    ) {
        let upload = match self.upload(owner, thread, id) {
            Ok(upload) => upload,
            Err(e) => return drop(reply.send(Err(e))),
        };
        if self.media.writing.contains(&id) || self.media.writing.len() >= MAX_TRANSFERS {
            return drop(reply.send(Err(busy())));
        }
        if offset != upload.offset || data.len() > CHUNK_BYTES.div_ceil(3) * 4 {
            self.abandon_upload(id);
            return drop(reply.send(Err(invalid())));
        }
        let attachment = upload.attachment.clone();
        self.media.writing.insert(id);
        let dir = self.host.data_dir.join("page-media");
        let hold = self.sessions.clone();
        self.spawn_blocking(
            move || {
                let _hold = hold;
                write_chunk(&dir, &attachment, offset, &data)
            },
            move |hub, result| {
                hub.media.writing.remove(&id);
                let result = result
                    .flatten()
                    .and_then(|(end, kind)| hub.chunk_written(id, end, kind));
                if result.is_err() {
                    hub.abandon_upload(id);
                }
                let _ = reply.send(result);
            },
        );
    }

    fn chunk_written(
        &mut self,
        id: AttachmentId,
        end: u64,
        kind: Option<MediaKind>,
    ) -> Result<Response, Failure> {
        let upload = self
            .media
            .uploads
            .get_mut(&id)
            .ok_or_else(|| not_found("upload"))?;
        upload.offset = end;
        upload.touched = Instant::now();
        let Some(kind) = kind else {
            return Ok(Response::Done);
        };
        upload.attachment.kind = kind;
        let attachment = upload.attachment.clone();
        self.store
            .finish_attachment(upload.thread, &attachment, Timestamp::now().plus(UNSAVED))
            .map_err(failed)?;
        self.media.uploads.remove(&id);
        Ok(Response::PageAttachment { attachment })
    }

    pub(super) fn attachment(
        &self,
        thread: ThreadId,
        id: AttachmentId,
    ) -> Result<Attachment, Failure> {
        self.store.page_attachment(thread, id).map_err(|e| match e {
            hush_store::Error::UnknownAttachment => not_found("page attachment"),
            other => failed(other),
        })
    }

    pub(super) fn read_chunk(
        &mut self,
        thread: ThreadId,
        id: AttachmentId,
        offset: u64,
        reply: Answered,
    ) {
        let attachment = match self.attachment(thread, id) {
            Ok(info) => info,
            Err(e) => return drop(reply.send(Err(e))),
        };
        if offset >= attachment.len {
            return drop(reply.send(Err(invalid())));
        }
        if self.media.reads >= MAX_TRANSFERS {
            return drop(reply.send(Err(busy())));
        }
        self.media.reads += 1;
        let dir = self.host.data_dir.join("page-media");
        self.spawn_blocking(
            move || -> io::Result<Response> {
                let file = open(&dir, id, false, false)?;
                if file.metadata()?.len() != attachment.len {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let len = (attachment.len - offset).min(CHUNK_BYTES as u64) as usize;
                let mut bytes = vec![0; len];
                file.read_exact_at(&mut bytes, offset)?;
                Ok(Response::PageChunk {
                    data: STANDARD.encode(bytes),
                })
            },
            move |hub, result| {
                hub.media.reads -= 1;
                let result = hub
                    .attachment(thread, id)
                    .and_then(|_| result?.map_err(failed));
                let _ = reply.send(result);
            },
        );
    }
}

fn open(dir: &Path, id: AttachmentId, write: bool, new: bool) -> io::Result<File> {
    if new {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(dir)?;
    }
    let file = OpenOptions::new()
        .create_new(new)
        .read(true)
        .write(write)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(private_path(dir, id)?)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn write_chunk(
    dir: &Path,
    attachment: &Attachment,
    offset: u64,
    data: &str,
) -> Result<(u64, Option<MediaKind>), Failure> {
    let bytes = STANDARD.decode(data).map_err(|_| invalid())?;
    let end = offset + bytes.len() as u64;
    if bytes.is_empty() || bytes.len() > CHUNK_BYTES || end > attachment.len {
        return Err(invalid());
    }
    let file = open(dir, attachment.id, true, offset == 0).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() != offset {
        return Err(invalid());
    }
    file.write_all_at(&bytes, offset).map_err(failed)?;
    if end != attachment.len {
        return Ok((end, None));
    }
    file.sync_all().map_err(failed)?;
    let mut header = vec![0; end.min(512) as usize];
    file.read_exact_at(&mut header, 0).map_err(failed)?;
    Ok((end, Some(MediaKind::detect(&attachment.name, &header))))
}
