//! The workbench: one experiment, who works on it, what came out, and what to do with it.

use crate::{
    fleet::{self, FleetExt as _, Topic, Watching},
    nav::{self, Route, Spot},
    shell::chrome::Glass as _,
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, Ago, AvatarSize, ForFingers as _, HarnessGlyph, Markdown, agent_spec::effort,
        copy_button, fmt, margin, status,
    },
    workspace::assistant::{
        scratch::{Change, change, thread_in},
        start::model,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::Agent,
    ids::{AgentId, ItemId, ProjectId, ThreadId},
    transcript::ItemBody,
};
use hush_protocol::Request;

/// Helpers shown by name.
const CREW: usize = 8;

/// The user wants to start something in a folder that has nothing in it.
pub(super) struct Begin;

pub(super) const WIDTH: Pixels = px(812.);

pub(super) struct Bench {
    project: ProjectId,
    thread: Option<ThreadId>,
    /// What its lead said last.
    report: Option<(ItemId, SharedString)>,
    changing: Option<Change>,
    watching: Option<Watching>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Begin> for Bench {}

impl Bench {
    pub fn new(project: ProjectId, cx: &mut Context<Self>) -> Self {
        let topics = [
            Topic::Projects,
            Topic::Threads,
            Topic::Agents,
            Topic::Requests,
            Topic::Usage,
            Topic::Machines,
            Topic::Status,
        ];
        let heard = cx.subscribe(&cx.daemons(), |this, _, changed, cx| {
            if this
                .thread
                .is_some_and(|id| changed.changes.touches(Topic::Transcript(id)))
            {
                this.read_report(cx);
            }
        });
        let mut this = Self {
            project,
            thread: None,
            report: None,
            changing: None,
            watching: None,
            _subscriptions: [
                fleet::on_change(topics, cx, |this, _, cx| this.catch_up(cx)),
                heard,
            ],
        };
        this.catch_up(cx);
        this
    }

    fn catch_up(&mut self, cx: &mut Context<Self>) {
        let thread = thread_in(&cx.fleet(), self.project);
        if self.thread != thread {
            self.thread = thread;
            self.watching = thread.map(|thread| cx.watch_thread(thread));
        }
        self.read_report(cx);
        cx.notify();
    }

    /// Agents write many times a second, but only their last words are shown here, and
    /// only once they are done.
    fn read_report(&mut self, cx: &mut Context<Self>) {
        let report = {
            let fleet = cx.fleet();
            let lead = self.thread.and_then(|id| fleet.thread(id)).map(|t| t.lead);
            let lead = lead.and_then(|lead| fleet.agent(lead));
            let lead = lead.filter(|lead| !lead.status.is_active());
            lead.and_then(|lead| {
                let items = &fleet.transcript(lead.thread)?.items;
                items.iter().rev().find_map(|item| match &item.body {
                    ItemBody::Text { text } if item.agent == lead.id && !text.trim().is_empty() => {
                        Some((item.id, text))
                    }
                    _ => None,
                })
            })
            .filter(|(id, text)| {
                let shown = self.report.as_ref();
                shown.is_none_or(|(shown, words)| shown != id || words.as_ref() != text.as_str())
            })
            .map(|(id, text)| (id, SharedString::from(text.clone())))
        };
        if let Some(report) = report {
            self.report = Some(report);
            cx.notify();
        }
    }

    fn change(&mut self, what: Change, cx: &mut Context<Self>) {
        if self.changing.is_some() {
            return;
        }
        let asked = change(self.project, what, cx);
        let thread = self.thread.filter(|_| what == Change::Keep);
        // Once it is a project this workbench is gone, often before the answer is here.
        cx.spawn(async move |this, cx| {
            let done = asked.await;
            cx.update(|cx| {
                if done
                    && nav::current(cx) == Route::Experiments
                    && let Some(thread) = thread
                {
                    nav::go(Route::Thread(thread), cx);
                }
            });
            let _ = this.update(cx, |this, cx| {
                this.changing = None;
                cx.notify();
            });
        })
        .detach();
        self.changing = Some(what);
        cx.notify();
    }

