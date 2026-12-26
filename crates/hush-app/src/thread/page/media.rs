//! A file on the page: a picture, a video, a sound, a web page or anything else. The page
//! has only a line of Markdown for it, the thread's own machine has the file.
//!
//! Agents write on the page too, so nothing here trusts what it finds. Only pictures of that
//! machine load by themselves, everything else waits until the user asks for it. Nothing is
//! ever loaded from the web, and no script in a page runs.

mod adding;
mod files;
mod line;
mod mobile;
mod native;
mod picture;
#[cfg(all(test, feature = "shots"))]
mod tests;
mod view;

pub use adding::{Added, Adding, choose, from_clipboard, from_files};

use super::{
    embedded_block::{Part, PartEvent, Way},
    transfer,
};
use crate::{composer::WithoutGlass, toast, ui::open_link};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    prelude::*,
    *,
};
use hush_core::ids::ThreadId;
use hush_protocol::page::{Attachment, MediaKind};
use line::{Line, Target};
pub(super) use mobile::PageFiles;
use picture::Picture;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Larger pictures wait until the user asks for them.
const BY_ITSELF: u64 = 20 << 20;

/// Whether this paragraph is a file: one picture, or one link to something stored here.
pub fn is(line: &str) -> bool {
    Line::read(line).is_some()
}

pub struct Media {
    thread: ThreadId,
    /// As it is on the page.
    source: String,
    line: Option<Line>,
    stage: Stage,
    shown: Option<Shown>,
    /// How large what is shown is, also while it is not in memory.
    shape: Option<Size<f32>>,
    work: Option<Work>,
    problem: Option<Problem>,
    caption: Entity<InputState>,
    captioning: bool,
    reading: bool,
    focus: FocusHandle,
    /// There for as long as this is drawn.
    seat: WeakEntity<Seat>,
    leaving: Option<Subscription>,
    asking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Default)]
struct Seat {
    /// While a view of the system is on screen.
    plain: Option<WithoutGlass>,
}

enum Stage {
    New,
    /// The machine is asked what the file is.
    Asking(#[allow(dead_code)] Task<()>),
    Known(Attachment),
    Missing(SharedString),
    /// Not a file of this thread.
    Elsewhere,
}

enum Shown {
    Picture(Picture),
    Player(native::Player),
    Page {
        /// `None` where the system has no view for it. Its words are shown then.
        view: Option<NativeView>,
        html: SharedString,
        source: bool,
    },
}

/// Something on its way from or to the machine.
struct Work {
    says: &'static str,
    done: u64,
    total: u64,
    _task: Task<()>,
}

struct Problem {
    says: SharedString,
    again: Again,
}

#[derive(Clone)]
enum Again {
    Get(Then),
    Send(Arc<adding::Local>),
}

/// What the user wants the file for.
#[derive(Clone)]
enum Then {
    Picture,
    Play,
    Page,
    Open,
    Save(PathBuf),
    Export,
}

enum Got {
    Picture(Picture),
    Play(Arc<Path>),
    Page { html: String, harmless: String },
    Open(Arc<Path>),
    Saved,
    Export(Arc<Path>),
}

impl Media {
    pub fn new(
        thread: ThreadId,
        markdown: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let caption = cx.new(|cx| InputState::new(window, cx).placeholder("Write a caption"));
        let focus = cx.focus_handle();
        let _subscriptions = vec![
            cx.subscribe_in(&caption, window, Self::captioned),
            cx.on_focus_in(&focus, window, |_, _, cx| {
                // The page would take its keys for the block that had the caret before. No
                // field of its own has it, so the page hears of one that is not there.
                cx.emit(PartEvent::Field(WeakEntity::new_invalid()));
                cx.notify();
            }),
            cx.on_focus_out(&focus, window, |_, _, _, cx| cx.notify()),
            cx.on_release(|this, cx| this.forget(cx)),
        ];
        let mut this = Self {
            thread,
            source: String::new(),
            line: None,
            stage: Stage::Elsewhere,
            shown: None,
            shape: None,
            work: None,
            problem: None,
            caption,
            captioning: false,
            reading: false,
            focus,
            seat: WeakEntity::new_invalid(),
            leaving: None,
            asking: None,
            _subscriptions,
        };
        this.set_markdown(markdown, window, cx);
        this
    }

    fn file(&self) -> Option<&Attachment> {
        match &self.stage {
            Stage::Known(file) => Some(file),
            _ => None,
        }
    }

    fn kind(&self) -> Option<MediaKind> {
        self.file().map(|file| match file.kind {
            // The machine knows whole pages only, and agents write parts of one. Showing it
            // is as harmless whatever is in it.
            MediaKind::File if files::is_page(&file.name) => MediaKind::Html,
            kind => kind,
        })
    }

