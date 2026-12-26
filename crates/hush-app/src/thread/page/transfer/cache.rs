use super::{Attachment, DaemonId, ThreadId};
use gpui_kit::{App, AppContext as _, BackgroundExecutor, Global, SharedString, Task};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, Write as _},
    os::unix::fs::PermissionsExt as _,
    path::Path,
    sync::{Arc, Weak},
};
use tempfile::TempDir;

const BYTES: u64 = 512 << 20;
const FILES: usize = 128;

#[derive(Default)]
struct Cache {
    files: VecDeque<Entry>,
    writing: Vec<(Weak<()>, u64)>,
}
impl Global for Cache {}

pub(super) enum Slot {
    Ready(Arc<Path>),
    New(Task<Result<Writing, SharedString>>),
}

pub(super) struct Entry {
    daemon: DaemonId,
    thread: ThreadId,
    info: Attachment,
    executor: BackgroundExecutor,
    reservation: Option<Arc<()>>,
    path: Arc<Path>,
    directory: Option<TempDir>,
}

pub(super) fn reserve(
    daemon: DaemonId,
    thread: ThreadId,
    info: &Attachment,
    cx: &mut App,
) -> Result<Slot, SharedString> {
    if !cx.has_global::<Cache>() {
        cx.set_global(Cache::default());
        cx.on_app_quit(|cx| {
            let mut files = std::mem::take(&mut cx.global_mut::<Cache>().files);
            cx.background_spawn(async move {
                for entry in &mut files {
                    drop(entry.directory.take());
                }
            })
        })
        .detach();
    }
    let executor = cx.background_executor().clone();
    let cache = cx.global_mut::<Cache>();
    let files = &mut cache.files;
    if let Some(at) = files
        .iter()
        .position(|entry| entry.daemon == daemon && entry.thread == thread && entry.info == *info)
    {
        let entry = files.remove(at).unwrap();
        let path = entry.path.clone();
        files.push_back(entry);
        return Ok(Slot::Ready(path));
    }
    cache
        .writing
        .retain(|(active, _)| active.strong_count() != 0);
    let mut total = info.len
        + cache.writing.iter().map(|(_, len)| len).sum::<u64>()
        + files.iter().map(|f| f.info.len).sum::<u64>();
    let mut evicted = Vec::new();
    while total > BYTES || files.len() + cache.writing.len() >= FILES {
        let Some(at) = files
            .iter()
            .position(|file| Arc::strong_count(&file.path) == 1)
        else {
            executor.spawn(async move { drop(evicted) }).detach();
            return Err("Close another attachment and try again.".into());
        };
        let mut old = files.remove(at).unwrap();
        total -= old.info.len;
        evicted.extend(old.directory.take());
    }
    let reservation = Arc::new(());
    cache.writing.push((Arc::downgrade(&reservation), info.len));
    let root = cx
        .try_global::<super::super::media::PageFiles>()
        .map(|files| files.cache.clone());
    let info = info.clone();
    Ok(Slot::New(cx.background_spawn(async move {
        for old in evicted {
            old.close().map_err(failed)?;
        }
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("hush-page-")
            .permissions(fs::Permissions::from_mode(0o700));
        let directory = match root {
            Some(root) => builder.tempdir_in(root),
            None => builder.tempdir(),
        }
        .map_err(failed)?;
        let path = Arc::from(directory.path().join(&info.name));
        let (file, partial) = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o600))
            .tempfile_in(directory.path())
            .map_err(failed)?
            .keep()
            .map_err(|err| failed(err.error))?;
        let entry = Entry {
            daemon,
            thread,
            info,
            executor,
            reservation: Some(reservation),
            directory: Some(directory),
            path,
        };
        Ok(Writing {
            file,
            partial,
            entry,
        })
    })))
}

fn failed(error: io::Error) -> SharedString {
    format!("Could not save a temporary copy: {error}.").into()
}

pub(super) struct Writing {
    file: File,
    partial: std::path::PathBuf,
    entry: Entry,
}

impl Writing {
    pub(super) fn write(&mut self, bytes: &[u8]) -> Result<(), SharedString> {
        self.file.write_all(bytes).map_err(failed)
    }

    pub(super) fn finish(mut self) -> Result<Entry, SharedString> {
        self.file.flush().map_err(failed)?;
        if self.file.metadata().map_err(failed)?.len() != self.entry.info.len {
            return Err(super::INVALID.into());
        }
        drop(self.file);
        fs::rename(self.partial, &self.entry.path).map_err(failed)?;
        Ok(self.entry)
    }
}

impl Entry {
    pub(super) fn keep(mut self, cx: &mut App) -> Arc<Path> {
        self.reservation = None;
        let path = self.path.clone();
        cx.global_mut::<Cache>().files.push_back(self);
        path
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(dir) = self.directory.take() {
            let reservation = self.reservation.take();
            self.executor
                .spawn(async move { drop((dir, reservation)) })
                .detach();
        }
    }
}
