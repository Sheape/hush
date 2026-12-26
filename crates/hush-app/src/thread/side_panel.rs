//! Beside a thread: who is on it, the team's tasks, the machines, what it spent, and what
//! is left of the plans it draws on. A side conversation takes its place while it is open.

use super::{
    Focused, ShowEveryone, View, agent_strip, family,
    handoff::{self, Carried, Handoff, Who},
    is_active,
    machines::{self, Readings},
    people, role,
    spent::Spent,
    state,
    transcript::Transcript,
};
use crate::{
    composer::Composer,
    fleet::{self, Fleet, FleetExt as _, Of, Topic},
    nav, probe,
    shell::{
        cached,
        chrome::{Control, pressable, section},
    },
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, AvatarSize, ForFingers as _, HarnessGlyph, Meter, fmt, is_touch,
        status::{self, Tone},
        time,
    },
    workspace::watchlists::{Picture, state as state_of_watch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::ContextMenuExt as _,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentOrigin},
    ids::{AgentId, ItemId, ThreadId},
    limits::{AccountLimits, LimitWindow},
    orchestration::{Orchestration, Task as Card, TaskState},
    time::Timestamp,
    transcript::ItemBody,
};
use hush_protocol::Request;
use std::time::Duration;

/// Agents listed before the finished subagents are folded.
const MANY: usize = 10;
/// The last thing an agent said is looked for among this many items.
const LATEST: usize = 300;
/// Characters of it that can be on screen.
const SHOWN: usize = 420;

pub struct SidePanel {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// Show finished subagents even when there are many agents.
    everyone: bool,
    /// The same for finished tasks.
    all_tasks: bool,
    spent: Entity<Spent>,
    readings: Readings,
    talk: Option<Talk>,
    /// Kept when it is closed, with what was written.
    form: Option<Entity<handoff::Form>>,
    handing: bool,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 3],
    /// Windows reset by themselves.
    _minute: time::Tick,
}

