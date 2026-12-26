//! Beside a thread: its agents as a tree, the team's tasks, what it spent, and what is
//! left of the plans it draws on.

use super::{Focused, family, is_active, role, spent::Spent, state};
use crate::{
    fleet::{self, Fleet, FleetExt as _, Of, Topic},
    probe,
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, AvatarSize, ForFingers as _, HarnessGlyph, Meter, SectionHeader, fmt,
        hairline,
        status::{self, Tone},
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentOrigin},
    ids::{AgentId, ThreadId},
    limits::{AccountLimits, LimitWindow},
    orchestration::{Task as Card, TaskState},
    time::Timestamp,
};
use std::time::Duration;

/// Agents listed before the finished subagents are folded.
const MANY: usize = 10;

pub struct SidePanel {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// Show finished subagents even when there are many agents.
    everyone: bool,
    /// The same for finished tasks.
    all_tasks: bool,
    spent: Entity<Spent>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 3],
    /// Windows reset by themselves.
    _minute: Task<()>,
}

impl SidePanel {
    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let spent = cx.new(|_| Spent::new(thread));
        let topics = [
            Topic::Agents,
            Topic::Tasks,
            Topic::Usage,
            Topic::Limits,
            Topic::Status,
        ];
        Self {
            thread,
            everyone: false,
            all_tasks: false,
            scroll: ScrollHandle::new(),
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                cx.observe(&focused, |_, _, cx| cx.notify()),
                cx.observe(&spent, |_, _, cx| cx.notify()),
            ],
            _minute: cx.spawn(async move |this, cx| {
                loop {
                    let into = Timestamp::now().0.rem_euclid(60_000) as u64;
                    let wait = Duration::from_millis(60_000 - into);
                    cx.background_executor().timer(wait).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
            focused,
            spent,
        }
    }

    fn agents(&self, fleet: &Fleet, view: &WeakEntity<Self>, cx: &App) -> AnyElement {
        let family = family(fleet, self.thread);
        let selected = self.focused.read(cx).agent;
        let all = family.len();
        let shown: Vec<_> = family
            .into_iter()
            .filter_map(|(id, depth)| Some((fleet.agent(id)?, depth)))
            .filter(|(agent, depth)| {
                self.everyone
                    || all <= MANY
                    || *depth == 0
                    || is_active(agent)
                    || selected == Some(agent.id)
            })
            .collect();
        let hidden = all - shown.len();
        let view = view.clone();
        v_flex()
            .w_full()
            .child(SectionHeader::new("Agents").child(all.to_string()))
            .children(
                shown
                    .iter()
                    .map(|(agent, depth)| self.agent(agent, *depth, fleet, cx)),
            )
            .when(all > MANY && (hidden > 0 || self.everyone), |this| {
                let label = match hidden {
                    0 => "Hide finished subagents".to_string(),
                    n => format!("Show {}", fmt::plural(n, "finished subagent")),
                };
                this.child(fold("finished-agents", label, cx, move |cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.everyone = !this.everyone;
                        cx.notify();
                    });
                }))
            })
            .into_any_element()
    }

    /// The team's board: what is being done, what comes next, what is finished.
    fn tasks(&self, fleet: &Fleet, view: &WeakEntity<Self>, cx: &App) -> Option<AnyElement> {
        let mut cards: Vec<_> = fleet
            .thread_tasks(self.thread)
            .filter(|card| card.state != TaskState::Dropped)
            .collect();
        if cards.is_empty() {
            return None;
        }
        cards.sort_by_key(|card| match card.state {
            TaskState::Claimed => 0,
            TaskState::Open => 1,
            _ => 2,
        });
        let all = cards.len();
        let to_do = cards.partition_point(|card| card.state != TaskState::Done);
        let (open, done) = cards.split_at(to_do);
        let waits = |card: &Card| {
            let first = open
                .iter()
                .filter(|other| card.blocked_by.contains(&other.id));
            let first: Vec<&str> = first.map(|other| other.title.as_str()).collect();
            (!first.is_empty()).then(|| format!("After {}", first.join(", ")))
        };
        let folds = all > MANY && !done.is_empty();
        let shown = if folds && !self.all_tasks {
            open
        } else {
            &cards[..]
        };
        let label = match self.all_tasks {
            true => "Hide finished tasks".to_string(),
            false => format!("Show {}", fmt::plural(done.len(), "finished task")),
        };
        let view = view.clone();
        Some(
            v_flex()
                .w_full()
                .child(SectionHeader::new("Tasks").child(format!("{} of {all} done", done.len())))
                .children(shown.iter().map(|card| task(card, waits(card), fleet, cx)))
                .when(folds, |this| {
                    this.child(fold("finished-tasks", label, cx, move |cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.all_tasks = !this.all_tasks;
                            cx.notify();
                        });
                    }))
                })
                .into_any_element(),
        )
    }

    fn agent(&self, agent: &Of<Agent>, depth: usize, fleet: &Fleet, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (id, on) = (agent.id, self.focused.read(cx).agent == Some(agent.id));
        let (tone, words, _) = state(agent);
        let doing = agent
            .problem
            .as_ref()
            .or(agent.activity.as_ref().filter(|_| is_active(agent)));
        let usage = fleet.agent_usage(id);
        let spent = match (usage.tokens.total(), fmt::cost(&usage)) {
            // A subagent's harness often counts it with its parent.
            (0, _) if agent.origin == AgentOrigin::Native => None,
            (0, _) => None,
            (n, None) => Some(fmt::tokens(n)),
            (n, Some(cost)) => Some(format!("{} · {cost}", fmt::tokens(n))),
        };
        let focused = self.focused.clone();
        let name = agent.persona.name.clone();
        h_flex()
            .id((ElementId::from("tree"), id.to_string()))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{name}, {words}"))
            .aria_selected(on)
            .tab_index(0)
            .items_start()
            .mx(px(-6.))
            // Deeper than three is rare, and names need the room.
            .pl(px(6. + 16. * depth.min(3) as f32))
            .pr(px(6.))
            .py(px(5.))
            .for_fingers(cx)
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(on, |this| this.bg(theme.list_active))
            .when(!on, |this| this.hover(|this| this.bg(theme.list_hover)))
            .focus_visible(|this| this.border_color(theme.ring))
            .child(AgentAvatar::new(agent).size(AvatarSize::Small))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(div().flex_none().max_w(px(150.)).truncate().child(name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .children(role(agent)),
                            )
                            .children(spent.map(|spent| {
                                let who_pays = self.spent.read(cx).by(id);
                                div()
                                    .id("spent")
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(spent)
                                    .when_some(who_pays, |this, words| {
                                        this.tooltip(move |tip, cx| {
                                            Tooltip::new(words.clone()).build(tip, cx)
                                        })
                                    })
                            })),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_xs()
                            .child(div().flex_none().text_color(tone.color(cx)).child(words))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(cx.hush().faint)
                                    .children(doing.cloned()),
                            )
                            .children(context(agent, cx)),
                    ),
            )
            .on_click(move |_, _, cx| {
                focused.update(cx, |focused, cx| focused.select((!on).then_some(id), cx));
            })
            .into_any_element()
    }
}