    fn person(agent: &Agent, size: AvatarSize, words: SharedString, cx: &App) -> Div {
        let fleet = cx.fleet();
        let machine = fleet.machine(agent.machine);
        let known = machine.as_ref().map_or(&[][..], |m| &m.it.harnesses);
        let spec = &agent.spec;
        let mut runs = vec![model(spec.model.as_deref(), spec.harness, known).to_string()];
        runs.extend(
            spec.effort
                .map(|e| format!("{} effort", effort(e).to_lowercase())),
        );
        runs.push(status::permission(spec.permission).to_lowercase());
        let muted = cx.theme().muted_foreground;
        let (tone, state) = status::agent(agent.status);
        h_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                AgentAvatar::new(agent)
                    .size(size)
                    .plain()
                    .ring(agent.status)
                    .on(cx.hush().card),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .font_semibold()
                                    .child(agent.persona.name.clone()),
                            )
                            .child(div().min_w_0().truncate().text_color(muted).child(words)),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_xs()
                            .text_color(muted)
                            .child(HarnessGlyph::new(spec.harness).size(px(12.)))
                            .child(div().flex_none().child(spec.harness.label()))
                            .child(div().min_w_0().truncate().child(runs.join(", "))),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(tone.color(cx))
                    .child(state),
            )
    }

    fn crew(&self, lead: AgentId, cx: &App) -> impl IntoElement + use<> {
        let fleet = cx.fleet();
        let Some(thread) = self.thread else {
            return v_flex();
        };
        let doing = |agent: &Agent| {
            let now = agent.activity.clone().filter(|_| agent.status.is_active());
            let words = now.or_else(|| agent.task.clone());
            SharedString::from(words.unwrap_or_else(|| agent.role.clone()))
        };
        let helpers: Vec<_> = fleet
            .thread_agents(thread)
            .filter(|agent| agent.id != lead)
            .collect();
        let more = helpers.len().saturating_sub(CREW);
        v_flex()
            .gap_3()
            .children(
                fleet
                    .agent(lead)
                    .map(|lead| Self::person(&lead, AvatarSize::Large, doing(&lead), cx)),
            )
            .when(!helpers.is_empty(), |this| {
                let helpers = helpers.iter().take(CREW);
                let rows = helpers.map(|a| Self::person(a, AvatarSize::Medium, doing(a), cx));
                this.child(
                    v_flex()
                        .pl(px(18.))
                        .gap_2()
                        .border_l_1()
                        .border_color(cx.hush().hairline)
                        .children(rows)
                        .when(more > 0, |this| {
                            let words = format!("{more} more in the conversation");
                            this.child(div().text_xs().text_color(cx.hush().faint).child(words))
                        }),
                )
            })
    }

    fn path(path: String, machine: String, cx: &App) -> impl IntoElement {
        h_flex()
            .min_w_0()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_none().child(format!("On {machine}, in")))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(path.clone()),
            )
            .child(
                div().flex_none().child(
                    copy_button("copy-folder", Size::XSmall, cx)
                        .value(path)
                        .accessibility_label("Copy the folder’s path")
                        .tooltip("Copy the folder’s path"),
                ),
            )
    }

    fn actions(&self, state: &State, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let off = !state.online || self.changing.is_some();
        let busy = |what| self.changing == Some(what);
        let act = |id, label, icon, what| {
            Button::new(id)
                .outline()
                .for_fingers(cx)
                .icon(icon)
                .label(label)
                .loading(busy(what))
                .disabled(off)
                .on_click(cx.listener(move |this, _, _, cx| this.change(what, cx)))
        };
        let open = self.thread.map(|thread| {
            Button::new("open-experiment")
                .primary()
                .for_fingers(cx)
                .icon(IconName::MessageSquare)
                .label("Open the conversation")
                .on_click(move |_, _, cx| nav::go(Route::Thread(thread), cx))
        });
        let begin = (self.thread.is_none() && !state.archived).then(|| {
            Button::new("begin-experiment")
                .primary()
                .for_fingers(cx)
                .icon(IconName::Plus)
                .label("Start something in it")
                .disabled(off)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Begin)))
        });
        let stop = self.thread.filter(|_| state.active).map(|thread| {
            let daemon = state.daemon;
            Button::new("stop-experiment")
                .outline()
                .for_fingers(cx)
                .icon(IconName::CircleStop)
                .label("Stop")
                .disabled(!state.online)
                .on_click(move |_, _, cx| cx.send(daemon, Request::StopThread { thread }))
        });
        let row = h_flex()
            .flex_wrap()
            .gap_2()
            .children(open)
            .children(begin)
            .children(stop);
        if state.archived {
            let icon = IconName::ArchiveRestore;
            return row.child(act("bring-back", "Bring back", icon, Change::BringBack));
        }
        row.child(
            act(
                "keep-project",
                "Keep as a project",
                IconName::FolderPlus,
                Change::Keep,
            )
            .tooltip("It moves to Projects. Its folder stays where it is."),
        )
        .child(
            act("put-away", "Put away", IconName::Archive, Change::PutAway)
                .tooltip("Its folder stays, and it can come back"),
        )
    }
}

/// The experiment as far as this page needs it.
struct State {
    daemon: fleet::DaemonId,
    online: bool,
    archived: bool,
    active: bool,
    title: String,
    path: String,
    machine: String,
    lead: Option<AgentId>,
    /// Who waits for an answer.
    asks: Option<(AgentId, String)>,
    problem: Option<String>,
    spent: Option<String>,
    updated: hush_core::time::Timestamp,
}