    /// What it is called.
    fn name(&self) -> SharedString {
        let words = self
            .line
            .as_ref()
            .map(|line| line.words.trim())
            .unwrap_or_default();
        match self.file() {
            Some(file) => file.name.clone().into(),
            None if words.is_empty() => "File".into(),
            None => words.to_string().into(),
        }
    }

    /// What is written under it. The name alone is not worth a caption.
    fn words(&self) -> &str {
        let words = self
            .line
            .as_ref()
            .map(|line| line.words.as_str())
            .unwrap_or_default();
        match self.file().is_some_and(|file| file.name == words) {
            true => "",
            false => words,
        }
    }

    fn fill_caption(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let words = self.words().to_string();
        self.caption.update(cx, |caption, cx| {
            if caption.value() != words {
                caption.set_value(words, window, cx);
            }
        });
    }

    /// Where it is drawn it is wanted, and only there.
    fn sit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seat = window.use_keyed_state("seat", cx, |_, cx| {
            cx.on_release(|seat: &mut Seat, cx| {
                if seat.plain.take().is_some() {
                    cx.refresh_windows();
                }
            })
            .detach();
            Seat::default()
        });
        if self.seat != seat.downgrade() {
            self.seat = seat.downgrade();
            self.leaving = Some(cx.observe_release(&seat, |this, _, _| {
                if let Some(Shown::Player(player)) = &this.shown {
                    player.pause();
                }
            }));
        }
        let native = match &self.shown {
            Some(Shown::Player(_)) => true,
            Some(Shown::Page { view, source, .. }) => view.is_some() && !source,
            _ => false,
        };
        if seat.read(cx).plain.is_some() != native {
            let plain = native.then(|| WithoutGlass::hold(cx));
            seat.update(cx, |seat, _| seat.plain = plain);
            // The message field may have been drawn already.
            cx.defer(|cx| cx.refresh_windows());
        }
        match &self.stage {
            Stage::New => self.ask(window, cx),
            Stage::Known(file)
                if file.kind == MediaKind::Image
                    && file.len <= BY_ITSELF
                    && self.shown.is_none()
                    && self.work.is_none()
                    && self.problem.is_none() =>
            {
                self.get(Then::Picture, window, cx);
            }
            _ => {}
        }
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Target::Stored(id)) = self.line.as_ref().map(|line| line.target.clone()) else {
            return;
        };
        let answer = transfer::attachment(self.thread, id, cx);
        self.stage = Stage::Asking(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.stage = match answer {
                    Ok(file) => Stage::Known(file),
                    Err(why) => Stage::Missing(why),
                };
                this.fill_caption(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Bring the file here and do with it what the user wants.
    fn get(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file().cloned() else {
            return;
        };
        self.problem = None;
        let this = cx.weak_entity();
        let progress = move |done, cx: &mut App| Self::progress(&this, done, cx);
        let download = transfer::download(self.thread, &file, progress, cx);
        let svg = cx.svg_renderer();
        let again = Again::Get(then.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let got = match download.await {
                Ok(path) => cx.background_spawn(use_file(path, then, svg)).await,
                Err(why) => Err(why),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                match got {
                    Ok(got) => this.show(got, window, cx),
                    Err(says) => this.problem = Some(Problem { says, again }),
                }
                cx.notify();
            });
        });
        self.work = Some(Work {
            says: "Loading",
            done: 0,
            total: file.len,
            _task: task,
        });
        cx.notify();
    }