/// How full the agent's context is, once it is worth knowing.
fn context(agent: &Of<Agent>, cx: &App) -> Option<AnyElement> {
    let context = agent.context?;
    let window = context.window.filter(|window| *window > 0)?;
    let full = context.used as f32 / window as f32 * 100.;
    let color = if full > 80. {
        cx.hush().waiting
    } else {
        cx.hush().faint
    };
    let exact = format!(
        "{} of {} tokens of context in use",
        fmt::count(context.used),
        fmt::count(window)
    );
    Some(
        div()
            .id("context")
            .flex_none()
            .text_color(color)
            .child(format!("Context {}", fmt::percent(full)))
            .tooltip(move |tip, cx| Tooltip::new(exact.clone()).build(tip, cx))
            .into_any_element(),
    )
}

fn section(title: impl Into<SharedString>) -> Div {
    v_flex().w_full().child(SectionHeader::new(title))
}

/// Shows or hides what is finished, below a long list.
fn fold(id: &'static str, label: String, cx: &App, toggle: impl Fn(&mut App) + 'static) -> Div {
    let button = Button::new(id)
        .ghost()
        .xsmall()
        .for_fingers(cx)
        .label(label);
    h_flex()
        .ml(px(-6.))
        .child(button.on_click(move |_, _, cx| toggle(cx)))
}

/// A card of the team's board. `waits` names what has to be done first.
fn task(card: &Card, waits: Option<String>, fleet: &Fleet, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let done = card.state == TaskState::Done;
    let (icon, tone, state) = match card.state {
        TaskState::Claimed => (IconName::CircleDot, Tone::Working, "In progress"),
        TaskState::Done => (IconName::CircleCheck, Tone::Done, "Done"),
        _ if waits.is_some() => (IconName::CircleDashed, Tone::Quiet, "Waits"),
        _ => (IconName::Circle, Tone::Quiet, "Open"),
    };
    let owner = card.owner.and_then(|id: AgentId| fleet.agent(id));
    let detail: SharedString = match card.detail.trim() {
        "" => card.title.clone().into(),
        detail => format!("{}\n{detail}", card.title).into(),
    };
    h_flex()
        .id(ElementId::Uuid(card.id.as_uuid()))
        .test_support()
        .role(Role::ListItem)
        .aria_label(format!("{}, {state}", card.title))
        .items_start()
        .py(px(4.))
        .gap_2()
        .child(
            Icon::new(icon)
                .size(px(14.))
                .mt(px(3.))
                .flex_none()
                .text_color(tone.color(cx)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .w_full()
                        .line_clamp(2)
                        .when(done, |this| this.text_color(theme.muted_foreground))
                        .child(card.title.clone()),
                )
                .when(owner.is_some() || waits.is_some(), |this| {
                    this.child(
                        h_flex()
                            .h(px(20.))
                            .gap(px(5.))
                            .text_xs()
                            .text_color(cx.hush().faint)
                            .children(owner.map(|owner| {
                                let name = owner.persona.name.clone();
                                let face = AgentAvatar::new(&owner).size(AvatarSize::Small);
                                h_flex()
                                    .flex_none()
                                    .gap(px(5.))
                                    .text_color(theme.muted_foreground)
                                    .child(face.plain())
                                    .child(div().max_w(px(120.)).truncate().child(name))
                            }))
                            .child(div().min_w_0().truncate().children(waits)),
                    )
                }),
        )
        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
        .into_any_element()
}

