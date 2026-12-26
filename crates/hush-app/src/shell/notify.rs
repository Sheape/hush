use crate::{
    nav::{self, Route},
    prefs,
    sidebar::{Sidebar, outline::Outline},
    ui::{fmt, status::Tone},
};
use gpui_kit::*;
use hush_core::ids::ThreadId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wanted {
    pub needs_you: bool,
    pub finished: bool,
    pub failed: bool,
    pub badge: bool,
}

impl Default for Wanted {
    fn default() -> Self {
        Self {
            needs_you: true,
            finished: true,
            failed: true,
            badge: true,
        }
    }
}

impl Wanted {
    pub fn get(cx: &App) -> Self {
        prefs::get("notifications", cx)
    }
    pub fn set(self, cx: &mut App) {
        prefs::set("notifications", &self, cx);
    }
    fn has(self, news: News) -> bool {
        match news {
            News::NeedsYou => self.needs_you,
            News::Failed => self.failed,
            News::Finished => self.finished,
        }
    }
}

pub trait System {
    fn show(&self, note: Note, cx: &mut App);
    fn withdraw(&self, tag: &str, cx: &mut App);
    fn badge(&self, count: usize, cx: &mut App);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub tag: String,
    pub title: String,
    pub body: String,
}

const SEVERAL: &str = "several";

const SETTLE: Duration = Duration::from_secs(2);
const GAP: Duration = Duration::from_secs(10);
const APART: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum News {
    NeedsYou,
    Failed,
    Finished,
}

impl News {
    fn of(before: Tone, now: Tone) -> Option<Self> {
        match now {
            Tone::Waiting if before != Tone::Waiting => Some(Self::NeedsYou),
            Tone::Failed if before != Tone::Failed => Some(Self::Failed),
            Tone::Done if before != Tone::Done => Some(Self::Finished),
            _ => None,
        }
    }

    fn holds(self, now: Tone) -> bool {
        now == match self {
            Self::NeedsYou => Tone::Waiting,
            Self::Failed => Tone::Failed,
            Self::Finished => Tone::Done,
        }
    }
}

pub struct Notifier {
    system: Rc<dyn System>,
    sidebar: Entity<Sidebar>,
    seen: HashMap<ThreadId, Tone>,
    known: HashSet<crate::fleet::DaemonId>,
    fresh: BTreeMap<ThreadId, News>,
    shown: HashMap<String, News>,
    badge: usize,
    last: Option<Instant>,
    in_front: bool,
    task: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl Notifier {
    pub fn new(
        system: Rc<dyn System>,
        sidebar: Entity<Sidebar>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _subscriptions = [
            cx.observe(&sidebar, |this, _, cx| this.look(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                this.in_front = window.is_window_active();
                if this.in_front {
                    this.fresh.clear();
                    for (tag, _) in std::mem::take(&mut this.shown) {
                        this.system.clone().withdraw(&tag, cx);
                    }
                }
            }),
        ];
        let mut this = Self {
            system,
            sidebar,
            seen: HashMap::new(),
            known: HashSet::new(),
            fresh: BTreeMap::new(),
            shown: HashMap::new(),
            badge: 0,
            last: None,
            in_front: window.is_window_active(),
            task: None,
            _subscriptions,
        };
        this.look(cx);
        this
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let sidebar = self.sidebar.clone();
        self.compare(sidebar.read(cx).outline());
        let waiting = match Wanted::get(cx).badge {
            true => sidebar.read(cx).waiting(),
            false => 0,
        };
        let system = self.system.clone();
        if waiting != self.badge {
            self.badge = waiting;
            system.badge(waiting, cx);
        }
        let seen = &self.seen;
        let stale = self.shown.extract_if(|tag, news| {
            let thread = tag.parse::<ThreadId>().ok();
            thread.is_some_and(|t| seen.get(&t).is_none_or(|tone| !news.holds(*tone)))
        });
        for (tag, _) in stale {
            system.withdraw(&tag, cx);
        }
        if self.in_front {
            self.fresh.clear();
        } else if !self.fresh.is_empty() && self.task.is_none() {
            let now = cx.background_executor().now();
            let rested = self.last.map_or(GAP, |last| now.duration_since(last));
            let wait = SETTLE.max(GAP.saturating_sub(rested));
            self.task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| this.tell(cx));
            }));
        }
    }

    fn compare(&mut self, outline: &Outline) {
        let mut heard = HashSet::new();
        for line in outline.threads().filter(|line| line.online) {
            heard.insert(line.daemon);
            let now = line.status.tone;
            let before = self.seen.insert(line.id, now);
            if self
                .fresh
                .get(&line.id)
                .is_some_and(|news| !news.holds(now))
            {
                self.fresh.remove(&line.id);
            }
            let before = before.or(self.known.contains(&line.daemon).then_some(Tone::Quiet));
            if let Some(news) = before.and_then(|before| News::of(before, now)) {
                self.fresh.insert(line.id, news);
            }
        }
        self.known.extend(heard);
        if self.seen.len() > outline.threads().count() {
            let there: HashSet<ThreadId> = outline.threads().map(|line| line.id).collect();
            self.seen.retain(|id, _| there.contains(id));
            self.fresh.retain(|id, _| there.contains(id));
        }
    }

    fn tell(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        let wanted = Wanted::get(cx);
        let mut news: Vec<_> = std::mem::take(&mut self.fresh).into_iter().collect();
        news.retain(|(_, news)| wanted.has(*news));
        if news.is_empty() || self.in_front {
            return;
        }
        news.sort_by_key(|(_, news)| *news);
        self.last = Some(cx.background_executor().now());
        let notes: Vec<(News, Note)> = if news.len() > APART {
            vec![(news[0].1, several(&news))]
        } else {
            let sidebar = self.sidebar.read(cx);
            let note =
                |(id, news): &(ThreadId, News)| Some((*news, one(sidebar.outline(), *id, *news)?));
            news.iter().filter_map(note).collect()
        };
        for (news, note) in notes {
            self.shown.insert(note.tag.clone(), news);
            self.system.clone().show(note, cx);
        }
    }
}