impl Bench {
    fn state(&self, cx: &App) -> Option<State> {
        let fleet = cx.fleet();
        let project = fleet.project(self.project)?;
        let thread = self.thread.and_then(|thread| fleet.thread(thread));
        let lead = thread.and_then(|thread| fleet.agent(thread.lead));
        let machine = fleet.machine_of(project.daemon);
        let status = self.thread.map(|id| status::ThreadStatus::of(&fleet, id));
        let asks = self.thread.and_then(|id| {
            let request = fleet.thread_requests(id).next()?;
            let agent = fleet.agent(request.agent)?;
            Some((agent.id, agent.persona.name.clone()))
        });
        let spent = self
            .thread
            .map(|id| fleet.thread_usage(id))
            .and_then(|usage| {
                let tokens = usage.tokens.total();
                let cost = fmt::cost(&usage).map(|cost| format!(", {cost}"));
                let words = format!("{} tokens{}", fmt::tokens(tokens), cost.unwrap_or_default());
                (tokens > 0).then_some(words)
            });
        Some(State {
            daemon: project.daemon,
            online: project.online,
            archived: project.archived || thread.is_some_and(|thread| thread.archived),
            active: status.is_some_and(|status| status.is_active()),
            title: thread.map_or(&project.name, |t| &t.it.title).clone(),
            path: project.path.clone(),
            machine: machine.map_or("its machine".into(), |machine| machine.name.clone()),
            lead: lead.map(|lead| lead.id),
            asks,
            problem: lead.and_then(|lead| lead.problem.clone()),
            spent,
            updated: thread.map_or(project.created_at, |thread| thread.updated_at),
        })
    }
}

impl Render for Bench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.state(cx) else {
            return div().into_any_element();
        };
        let faint = cx.hush().faint;
        let muted = cx.theme().muted_foreground;
        let waiting = cx.hush().waiting;
        let tile = h_flex()
            .flex_none()
            .size(px(36.))
            .justify_center()
            .rounded(px(12.))
            .bg(cx.theme().primary.opacity(0.14))
            .text_color(cx.theme().primary)
            .child(Icon::new(IconName::FlaskConical).size(px(19.)));
        let head = h_flex()
            .items_start()
            .gap_3()
            .child(tile)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("bench-title")
                            .test_support()
                            .text_lg()
                            .font_semibold()
                            .child(state.title.clone()),
                    )
                    .child(Self::path(state.path.clone(), state.machine.clone(), cx)),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(faint)
                    .child(Ago::new("bench-ago", state.updated)),
            );
        let note = |id: &'static str, color: Hsla, words: String| {
            h_flex()
                .id(id)
                .test_support()
                .w_full()
                .px_3()
                .py_2()
                .gap_3()
                .rounded(px(12.))
                .bg(color.opacity(0.12))
                .child(div().flex_1().min_w_0().child(words))
        };
        let asks = state
            .asks
            .clone()
            .zip(self.thread)
            .map(|((agent, name), thread)| {
                note(
                    "bench-asks",
                    waiting,
                    format!("{name} waits for your answer."),
                )
                .child(
                    Button::new("bench-answer")
                        .small()
                        .outline()
                        .for_fingers(cx)
                        .label("Answer")
                        .on_click(move |_, _, cx| nav::go_to(thread, Spot::Agent(agent), cx)),
                )
            });
        let problem = state.problem.clone().filter(|_| !state.active);
        let problem = problem.map(|why| note("bench-problem", cx.hush().failed, why));
        let away = (!state.online).then(|| {
            let words = format!("{} is out of reach. This is how it was.", state.machine);
            note("bench-away", muted, words)
        });
        let report = self
            .report
            .as_ref()
            .filter(|_| !state.active)
            .map(|(id, text)| {
                let id = id.as_uuid().as_u128() as u64;
                v_flex()
                    .id("bench-report")
                    .test_support()
                    .pt_4()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.hush().hairline)
                    .child(div().font_semibold().child("What came out"))
                    .child(Markdown::new(("report", id), text.clone()))
            });
        let empty = self.thread.is_none().then(|| {
            div()
                .text_color(muted)
                .child("The folder is there, but nothing was started in it.")
        });
        let card = v_flex()
            .id("bench")
            .test_support()
            .w_full()
            .p_5()
            .gap_4()
            .glass_pane(cx)
            .child(head)
            .children(away)
            .children(asks)
            .children(problem)
            .children(empty)
            .children(state.lead.map(|lead| self.crew(lead, cx)))
            .children(
                state
                    .spent
                    .clone()
                    .map(|words| div().text_xs().text_color(faint).child(words)),
            )
            .child(self.actions(&state, cx))
            .children(report);
        v_flex()
            .id("bench-page")
            .size_full()
            .items_center()
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .max_w(WIDTH)
                    .px(margin(cx))
                    .pb_6()
                    .child(card),
            )
            .overflow_y_scrollbar()
            .into_any_element()
    }
}
