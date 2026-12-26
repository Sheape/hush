//! Reading and saving. Text is never thrown away: what cannot be saved stays in the
//! editor, and what someone else saved meanwhile is put beside it.

use super::{Held, Stage, ThreadPage, merge, words};
use crate::{
    fleet::{Changed, DaemonId, FleetExt as _, Topic},
    prefs,
};
use gpui_kit::*;
use hush_core::ids::{AgentId, MachineId, ThreadId};
use hush_protocol::{ErrorCode, Failure, Request, Response, page::Page};
use std::{collections::VecDeque, time::Duration};

const PAUSE: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) struct SyncState {
    owner: Option<MachineId>,
    closing: bool,
    refresh: bool,
    deferred: Option<Page>,
    merging: Option<Task<()>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Save {
    pub text: SharedString,
    /// Whose words the user took over with it.
    pub agent: Option<AgentId>,
}

const DRAFTS: &str = "page_drafts";

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Unsaved {
    owner: MachineId,
    text: String,
    revision: u64,
    base: String,
    sent: Option<String>,
}

struct WatchingDrafts;
impl Global for WatchingDrafts {}

fn watch_drafts(cx: &mut App) {
    if cx.has_global::<WatchingDrafts>() {
        return;
    }
    cx.set_global(WatchingDrafts);
    cx.default_global::<Held>().unsaved = prefs::get(DRAFTS, cx);
    prune(cx);
    cx.subscribe(&cx.daemons(), |_, change: &Changed, cx| {
        if change.changes.touches(Topic::Everything) || change.changes.touches(Topic::Status) {
            prune(cx);
        }
    })
    .detach();
}

fn deleted(owner: MachineId, thread: ThreadId, cx: &App) -> bool {
    let fleet = cx.fleet();
    fleet.thread(thread).is_none()
        && cx.daemons().read(cx).list().iter().any(|daemon| {
            daemon.is_online() && fleet.machine_of(daemon.id).is_some_and(|m| m.id == owner)
        })
}

fn prune(cx: &mut App) {
    let removed: Vec<_> = cx
        .global::<Held>()
        .unsaved
        .iter()
        .filter_map(|(&id, draft)| deleted(draft.owner, id, cx).then_some(id))
        .collect();
    if !removed.is_empty() {
        let held = cx.global_mut::<Held>();
        for id in removed {
            held.unsaved.remove(&id);
        }
        persist(cx);
    }
}

fn persist(cx: &mut App) {
    let drafts = cx.global::<Held>().unsaved.clone();
    prefs::set(DRAFTS, &drafts, cx);
}

fn forget(thread: ThreadId, cx: &mut App) {
    if cx.global_mut::<Held>().unsaved.remove(&thread).is_some() {
        persist(cx);
    }
}

fn page(answer: Result<Response, Failure>) -> Result<Page, Failure> {
    match answer? {
        Response::Page { page } => Ok(page),
        _ => Err(Failure::new(
            ErrorCode::Unsupported,
            "The daemon gave another answer than the page. Update hush there.",
        )),
    }
}

impl ThreadPage {
    /// Where the page is, if it can be reached.
    pub(super) fn daemon(&self, cx: &App) -> Option<DaemonId> {
        let fleet = cx.fleet();
        let thread = fleet.thread(self.thread)?;
        thread.online.then_some(thread.daemon)
    }

    fn busy(&self) -> bool {
        self.sync.closing
            || self.reading.is_some()
            || self.saving.is_some()
            || self.sync.merging.is_some()
    }

    pub(super) fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.sync.deferred.is_some() {
            self.sync.refresh = true;
            return;
        }
        self.sync.refresh = false;
        let Some(daemon) = self.daemon(cx) else {
            return;
        };
        watch_drafts(cx);
        self.sync.owner = cx.fleet().machine_of(daemon).map(|m| m.id);
        let latest = Request::ReadPage {
            thread: self.thread,
            revision: None,
        };
        let answer = cx.call(daemon, latest);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = page(answer.await);
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = None;
                match answer {
                    Ok(page) => this.found(page, window, cx),
                    Err(failure) if !this.is_ready() => {
                        this.stage = Stage::Failed(failure.message.into());
                    }
                    Err(_) => {}
                }
                this.save_next(window, cx);
                cx.notify();
            });
        }));
    }

    fn found(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_ready() {
            self.stage = Stage::Ready;
            let held = cx
                .global::<Held>()
                .unsaved
                .get(&self.thread)
                .filter(|held| Some(held.owner) == self.sync.owner)
                .cloned();
            let Some(held) = held else {
                let text = page.markdown.clone();
                self.page = page;
                return self.show(text, window, cx);
            };
            if held.text == page.markdown
                || held.base == page.markdown
                || held.sent.is_some_and(|sent| sent == page.markdown)
            {
                self.page = page;
                return self.show(held.text, window, cx);
            }
            self.page = Page {
                revision: held.revision,
                markdown: held.base,
                ..Page::default()
            };
            if page.revision <= self.page.revision {
                self.clash(page);
                return self.show(held.text, window, cx);
            }
            self.show(held.text, window, cx);
        }
        if page.revision <= self.theirs.as_ref().unwrap_or(&self.page).revision {
            return;
        }
        if self.is_composing(cx) {
            self.sync.deferred = Some(page);
            return;
        }
        let mine = self.text(cx);
        if mine == page.markdown {
            self.queue.clear();
            self.theirs = None;
            self.problem = None;
            self.page = page;
            return self.edited(window, cx);
        }
        if self.theirs.is_some() {
            return self.clash(page);
        }
        if self.queue.is_empty() && mine == self.page.markdown {
            let text = page.markdown.clone();
            self.problem = None;
            self.page = page;
            return self.show(text, window, cx);
        }
        if self
            .queue
            .front()
            .is_some_and(|next| next.text == page.markdown)
        {
            self.queue.pop_front();
            self.page = page;
            self.problem = None;
            return self.edited(window, cx);
        }
        let base = self.page.markdown.clone();
        let queue = self.queue.clone();
        let work = cx.background_spawn(async move {
            let result = rebase(&base, &mine, &queue, &page.markdown);
            (mine, queue, page, result)
        });
        self.sync.merging = Some(cx.spawn_in(window, async move |this, cx| {
            let (mine, queue, page, result) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sync.merging = None;
                if this.is_composing(cx) || this.text(cx) != mine || this.queue != queue {
                    this.found(page, window, cx);
                } else if let Ok((text, queue)) = result {
                    this.page = page;
                    this.queue = queue;
                    this.problem = None;
                    this.show(text, window, cx);
                } else {
                    this.clash(page);
                }
                this.save_next(window, cx);
                cx.notify();
            });
        }));
    }

    fn clash(&mut self, page: Page) {
        self.theirs = Some(page);
        self.asking = false;
        self.unsaved = true;
        self.difference = None;
        self.comparing = None;
        self.pause = None;
    }

    pub(super) fn save_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pause = None;
        if !self.is_ready() || self.is_composing(cx) {
            return;
        }
        if let Some(page) = self.sync.deferred.take() {
            self.found(page, window, cx);
            self.save_next(window, cx);
            return;
        }
        if !self.unsaved && self.queue.is_empty() {
            forget(self.thread, cx);
        }
        if self.unsaved && self.theirs.is_none() {
            self.pause = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(PAUSE).await;
                let _ = this.update_in(cx, |this, window, cx| this.save(window, cx));
            }));
        }
    }

    /// Save the text as it is.
    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pause = None;
        if !self.is_ready() || self.theirs.is_some() || self.is_composing(cx) {
            return;
        }
        let text = self.text(cx);
        if text != self.page.markdown || !self.queue.is_empty() {
            // One of the user's own that has not left yet is outdated by the next.
            let waiting = self.queue.len() > usize::from(self.saving.is_some());
            if waiting && self.queue.back().is_some_and(|last| last.agent.is_none()) {
                self.queue.pop_back();
            }
            self.queue(text, None);
        }
        self.save_next(window, cx);
        cx.notify();
    }

    pub(super) fn queue(&mut self, text: SharedString, agent: Option<AgentId>) {
        if self.queue.back().is_none_or(|last| last.text != text) {
            self.queue.push_back(Save { text, agent });
        }
    }

    pub(super) fn save_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.sync.deferred.is_some() {
            return;
        }
        if self.sync.refresh {
            return self.read(window, cx);
        }
        if self.theirs.is_some() || !self.is_ready() {
            return;
        }
        while let Some(next) = self.queue.front()
            && next.text == self.page.markdown
        {
            self.queue.pop_front();
        }
        let Some(next) = self.queue.front().cloned() else {
            if self.asking && !self.unsaved && !self.is_composing(cx) {
                self.ask(window, cx);
            }
            return;
        };
        let Some(daemon) = self.daemon(cx) else {
            self.asking = false;
            self.problem = Some("Its machine is out of reach. Your text is kept here.".into());
            return;
        };
        self.problem = None;
        let thread = self.thread;
        let base = self.page.revision;
        let answer = cx.call(
            daemon,
            Request::SavePage {
                thread,
                base,
                markdown: next.text.to_string(),
                agent: next.agent,
            },
        );
        self.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let mut answer = page(answer.await);
            // Someone else was faster, or it arrived and its answer did not: look.
            if let Err(failure) = &answer
                && matches!(
                    failure.code,
                    ErrorCode::Outdated | ErrorCode::OutcomeUnknown
                )
            {
                let latest = Request::ReadPage {
                    thread,
                    revision: None,
                };
                let Ok(latest) = cx.update(|_, cx| cx.call(daemon, latest)) else {
                    return;
                };
                match page(latest.await) {
                    Ok(page) if page.revision <= base => {}
                    latest => answer = latest,
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = None;
                if this.sync.closing {
                    return;
                }
                this.saved(next, answer, window, cx);
                cx.notify();
            });
        }));
    }

    fn saved(
        &mut self,
        sent: Save,
        answer: Result<Page, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match answer {
            Ok(page) if page.markdown == sent.text => {
                self.queue.pop_front();
                self.page = page;
                self.unsaved = self.text(cx) != self.page.markdown;
                self.take_notes(cx);
                if !self.unsaved && self.queue.is_empty() {
                    forget(self.thread, cx);
                }
                if self.unsaved && self.pause.is_none() && self.queue.is_empty() {
                    self.save_soon(window, cx);
                }
                self.save_next(window, cx);
            }
            Ok(theirs) => {
                self.found(theirs, window, cx);
                self.save_next(window, cx);
            }
            // The agent was removed meanwhile. The words are still worth keeping.
            Err(failure) if failure.code == ErrorCode::Invalid && sent.agent.is_some() => {
                if let Some(first) = self.queue.front_mut() {
                    first.agent = None;
                }
                self.save_next(window, cx);
            }
            Err(failure) => {
                self.asking = false;
                self.problem = Some(failure.message.into());
                if self.sync.refresh {
                    self.read(window, cx);
                }
            }
        }
    }

    /// Put the two versions beside each other, or the comparison away.
    pub(super) fn compare(&mut self, cx: &mut Context<Self>) {
        self.comparing = None;
        let Some(theirs) = self.theirs.as_ref().filter(|_| self.difference.is_none()) else {
            self.difference = None;
            return cx.notify();
        };
        let revision = theirs.revision;
        let theirs = theirs.markdown.clone();
        let mine = self.text(cx);
        let places = cx.background_spawn(async move { (words::places(&mine, &theirs), mine) });
        self.comparing = Some(cx.spawn(async move |this, cx| {
            let (places, mine) = places.await;
            let _ = this.update(cx, |this, cx| {
                if this.theirs.as_ref().is_some_and(|p| p.revision == revision)
                    && this.text(cx) == mine
                {
                    this.difference = Some(places);
                    cx.notify();
                }
            });
        }));
    }

    /// Of two versions, the text here goes on top. The other one stays in the history.
    pub(super) fn keep_mine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing(cx) {
            return;
        }
        let Some(theirs) = self.theirs.take() else {
            return;
        };
        self.difference = None;
        self.queue.clear();
        self.page = theirs;
        self.edited(window, cx);
        self.save(window, cx);
    }

    /// Of two versions, the other one goes on top. The text here is saved below it.
    pub(super) fn take_theirs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(theirs) = self.theirs.clone() else {
            return;
        };
        self.keep_mine(window, cx);
        self.put(theirs.markdown, None, window, cx);
    }

    /// Replace the whole page. What was on it is saved first, so that it can come back.
    pub(super) fn put(
        &mut self,
        text: String,
        agent: Option<AgentId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_ready()
            || self.is_composing(cx)
            || self.theirs.is_some()
            || self.text(cx) == text
        {
            return;
        }
        self.save(window, cx);
        self.show(text.clone(), window, cx);
        self.queue(text.into(), agent);
        self.save_next(window, cx);
    }

    pub(super) fn keep(&mut self, quits: bool, cx: &mut App) -> Task<()> {
        if self.sync.closing || !self.is_ready() || (!self.unsaved && self.queue.is_empty()) {
            return Task::ready(());
        }
        self.sync.closing = quits;
        self.pause = None;
        self.reading = None;
        self.sync.merging = None;
        let thread = self.thread;
        let Some(owner) = self.sync.owner.filter(|&owner| !deleted(owner, thread, cx)) else {
            return Task::ready(());
        };
        let text = self.text(cx);
        let sent = self
            .saving
            .as_ref()
            .and(self.queue.front())
            .map(|save| save.text.clone());
        let held = Unsaved {
            owner,
            text: text.to_string(),
            revision: self.page.revision,
            base: self.page.markdown.clone(),
            sent: sent.as_ref().map(ToString::to_string),
        };
        cx.global_mut::<Held>().unsaved.insert(thread, held);
        persist(cx);
        let written = prefs::flush(cx);
        let under_way = self.saving.take().unwrap_or(Task::ready(()));
        let daemon = self.daemon(cx).filter(|_| self.theirs.is_none());
        let base = self.page.revision;
        cx.spawn(async move |cx| {
            written.await;
            under_way.await;
            let Some(daemon) = daemon else { return };
            // A lost reply does not mean the next revision was ours.
            let base = if let Some(sent) = sent {
                let read = Request::ReadPage {
                    thread,
                    revision: None,
                };
                let Ok(latest) = page(cx.update(|cx| cx.call(daemon, read)).await) else {
                    return;
                };
                if latest.markdown == text {
                    None
                } else if latest.revision == base
                    || (latest.revision == base + 1 && latest.markdown == sent)
                {
                    Some(latest.revision)
                } else {
                    return;
                }
            } else {
                Some(base)
            };
            if let Some(base) = base {
                let save = Request::SavePage {
                    thread,
                    base,
                    markdown: text.to_string(),
                    agent: None,
                };
                if page(cx.update(|cx| cx.call(daemon, save)).await).is_err() {
                    return;
                }
            }
            cx.update(|cx| {
                if cx
                    .global::<Held>()
                    .unsaved
                    .get(&thread)
                    .is_some_and(|held| held.text == text)
                {
                    forget(thread, cx);
                }
                prefs::flush(cx)
            })
            .await;
        })
    }
}

fn rebase(
    base: &str,
    mine: &SharedString,
    queue: &VecDeque<Save>,
    theirs: &str,
) -> Result<(SharedString, VecDeque<Save>), merge::Clash> {
    let text: SharedString = merge::merge(base, mine, theirs)?.into();
    let mut rebased = queue.clone();
    for save in &mut rebased {
        save.text = if &save.text == mine {
            text.clone()
        } else {
            merge::merge(base, &save.text, theirs)?.into()
        };
    }
    Ok((text, rebased))
}