fn one(outline: &Outline, id: ThreadId, news: News) -> Option<Note> {
    let line = outline.thread(id)?;
    let project = outline.project_of(id).map(|p| p.name.to_string());
    let words = match news {
        News::NeedsYou => "Needs you",
        News::Failed => "Failed",
        News::Finished => "Finished",
    };
    Some(Note {
        tag: id.to_string(),
        title: line.title.to_string(),
        body: match project {
            Some(project) => format!("{words}, in {project}"),
            None => words.into(),
        },
    })
}

fn several(news: &[(ThreadId, News)]) -> Note {
    let count = |kind| news.iter().filter(|(_, news)| *news == kind).count();
    let parts = [
        (count(News::NeedsYou), "need you", "needs you"),
        (count(News::Failed), "failed", "failed"),
        (count(News::Finished), "finished", "finished"),
    ];
    let parts = parts.iter().filter(|(n, ..)| *n > 0);
    let parts: Vec<String> = parts
        .map(|(n, many, one)| format!("{n} {}", if *n == 1 { one } else { many }))
        .collect();
    Note {
        tag: SEVERAL.into(),
        title: fmt::plural(news.len(), "thread"),
        body: parts.join(", "),
    }
}

pub fn open(tag: &str, cx: &mut App) {
    cx.activate(true);
    if let Some(window) = cx.windows().first().copied() {
        let _ = window.update(cx, |_, window, _| window.activate_window());
    }
    if let Ok(thread) = tag.parse::<ThreadId>() {
        nav::go(Route::Thread(thread), cx);
    }
}

pub fn desktop(cx: &mut App) -> Rc<dyn System> {
    cx.on_system_notification_response(|response, cx| open(&response.tag, cx));
    Rc::new(Desktop)
}

struct Desktop;

impl System for Desktop {
    fn show(&self, note: Note, cx: &mut App) {
        cx.show_system_notification(SystemNotification {
            tag: note.tag.into(),
            title: note.title.into(),
            body: note.body.into(),
            actions: Vec::new(),
        });
    }

    fn withdraw(&self, tag: &str, cx: &mut App) {
        cx.dismiss_system_notification(tag).detach();
    }

    #[cfg(target_os = "macos")]
    fn badge(&self, count: usize, _: &mut App) {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let label = (count > 0).then(|| NSString::from_str(&count.to_string()));
        let tile = NSApplication::sharedApplication(main).dockTile();
        tile.setBadgeLabel(label.as_deref());
    }

    #[cfg(not(target_os = "macos"))]
    fn badge(&self, _: usize, _: &mut App) {}
}