    fn progress(this: &WeakEntity<Self>, done: u64, cx: &mut App) {
        // A file that is here already says so while this is being changed.
        let this = this.clone();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(work) = &mut this.work {
                    work.done = done;
                    cx.notify();
                }
            });
        });
    }

    fn show(&mut self, got: Got, window: &mut Window, cx: &mut Context<Self>) {
        match got {
            Got::Picture(picture) => {
                let bytes = picture.bytes();
                self.shape = Some(picture.size);
                self.forget(cx);
                self.shown = Some(Shown::Picture(picture));
                let this = cx.entity();
                cx.defer(move |cx| picture::keep(&this, bytes, cx));
            }
            // The user went elsewhere while it was on its way.
            Got::Play(_) if self.seat.upgrade().is_none() => {}
            Got::Play(path) | Got::Open(path) if cx.has_global::<PageFiles>() => {
                if self.can_open(cx) {
                    self.system_file(path, false, cx);
                }
            }
            Got::Export(path) => self.system_file(path, true, cx),
            Got::Play(path) => match native::Player::new(&path, window, cx) {
                Some(player) => {
                    window.focus(&self.focus, cx);
                    self.shown = Some(Shown::Player(player));
                    self.watch_player(window, cx);
                }
                None => cx.open_with_system(&path),
            },
            Got::Page { html, harmless } => {
                self.shown = Some(Shown::Page {
                    view: native::page(&harmless, window, cx),
                    html: html.into(),
                    source: false,
                });
            }
            Got::Open(path) => cx.open_with_system(&path),
            Got::Saved => toast::done(format!("Saved {}", self.name()), cx),
        }
    }

    /// The system reads the file on its own and tells only when asked.
    fn watch_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            for _ in 0..100 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let settled = this.update(cx, |this, cx| {
                    let Some(Shown::Player(player)) = &this.shown else {
                        return true;
                    };
                    if player.failed() {
                        this.shown = None;
                        this.problem = Some(Problem {
                            says: "The system's player cannot play this file.".into(),
                            again: Again::Get(Then::Open),
                        });
                        cx.notify();
                        return true;
                    }
                    let shape = player.shape();
                    if shape.is_some() {
                        this.shape = shape;
                        cx.notify();
                    }
                    shape.is_some()
                });
                if settled.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    fn forget(&mut self, cx: &mut App) {
        if let Some(Shown::Picture(picture)) = self.shown.take() {
            cx.drop_image(picture.image, None);
        }
    }

    /// Give up the memory of a picture, unless it is on screen.
    fn forget_picture(&mut self, cx: &mut App) -> bool {
        let out_of_view = self.seat.upgrade().is_none();
        if out_of_view {
            self.forget(cx);
        }
        out_of_view
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget(cx);
        self.shape = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work = None;
        // A picture would only start again.
        self.problem = Some(Problem {
            says: "Stopped.".into(),
            again: Again::Get(self.wanted()),
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// What pressing it does.
    fn wanted(&self) -> Then {
        match self.kind() {
            Some(MediaKind::Image) => match self.shown {
                Some(_) => Then::Open,
                None => Then::Picture,
            },
            Some(MediaKind::Video | MediaKind::Audio) => Then::Play,
            Some(MediaKind::Html) => Then::Page,
            _ => Then::Open,
        }
    }

    fn press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        match (&self.shown, &self.stage) {
            (Some(Shown::Player(player)), _) => player.toggle(),
            (Some(Shown::Page { .. }), _) => self.close(window, cx),
            (_, Stage::Elsewhere) => self.open_address(cx),
            (_, Stage::Known(_)) => match self.wanted() {
                Then::Open => self.open(window, cx),
                then => self.get(then, window, cx),
            },
            _ => {}
        }
    }

    fn open_address(&self, cx: &mut App) {
        if let Some(Target::Elsewhere(address)) = self.line.as_ref().map(|line| &line.target) {
            open_link(address, cx);
        }
    }

    fn system_file(&self, path: Arc<Path>, save: bool, cx: &mut App) {
        if self.seat.upgrade().is_none() {
            return;
        }
        let files = cx.global::<PageFiles>();
        let action = if save { files.save } else { files.open };
        let result = action(path, cx);
        let name = self.name();
        cx.spawn(async move |cx| {
            let result = result.await;
            cx.update(|cx| match result {
                Ok(true) if save => toast::done(format!("Saved {name}"), cx),
                Err(why) => toast::failed(why, cx),
                _ => {}
            });
        })
        .detach();
    }

    fn can_open(&self, cx: &App) -> bool {
        self.file().is_some_and(|file| {
            files::opens(&file.name)
                && (!cx.has_global::<PageFiles>()
                    || (file.kind != MediaKind::Html && !files::runs(&file.name)))
        })
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.can_open(cx) {
            true => self.get(Then::Open, window, cx),
            false => self.save(window, cx),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.file().map(|file| file.name.clone()) else {
            return;
        };
        if cx.has_global::<PageFiles>() {
            return self.get(Then::Export, window, cx);
        }
        // An empty folder leaves it to the system, which knows the last one.
        let chosen = cx.prompt_for_new_path(Path::new(""), Some(&name));
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update_in(cx, |this, window, cx| match chosen {
                Ok(Ok(Some(path))) => this.get(Then::Save(path), window, cx),
                Ok(Err(e)) => toast::failed(format!("Could not ask where to save it: {e}."), cx),
                _ => {}
            });
        }));
    }

    fn replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(adding::prompt(false, "Replace"));
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update_in(cx, |this, window, cx| match chosen {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.send(adding::Local::new(path, Some(cx)), window, cx);
                    }
                }
                Ok(Err(e)) => toast::failed(format!("Could not choose a file: {e}."), cx),
                _ => {}
            });
        }));
    }

    /// Put another file in the place of this one.
    fn send(&mut self, local: Arc<adding::Local>, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        let thread = self.thread;
        let path = local.path.clone();
        let again = Again::Send(local);
        let task = cx.spawn_in(window, async move |this, cx| {
            let look = path.clone();
            let sent = async {
                let (name, len) = cx
                    .background_spawn(async move { adding::look(&look) })
                    .await?;
                let progress = this.clone();
                let upload = this.update(cx, |this, cx| {
                    if let Some(work) = &mut this.work {
                        work.total = len;
                    }
                    let progress = move |done, cx: &mut App| Self::progress(&progress, done, cx);
                    transfer::upload(thread, name, transfer::Source::File(path), progress, cx)
                });
                upload.map_err(|_| SharedString::default())?.await
            };
            let sent = sent.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                match sent {
                    Ok(file) => this.take(file, window, cx),
                    Err(says) => this.problem = Some(Problem { says, again }),
                }
                cx.notify();
            });
        });
        self.work = Some(Work {
            says: "Sending",
            done: 0,
            total: 0,
            _task: task,
        });
        cx.notify();
    }

    fn take(&mut self, file: Attachment, window: &mut Window, cx: &mut Context<Self>) {
        let words = match self.words().trim() {
            "" => file.name.clone(),
            words => words.to_string(),
        };
        self.line = Some(adding::line(&file, &words));
        self.forget(cx);
        self.shape = None;
        self.stage = Stage::Known(file);
        self.fill_caption(window, cx);
        self.edited(cx);
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        if let Some(line) = &self.line {
            self.source = line.write();
        }
        cx.emit(PartEvent::Edited);
        cx.notify();
    }

    fn write_caption(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.captioning = true;
        self.caption
            .update(cx, |caption, cx| caption.focus(window, cx));
        cx.notify();
    }

    fn captioned(
        &mut self,
        caption: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let words = caption.read(cx).value();
                if words == self.words() {
                    return;
                }
                let name = self.file().map(|file| file.name.clone());
                if let Some(line) = &mut self.line {
                    line.words = match words.trim() {
                        "" => name.unwrap_or_default(),
                        _ => words.into(),
                    };
                    self.edited(cx);
                }
            }
            InputEvent::PressEnter { .. } => cx.emit(PartEvent::Below),
            InputEvent::Blur => {
                self.captioning = false;
                cx.notify();
            }
            InputEvent::Focus => {}
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        let with_others = held.control || held.alt || held.platform || held.shift;
        if with_others || !self.focus.is_focused(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" | "left" => cx.emit(PartEvent::Leave(Way::Up)),
            "down" | "right" => cx.emit(PartEvent::Leave(Way::Down)),
            "space" => self.press(window, cx),
            "enter" if !self.reading => cx.emit(PartEvent::Below),
            "backspace" | "delete" if !self.reading => cx.emit(PartEvent::Remove),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.problem.take().map(|problem| problem.again) {
            Some(Again::Get(Then::Open)) => self.open(window, cx),
            Some(Again::Get(then)) => self.get(then, window, cx),
            Some(Again::Send(path)) => self.send(path, window, cx),
            None => {}
        }
    }
}

