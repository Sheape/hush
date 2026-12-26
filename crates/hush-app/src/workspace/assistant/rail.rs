//! The list beside the page: conversations, or experiments by how far they are.

use super::{
    scratch::{self, Change, Scratch, change},
    start::model,
};
use crate::{
    fleet::{self, DaemonId, FleetExt as _, Topic},
    nav::{self, Route},
    shell::chrome::{self, Glass as _},
    sidebar::rename_thread,
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, Ago, ForFingers as _, Mascot, MascotKind, Mood, is_touch, menu_item,
        status::Tone,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
        VirtualListScrollHandle,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::DropdownMenu as _,
        scroll::ScrollableElement as _,
        v_flex, v_virtual_list,
    },
    prelude::*,
    *,
};
use hush_core::{ids::ProjectId, project::WorkspaceKind};
use std::rc::Rc;

pub(in crate::workspace) const WIDTH: Pixels = px(300.);
const ROW: Pixels = px(56.);
const HEADING: Pixels = px(36.);

/// A row was chosen that has no page of its own to go to.
pub(in crate::workspace) struct Picked {
    pub project: ProjectId,
    pub daemon: DaemonId,
}

enum Line {
    Heading(&'static str, usize),
    /// Where it is in `all`.
    Row(usize),
}

pub(in crate::workspace) struct Rail {
    kind: WorkspaceKind,
    all: Vec<Scratch>,
    lines: Vec<Line>,
    heights: Rc<Vec<Size<Pixels>>>,
    scroll: VirtualListScrollHandle,
    shows_put_away: bool,
    selected: Option<ProjectId>,
    /// A folder that is being filled.
    hidden: Option<ProjectId>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Picked> for Rail {}

impl Rail {
    pub fn new(kind: WorkspaceKind, cx: &mut Context<Self>) -> Self {
        let topics = [
            Topic::Projects,
            Topic::Threads,
            Topic::Agents,
            Topic::Machines,
            Topic::Status,
        ];
        let mut this = Self {
            kind,
            all: Vec::new(),
            lines: Vec::new(),
            heights: Rc::default(),
            scroll: VirtualListScrollHandle::new(),
            shows_put_away: false,
            selected: None,
            hidden: None,
            _subscriptions: [
                fleet::on_change(topics, cx, |this, _, cx| this.catch_up(cx)),
                // What was read or renamed elsewhere shows when one comes back.
                cx.observe(&nav::navigator(cx), |_, _, cx| cx.notify()),
            ],
        };
        this.catch_up(cx);
        this
    }

    fn catch_up(&mut self, cx: &mut Context<Self>) {
        self.all = scratch::all(self.kind, cx);
        self.arrange(cx);
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let hidden = self.hidden;
        let shown = |it: &&(usize, &Scratch)| Some(it.1.project) != hidden || it.1.thread.is_some();
        let all: Vec<_> = self.all.iter().enumerate().collect();
        let part = |wanted: &dyn Fn(&Scratch) -> bool| -> Vec<usize> {
            let part = all.iter().filter(shown).filter(|(_, it)| wanted(it));
            part.map(|(at, _)| *at).collect()
        };
        let mut parts = match self.kind {
            WorkspaceKind::Conversation => vec![("Recent", part(&|it| !it.archived))],
            WorkspaceKind::Experiment => vec![
                (
                    "Under way",
                    part(&|it| !it.archived && it.status.is_active()),
                ),
                (
                    "To look at",
                    part(&|it| !it.archived && !it.status.is_active()),
                ),
            ],
        };
        if self.shows_put_away {
            parts.push(("Put away", part(&|it| it.archived)));
        }
        self.lines.clear();
        for (title, rows) in parts.into_iter().filter(|(_, rows)| !rows.is_empty()) {
            self.lines.push(Line::Heading(title, rows.len()));
            self.lines.extend(rows.into_iter().map(Line::Row));
        }
        let heights = self.lines.iter().map(|line| match line {
            Line::Heading(..) => size(px(0.), HEADING),
            Line::Row(_) => size(px(0.), ROW),
        });
        self.heights = Rc::new(heights.collect());
        cx.notify();
    }

