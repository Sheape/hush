//! Files on their way to the page. They stand where they will be until the machine has
//! them, one after the other, and each can be stopped or tried again.

use super::{line::Line, transfer};
use crate::{
    theme::ActiveHush as _,
    ui::{ForFingers as _, Meter, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::ids::ThreadId;
use hush_protocol::page::{Attachment, MediaKind};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub enum Added {
    /// What to put on the page, a block for each. There may be more later.
    Lines(Vec<String>),
    /// Nothing is left to wait for.
    Gone,
}

pub struct Adding {
    thread: ThreadId,
    files: Vec<File>,
    next: usize,
    /// The first file that has not failed is on its way.
    sending: Option<Task<()>>,
    focus: FocusHandle,
}

struct File {
    id: usize,
    name: SharedString,
    from: From,
    done: u64,
    total: u64,
    failed: Option<SharedString>,
}

#[derive(Clone)]
enum From {
    Disk(Arc<Local>),
    Memory(Arc<[u8]>),
}

pub(super) struct Local {
    pub path: PathBuf,
    release: Option<BackgroundExecutor>,
}

impl Local {
    pub fn new(path: PathBuf, picker: Option<&App>) -> Arc<Self> {
        let release = picker.and_then(|cx| {
            let cache = &cx.try_global::<super::PageFiles>()?.cache;
            let dir = path.parent()?;
            (dir.parent() == Some(cache) && dir.file_name()?.to_str()?.starts_with("gpui-import-"))
                .then(|| cx.background_executor().clone())
        });
        Arc::new(Self { path, release })
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if let Some(executor) = &self.release {
            let path = std::mem::take(&mut self.path);
            executor
                .spawn(async move {
                    let _ = std::fs::remove_file(&path);
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::remove_dir(dir);
                    }
                })
                .detach();
        }
    }
}

/// Ask the user for files.
pub fn choose(
    kind: Option<MediaKind>,
    thread: ThreadId,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Adding> {
    let ask = match kind {
        Some(MediaKind::Image) => "Add picture",
        Some(MediaKind::Video) => "Add video",
        Some(MediaKind::Audio) => "Add sound",
        Some(MediaKind::Html) => "Add web page",
        Some(MediaKind::File) | None => "Add file",
    };
    let chosen = cx.prompt_for_paths(prompt(true, ask));
    cx.new(|cx| {
        let mut this = Adding::new(thread, cx);
        this.sending = Some(cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update(cx, |this: &mut Adding, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => this.add_paths(&paths, Some(cx)),
                    Ok(Err(e)) => crate::toast::failed(format!("Could not choose files: {e}."), cx),
                    _ => {}
                }
                this.go_on(cx);
            });
        }));
        this
    })
}

/// Pictures and files that were copied. Words are left to the page, also when the program
/// they are from put a picture of them beside them.
pub fn from_clipboard(
    item: &ClipboardItem,
    thread: ThreadId,
    cx: &mut App,
) -> Option<Entity<Adding>> {
    let mut paths = Vec::new();
    let mut pictures = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::ExternalPaths(copied) => paths.extend_from_slice(copied.paths()),
            ClipboardEntry::Image(image) if !image.bytes.is_empty() => pictures.push(image),
            ClipboardEntry::String(words) if !words.text().trim().is_empty() => return None,
            _ => {}
        }
    }
    if paths.is_empty() && pictures.is_empty() {
        return None;
    }
    Some(cx.new(|cx| {
        let mut this = Adding::new(thread, cx);
        // With the files come pictures of their icons.
        if paths.is_empty() {
            for image in pictures {
                let name = format!("Pasted picture.{}", image.format.extension());
                let bytes = image.bytes.as_slice();
                this.add(name, From::Memory(bytes.into()), bytes.len() as u64);
            }
        }
        this.add_paths(&paths, None);
        this.start(cx);
        this
    }))
}

pub fn from_files(paths: &[PathBuf], thread: ThreadId, cx: &mut App) -> Entity<Adding> {
    cx.new(|cx| {
        let mut this = Adding::new(thread, cx);
        this.add_paths(paths, None);
        this.start(cx);
        this
    })
}

pub fn prompt(multiple: bool, ask: &'static str) -> PathPromptOptions {
    PathPromptOptions {
        files: true,
        directories: false,
        multiple,
        prompt: Some(ask.into()),
    }
}

