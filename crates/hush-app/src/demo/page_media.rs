use base64::{Engine, engine::general_purpose::STANDARD};
use hush_core::ids::{AttachmentId, MachineId, ThreadId};
use hush_net::client::View;
use hush_protocol::{
    ErrorCode, Failure, Request, Response,
    page::{
        Attachment, CHUNK_BYTES, HISTORY_LIMIT, MAX_ATTACHMENTS, MAX_THREAD_BYTES, MediaKind,
        attachment_ids,
    },
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    time::{Duration, Instant},
};

type Key = (MachineId, ThreadId);
type Files = BTreeMap<AttachmentId, File>;

thread_local! {
    static MEDIA: RefCell<BTreeMap<Key, Files>> = RefCell::default();
}

struct File {
    info: Attachment,
    bytes: Vec<u8>,
    touched: Instant,
    revision: Option<u64>,
}

impl File {
    fn ready(&self) -> bool {
        self.bytes.len() as u64 == self.info.len
    }
}

pub(super) fn reset() {
    MEDIA.with_borrow_mut(BTreeMap::clear);
}
pub(super) fn delete(key: Key) {
    MEDIA.with_borrow_mut(|media| media.remove(&key));
}

fn missing() -> Failure {
    Failure::new(ErrorCode::NotFound, "That page attachment is gone.")
}
fn invalid() -> Failure {
    Failure::new(
        ErrorCode::Invalid,
        "Check the file size and upload it again.",
    )
}

fn with_files<T>(key: Key, f: impl FnOnce(&mut Files) -> T) -> T {
    MEDIA.with_borrow_mut(|media| {
        let files = media.entry(key).or_default();
        files.retain(|_, file| {
            file.revision.is_some()
                || file.touched.elapsed()
                    < Duration::from_secs(if file.ready() { 86400 } else { 900 })
        });
        f(files)
    })
}

pub(super) fn retain(key: Key, revision: u64, markdown: &str) -> Result<(), Failure> {
    with_files(key, |files| {
        let ids: Vec<_> = attachment_ids(markdown).collect();
        if ids.iter().any(|id| !files.get(id).is_some_and(File::ready)) {
            return Err(missing());
        }
        for id in ids {
            files.get_mut(&id).unwrap().revision = Some(revision);
        }
        files.retain(|_, file| {
            file.revision
                .is_none_or(|r| revision - r < HISTORY_LIMIT as u64)
        });
        Ok(())
    })
}

pub(super) fn answer(view: &View, thread: ThreadId, request: Request) -> Result<Response, Failure> {
    let key = (view.daemon.as_ref().expect("a demo daemon").machine, thread);
    with_files(key, |files| match request {
        Request::StartPageUpload { name, len, .. } => {
            let info = Attachment::start(name, len)?;
            if files.len() >= MAX_ATTACHMENTS
                || files.values().map(|f| f.info.len).sum::<u64>() + len > MAX_THREAD_BYTES
            {
                return Err(Failure::new(
                    ErrorCode::Invalid,
                    "This thread has no room for that file.",
                ));
            }
            let id = info.id;
            files.insert(
                id,
                File {
                    info,
                    bytes: Vec::new(),
                    touched: Instant::now(),
                    revision: None,
                },
            );
            Ok(Response::PageUpload { id })
        }
        Request::CancelPageUpload { id, .. } => {
            if files.get(&id).is_none_or(File::ready) {
                return Err(missing());
            }
            files.remove(&id);
            Ok(Response::Done)
        }
        Request::UploadPageChunk {
            id, offset, data, ..
        } => {
            let file = files
                .get_mut(&id)
                .filter(|f| !f.ready())
                .ok_or_else(missing)?;
            let bytes = (data.len() <= CHUNK_BYTES.div_ceil(3) * 4
                && offset == file.bytes.len() as u64)
                .then(|| STANDARD.decode(data).ok())
                .flatten()
                .filter(|b| {
                    !b.is_empty()
                        && b.len() <= CHUNK_BYTES
                        && offset + b.len() as u64 <= file.info.len
                });
            let Some(bytes) = bytes else {
                files.remove(&id);
                return Err(invalid());
            };
            file.bytes.extend(bytes);
            file.touched = Instant::now();
            if !file.ready() {
                return Ok(Response::Done);
            }
            file.info.kind =
                MediaKind::detect(&file.info.name, &file.bytes[..file.bytes.len().min(512)]);
            Ok(Response::PageAttachment {
                attachment: file.info.clone(),
            })
        }
        Request::ReadPageAttachment { id, .. } => {
            let file = files.get(&id).filter(|f| f.ready()).ok_or_else(missing)?;
            Ok(Response::PageAttachment {
                attachment: file.info.clone(),
            })
        }
        Request::ReadPageChunk { id, offset, .. } => {
            let file = files.get(&id).filter(|f| f.ready()).ok_or_else(missing)?;
            if offset >= file.info.len {
                return Err(invalid());
            }
            let bytes = &file.bytes[offset as usize..];
            Ok(Response::PageChunk {
                data: STANDARD.encode(&bytes[..bytes.len().min(CHUNK_BYTES)]),
            })
        }
        _ => unreachable!(),
    })
}
