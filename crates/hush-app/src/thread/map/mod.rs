//! Who works for whom: a card for each agent, with a line from the one who gave it the
//! work, on the machine it runs on.

mod lines;
mod plan;

use super::{
    Focused, View, agent_strip, family,
    handoff::{Carried, Who},
    machines::{Cores, Readings},
    people, role, state,
};
use crate::{
    fleet::{self, Fleet, FleetExt as _, Topic},
    probe,
    shell::chrome::pressable,
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize, Empty, Mascot, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, StyledExt as _, h_flex, menu::ContextMenuExt as _, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{AgentOrigin, AgentStatus},
    ids::{AgentId, MachineId, ThreadId},
    orchestration::Orchestration,
    project::Thread,
};
use lines::{Kind, Line, lines};
use plan::{Node, Plan, Rect, plan};
use std::collections::{HashMap, HashSet};

/// Space beside the board.
const MARGIN: f32 = 16.;
/// Where a line meets a card, from its top.
const ARRIVES: f32 = 58.;

pub struct Map {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// Agents whose subagents are hidden.
    folded: HashSet<AgentId>,
    readings: Readings,
    scroll: ScrollHandle,
    /// Whom it last scrolled to.
    revealed: Option<AgentId>,
    /// For the arrow keys, which move from card to card.
    cards: HashMap<AgentId, FocusHandle>,
    /// As drawn last: each agent, its place, and whom its line comes from.
    drawn: Vec<(AgentId, Rect, Option<usize>)>,
    _subscriptions: [Subscription; 2],
}

