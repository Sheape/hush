//! What to watch, how often and by whom, with what that means before it starts.

use super::{
    detail::{cost, heading},
    is_busy, key, watched, words,
};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    nav::{self, Route},
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize, Empty, ForFingers as _, agent_spec},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    ids::ThreadId,
    orchestration::Orchestration,
    watch::{WatchKind, WatchSpec},
};
use hush_protocol::Request;

const INTERVALS: [u32; 8] = [15, 30, 60, 180, 360, 720, 1_440, 10_080];
const HOURLY: u32 = 60;
const DAILY: u32 = 1_440;

#[derive(Debug, Clone, PartialEq)]
struct Choice<V> {
    title: SharedString,
    value: V,
}

impl<V: Clone + PartialEq> SearchableListItem for Choice<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &V {
        &self.value
    }
}

type Choices<V> = Entity<SelectState<SearchableVec<Choice<V>>>>;

pub enum FormEvent {
    Saved(ThreadId),
    Cancelled,
}

pub struct Form {
    /// The thread whose watch this changes. A new one has none yet.
    changes: Option<ThreadId>,
    kind: WatchKind,
    name: Entity<InputState>,
    instruction: Entity<TextareaState>,
    every: Choices<u32>,
    /// The interval is the user's own, not the usual one for the kind.
    timed: bool,
    threads: Vec<Choice<ThreadId>>,
    thread: Choices<ThreadId>,
    problem: Option<SharedString>,
    saving: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for Form {}

/// Conversations that can keep a watch: one agent, a folder the user trusts, none yet.
fn free_threads(cx: &App) -> Vec<Choice<ThreadId>> {
    let fleet = cx.fleet();
    let mut threads: Vec<_> = fleet
        .threads()
        .filter(|t| t.online && !t.archived && t.watch.is_none() && t.run.is_none())
        .filter(|t| matches!(t.orchestration, Orchestration::Solo { .. }))
        .filter_map(|thread| {
            let project = fleet.project(thread.project)?;
            let fits = project.trusted && !project.archived;
            let choice = Choice {
                title: format!("{} · {}", thread.title, project.name).into(),
                value: thread.id,
            };
            fits.then_some((thread.updated_at, choice))
        })
        .collect();
    threads.sort_by_key(|(updated, _)| std::cmp::Reverse(*updated));
    threads.into_iter().map(|(_, choice)| choice).collect()
}

fn intervals(own: Option<u32>) -> Vec<Choice<u32>> {
    let mut all = INTERVALS.to_vec();
    all.extend(own);
    all.sort_unstable();
    all.dedup();
    all.into_iter()
        .map(|minutes| Choice {
            title: words::every(minutes).into(),
            value: minutes,
        })
        .collect()
}

impl Form {
    pub fn new(changes: Option<ThreadId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let old = changes.and_then(|id| {
            let fleet = cx.fleet();
            Some(watched(&fleet.thread(id)?)?.spec.clone())
        });
        let kind = old.as_ref().map_or(WatchKind::Change, |old| old.kind);
        let minutes = old.as_ref().map_or(HOURLY, |old| old.every_minutes);
        let intervals = intervals(old.as_ref().map(|old| old.every_minutes));
        let at = intervals.iter().position(|every| every.value == minutes);
        let threads = free_threads(cx);

        let name = cx.new(|cx| {
            let input = InputState::new(window, cx);
            input.default_value(old.as_ref().map_or("", |old| &old.name).to_owned())
        });
        let instruction = cx.new(|cx| {
            let input = TextareaState::new(window, cx).auto_grow(2, 8);
            input.default_value(old.as_ref().map_or("", |old| &old.instruction).to_owned())
        });
        let every = cx.new(|cx| {
            let at = at.map(IndexPath::new);
            SelectState::new(SearchableVec::new(intervals), at, window, cx)
        });
        let thread = cx.new(|cx| {
            let threads = SearchableVec::new(threads.clone());
            SelectState::new(threads, None, window, cx).searchable(true)
        });
        let _subscriptions = vec![
            cx.subscribe(&name, |this, _, event, cx| this.typed(event, cx)),
            cx.subscribe(&instruction, |this, _, event, cx| this.typed(event, cx)),
            cx.subscribe(&every, |this, _, _: &SelectEvent<_>, cx| {
                this.timed = true;
                cx.notify();
            }),
            cx.subscribe(&thread, |this, _, _: &SelectEvent<_>, cx| {
                this.problem = None;
                cx.notify();
            }),
            fleet::on_change(
                [
                    Topic::Threads,
                    Topic::Projects,
                    Topic::Agents,
                    Topic::Status,
                ],
                cx,
                |_, _, cx| cx.notify(),
            ),
        ];
        let mut form = Self {
            changes,
            kind,
            name,
            instruction,
            every,
            timed: changes.is_some(),
            threads,
            thread,
            problem: None,
            saving: None,
            _subscriptions,
        };
        form.set_examples(window, cx);
        form
    }