/// The plans the agents of this thread draw on. The usage page has the rest.
fn limits(fleet: &Fleet, thread: ThreadId, now: Timestamp, cx: &App) -> Option<AnyElement> {
    let agents: Vec<_> = fleet.thread_agents(thread).collect();
    let used = |limits: &AccountLimits| {
        agents
            .iter()
            .any(|a| a.spec.harness == limits.harness && a.machine == limits.machine)
    };
    // An account shared by machines is shown once, from its newest reading.
    let accounts: Vec<_> = fleet
        .all_limits()
        .into_iter()
        .filter(|readings| readings.iter().any(|limits| used(limits)))
        .map(|readings| readings[0])
        .filter(|limits| !limits.windows.is_empty())
        .collect();
    if accounts.is_empty() {
        return None;
    }
    Some(
        section("Limits")
            .gap_2()
            .children(accounts.iter().enumerate().map(|(at, limits)| {
                v_flex()
                    .gap(px(7.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(HarnessGlyph::new(limits.harness).size(px(13.)))
                            .child(div().font_medium().child(limits.harness.label()))
                            .children(limits.plan.clone().map(|plan| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.hush().faint)
                                    .child(plan)
                            })),
                    )
                    .children(
                        limits
                            .windows
                            .iter()
                            .enumerate()
                            .map(|(i, window)| meter((at, i), window, now, cx)),
                    )
            }))
            .into_any_element(),
    )
}

fn meter((at, i): (usize, usize), limit: &LimitWindow, now: Timestamp, cx: &App) -> AnyElement {
    let left = limit.left_percent(now);
    let over = limit.resets_in(now) == Some(Duration::ZERO);
    // Nobody has looked since the reset, so there is no pace to judge.
    let pace = limit.pace(now).filter(|_| !over).map(status::pace);
    let color = pace.map_or(cx.hush().idle, |(tone, _)| tone.color(cx));
    let resets = match limit.resets_in(now) {
        None => String::new(),
        _ if over => "reset, not yet confirmed".into(),
        Some(time) => format!("resets in {}", fmt::countdown(time)),
    };
    let id = SharedString::from(format!("limit-{at}-{i}"));
    let words = format!("{} left", fmt::percent(left));
    v_flex()
        .id(id.clone())
        .gap(px(4.))
        .child(
            h_flex()
                .gap(px(6.))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(div().min_w_0().truncate().child(limit.label.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_color(cx.theme().foreground)
                        .child(words.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_color(cx.hush().faint)
                        .child(resets),
                ),
        )
        .child(
            Meter::new(
                SharedString::from(format!("{id}-meter")),
                format!("{}, {words}", limit.label),
                left,
            )
            .color(color)
            .tick(limit.time_left_percent(now).filter(|_| !over))
            .height(px(6.)),
        )
        .when_some(pace, |this, (_, words)| {
            this.tooltip(move |window, cx| Tooltip::new(words).build(window, cx))
        })
        .into_any_element()
}

impl Render for SidePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("side_panel", cx);
        self.spent.update(cx, |spent, cx| spent.refresh(cx));
        let view = cx.weak_entity();
        let cx: &App = cx;
        let fleet = cx.fleet();
        let sections = [
            Some(self.agents(&fleet, &view, cx)),
            self.tasks(&fleet, &view, cx),
            Some(self.spent.read(cx).section(cx)),
            limits(&fleet, self.thread, Timestamp::now(), cx),
        ];
        v_flex()
            .id("side-panel")
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_3()
            .py_2()
            .gap_3()
            .bg(cx.theme().sidebar)
            .children(
                sections
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(at, section)| {
                        v_flex()
                            .flex_none()
                            .gap_2()
                            .when(at > 0, |this| this.child(hairline(cx)))
                            .child(section)
                    }),
            )
    }
}
