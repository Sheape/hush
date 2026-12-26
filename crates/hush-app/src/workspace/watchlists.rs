//! Recurring checks: each is kept by the agent of one conversation, on its daemon.

mod detail;
mod form;
mod picture;
mod words;

use crate::{
    fleet::{self, DaemonId, Fleet, FleetExt as _, Of, Topic},
    nav::{self, WatchTarget},
    probe,
    shell::chrome::{self, Glass as _},
    theme::ActiveHush as _,
    ui::{Ago, Empty, ForFingers as _, Mascot, MascotKind, Mood},
};
use form::{Form, FormEvent};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{agent::AgentStatus, ids::ThreadId, project::Thread, watch::Watch};
pub(crate) use picture::Picture;
use std::collections::BTreeSet;
use words::State;

/// Narrower than this, the list and what is open take turns.
const SIDE_BY_SIDE: Pixels = px(860.);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    List,
    Watch(ThreadId),
    Form,
}

pub(crate) struct Watchlists {
    open: Open,
    /// Kept while the user looks at something else, so that nothing typed is lost.
    form: Option<(Entity<Form>, Subscription)>,
    only_news: bool,
    _subscriptions: [Subscription; 2],
}

/// What a row shows, in the order of the list.
struct Row {
    thread: ThreadId,
    name: SharedString,
    line: SharedString,
    state: State,
    picture: Picture,
}

fn key(thread: ThreadId) -> u64 {
    thread.as_uuid().as_u128() as u64
}

fn watched<'a>(thread: &Of<'a, Thread>) -> Option<&'a Watch> {
    thread.it.watch.as_deref()
}

pub(crate) fn state(thread: &Of<Thread>, watch: &Watch, fleet: &Fleet) -> State {
    let asks = fleet
        .agent(thread.lead)
        .is_some_and(|agent| agent.status == AgentStatus::Waiting);
    State::of(watch, thread.online, asks)
}

/// Its agents have something to do. The daemon starts no check until they are done.
fn is_busy(thread: ThreadId, fleet: &Fleet) -> bool {
    let mut agents = fleet.thread_agents(thread);
    agents.any(|agent| agent.status.is_active() || !agent.queued.is_empty())
}