/// A side conversation, with a composer of its own.
struct Talk {
    head: ItemId,
    transcript: Entity<Transcript>,
    composer: Entity<Composer>,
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
            Topic::Threads,
            Topic::Tasks,
            Topic::Usage,
            Topic::Limits,
            Topic::Status,
            Topic::Machines,
        ];
        Self {
            thread,
            everyone: false,
            all_tasks: false,
            readings: Readings::new(thread, |panel: &mut Self| &mut panel.readings, cx),
            talk: None,
            form: None,
            handing: false,
            scroll: ScrollHandle::new(),
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                cx.observe(&focused, |this, focused, cx| {
                    // It may end while this is hidden and not drawn.
                    this.handing &= focused.read(cx).hand.is_some();
                    cx.notify();
                }),
                cx.observe(&spent, |_, _, cx| cx.notify()),
            ],
            _minute: time::every_minute(cx),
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
        let where_to = self.where_to(fleet, cx).filter(|_| all > 1);
        v_flex()
            .w_full()
            .children(where_to.map(|words| small(words, cx).px(px(8.)).pb(px(3.))))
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

    /// Where someone can be dragged from here.
    fn where_to(&self, fleet: &Fleet, cx: &App) -> Option<&'static str> {
        if is_touch(cx) {
            return None;
        }
        match self.focused.read(cx).view {
            View::Chat => Some("Drag someone into the chat to write to them."),
            View::Page => Some("Drag someone onto a line to ask about it."),
            View::Map => {
                let thread = fleet.thread(self.thread)?;
                let shared = handoff::shares_work(&thread.orchestration);
                shared.then_some("Drag someone onto a card to give them part of it.")
            }
        }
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
                .child(section("Tasks").child(small(format!("{} of {all} done", done.len()), cx)))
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
        let (theme, hush) = (cx.theme(), cx.hush());
        let (id, on) = (agent.id, self.focused.read(cx).agent == Some(agent.id));
        let thread = fleet.thread(self.thread);
        let words = agent_strip::words(agent, thread.as_deref());
        let focused = self.focused.clone();
        let name = agent.persona.name.clone();
        let quiet = theme.muted_foreground;
        // The cards of the map and the captions of lanes have the plain one.
        let named_there = self.focused.read(cx).view == View::Map || self.has_captions(fleet, cx);
        let id_of_row: ElementId = match named_there {
            true => (ElementId::from("tree"), id.to_string()).into(),
            false => ElementId::Uuid(id.as_uuid()),
        };
        h_flex()
            .id(id_of_row)
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{name}, {words}"))
            .aria_selected(on)
            .tab_index(0)
            // Deeper than three is rare, and names need the room.
            .pl(px(8. + 13. * depth.min(3) as f32))
            .pr(px(7.))
            .py(px(6.))
            .for_fingers(cx)
            .gap(px(11.))
            .rounded(px(13.))
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .when(on, |this| this.bg(hush.raise))
            .when(!on, |this| this.hover(|this| this.bg(hush.wash)))
            .focus_visible(|this| this.border_color(theme.ring))
            .child(
                AgentAvatar::new(agent)
                    .size(AvatarSize::Large)
                    .on(theme.sidebar),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .child(div().min_w_0().truncate().font_semibold().child(name))
                            .child(
                                small(role(agent).unwrap_or_default(), cx)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(rems(0.7875))
                                    .text_color(hush.faint)
                                    .children(self.spent(agent, fleet, cx)),
                            ),
                    )
                    .child(people::spec(agent, fleet, quiet))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_x(px(9.))
                            .text_size(rems(0.775))
                            .line_height(relative(1.4))
                            .text_color(hush.faint)
                            .child(
                                div().flex_1().min_w(px(96.)).truncate().child(
                                    agent_strip::doing(agent).unwrap_or_else(|| words.into()),
                                ),
                            )
                            .children(context(agent, cx)),
                    ),
            )
            .child(people::sign(agent, None, cx))
            .on_click(move |_, _, cx| {
                focused.update(cx, |focused, cx| focused.select((!on).then_some(id), cx));
            })
            // A finger scrolls with the same movement.
            .when(
                agent.origin != AgentOrigin::Native && !is_touch(cx),
                |this| this.on_drag(Carried::new(Who::Agent(id), &self.focused), Carried::lift),
            )
            .context_menu(agent_strip::menu(agent))
            .into_any_element()
    }

    /// Lanes name their agents themselves, above each column.
    fn has_captions(&self, fleet: &Fleet, cx: &App) -> bool {
        let thread = fleet.thread(self.thread);
        let lanes = thread.is_some_and(|t| matches!(t.orchestration, Orchestration::Lanes { .. }));
        lanes && self.focused.read(cx).view == View::Chat
    }

    /// How full its context is and what it spent. Wraps rather than hide a price.
    fn numbers(&self, agent: &Of<Agent>, fleet: &Fleet, cx: &App) -> Div {
        h_flex()
            .flex_wrap()
            .gap_x(px(9.))
            .text_size(rems(0.775))
            .line_height(relative(1.4))
            .text_color(cx.hush().faint)
            .children(context(agent, cx))
            .children(self.spent(agent, fleet, cx))
    }

    /// Tokens and money of one agent.
    fn spent(&self, agent: &Of<Agent>, fleet: &Fleet, cx: &App) -> Option<AnyElement> {
        let usage = fleet.agent_usage(agent.id);
        // A subagent's harness often counts it with its parent.
        let tokens = Some(usage.tokens.total()).filter(|n| *n > 0)?;
        let words = match fmt::cost(&usage) {
            None => fmt::tokens(tokens),
            Some(cost) => format!("{} · {cost}", fmt::tokens(tokens)),
        };
        let who_pays = self.spent.read(cx).by(agent.id);
        Some(
            div()
                .id("spent")
                .flex_none()
                .child(words)
                .when_some(who_pays, |this, words| {
                    this.tooltip(move |tip, cx| Tooltip::new(words.clone()).build(tip, cx))
                })
                .into_any_element(),
        )
    }

    /// All about the card that was chosen on the map.
    fn card(&self, agent: &Of<Agent>, fleet: &Fleet, cx: &App) -> AnyElement {
        let (id, daemon) = (agent.id, agent.daemon);
        let quiet = cx.theme().muted_foreground;
        let thread = fleet.thread(self.thread);
        let machine = fleet
            .machine(agent.machine)
            .map(|m| format!("on {}", m.name));
        let place = role(agent).map(String::from).into_iter().chain(machine);
        let place = place.collect::<Vec<_>>().join(", ");
        let (tone, _, _) = state(agent);
        let words = agent_strip::words(agent, thread.as_deref());
        let task = agent
            .task
            .clone()
            .or_else(|| thread.map(|t| t.title.clone()));
        let below = fleet.thread_agents(self.thread);
        let below: Vec<String> = below
            .filter(|child| child.parent == Some(id))
            .map(|child| {
                let words = agent_strip::words(&child, thread.as_deref()).to_lowercase();
                format!("{}: {words}", child.persona.name)
            })
            .collect();
        // hush cannot stop what runs inside another agent's harness.
        let can_stop = is_active(agent) && agent.origin != AgentOrigin::Native;
        let can_hand_off = handoff::can_hand_off(fleet, agent);
        let said = fleet.transcript(self.thread).and_then(|transcript| {
            let latest = transcript.items.iter().rev().take(LATEST);
            latest
                .filter(|item| item.agent == id && !item.streaming && item.reply_to.is_none())
                .find_map(|item| match &item.body {
                    ItemBody::Text { text } => Some((item.id, text)),
                    _ => None,
                })
        });
        v_flex()
            .id("card")
            .test_support()
            .role(Role::Group)
            .aria_label(format!("{}, {words}", agent.persona.name))
            .w_full()
            .px(px(8.))
            .gap(px(11.))
            .child(
                h_flex()
                    .gap(px(14.))
                    .child(
                        AgentAvatar::new(agent)
                            .size(AvatarSize::Huge)
                            .on(cx.theme().sidebar),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(rems(1.0625))
                                    .font_semibold()
                                    .child(agent.persona.name.clone()),
                            )
                            .child(people::spec(agent, fleet, quiet))
                            .child(small(place, cx)),
                    ),
            )
            .children(task.map(|task| div().font_semibold().line_clamp(4).child(task)))
            .child(
                h_flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().mt(px(2.)).child(people::sign(agent, None, cx)))
                    .child(
                        div()
                            .flex_none()
                            .font_semibold()
                            .text_color(tone.color(cx))
                            .child(words),
                    )
                    .children(
                        agent_strip::doing(agent).map(|doing| {
                            div().min_w_0().line_clamp(3).text_color(quiet).child(doing)
                        }),
                    ),
            )
            .when(!below.is_empty(), |this| {
                this.child(small(below.join(", "), cx))
            })
            .child(self.numbers(agent, fleet, cx))
            .when(can_stop || can_hand_off, |this| {
                let act = |id: &'static str, words: String, icon: IconName, label: &'static str| {
                    pressable(id, words, cx)
                        .h(px(32.))
                        .for_fingers(cx)
                        .px(px(13.))
                        .gap(px(7.))
                        .rounded_full()
                        .bg(cx.hush().raise)
                        .hover(|this| this.bg(cx.hush().raise_hover))
                        .child(Icon::new(icon).size(px(15.)))
                        .child(label)
                };
                let name = &agent.persona.name;
                this.child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .when(can_hand_off, |this| {
                            let focused = self.focused.clone();
                            let words = format!("Hand off part of the work of {name}");
                            let icon = IconName::ArrowLeftRight;
                            this.child(act("hand-off", words, icon, "Hand off part").on_click(
                                move |_, _, cx| {
                                    let handoff = Handoff {
                                        who: None,
                                        from: id,
                                        about: None,
                                    };
                                    focused.update(cx, |f, cx| f.hand_off(Some(handoff), cx));
                                },
                            ))
                        })
                        .when(can_stop, |this| {
                            let words = format!("Stop {name}");
                            let icon = IconName::CircleStop;
                            this.child(act("stop-agent", words, icon, "Stop").on_click(
                                move |_, _, cx| cx.send(daemon, Request::Interrupt { agent: id }),
                            ))
                        }),
                )
            })
            .children(said.map(|(item, text)| {
                let focused = self.focused.clone();
                let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                v_flex()
                    .pt(px(11.))
                    .gap(px(5.))
                    .items_start()
                    .border_t_1()
                    .border_color(cx.hush().hairline)
                    .child(
                        div()
                            .w_full()
                            .line_clamp(5)
                            .child(words.chars().take(SHOWN).collect::<String>()),
                    )
                    .child(
                        pressable("open-said", "Open in the chat", cx)
                            .text_size(rems(0.8125))
                            .font_medium()
                            .text_color(cx.theme().primary)
                            .hover(|this| this.underline())
                            .child("Open in the chat")
                            .on_click(move |_, _, cx| {
                                focused.update(cx, |f, cx| f.open_item(item, cx))
                            }),
                    )
            }))
            .into_any_element()
    }

    /// Whom the lead can bring in, once the user has said what for.
    fn helpers(&self, fleet: &Fleet, cx: &App) -> Option<AnyElement> {
        let thread = fleet.thread(self.thread)?;
        let Orchestration::Orchestrator { workers, .. } = &thread.orchestration else {
            return None;
        };
        let lead = fleet.agent(thread.lead).filter(|_| !workers.is_empty())?.id;
        let machine = fleet.machine_of(thread.daemon);
        let rows = workers.iter().enumerate().map(|(at, spec)| {
            let who = Who::New(spec.clone());
            let handoff = Handoff {
                who: Some(who.clone()),
                from: lead,
                about: None,
            };
            let focused = self.focused.clone();
            let model = spec.model.as_ref().map(|model| format!(", {model}"));
            let label = format!(
                "Give {}{} a task",
                spec.harness.label(),
                model.unwrap_or_default()
            );
            pressable(("helper", at), label, cx)
                .w_full()
                .for_fingers(cx)
                .py(px(6.))
                .gap(px(11.))
                .rounded(px(9.))
                .hover(|this| this.bg(cx.hush().wash))
                .child(HarnessGlyph::new(spec.harness).size(px(17.)))
                .child(
                    people::spec_of(
                        spec,
                        spec.model.as_ref(),
                        machine.as_ref(),
                        cx.theme().muted_foreground,
                    )
                    .flex_1(),
                )
                .child(
                    Icon::new(IconName::Plus)
                        .size(px(14.))
                        .flex_none()
                        .text_color(cx.hush().faint),
                )
                .on_click(move |_, _, cx| {
                    focused.update(cx, |f, cx| f.hand_off(Some(handoff.clone()), cx));
                })
                .when(!is_touch(cx), |this| {
                    this.on_drag(Carried::new(who, &self.focused), Carried::lift)
                })
        });
        let how = match is_touch(cx) {
            true => "Pick one to give it a task.",
            false => "Pick or drag one to give it a task.",
        };
        Some(
            v_flex()
                .id("helpers")
                .test_support()
                .w_full()
                .child(section("Free to help"))
                .child(small(how, cx).pb(px(3.)))
                .children(rows)
                .into_any_element(),
        )
    }

    /// What is checked again and again in this project.
    fn watches(&self, fleet: &Fleet, cx: &App) -> Option<AnyElement> {
        let project = fleet.thread(self.thread)?.project;
        let rows = fleet
            .threads()
            .filter(|thread| thread.project == project && !thread.archived)
            .filter_map(|thread| {
                let watch = thread.it.watch.as_deref()?;
                let (id, state) = (thread.id, state_of_watch(&thread, watch, fleet));
                let (name, says) = (watch.spec.name.clone(), state.word());
                let row: ElementId = (ElementId::from("watch"), id.to_string()).into();
                Some(
                    pressable(row, format!("{name}, {says}"), cx)
                        .w_full()
                        .for_fingers(cx)
                        .py(px(5.))
                        .gap(px(11.))
                        .rounded(px(9.))
                        .hover(|this| this.bg(cx.hush().wash))
                        .child(Picture::of(watch).draw(px(24.)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().font_semibold().child(name))
                                .child(small(says, cx).text_color(state.color(cx))),
                        )
                        .on_click(move |_, _, cx| nav::open_watch(Some(id), cx)),
                )
            });
        let new = Button::new("new-watch")
            .ghost()
            .xsmall()
            .for_fingers(cx)
            .icon(IconName::Plus)
            .label("New watch")
            .on_click(|_, _, cx| nav::open_watch(None, cx));
        Some(
            v_flex()
                .w_full()
                .child(section("Watchlists").justify_between().child(new))
                .children(rows)
                .into_any_element(),
        )
    }

    fn machines(&self, fleet: &Fleet, cx: &App) -> Option<AnyElement> {
        let machines = machines::of_thread(fleet, self.thread);
        let rows: Vec<_> = machines
            .into_iter()
            .filter_map(|id| fleet.machine(id))
            .map(|machine| machines::row(&machine, fleet, cx))
            .collect();
        let part = v_flex().w_full().child(section("Machines")).children(rows);
        Some(part.into_any_element())
    }

    /// The title and, at its right end, what changes whom one looks at.
    fn head(&self, title: &'static str, fleet: &Fleet, cx: &App) -> Div {
        let chosen = self.focused.read(cx).agent;
        let mut agents = fleet.thread_agents(self.thread).map(|agent| agent.id);
        let first = agents.next();
        let several = agents.next().is_some();
        let said = self.has_captions(fleet, cx);
        let to_edit = chosen.or(first.filter(|_| !several)).filter(|_| !said);
        let focused = self.focused.clone();
        bar(title)
            .when(several && !said, |this| {
                let on = chosen.is_none();
                this.child(
                    pressable("everyone", "Show everyone", cx)
                        .aria_selected(on)
                        .h(px(28.))
                        .for_fingers(cx)
                        .px(px(11.))
                        .rounded_full()
                        .text_size(rems(0.8125))
                        .when(on, |this| this.bg(cx.hush().raise))
                        .when(!on, |this| {
                            this.text_color(cx.theme().muted_foreground)
                                .hover(|this| this.bg(cx.hush().wash))
                        })
                        .child("Everyone")
                        .tooltip(|window, cx| {
                            Tooltip::new("Show what all of them say")
                                .action(&ShowEveryone, None)
                                .build(window, cx)
                        })
                        .on_click(move |_, _, cx| focused.update(cx, |f, cx| f.select(None, cx))),
                )
            })
            .children(to_edit.map(|agent| agent_strip::edit(agent, cx)))
    }

    /// The form, while a task is being handed over.
    fn handing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let opened = !self.handing;
        self.handing = self.focused.read(cx).hand.is_some();
        if !self.handing {
            return None;
        }
        let (thread, focused) = (self.thread, self.focused.clone());
        let form = self
            .form
            .get_or_insert_with(|| cx.new(|cx| handoff::Form::new(thread, focused, window, cx)))
            .clone();
        if opened {
            let form = form.clone();
            window.defer(cx, move |window, cx| {
                form.update(cx, |form, cx| form.write(window, cx))
            });
        }
        let focused = self.focused.clone();
        let close = close("close-handoff", "Close without handing over", cx)
            .on_click(move |_, _, cx| focused.update(cx, |f, cx| f.hand_off(None, cx)));
        Some(
            v_flex()
                .size_full()
                .child(bar("Hand off").child(close))
                .child(div().flex_1().min_h_0().child(cached(form, window)))
                .into_any_element(),
        )
    }

    /// Follow what the user opened or closed.
    fn follow_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head = {
            let focused = self.focused.read(cx);
            focused.talk.filter(|_| focused.view == View::Chat)
        };
        // It is kept while the user looks at the map or the page.
        let Some(head) = head.filter(|head| self.talk.as_ref().is_none_or(|t| t.head != *head))
        else {
            return;
        };
        let thread = self.thread;
        let to = {
            let fleet = cx.fleet();
            let items = fleet.transcript(thread).map(|t| &t.items[..]);
            let head = items.and_then(|items| {
                let at = items.binary_search_by_key(&head, |item| item.id).ok()?;
                Some(&items[at])
            });
            match head.map(|item| (&item.body, item.agent)) {
                Some((
                    ItemBody::Prompt {
                        from: Some(from), ..
                    },
                    _,
                )) => *from,
                Some((_, agent)) => agent,
                None => return,
            }
        };
        let composer = cx.new(|cx| Composer::reply(thread, head, to, window, cx));
        let focused = self.focused.clone();
        let transcript = cx.new(|cx| Transcript::beside(thread, focused, head, cx));
        let write = composer.clone();
        window.defer(cx, move |window, cx| {
            write.update(cx, |composer, cx| composer.write(window, cx))
        });
        self.talk = Some(Talk {
            head,
            transcript,
            composer,
        });
    }

    fn talk(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let focused = self.focused.read(cx);
        let shown = focused.talk.filter(|_| focused.view == View::Chat)?;
        let talk = self.talk.as_ref().filter(|talk| talk.head == shown)?;
        let focused = self.focused.clone();
        Some(
            v_flex()
                .id("side-talk")
                .test_support()
                .size_full()
                .child(bar("Side talk").child(
                    close("close-talk", "Close the side talk", cx).on_click(move |_, _, cx| {
                        focused.update(cx, |f, cx| f.talk_about(None, cx))
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(cached(talk.transcript.clone(), window)),
                )
                .child(div().flex_none().p(px(10.)).child(talk.composer.clone()))
                .into_any_element(),
        )
    }
}

fn close(id: &'static str, label: &'static str, cx: &App) -> Control {
    pressable(id, label, cx)
        .size(px(28.))
        .for_fingers(cx)
        .justify_center()
        .rounded_full()
        .hover(|this| this.bg(cx.hush().wash))
        .child(Icon::new(IconName::X).size(px(16.)))
}

/// What the panel is about, above everything that scrolls.
fn bar(title: &'static str) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .h(px(49.))
        .pl(px(18.))
        .pr(px(12.))
        .gap(px(4.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(rems(0.90625))
                .font_semibold()
                .child(title),
        )
}

fn small(words: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(rems(0.7875))
        .line_height(relative(1.4))
        .text_color(cx.theme().muted_foreground)
        .child(words.into())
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
            .child(format!("{} full", fmt::percent(full)))
            .tooltip(move |tip, cx| Tooltip::new(exact.clone()).build(tip, cx))
            .into_any_element(),
    )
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
        v_flex()
            .w_full()
            .gap_2()
            .child(section("Limits"))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("side_panel", cx);
        if let Some(form) = self.handing(window, cx) {
            self.readings.hide();
            return form;
        }
        self.follow_talk(window, cx);
        if let Some(talk) = self.talk(window, cx) {
            self.readings.hide();
            return talk;
        }
        self.spent.update(cx, |spent, cx| spent.refresh(cx));
        let machines = machines::of_thread(&cx.fleet(), self.thread);
        self.readings.show(machines, cx);
        let view = cx.weak_entity();
        let cx: &App = cx;
        let fleet = cx.fleet();
        let focused = self.focused.read(cx);
        let chosen = focused.agent.filter(|_| focused.view == View::Map);
        let chosen = chosen.and_then(|agent| fleet.agent(agent));
        let (title, first) = match &chosen {
            Some(agent) => ("On this card", self.card(agent, &fleet, cx)),
            None => ("On this thread", self.agents(&fleet, &view, cx)),
        };
        let sections = [
            self.tasks(&fleet, &view, cx),
            self.helpers(&fleet, cx),
            self.machines(&fleet, cx),
            self.watches(&fleet, cx),
            Some(self.spent.read(cx).section(cx)),
            limits(&fleet, self.thread, time::now(cx), cx),
        ];
        let sections = sections.into_iter().flatten();
        v_flex()
            .size_full()
            .child(self.head(title, &fleet, cx))
            .child(
                v_flex()
                    .id("side-panel")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(10.))
                    .pb(px(14.))
                    .gap(px(14.))
                    .child(div().flex_none().w_full().child(first))
                    .children(
                        sections.map(|part| div().flex_none().w_full().px(px(8.)).child(part)),
                    ),
            )
            .into_any_element()
    }
}