    pub fn changes(&self) -> Option<ThreadId> {
        self.changes
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.name.update(cx, |name, cx| name.focus(window, cx));
    }

    fn typed(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            self.problem = None;
            cx.notify();
        }
    }

    fn set_examples(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, instruction) = match self.kind {
            WatchKind::Change => ("Zed releases", "A new stable version of Zed comes out"),
            WatchKind::Report => (
                "Week in review",
                "What changed in this project since the last report, in five lines",
            ),
        };
        self.name
            .update(cx, |input, cx| input.set_placeholder(name, window, cx));
        self.instruction.update(cx, |input, cx| {
            input.set_placeholder(instruction, window, cx)
        });
    }

    fn set_kind(&mut self, kind: WatchKind, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        self.set_examples(window, cx);
        if !self.timed {
            let usual = match kind {
                WatchKind::Change => HOURLY,
                WatchKind::Report => DAILY,
            };
            self.every
                .update(cx, |every, cx| every.set_selected_value(&usual, window, cx));
        }
        cx.notify();
    }

    fn target(&self, cx: &App) -> Option<ThreadId> {
        self.changes
            .or_else(|| self.thread.read(cx).selected_value().copied())
    }

    fn spec(&self, cx: &App) -> Option<WatchSpec> {
        Some(WatchSpec {
            name: self.name.read(cx).value().trim().to_owned(),
            instruction: self.instruction.read(cx).value().trim().to_owned(),
            every_minutes: *self.every.read(cx).selected_value()?,
            kind: self.kind,
        })
    }

    fn is_filled(&self, cx: &App) -> bool {
        let spec = self.spec(cx);
        let free = |thread| !is_busy(thread, &cx.fleet());
        self.target(cx).is_some_and(free)
            && spec.is_some_and(|spec| !spec.name.is_empty() && !spec.instruction.is_empty())
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(thread), Some(spec)) = (self.target(cx), self.spec(cx)) else {
            return;
        };
        if self.saving.is_some() {
            return;
        }
        let daemon = cx.fleet().thread(thread).map(|thread| thread.daemon);
        let problem = match (spec.validate(), daemon) {
            (Err(why), _) => Some(why),
            (_, None) => Some("That conversation is gone. Choose another."),
            _ => None,
        };
        self.problem = problem.map(Into::into);
        if let (None, Some(daemon)) = (problem, daemon) {
            let request = Request::SetWatch {
                thread,
                spec: Some(spec),
            };
            let saved = cx.call(daemon, request);
            self.saving = Some(cx.spawn(async move |this, cx| {
                let saved = saved.await;
                let _ = this.update(cx, |this, cx| {
                    this.saving = None;
                    match saved {
                        Ok(_) => cx.emit(FormEvent::Saved(thread)),
                        Err(failure) => this.problem = Some(failure.message.into()),
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    /// Conversations come and go while the form is open.
    fn follow_threads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let threads = free_threads(cx);
        if threads == self.threads {
            return;
        }
        self.threads = threads.clone();
        self.thread.update(cx, |select, cx| {
            let chosen = select.selected_value().copied();
            select.set_items(SearchableVec::new(threads), window, cx);
            if let Some(chosen) = chosen {
                select.set_selected_value(&chosen, window, cx);
            }
        });
    }

    fn kind_card(&self, kind: WatchKind, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (id, icon, title, words) = match kind {
            WatchKind::Change => (
                "kind-change",
                IconName::Droplet,
                "Something that may change",
                "Checks often, speaks up rarely",
            ),
            WatchKind::Report => (
                "kind-report",
                IconName::FileText,
                "A regular report",
                "Has something to say every time",
            ),
        };
        let chosen = self.kind == kind;
        let theme = cx.theme();
        let (accent, ring, wash) = (theme.primary, theme.ring, cx.hush().wash);
        h_flex()
            .id(id)
            .test_support()
            .role(Role::RadioButton)
            .aria_label(format!("{title}. {words}"))
            .aria_selected(chosen)
            .tab_index(0)
            .flex_1()
            .min_w(px(210.))
            .p_3()
            .gap_3()
            .rounded(px(13.))
            .border_1()
            .border_color(if chosen { accent } else { cx.hush().hairline })
            .bg(cx.hush().card)
            .cursor_pointer()
            .when(!chosen, |this| this.hover(move |this| this.bg(wash)))
            .focus_visible(move |this| this.border_color(ring))
            .child(Icon::new(icon).size(px(20.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_semibold().child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(words),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.set_kind(kind, window, cx)))
    }

    /// Who will do it, what they may do and what it uses. Nothing starts before the user
    /// has seen this.
    fn terms(&self, thread: ThreadId, cx: &App) -> Option<impl IntoElement + use<>> {
        let fleet = cx.fleet();
        let thread = fleet.thread(thread)?;
        let agent = fleet.agent(thread.lead)?;
        let paused = watched(&thread).is_some_and(|watch| watch.paused);
        let minutes = *self.every.read(cx).selected_value()?;
        let known = agent_spec::harnesses(agent.daemon, cx);
        let trouble = match is_busy(thread.id, &fleet) {
            true => Some("It is busy now. This can be saved when it is done.".into()),
            false => agent_spec::refusal(&agent.spec, &known),
        };
        let place = match fleet.machine_of(agent.daemon) {
            Some(machine) => format!("In {} on {}", agent.cwd, machine.name),
            None => format!("In {}", agent.cwd),
        };
        let first = match paused {
            true => "It stays paused until you resume it.".into(),
            false => format!("The next check is in {}.", words::span(minutes)),
        };
        let quiet = cx.theme().muted_foreground;
        Some(
            v_flex()
                .id("watch-terms")
                .test_support()
                .role(Role::Note)
                .aria_label("What this means")
                .w_full()
                .p_4()
                .gap_3()
                .rounded(px(13.))
                .bg(cx.hush().card)
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            AgentAvatar::new(&agent)
                                .size(AvatarSize::Large)
                                .on(cx.hush().card),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_semibold()
                                        .child(format!("{} looks", agent.persona.name)),
                                )
                                .child(div().text_xs().text_color(quiet).child(place)),
                        ),
                )
                .child(
                    div()
                        .child(
                            div()
                                .font_medium()
                                .child(format!("Every {}", words::every(minutes))),
                        )
                        .child(
                            div()
                                .text_color(quiet)
                                .child(format!("That is {}. {first}", words::rate(minutes))),
                        ),
                )
                .child(cost(&agent, cx))
                .children(trouble.map(|why| div().text_color(cx.hush().waiting).child(why))),
        )
    }

    fn no_threads(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        Empty::new("No conversation can keep a watch yet")
            .detail(
                "A watch needs a conversation with a single agent, in a project you trust. Each \
                 keeps one watch.",
            )
            .action(
                Button::new("start-conversation")
                    .for_fingers(cx)
                    .primary()
                    .label("New thread")
                    .on_click(|_, _, cx| nav::go(Route::NewThread, cx)),
            )
            .action(self.cancel(cx))
    }

    fn cancel(&self, cx: &Context<Self>) -> Button {
        Button::new("cancel-watch")
            .for_fingers(cx)
            .label("Cancel")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancelled)))
    }
}