    pub fn get(&self, project: ProjectId) -> Option<&Scratch> {
        self.all.iter().find(|it| it.project == project)
    }

    /// The one to show when none was chosen.
    pub fn first(&self) -> Option<ProjectId> {
        self.lines.iter().find_map(|line| match line {
            Line::Row(at) if !self.all[*at].archived => Some(self.all[*at].project),
            _ => None,
        })
    }

    pub fn select(&mut self, selected: Option<ProjectId>, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
        }
    }

    pub fn hide(&mut self, folder: Option<ProjectId>, cx: &mut Context<Self>) {
        if self.hidden != folder {
            self.hidden = folder;
            self.arrange(cx);
        }
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(it) = self.all.get(at) else { return };
        match (self.kind, it.thread) {
            (WorkspaceKind::Conversation, Some(thread)) => nav::go(Route::Thread(thread), cx),
            _ => cx.emit(Picked {
                project: it.project,
                daemon: it.daemon,
            }),
        }
    }

    fn row(&self, at: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let it = self.all.get(at)?;
        let selected = self.selected == Some(it.project);
        let (words, color) = line(it, cx);
        let muted = cx.theme().muted_foreground;
        let face = {
            let fleet = cx.fleet();
            let lead = it.lead.and_then(|lead| fleet.agent(lead));
            lead.map(|agent| AgentAvatar::new(&agent).on(cx.theme().sidebar))
        };
        let face = match face {
            Some(face) => face.into_any_element(),
            None => Icon::new(IconName::Folder)
                .size(px(20.))
                .m(px(4.))
                .text_color(muted)
                .into_any_element(),
        };
        let id = it.project.as_uuid().as_u128() as u64;
        let body = v_flex()
            .flex_1()
            .min_w_0()
            .child(div().truncate().font_medium().child(it.title.clone()))
            .child(div().truncate().text_xs().text_color(color).child(words));
        let time = div()
            .flex_none()
            .text_xs()
            .text_color(cx.hush().faint)
            .child(Ago::new(("scratch-ago", id), it.at));
        let (wash, primary) = (cx.hush().wash, cx.theme().primary);
        let press = chrome::pressable(("scratch", id), it.title.clone(), cx)
            .aria_selected(selected)
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(9.))
            .gap(px(11.))
            .child(face)
            .child(body)
            .child(time)
            .on_click(cx.listener(move |this, _, _, cx| this.pick(at, cx)));
        Some(
            h_flex()
                .size_full()
                .pr(px(4.))
                .gap(px(2.))
                .rounded(px(12.))
                .when(!it.online, |this| this.opacity(0.6))
                .map(|this| match selected {
                    true => this.bg(primary.opacity(0.14)),
                    false => this.hover(move |this| this.bg(wash)),
                })
                .child(press)
                .child(self.menu(it, id, cx))
                .into_any_element(),
        )
    }

