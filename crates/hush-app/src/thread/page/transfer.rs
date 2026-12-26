mod cache;
#[cfg(all(test, feature = "shots"))]
mod tests;

use crate::fleet::{DaemonId, FleetExt as _};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::{App, AppContext as _, AsyncApp, SharedString, Task};
use hush_core::ids::{AttachmentId, ThreadId};
use hush_protocol::{
    Request, Response,
    page::{Attachment, CHUNK_BYTES, MAX_ATTACHMENT_BYTES},
};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::{Semaphore, oneshot};

static TRANSFERS: Semaphore = Semaphore::const_new(4);

pub enum Source {
    File(PathBuf),
    Bytes(Arc<[u8]>),
}

const UNEXPECTED: &str =
    "The machine returned an unexpected answer. Update hush there and try again.";
const CHANGED: &str = "The file changed while it was being sent. Try again.";
const INVALID: &str = "The attachment is incomplete or damaged. Try downloading it again.";

fn check_name(name: &str) -> Result<(), SharedString> {
    if name.trim().is_empty()
        || name.len() > 255
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err("Choose a simple file name of at most 255 bytes.".into());
    }
    Ok(())
}

fn check_len(len: u64) -> Result<(), SharedString> {
    match len {
        0 => Err("The file is empty. Choose another file.".into()),
        1..=MAX_ATTACHMENT_BYTES => Ok(()),
        _ => Err("Choose a file no larger than 256 MiB.".into()),
    }
}

fn daemon(thread: ThreadId, cx: &App) -> Result<DaemonId, SharedString> {
    cx.fleet()
        .thread(thread)
        .map(|thread| thread.daemon)
        .ok_or_else(|| "This thread is no longer available.".into())
}

async fn request(
    daemon: DaemonId,
    request: Request,
    cx: &mut AsyncApp,
) -> Result<Response, SharedString> {
    cx.update(|cx| cx.call(daemon, request))
        .await
        .map_err(|failure| failure.message.into())
}

fn open(source: Source) -> Result<(Box<dyn Read + Send>, u64), SharedString> {
    match source {
        Source::Bytes(bytes) => {
            let len = bytes.len() as u64;
            Ok((Box::new(Cursor::new(bytes)), len))
        }
        Source::File(path) => {
            let failed = |err| format!("Could not read the file: {err}.");
            if !path.metadata().map_err(failed)?.is_file() {
                return Err("Choose a regular file.".into());
            }
            let file = File::open(path).map_err(failed)?;
            let len = file.metadata().map_err(failed)?.len();
            Ok((Box::new(file), len))
        }
    }
}

pub fn upload(
    thread: ThreadId,
    name: String,
    source: Source,
    progress: impl Fn(u64, &mut App) + 'static,
    cx: &mut App,
) -> Task<Result<Attachment, SharedString>> {
    let daemon = daemon(thread, cx);
    cx.spawn(async move |cx| {
        let daemon = daemon?;
        check_name(&name)?;
        let _permit = TRANSFERS.acquire().await.expect("never closed");
        let (mut reader, len) = cx.background_spawn(async move { open(source) }).await?;
        check_len(len)?;
        let start = Request::StartPageUpload {
            thread,
            name: name.clone(),
            len,
        };
        let (ready, started) = oneshot::channel();
        let (done, finished) = oneshot::channel();
        // Even if the caller leaves before the first reply, the daemon may allocate an id.
        cx.spawn(async move |cx| {
            let answer = match request(daemon, start, cx).await {
                Ok(Response::PageUpload { id }) => Ok(id),
                Ok(_) => Err(SharedString::from(UNEXPECTED)),
                Err(error) => Err(error),
            };
            let id = answer.as_ref().ok().copied();
            let _ = ready.send(answer);
            if let Some(id) = id
                && finished.await.is_err()
            {
                let _ = request(daemon, Request::CancelPageUpload { thread, id }, cx).await;
            }
        })
        .detach();
        let id = started
            .await
            .map_err(|_| "The upload stopped. Try again.")??;
        let mut offset = 0;
        loop {
            let count = (len - offset).min(CHUNK_BYTES as u64);
            let end = offset + count;
            let data;
            (reader, data) = cx
                .background_spawn(async move {
                    let mut chunk = vec![0; count as usize];
                    reader.read_exact(&mut chunk).map_err(|_| CHANGED)?;
                    if end == len && reader.read(&mut [0]).map_err(|_| CHANGED)? != 0 {
                        return Err(CHANGED);
                    }
                    Ok((reader, STANDARD.encode(chunk)))
                })
                .await?;
            let send = Request::UploadPageChunk {
                thread,
                id,
                offset,
                data,
            };
            match request(daemon, send, cx).await? {
                Response::Done if end < len => {
                    offset = end;
                    cx.update(|cx| progress(offset, cx));
                }
                Response::PageAttachment { attachment }
                    if end == len
                        && attachment.id == id
                        && attachment.len == len
                        && attachment.name == name =>
                {
                    let _ = done.send(());
                    cx.update(|cx| progress(len, cx));
                    return Ok(attachment);
                }
                _ => return Err(UNEXPECTED.into()),
            }
        }
    })
}