fn rows(cx: &App) -> Vec<Row> {
    let fleet = cx.fleet();
    let mut rows: Vec<Row> = fleet
        .threads()
        .filter_map(|thread| {
            let watch = watched(&thread)?;
            let state = state(&thread, watch, &fleet);
            let project = fleet.project(thread.project);
            let said = match state {
                State::Blocked => &watch.history.first()?.summary,
                _ => words::news(watch).map_or(&watch.spec.instruction, |news| &news.summary),
            };
            let line = match project {
                Some(project) => format!("{} · {said}", project.name),
                None => said.clone(),
            };
            Some(Row {
                thread: thread.id,
                name: watch.spec.name.clone().into(),
                line: words::one_line(&line).into(),
                state,
                picture: Picture::of(watch),
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        let place = |row: &Row| (row.state.rank(), row.name.to_lowercase(), row.thread);
        place(a).cmp(&place(b))
    });
    rows
}

impl Watchlists {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let topics = [
            Topic::Threads,
            Topic::Projects,
            Topic::Agents,
            Topic::Machines,
            Topic::Status,
        ];
        cx.defer_in(window, Self::follow);
        Self {
            open: Open::List,
            form: None,
            only_news: false,
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                    this.follow(window, cx)
                }),
            ],
        }
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if nav::current(cx) != nav::Route::Watchlists {
            return;
        }
        match nav::take_watch(cx) {
            Some(WatchTarget::New) => self.write(None, window, cx),
            Some(WatchTarget::Detail(thread)) => {
                self.only_news = false;
                self.show(Open::Watch(thread), cx);
            }
            None => {}
        }
    }

    fn show(&mut self, open: Open, cx: &mut Context<Self>) {
        self.open = open;
        cx.notify();
    }

    /// Opens the form for a new watch, or to change that of `thread`.
    fn write(&mut self, thread: Option<ThreadId>, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self.form.as_ref();
        if kept.is_none_or(|(form, _)| form.read(cx).changes() != thread) {
            let form = cx.new(|cx| Form::new(thread, window, cx));
            let heard = cx.subscribe(&form, |this, form, event, cx| {
                let open = match event {
                    FormEvent::Saved(thread) => Some(*thread),
                    FormEvent::Cancelled => form.read(cx).changes(),
                };
                this.form = None;
                this.show(open.map_or(Open::List, Open::Watch), cx);
            });
            self.form = Some((form, heard));
        }
        if let Some((form, _)) = &self.form {
            form.update(cx, |form, cx| form.focus(window, cx));
        }
        self.show(Open::Form, cx);
    }

    fn new_button(&self, cx: &Context<Self>) -> Button {
        Button::new("new-watch")
            .for_fingers(cx)
            .primary()
            .icon(IconName::Plus)
            .label("New watch")
            .on_click(cx.listener(|this, _, window, cx| this.write(None, window, cx)))
    }

    fn top(&self, rows: &[Row], cx: &Context<Self>) -> impl IntoElement + use<> {
        let fleet = cx.fleet();
        let daemons: BTreeSet<DaemonId> = rows
            .iter()
            .filter_map(|row| Some(fleet.thread(row.thread)?.daemon))
            .collect();
        let machines: Vec<_> = daemons
            .iter()
            .filter_map(|daemon| fleet.machine_of(*daemon))
            .collect();
        let animal = match &machines[..] {
            [machine] => Mascot::of_machine(machine),
            _ => Mascot::new(MascotKind::Penguin, Mood::Idle),
        };
        let place = match &machines[..] {
            [machine] => format!(" on {}", machine.name),
            [] => String::new(),
            many => format!(" on {} machines", many.len()),
        };
        let watches = match rows.len() {
            1 => "1 watch".into(),
            n => format!("{n} watches"),
        };
        h_flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .gap_3()
            .child(animal.size(px(58.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(150.))
                    .child(
                        div()
                            .id("watchlists-title")
                            .test_support()
                            .role(Role::Heading)
                            .aria_label("Watchlists")
                            .text_xl()
                            .font_semibold()
                            .child("Watchlists"),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(format!(
                        "{watches}{place}. They go on while this app is closed."
                    ))),
            )
            .child(self.new_button(cx))
    }

    fn list(
        &self,
        rows: Vec<Row>,
        shown: Option<ThreadId>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let top = self.top(&rows, cx);
        v_flex()
            .id("watches")
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(top)
            .child(
                v_flex()
                    .id("watch-rows")
                    .role(Role::List)
                    .aria_label("Watches")
                    .gap_1()
                    .children(rows.into_iter().map(|row| {
                        let selected = shown == Some(row.thread);
                        self.row(row, selected, cx)
                    })),
            )
            .child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .child("Changes, reports and blocks go to your Inbox. Quiet checks stay here."),
            )
    }

    fn row(&self, row: Row, selected: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hush = cx.hush();
        let thread = row.thread;
        let word = row.state.word();
        let label = format!("{}. {word}. {}", row.name, row.line);
        chrome::pressable(("watch", key(thread)), label, cx)
            .aria_selected(selected)
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .rounded(px(13.))
            .map(|this| match selected {
                true => this.bg(cx.theme().primary.opacity(0.14)),
                false => this.hover(move |this| this.bg(hush.wash)),
            })
            .child(row.picture.draw(px(44.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_semibold().child(row.name))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(row.line),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .text_xs()
                    .text_color(row.state.color(cx))
                    .child(word)
                    .children(
                        row.state
                            .since()
                            .map(|at| Ago::new(("watch-age", key(thread)), at)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.show(Open::Watch(thread), cx)))
    }

    fn empty(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        Empty::new("Nothing is being watched")
            .detail(
                "An agent can look at something every so often and tell you when it changes, or \
                 send you a regular report.",
            )
            .action(self.new_button(cx))
    }

    fn back(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        h_flex().flex_none().px_3().pt_2().child(
            Button::new("all-watches")
                .for_fingers(cx)
                .ghost()
                .icon(IconName::ArrowLeft)
                .label("All watches")
                .on_click(cx.listener(|this, _, _, cx| this.show(Open::List, cx))),
        )
    }
}

impl Render for Watchlists {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("watchlists", cx);
        let rows = rows(cx);
        let wide = window.viewport_size().width >= SIDE_BY_SIDE;
        let form = self.form.as_ref().map(|(form, _)| form.clone());
        let form = form.filter(|_| self.open == Open::Form);
        // The watch that was open may be gone.
        let shown = match self.open {
            Open::Watch(thread) if rows.iter().any(|row| row.thread == thread) => Some(thread),
            _ if form.is_none() && wide => rows.first().map(|row| row.thread),
            _ => None,
        };
        let page = div().id("watchlists").test_support().size_full().text_sm();
        if rows.is_empty() && form.is_none() {
            return page.child(self.empty(cx));
        }
        let alone = !wide || rows.is_empty();
        let open = match (form, shown) {
            (Some(form), _) => Some(form.into_any_element()),
            (None, Some(thread)) => self.detail(thread, cx),
            (None, None) => None,
        };
        let open = open.map(|open| {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .when(alone, |this| this.child(self.back(cx)))
                .child(div().flex_1().min_h_0().child(open))
        });
        if alone {
            return match open {
                Some(open) => page.child(open),
                None => page.child(self.list(rows, None, cx)),
            };
        }
        page.child(
            h_flex()
                .size_full()
                .items_stretch()
                .p_2()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(relative(0.42))
                        .max_w(px(480.))
                        .h_full()
                        .overflow_hidden()
                        .glass_pane(cx)
                        .child(self.list(rows, shown, cx)),
                )
                .children(open),
        )
    }
}
