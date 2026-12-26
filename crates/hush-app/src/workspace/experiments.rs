//! Things tried in a folder of their own, to keep as a project or to put away.

mod bench;

use super::assistant::{
    beside,
    rail::{Picked, Rail},
    start::Start,
};
use crate::{
    fleet::{FleetExt as _, Topic},
    nav::{self, Route},
    ui::{ForFingers as _, margin},
};
use bench::{Begin, Bench};
use gpui_kit::{
    assets::IconName,
    component::{Sizable as _, button::Button, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::{ids::ProjectId, project::WorkspaceKind};

pub(crate) struct Experiments {
    start: Entity<Start>,
    rail: Entity<Rail>,
    /// What lies on the workbench. Without it there is a place to start one.
    open: Option<(ProjectId, Entity<Bench>, Subscription)>,
    /// The user wants to start one, so nothing is laid there by itself.
    starts: bool,
    over: bool,
    _subscriptions: [Subscription; 4],
}

impl Experiments {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let kind = WorkspaceKind::Experiment;
        let start = cx.new(|cx| Start::new(Route::Experiments, kind, window, cx));
        let rail = cx.new(|cx| Rail::new(kind, cx));
        let mut this = Self {
            _subscriptions: [
                cx.observe(&start, |this, start, cx| {
                    let folder = start.read(cx).folder();
                    this.rail.update(cx, |rail, cx| rail.hide(folder, cx));
                }),
                cx.subscribe_in(&rail, window, |this, _, picked: &Picked, window, cx| {
                    this.over = false;
                    this.starts = false;
                    this.lay(picked.project, window, cx);
                }),
                cx.subscribe_in(&cx.daemons(), window, |this, _, changed, window, cx| {
                    let shown = [Topic::Projects, Topic::Threads, Topic::Status];
                    if shown.iter().any(|topic| changed.changes.touches(*topic)) {
                        this.catch_up(window, cx);
                    }
                }),
                // One comes back to what was started, unless there is more being written.
                cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                    let here = nav::current(cx) == Route::Experiments;
                    if here && this.open.is_none() && this.start.read(cx).is_empty(cx) {
                        this.starts = false;
                        this.catch_up(window, cx);
                    }
                }),
            ],
            start,
            rail,
            open: None,
            starts: false,
            over: false,
        };
        this.catch_up(window, cx);
        this
    }

    /// What was on the workbench may be a project by now, or gone.
    fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let there = self.open.as_ref().is_some_and(|(project, ..)| {
            let fleet = cx.fleet();
            let project = fleet.project(*project);
            project.is_some_and(|p| p.workspace == Some(WorkspaceKind::Experiment))
        });
        // A new folder shows up before its thread does, or without one if that is refused.
        let writes = self.open.is_none() && !self.start.read(cx).is_empty(cx);
        if there || self.starts || writes {
            return;
        }
        match self.rail.read(cx).first() {
            Some(project) => self.lay(project, window, cx),
            None => {
                self.open = None;
                self.rail.update(cx, |rail, cx| rail.select(None, cx));
                cx.notify();
            }
        }
    }

    fn lay(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.as_ref().is_none_or(|(open, ..)| *open != project) {
            let bench = cx.new(|cx| Bench::new(project, cx));
            let begin = cx.subscribe_in(&bench, window, move |this, _, Begin, window, cx| {
                let daemon = this.rail.read(cx).get(project).map(|it| it.daemon);
                if let Some(daemon) = daemon {
                    this.start
                        .update(cx, |start, cx| start.go_on_in(project, daemon, window, cx));
                    this.begin(window, cx);
                }
            });
            self.open = Some((project, bench, begin));
        }
        self.rail
            .update(cx, |rail, cx| rail.select(Some(project), cx));
        cx.notify();
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = None;
        (self.starts, self.over) = (true, false);
        self.rail.update(cx, |rail, cx| rail.select(None, cx));
        self.start
            .update(cx, |start, cx| start.write_soon(window, cx));
        cx.notify();
    }
}

impl Render for Experiments {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match &self.open {
            None => self.start.clone().into_any_element(),
            Some((_, bench, _)) => v_flex()
                .size_full()
                .child(
                    h_flex()
                        .flex_none()
                        .w_full()
                        .max_w(bench::WIDTH)
                        .mx_auto()
                        .justify_end()
                        .px(margin(cx))
                        .pb_2()
                        .child(
                            Button::new("new-experiment")
                                .outline()
                                .small()
                                .for_fingers(cx)
                                .icon(IconName::Plus)
                                .label("New experiment")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.begin(window, cx)),
                                ),
                        ),
                )
                .child(div().flex_1().min_h_0().child(bench.clone()))
                .into_any_element(),
        };
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.over = !this.over;
            cx.notify();
        });
        beside(
            &self.rail,
            page,
            "Experiments",
            self.over,
            toggle,
            window,
            cx,
        )
    }
}