pub fn attachment(
    thread: ThreadId,
    id: AttachmentId,
    cx: &mut App,
) -> Task<Result<Attachment, SharedString>> {
    let daemon = daemon(thread, cx);
    cx.spawn(async move |cx| {
        let read = Request::ReadPageAttachment { thread, id };
        match request(daemon?, read, cx).await? {
            Response::PageAttachment { attachment } if attachment.id == id => {
                check_name(&attachment.name)?;
                check_len(attachment.len)?;
                Ok(attachment)
            }
            _ => Err(UNEXPECTED.into()),
        }
    })
}

pub fn download(
    thread: ThreadId,
    attachment: &Attachment,
    progress: impl Fn(u64, &mut App) + 'static,
    cx: &mut App,
) -> Task<Result<Arc<Path>, SharedString>> {
    let daemon = match daemon(thread, cx) {
        Ok(daemon) => daemon,
        Err(error) => return Task::ready(Err(error)),
    };
    if let Err(error) = check_name(&attachment.name).and_then(|_| check_len(attachment.len)) {
        return Task::ready(Err(error));
    }
    let pending = match cache::reserve(daemon, thread, attachment, cx) {
        Ok(cache::Slot::Ready(path)) => {
            progress(attachment.len, cx);
            return Task::ready(Ok(path));
        }
        Ok(cache::Slot::New(pending)) => pending,
        Err(error) => return Task::ready(Err(error)),
    };
    let (id, len) = (attachment.id, attachment.len);
    cx.spawn(async move |cx| {
        let _permit = TRANSFERS.acquire().await.expect("never closed");
        let mut file = pending.await?;
        let mut offset = 0;
        while offset < len {
            let read = Request::ReadPageChunk { thread, id, offset };
            let Response::PageChunk { data } = request(daemon, read, cx).await? else {
                return Err(UNEXPECTED.into());
            };
            let written;
            (file, written) = cx
                .background_spawn(async move {
                    if data.len() > CHUNK_BYTES.div_ceil(3) * 4 {
                        return Err(SharedString::from(INVALID));
                    }
                    let chunk = STANDARD.decode(data).map_err(|_| INVALID)?;
                    let count = chunk.len() as u64;
                    if count == 0 || chunk.len() > CHUNK_BYTES || count > len - offset {
                        return Err(INVALID.into());
                    }
                    file.write(&chunk)?;
                    Ok((file, count))
                })
                .await?;
            offset += written;
            cx.update(|cx| progress(offset, cx));
        }
        let complete = cx.background_spawn(async move { file.finish() }).await?;
        Ok(cx.update(|cx| complete.keep(cx)))
    })
}