    fn menu(&self, it: &Scratch, id: u64, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (project, thread, title) = (it.project, it.thread, it.title.clone());
        let (kind, archived, online) = (self.kind, it.archived, it.online);
        Button::new(("scratch-more", id))
            .ghost()
            .small()
            .for_fingers(cx)
            .flex_none()
            .icon(IconName::Ellipsis)
            .text_color(cx.hush().faint)
            .accessibility_label(format!("More for {title}"))
            .tooltip(match online {
                true => "Rename, keep or put away",
                false => "Its machine is out of reach",
            })
            .dropdown_menu(move |menu, _, cx| {
                let item = |change_: Change, label: &'static str, icon| {
                    menu_item(label, cx)
                        .icon(icon)
                        .disabled(!online)
                        .on_click(move |_, _, cx| change(project, change_, cx).detach())
                };
                if archived {
                    let back = item(Change::BringBack, "Bring back", IconName::ArchiveRestore);
                    return menu.item(back);
                }
                let menu = menu.min_w(px(210.)).when_some(thread, |menu, thread| {
                    let title = title.clone();
                    let rename = menu_item("Rename", cx)
                        .icon(IconName::Pencil)
                        .disabled(!online);
                    menu.item(rename.on_click(move |_, window, cx| {
                        rename_thread(thread, title.clone(), window, cx)
                    }))
                });
                let menu = menu.when(kind == WorkspaceKind::Conversation, |menu| {
                    menu.item(item(
                        Change::Experiment,
                        "Make it an experiment",
                        IconName::FlaskConical,
                    ))
                });
                menu.item(item(
                    Change::Keep,
                    "Keep as a project",
                    IconName::FolderPlus,
                ))
                .separator()
                .item(item(Change::PutAway, "Put away", IconName::Archive))
            })
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = match self.kind {
            WorkspaceKind::Conversation => "Conversations",
            WorkspaceKind::Experiment => "Experiments",
        };
        let away = self.all.iter().filter(|it| it.archived).count();
        let shows = self.shows_put_away;
        chrome::section(title)
            .flex_none()
            .h(px(48.))
            .pl(px(18.))
            .pr(px(10.))
            .when(away > 0 || shows, |this| {
                this.child(
                    Button::new("show-put-away")
                        .ghost()
                        .small()
                        .for_fingers(cx)
                        .icon(IconName::Archive)
                        .selected(shows)
                        .accessibility_label(format!("Put away, {away}"))
                        .tooltip(match shows {
                            true => "Hide what was put away",
                            false => "Show what was put away",
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shows_put_away = !this.shows_put_away;
                            this.arrange(cx);
                        })),
                )
            })
    }

    fn empty(&self, cx: &App) -> impl IntoElement + use<> {
        let words = match self.kind {
            WorkspaceKind::Conversation => "What you ask is listed here.",
            WorkspaceKind::Experiment => "What you try is listed here.",
        };
        v_flex()
            .id("nothing-yet")
            .test_support()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .text_color(cx.theme().muted_foreground)
            .child(Mascot::new(MascotKind::HermitCrab, Mood::Idle).size(px(64.)))
            .child(words)
    }
}

/// What the second line says, and its colour.
fn line(it: &Scratch, cx: &App) -> (SharedString, Hsla) {
    let muted = cx.theme().muted_foreground;
    let fleet = cx.fleet();
    let machine = fleet.machine_of(it.daemon);
    if !it.online {
        let name = machine.map_or("Its machine".into(), |m| m.name.clone());
        return (format!("{name} is out of reach").into(), muted);
    }
    match it.status.tone {
        Tone::Waiting => return ("Needs you".into(), cx.hush().waiting),
        Tone::Working => return ("Working".into(), cx.hush().working),
        Tone::Failed => return ("Failed".into(), cx.hush().failed),
        Tone::Done | Tone::Quiet => {}
    }
    let Some(lead) = it.lead.and_then(|lead| fleet.agent(lead)) else {
        return ("Nothing started yet".into(), muted);
    };
    let known = machine.as_ref().map_or(&[][..], |m| &m.it.harnesses);
    let kind = lead.spec.harness;
    let model = model(lead.spec.model.as_deref(), kind, known);
    (format!("{}, {model}", kind.label()).into(), muted)
}

impl Render for Rail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = if self.lines.is_empty() {
            self.empty(cx).into_any_element()
        } else {
            let rows = v_virtual_list(
                cx.entity(),
                "scratch-rows",
                self.heights.clone(),
                |this, range, _, cx| {
                    range
                        .filter_map(|at| match this.lines.get(at)? {
                            Line::Row(at) => this.row(*at, cx),
                            Line::Heading(title, count) => Some(heading(title, *count, cx)),
                        })
                        .collect::<Vec<_>>()
                },
            );
            div()
                .relative()
                .size_full()
                .px(px(8.))
                .child(rows.track_scroll(&self.scroll).size_full())
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };
        v_flex()
            .id("scratch-rail")
            .test_support()
            .size_full()
            .overflow_hidden()
            .map(|this| match is_touch(cx) {
                true => this,
                false => this.glass_pane(cx),
            })
            .child(self.header(cx))
            .child(div().flex_1().min_h_0().pb_2().child(list))
    }
}

fn heading(title: &'static str, count: usize, cx: &App) -> AnyElement {
    h_flex()
        .size_full()
        .px(px(10.))
        .pb(px(4.))
        .gap_2()
        .items_end()
        .text_xs()
        .font_medium()
        .text_color(cx.hush().faint)
        .child(title)
        .child(count.to_string())
        .into_any_element()
}