/// For the background: everything that reads or writes the file itself.
async fn use_file(path: Arc<Path>, then: Then, svg: SvgRenderer) -> Result<Got, SharedString> {
    Ok(match then {
        Then::Picture => Got::Picture(picture::read(path, svg).await?),
        Then::Page => {
            let html = files::read_html(&path)?;
            let harmless = files::harmless(&html);
            Got::Page { html, harmless }
        }
        Then::Play => {
            files::prepare(&path)?;
            Got::Play(path)
        }
        Then::Open => {
            files::prepare(&path)?;
            Got::Open(path)
        }
        Then::Export => Got::Export(path),
        Then::Save(to) => {
            files::save(&path, &to)?;
            Got::Saved
        }
    })
}

impl EventEmitter<PartEvent> for Media {}

impl Focusable for Media {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Part for Media {
    fn markdown(&self, _: &App) -> String {
        self.source.clone()
    }

    fn set_markdown(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>) {
        let line = Line::read(markdown);
        let target = |line: &Option<Line>| line.as_ref().map(|line| line.target.clone());
        let same = self.line.is_some() && target(&line) == target(&self.line);
        self.source = markdown.to_string();
        self.line = line;
        if !same {
            self.forget(cx);
            self.shape = None;
            (self.work, self.problem) = (None, None);
            self.stage = match target(&self.line) {
                Some(Target::Stored(_)) => Stage::New,
                _ => Stage::Elsewhere,
            };
        }
        self.fill_caption(window, cx);
        cx.notify();
    }

    fn enter(&mut self, _: Way, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        self.reading = reading;
        self.captioning = false;
        cx.notify();
    }
}