fn field(label: &'static str, input: impl IntoElement) -> Div {
    v_flex()
        .w_full()
        .gap_1()
        .child(div().font_medium().child(label))
        .child(input)
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_threads(window, cx);
        if self.changes.is_none() && self.threads.is_empty() {
            return div()
                .size_full()
                .child(self.no_threads(cx))
                .into_any_element();
        }
        let target = self.target(cx);
        let changing = self.changes.is_some();
        let (title, button) = match changing {
            true => ("Change this watch", "Save changes"),
            false => ("What should be watched?", "Start watching"),
        };
        let about = match self.kind {
            WatchKind::Change => "Tell me when",
            WatchKind::Report => "What is it about?",
        };
        let id = self.changes.map_or(0, key);
        v_flex()
            .id(("watch-form", id))
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(620.))
                    .p_5()
                    .gap_4()
                    .child(div().text_xl().child(heading(title, cx)))
                    .child(
                        h_flex()
                            .id("watch-kind")
                            .role(Role::RadioGroup)
                            .aria_label("What kind")
                            .w_full()
                            .flex_wrap()
                            .items_stretch()
                            .gap_2()
                            .child(self.kind_card(WatchKind::Change, cx))
                            .child(self.kind_card(WatchKind::Report, cx)),
                    )
                    .child(field(
                        "Name",
                        Input::new(&self.name)
                            .id("watch-name")
                            .aria_label("Name")
                            .for_fingers(cx),
                    ))
                    .child(field(
                        about,
                        div()
                            .id("watch-instruction")
                            .test_support()
                            .child(Textarea::new(&self.instruction).aria_label(about)),
                    ))
                    .child(field(
                        "Every",
                        Select::new(&self.every)
                            .id("watch-every")
                            .accessibility_label("Every")
                            .for_fingers(cx),
                    ))
                    .when(!changing, |this| {
                        this.child(field(
                            "Conversation",
                            Select::new(&self.thread)
                                .id("watch-thread")
                                .accessibility_label("Conversation")
                                .placeholder("Choose who looks")
                                .search_placeholder("Search")
                                .for_fingers(cx),
                        ))
                    })
                    .children(target.and_then(|thread| self.terms(thread, cx)))
                    .children(self.problem.clone().map(|problem| {
                        div()
                            .id("watch-problem")
                            .test_support()
                            .role(Role::Status)
                            .aria_label(problem.clone())
                            .px_3()
                            .py_2()
                            .rounded(cx.theme().radius)
                            .bg(cx.hush().failed.opacity(0.12))
                            .child(problem)
                    }))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("save-watch")
                                    .for_fingers(cx)
                                    .primary()
                                    .label(button)
                                    .loading(self.saving.is_some())
                                    .disabled(!self.is_filled(cx))
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            )
                            .child(self.cancel(cx)),
                    ),
            )
            .into_any_element()
    }
}