impl Map {
    pub fn new(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            folded: HashSet::new(),
            readings: Readings::new(thread, |map: &mut Self| &mut map.readings, cx),
            scroll: ScrollHandle::new(),
            revealed: None,
            cards: HashMap::new(),
            drawn: Vec::new(),
            _subscriptions: [
                fleet::repaint_on(
                    [
                        Topic::Threads,
                        Topic::Agents,
                        Topic::Machines,
                        Topic::Status,
                    ],
                    cx,
                ),
                cx.observe(&focused, |this, focused, cx| {
                    if focused.read(cx).view != View::Map {
                        this.readings.hide();
                    }
                    cx.notify();
                }),
            ],
            focused,
        }
    }

    /// Everyone who is not folded away, each after the one its line comes from.
    fn nodes(&self, fleet: &Fleet, thread: &Thread) -> (Vec<AgentId>, Vec<Node>) {
        // Their agents hand the work on, though nobody started the next one.
        let chained = matches!(
            thread.orchestration,
            Orchestration::Pipeline { .. } | Orchestration::ReviewLoop { .. }
        );
        let (mut ids, mut nodes) = (Vec::new(), Vec::new());
        let mut above: Vec<usize> = Vec::new();
        let mut hidden_below: Option<usize> = None;
        let mut last_root = None;
        for (id, depth) in family(fleet, self.thread) {
            if hidden_below.is_some_and(|folded| depth > folded) {
                continue;
            }
            hidden_below = self.folded.contains(&id).then_some(depth);
            let Some(agent) = fleet.agent(id) else {
                continue;
            };
            above.truncate(depth);
            let at = nodes.len();
            let parent = match depth {
                0 if chained => last_root,
                0 => None,
                _ => above.last().copied(),
            };
            if depth == 0 {
                last_root = Some(at);
            }
            above.push(at);
            ids.push(id);
            nodes.push(Node {
                parent,
                machine: agent.machine,
            });
        }
        (ids, nodes)
    }

    fn fold(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        if !self.folded.remove(&agent) {
            self.folded.insert(agent);
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let here = |(id, ..): &(AgentId, Rect, Option<usize>)| {
            let card = self.cards.get(id);
            card.is_some_and(|card| card.is_focused(window))
        };
        let Some(at) = self.drawn.iter().position(here) else {
            return;
        };
        let to = match event.keystroke.key.as_str() {
            _ if event.keystroke.modifiers.modified() => return,
            "up" => at.checked_sub(1),
            "down" => Some(at + 1),
            "left" => self.drawn[at].2,
            "right" => self.drawn.iter().position(|(.., from)| *from == Some(at)),
            _ => return,
        };
        cx.stop_propagation();
        let Some((id, place, _)) = to.and_then(|to| self.drawn.get(to)).copied() else {
            return;
        };
        if let Some(card) = self.cards.get(&id) {
            card.focus(window, cx);
        }
        self.reveal(place, self.scroll.bounds().size, window, cx);
        cx.notify();
    }

    /// Scroll as little as needed to have all of a card in view.
    fn reveal(&self, card: Rect, view: Size<Pixels>, window: &Window, cx: &App) {
        let scale = scale(window);
        let covered = self.focused.read(cx).room;
        let mut offset = self.scroll.offset();
        let fit = |offset: Pixels, from: f32, to: f32, view: Pixels| {
            let (from, to) = (px(from * scale), px(to * scale));
            offset.min(view - to).max(-from)
        };
        offset.y = fit(
            offset.y,
            card.y,
            card.bottom() + SUMMARY + MARGIN,
            view.height - covered,
        );
        offset.x = fit(offset.x, card.x, card.right() + 2. * MARGIN, view.width);
        self.scroll.set_offset(offset.min(&Point::default()));
    }

    fn layout(
        &mut self,
        size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = scale(window);
        let width = f32::from(size.width) / scale - 2. * MARGIN;
        let chosen = self.focused.read(cx).agent;
        let (ids, nodes) = {
            let fleet = cx.fleet();
            match fleet.thread(self.thread) {
                Some(thread) => self.nodes(&fleet, &thread),
                None => Default::default(),
            }
        };
        if ids.is_empty() {
            return Empty::new("Nobody works here yet").into_any_element();
        }
        let plan = plan(&nodes, width);
        self.drawn = (ids.iter().zip(&plan.cards).zip(&nodes))
            .map(|((id, card), node)| (*id, *card, node.parent))
            .collect();
        for id in &ids {
            let handle = || cx.focus_handle().tab_stop(true);
            self.cards.entry(*id).or_insert_with(handle);
        }
        // The composer covers much of a small window: begin with whoever leads.
        let wanted = chosen.or(ids.first().copied().filter(|_| self.revealed.is_none()));
        if wanted.is_some() && self.revealed != wanted {
            self.revealed = wanted;
            if let Some((_, card, _)) = self.drawn.iter().find(|(id, ..)| Some(*id) == wanted) {
                self.reveal(*card, size, window, cx);
            }
        }
        let zones = plan.zones.iter().map(|(machine, _)| *machine).collect();
        self.readings.show(zones, cx);
        let view = cx.weak_entity();
        let board = Board {
            map: self,
            view,
            fleet: cx.fleet(),
            plan: &plan,
            nodes: &nodes,
            scale,
            chosen,
            cx,
        };
        let room = self.focused.read(cx).room + px(MARGIN);
        div()
            .id("map")
            .test_support()
            .role(Role::Group)
            .aria_label("Who works for whom")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .on_key_down(cx.listener(Self::on_key))
            .on_drag_move(|event: &DragMoveEvent<Carried>, _, cx| {
                let carried = event.drag(cx).clone();
                carried.says("", cx); // a card below the pointer says more
            })
            .child(
                v_flex()
                    .flex_none()
                    .min_w_full()
                    .w(px((plan.width + 2. * MARGIN) * scale))
                    .px(px(MARGIN * scale))
                    .pb(room)
                    .child(board.summary(&ids))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .mx_auto()
                            .w(px(plan.width * scale))
                            .h(px(plan.height * scale))
                            .children(plan.zones.iter().map(|(id, zone)| board.zone(*id, zone)))
                            .child(lines(board.lines(&ids)))
                            .child(board.you())
                            .children((0..ids.len()).filter_map(|at| board.card(at, ids[at]))),
                    ),
            )
            .into_any_element()
    }
}

/// The line above the board.
const SUMMARY: f32 = 28.;