/// Blocks. What a file is called and how large it is.
pub fn look(path: &Path) -> Result<(String, u64), SharedString> {
    let name = file_name(path);
    let file = std::fs::metadata(path).map_err(|e| format!("Could not read {name}: {e}."))?;
    match file.is_dir() {
        true => Err("This is a folder. Add the files in it instead.".into()),
        false => Ok((name, file.len())),
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

pub fn line(file: &Attachment, words: &str) -> Line {
    Line::stored(words, file.id, file.kind != MediaKind::File)
}

impl Adding {
    fn new(thread: ThreadId, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            files: Vec::new(),
            next: 0,
            sending: None,
            focus: cx.focus_handle(),
        }
    }

    fn add(&mut self, name: String, from: From, total: u64) {
        self.files.push(File {
            id: self.next,
            name: name.into(),
            from,
            done: 0,
            total,
            failed: None,
        });
        self.next += 1;
    }

    fn add_paths(&mut self, paths: &[PathBuf], picker: Option<&App>) {
        for path in paths {
            self.add(
                file_name(path),
                From::Disk(Local::new(path.clone(), picker)),
                0,
            );
        }
    }

    /// Before anyone can listen, so nothing may be said yet.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.sending = Some(cx.spawn(async move |this, cx| {
            let _ = this.update(cx, |this, cx| this.go_on(cx));
        }));
    }

    pub(super) fn go_on(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(file) = self.files.iter().find(|file| file.failed.is_none()) else {
            self.sending = None;
            if self.files.is_empty() {
                cx.emit(Added::Gone);
            }
            return;
        };
        let (id, thread, from) = (file.id, self.thread, file.from.clone());
        let pasted = file.name.to_string();
        self.sending = Some(cx.spawn(async move |this, cx| {
            let sent = async {
                let (name, source) = match from {
                    From::Memory(bytes) => (pasted, transfer::Source::Bytes(bytes)),
                    From::Disk(local) => {
                        let file = local.path.clone();
                        let look = cx.background_spawn(async move { look(&file) });
                        let (name, len) = look.await?;
                        let _ = this.update(cx, |this, cx| {
                            this.change(id, cx, |file| file.total = len);
                        });
                        (name, transfer::Source::File(local.path.clone()))
                    }
                };
                let progress = this.clone();
                let progress = move |done, cx: &mut App| {
                    let _ = progress
                        .update(cx, |this, cx| this.change(id, cx, |file| file.done = done));
                };
                cx.update(|cx| transfer::upload(thread, name, source, progress, cx))
                    .await
            };
            let sent: Result<Attachment, SharedString> = sent.await;
            let _ = this.update(cx, |this, cx| {
                match sent {
                    Ok(file) => {
                        this.files.retain(|file| file.id != id);
                        cx.emit(Added::Lines(vec![line(&file, &file.name).write()]));
                    }
                    Err(why) => this.change(id, cx, |file| file.failed = Some(why)),
                }
                this.go_on(cx);
            });
        }));
    }

    fn change(&mut self, id: usize, cx: &mut Context<Self>, change: impl FnOnce(&mut File)) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            change(file);
            cx.notify();
        }
    }

    pub(super) fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        let on_its_way = self.files.iter().find(|file| file.failed.is_none());
        let stop = on_its_way.is_some_and(|file| file.id == id);
        self.files.retain(|file| file.id != id);
        if stop || self.sending.is_none() {
            self.go_on(cx);
        }
        cx.notify();
    }

    fn try_again(&mut self, id: usize, cx: &mut Context<Self>) {
        self.change(id, cx, |file| (file.failed, file.done) = (None, 0));
        if self.sending.is_none() {
            self.go_on(cx);
        }
    }

    fn row(&self, file: &File, now: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = file.id;
        let quiet = cx.theme().muted_foreground;
        let says: SharedString = match &file.failed {
            Some(why) => why.clone(),
            None if !now => "Waiting".into(),
            None if file.total == 0 => "Reading".into(),
            None => format!("{} of {}", fmt::bytes(file.done), fmt::bytes(file.total)).into(),
        };
        let failed = file.failed.is_some();
        let share = file.done as f32 / file.total.max(1) as f32 * 100.;
        let stop = if failed { "Dismiss" } else { "Cancel" };
        v_flex()
            .id(("adding", id))
            .test_support()
            .role(if failed { Role::Alert } else { Role::Status })
            .aria_label(format!("{}: {says}", file.name))
            .w_full()
            .gap(px(7.))
            .px_3()
            .py(px(9.))
            .rounded(px(12.))
            .bg(cx.hush().wash)
            .text_sm()
            .child(
                h_flex()
                    .gap_x_3()
                    .gap_y_1()
                    .flex_wrap()
                    .child(
                        Icon::new(if failed {
                            IconName::TriangleAlert
                        } else {
                            IconName::Upload
                        })
                        .size(px(16.))
                        .text_color(if failed {
                            cx.hush().failed
                        } else {
                            quiet
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .truncate()
                            .child(file.name.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_color(if failed { cx.hush().failed } else { quiet })
                            .child(says),
                    )
                    .when(failed, |this| {
                        this.child(
                            Button::new(("again", id))
                                .xsmall()
                                .for_fingers(cx)
                                .label("Try again")
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.try_again(id, cx)),
                                ),
                        )
                    })
                    .child(
                        Button::new(("stop", id))
                            .xsmall()
                            .ghost()
                            .for_fingers(cx)
                            .label(stop)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
                    ),
            )
            .when(now && file.total > 0, |this| {
                let label = format!("Sending {}", file.name);
                this.child(Meter::new(("sent", id), label, share).height(px(4.)))
            })
    }
}

impl EventEmitter<Added> for Adding {}

impl Focusable for Adding {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Adding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self
            .files
            .iter()
            .find(|file| file.failed.is_none())
            .map(|file| file.id);
        let rows: Vec<_> = self
            .files
            .iter()
            .map(|file| (file, now == Some(file.id)))
            .collect();
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(file, now)| self.row(file, now, cx))
            .collect();
        v_flex()
            .w_full()
            .gap_1()
            .track_focus(&self.focus)
            .children(rows)
    }
}