/// Text can be larger than usual, and the board grows with it.
fn scale(window: &Window) -> f32 {
    window.rem_size() / px(16.)
}

struct Board<'a> {
    map: &'a Map,
    view: WeakEntity<Map>,
    fleet: Fleet<'a>,
    plan: &'a Plan,
    nodes: &'a [Node],
    scale: f32,
    chosen: Option<AgentId>,
    cx: &'a App,
}

impl Board<'_> {
    fn at(&self, rect: &Rect) -> Div {
        let px = |n: f32| px(n * self.scale);
        div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
    }

    fn summary(&self, ids: &[AgentId]) -> Div {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        let thread = self.fleet.thread(self.map.thread);
        for agent in ids.iter().filter_map(|id| self.fleet.agent(*id)) {
            let words = agent_strip::words(&agent, thread.as_deref());
            match counts.iter_mut().find(|(known, _)| *known == words) {
                Some((_, count)) => *count += 1,
                None => counts.push((words, 1)),
            }
        }
        h_flex()
            .h(px(SUMMARY * self.scale))
            .gap(px(14.))
            .overflow_hidden()
            .text_size(rems(0.85))
            .text_color(self.cx.theme().muted_foreground)
            .children(counts.into_iter().map(|(words, count)| {
                let words = words.to_lowercase();
                div().flex_none().child(format!("{count} {words}"))
            }))
    }

    fn zone(&self, id: MachineId, zone: &Rect) -> AnyElement {
        let hush = self.cx.hush();
        let machine = self.fleet.machine(id);
        let name = machine.map_or("A machine that is gone".into(), |m| m.name.clone());
        let words = match (machine, Cores::of(&self.fleet, id)) {
            (Some(machine), _) if !machine.online => Some("Out of reach".into()),
            (_, cores) => cores.map(Cores::words),
        };
        self.at(zone)
            .id((ElementId::from("zone"), id.to_string()))
            .test_support()
            .role(Role::Group)
            .aria_label(match &words {
                Some(words) => format!("{name}, {words}"),
                None => name.clone(),
            })
            .rounded(px(24.))
            .border_1()
            .border_color(hush.hairline)
            .bg(hush.card.opacity(0.46))
            .children(machine.map(|machine| {
                div()
                    .absolute()
                    .left(px(14.))
                    .top(px(-24.))
                    .child(Mascot::of_machine(&machine).size(px(56.)))
            }))
            .child(
                h_flex()
                    .h(px(40. * self.scale))
                    .pl(px(80.))
                    .pr(px(12.))
                    .gap(px(9.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(div().min_w_0().truncate().font_semibold().child(name))
                    .children(words.map(|words| {
                        div()
                            .flex_none()
                            .text_size(rems(0.8125))
                            .text_color(self.cx.theme().muted_foreground)
                            .child(words)
                    })),
            )
            .into_any_element()
    }

    fn lines(&self, ids: &[AgentId]) -> Vec<Line> {
        let at = |x: f32, y: f32| point(px(x * self.scale), px(y * self.scale));
        let text = self.cx.theme().foreground;
        let lines = ids.iter().zip(self.nodes).zip(&self.plan.cards);
        lines
            .filter_map(|((id, node), card)| {
                let agent = self.fleet.agent(*id)?;
                let from = node.parent.map_or(self.plan.you, |at| self.plan.cards[at]);
                let list = self.plan.list;
                let (from, to) = match list {
                    true => (
                        at(from.x + 12., from.bottom() + 3.),
                        at(card.x - 6., card.y + 34.),
                    ),
                    false => (
                        at(from.right() + 4., from.y + from.h / 2.),
                        at(card.x - 8., card.y + ARRIVES),
                    ),
                };
                let (_, _, status) = state(&agent);
                Some(Line {
                    from,
                    to,
                    down: list,
                    color: people::color(&agent).blend(text.opacity(0.16)),
                    kind: match status {
                        AgentStatus::Starting | AgentStatus::Working => Kind::Moving,
                        AgentStatus::Waiting | AgentStatus::Done => Kind::Solid,
                        AgentStatus::Idle => Kind::Dots,
                        AgentStatus::Failed | AgentStatus::Stopped | AgentStatus::Interrupted => {
                            Kind::Pale
                        }
                    },
                })
            })
            .collect()
    }

    /// What the user wanted. A click shows everyone again.
    fn you(&self) -> AnyElement {
        let (hush, ring) = (self.cx.hush(), self.cx.theme().ring);
        let title = self.fleet.thread(self.map.thread).map(|t| t.title.clone());
        let title = title.unwrap_or_default();
        let focused = self.map.focused.clone();
        self.at(&self.plan.you)
            .id("you-asked")
            .test_support()
            .role(Role::Button)
            .aria_label(format!("You asked: {title}. Show everyone"))
            .aria_selected(self.chosen.is_none())
            .tab_index(0)
            .flex()
            .flex_col()
            .justify_center()
            .px(px(11.))
            .rounded(px(12.))
            .border_2()
            .border_color(transparent_black())
            .focus_visible(move |this| this.border_color(ring))
            .bg(hush.paper)
            .text_color(hush.paper_ink)
            .cursor_pointer()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .text_size(rems(0.84))
                    .line_height(relative(1.3))
                    .font_semibold()
                    .child("You asked"),
            )
            .child(
                div()
                    .text_size(rems(0.8))
                    .line_height(relative(1.3))
                    .line_clamp(if self.plan.list { 1 } else { 2 })
                    .text_ellipsis()
                    .child(title),
            )
            .on_click(move |_, _, cx| focused.update(cx, |f, cx| f.select(None, cx)))
            .into_any_element()
    }

    /// Its machine, where no zone says it.
    fn elsewhere(&self, at: usize) -> Option<String> {
        let machine = self.nodes[at].machine;
        if self.nodes.iter().all(|node| node.machine == machine) {
            return None;
        }
        let mut above = at;
        while let Some(parent) = self.nodes[above].parent
            && self.nodes[parent].parent.is_some()
        {
            above = parent;
        }
        let said = !self.plan.list
            && self.nodes[above].parent.is_some()
            && self.nodes[above].machine == machine;
        let machine = self.fleet.machine(machine).filter(|_| !said)?;
        Some(machine.name.clone())
    }

    fn card(&self, at: usize, id: AgentId) -> Option<AnyElement> {
        let (theme, hush) = (self.cx.theme(), self.cx.hush());
        let agent = self.fleet.agent(id)?;
        let thread = self.fleet.thread(self.map.thread);
        let on = self.chosen == Some(id);
        let (tone, _, _) = state(&agent);
        let words = agent_strip::words(&agent, thread.as_deref());
        let surface = if on { people::color(&agent) } else { hush.card };
        let (ink, quiet) = match on {
            true => (people::ink(self.cx), people::ink(self.cx)),
            false => (theme.foreground, theme.muted_foreground),
        };
        let name = agent.persona.name.clone();
        let task = agent
            .task
            .clone()
            .or_else(|| role(&agent).map(String::from));
        let task = task.or_else(|| thread.map(|t| t.title.clone()));
        let doing = agent_strip::doing(&agent);
        let started = self.fleet.thread_agents(self.map.thread);
        let started = started.filter(|a| a.parent == Some(id)).count();
        let harness = agent.spec.harness.label();
        let model = people::model(&agent, &self.fleet);
        let model = model.map_or(harness.to_string(), |model| format!("{harness}  {model}"));
        let focused = self.map.focused.clone();
        let (ring, wash) = (theme.ring, hush.wash);
        let gleam = BoxShadow::new(px(0.), px(1.), hush.gleam).inset();
        let lifted = BoxShadow::new(px(0.), px(8.), black().opacity(0.35)).blur_radius(px(26.));
        let row = || h_flex().min_w_0().overflow_hidden().whitespace_nowrap();
        let small = || row().text_size(rems(0.7625)).line_height(relative(1.4));
        let who = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .when(started > 0, |this| this.pr(px(38.)))
                    .text_size(rems(0.9375))
                    .line_height(relative(1.25))
                    .font_semibold()
                    .child(name.clone()),
            )
            .child(
                small()
                    .text_color(quiet)
                    .child(div().truncate().child(model)),
            )
            .child(
                small()
                    .gap(px(8.))
                    .text_color(quiet)
                    .children(
                        agent
                            .spec
                            .effort
                            .map(|effort| people::effort(effort, quiet)),
                    )
                    .children(self.elsewhere(at).map(|name| div().truncate().child(name))),
            );
        let card = v_flex()
            .id(ElementId::Uuid(id.as_uuid()))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{name}, {}", words.to_lowercase()))
            .aria_selected(on)
            .track_focus(&self.map.cards[&id])
            .size_full()
            .px(px(12.))
            .py(px(9.))
            .rounded(px(13.))
            .border_2()
            .border_color(transparent_black())
            .focus_visible(move |this| this.border_color(ring))
            .bg(surface)
            .shadow(vec![if on { lifted } else { gleam }])
            .text_color(ink)
            .cursor_pointer()
            .overflow_hidden()
            .when(!on, |this| {
                let hovered = surface.blend(wash);
                this.hover(move |this| this.bg(hovered))
            })
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(10.))
                    .child(AgentAvatar::new(&agent).size(AvatarSize::Large).on(surface))
                    .child(who),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(6.))
                    .text_size(rems(0.86875))
                    .line_height(relative(1.36))
                    .line_clamp(2)
                    .children(task),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(7.))
                    .text_size(rems(0.8125))
                    .child(people::turning_sign(&agent, on.then_some(ink), self.cx))
                    .child(
                        div()
                            .flex_none()
                            .font_semibold()
                            .text_color(if on { ink } else { tone.color(self.cx) })
                            .child(words),
                    )
                    .children(
                        doing
                            .map(|doing| div().min_w_0().truncate().text_color(quiet).child(doing)),
                    ),
            )
            .on_click(move |_, _, cx| {
                focused.update(cx, |f, cx| f.select((!on).then_some(id), cx));
            })
            .when(agent.origin != AgentOrigin::Native, |this| {
                let carried = Carried::new(Who::Agent(id), &self.map.focused);
                this.on_drag(carried, Carried::lift)
            })
            .drag_over::<Carried>(move |style, _, _, _| style.border_color(ring))
            .on_drag_move(move |event: &DragMoveEvent<Carried>, _, cx| {
                if event.bounds.contains(&event.event.position) {
                    event.drag(cx).clone().over(id, cx);
                }
            })
            .on_drop(move |carried: &Carried, _, cx| carried.drop_on(id, cx))
            .context_menu(agent_strip::menu(&agent));
        Some(
            self.at(&self.plan.cards[at])
                .child(card)
                .when(started > 0, |this| {
                    this.child(self.fold(id, &name, started, ink))
                })
                .into_any_element(),
        )
    }

    fn fold(&self, id: AgentId, name: &str, started: usize, ink: Hsla) -> AnyElement {
        let folded = self.map.folded.contains(&id);
        let verb = if folded { "Show" } else { "Hide" };
        let label = format!(
            "{verb} the {} {name} started",
            fmt::plural(started, "agent")
        );
        let view = self.view.clone();
        let icon = match folded {
            true => IconName::ChevronRight,
            false => IconName::ChevronDown,
        };
        pressable((ElementId::from("fold"), id.to_string()), label, self.cx)
            .aria_expanded(!folded)
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .h(px(22.))
            .pl(px(8.))
            .pr(px(4.))
            .gap(px(1.))
            .rounded_full()
            .bg(ink.opacity(0.1))
            .text_color(ink)
            .text_size(rems(0.775))
            .font_semibold()
            .block_mouse_except_scroll()
            .child(started.to_string())
            .child(Icon::new(icon).size(px(14.)))
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |map, cx| map.fold(id, cx));
            })
            .into_any_element()
    }
}

impl Render for Map {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("map", cx);
        let view = cx.entity();
        container_query(move |size, window, cx| {
            view.update(cx, |this, cx| this.layout(size, window, cx))
        })
    }
}
