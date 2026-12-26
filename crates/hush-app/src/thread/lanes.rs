//! Lanes side by side, so that their answers can be compared. As many as fit; the
//! faces of the others stand at the right end and bring them into view.

use super::{
    Focused, family, header, strip,
    transcript::{Elsewhere, GoTo, Transcript},
};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    shell::cached,
    theme::ActiveHush as _,
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::ids::{AgentId, ItemId, ThreadId};
use std::{collections::HashMap, ops::Range};

/// Below this, code and commands are hard to follow.
const COLUMN: f32 = 330.;
/// Subagents named beside their lane. The side panel has all of them.
const FACES: usize = 4;

pub struct Lanes {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// By the agent they show: a lane, or a subagent the user looks at.
    transcripts: HashMap<AgentId, (Entity<Transcript>, [Subscription; 2])>,
    /// The leftmost lane in view.
    first: usize,
    /// How many fit, from the last frame.
    columns: usize,
    _subscriptions: [Subscription; 2],
}

/// One lane and everyone it started.
struct Lane {
    agents: Vec<AgentId>,
}

impl Lane {
    fn agent(&self) -> AgentId {
        self.agents[0]
    }
    /// Whom its column shows.
    fn shown(&self, focused: Option<AgentId>) -> AgentId {
        focused
            .filter(|agent| self.agents.contains(agent))
            .unwrap_or(self.agent())
    }
}

/// The lanes in view: `first` moves only as far as it must.
fn window_of(first: usize, columns: usize, lanes: usize) -> Range<usize> {
    let columns = columns.clamp(1, lanes.max(1));
    let first = first.min(lanes.saturating_sub(columns));
    first..(first + columns).min(lanes)
}

impl Lanes {
    pub fn new(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            transcripts: HashMap::new(),
            first: 0,
            columns: 1,
            _subscriptions: [
                fleet::repaint_on([Topic::Threads, Topic::Agents, Topic::Status], cx),
                cx.observe(&focused, |this, _, cx| {
                    this.bring_into_view(cx);
                    cx.notify();
                }),
            ],
            focused,
        }
    }

    fn lanes(&self, cx: &App) -> Vec<Lane> {
        let mut lanes: Vec<Lane> = Vec::new();
        for (agent, depth) in family(&cx.fleet(), self.thread) {
            match lanes.last_mut() {
                Some(lane) if depth > 0 => lane.agents.push(agent),
                _ => lanes.push(Lane {
                    agents: vec![agent],
                }),
            }
        }
        lanes
    }

    fn bring_into_view(&mut self, cx: &App) {
        let Some(agent) = self.focused.read(cx).agent else {
            return;
        };
        let lanes = self.lanes(cx);
        let at = lanes.iter().position(|lane| lane.agents.contains(&agent));
        if let Some(at) = at {
            let shown = window_of(self.first, self.columns, lanes.len());
            if at < shown.start {
                self.first = at;
            } else if at >= shown.end {
                self.first = at + 1 - shown.len();
            }
        }
    }

    /// Those in view, the one with the focus first.
    pub fn transcripts(&self, cx: &App) -> Vec<Entity<Transcript>> {
        let focused = self.focused.read(cx).agent;
        let lanes = self.lanes(cx);
        let shown = window_of(self.first, self.columns, lanes.len());
        let mut lanes: Vec<&Lane> = lanes[shown].iter().collect();
        lanes.sort_by_key(|lane| !focused.is_some_and(|agent| lane.agents.contains(&agent)));
        lanes
            .iter()
            .filter_map(|lane| self.transcripts.get(&lane.shown(focused)))
            .map(|(transcript, _)| transcript.clone())
            .collect()
    }

    /// Any lane can look: it says whose item it is once that is loaded. One in view loads
    /// older pages, and before the first drawing none is.
    pub fn look_for(&mut self, item: ItemId, cx: &mut Context<Self>) {
        let first = self.lanes(cx).first().map(Lane::agent);
        let in_view = self.transcripts(cx).into_iter().next();
        let Some(transcript) = in_view.or_else(|| Some(self.transcript(first?, cx))) else {
            return;
        };
        transcript.update(cx, |transcript, cx| transcript.look_for(item, cx));
    }

    fn transcript(&mut self, agent: AgentId, cx: &mut Context<Self>) -> Entity<Transcript> {
        let thread = self.thread;
        let (transcript, _) = self.transcripts.entry(agent).or_insert_with(|| {
            let transcript = cx.new(|cx| Transcript::lane(thread, agent, cx));
            let go = cx.subscribe(&transcript, |this, _, GoTo(agent), cx| {
                let agent = Some(*agent);
                this.focused
                    .update(cx, |focused, cx| focused.select(agent, cx));
            });
            let found = cx.subscribe(&transcript, |this, _, found: &Elsewhere, cx| {
                let agent = Some(found.agent);
                this.focused
                    .update(cx, |focused, cx| focused.select(agent, cx));
                let transcript = this.transcript(found.agent, cx);
                transcript.update(cx, |t, cx| t.look_for(found.item, cx));
            });
            (transcript, [go, found])
        });
        transcript.clone()
    }

    fn layout(&mut self, width: Pixels, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let lanes = self.lanes(cx);
        let columns = (f32::from(width) / COLUMN) as usize;
        if columns != self.columns {
            self.columns = columns;
            self.bring_into_view(cx);
        }
        let shown = window_of(self.first, columns, lanes.len());
        self.first = shown.start;
        let focused = self.focused.read(cx).agent;
        let hidden = || {
            let hidden = lanes.iter().enumerate();
            hidden.filter(|(at, _)| !shown.contains(at))
        };
        let line = cx.theme().sidebar_border;
        let mut row = h_flex().size_full().items_stretch();
        for at in shown.clone() {
            let transcript = self.transcript(lanes[at].shown(focused), cx);
            let others: Vec<AgentId> = if at + 1 == shown.end {
                hidden().map(|(_, lane)| lane.agent()).collect()
            } else {
                Vec::new()
            };
            row = row.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(at > shown.start, |this| {
                        this.border_l_1().border_color(line)
                    })
                    .child(self.caption(&lanes[at], focused, &others, cx))
                    .child(div().flex_1().min_h_0().child(cached(transcript, window))),
            );
        }
        row.into_any_element()
    }

    /// Who the column below shows, where it works, and at the right end the way to the
    /// lanes that do not fit.
    fn caption(
        &self,
        lane: &Lane,
        focused: Option<AgentId>,
        others: &[AgentId],
        cx: &App,
    ) -> AnyElement {
        let fleet = cx.fleet();
        let shown = lane.shown(focused);
        let below = shown != lane.agent();
        let Some(agent) = fleet.agent(shown) else {
            return div().h(px(strip::HEIGHT)).into_any_element();
        };
        let subagents = lane.agents[1..].iter().filter(|id| **id != shown);
        let faces = |ids: &mut dyn Iterator<Item = &AgentId>| {
            ids.filter_map(|id| fleet.agent(*id))
                .map(|agent| strip::face(&agent, &self.focused, cx))
                .collect::<Vec<_>>()
        };
        h_flex()
            .flex_none()
            .h(px(strip::HEIGHT))
            .px_2()
            .gap_1()
            .overflow_hidden()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .when(below, |this| {
                this.children(faces(&mut lane.agents[..1].iter())).child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(14.))
                        .flex_none()
                        .text_color(cx.hush().faint),
                )
            })
            .child(strip::member(&agent, None, &self.focused, cx))
            .children(faces(&mut subagents.take(FACES)))
            .child(
                h_flex().flex_1().min_w_0().justify_end().children(
                    agent
                        .checkout
                        .as_ref()
                        .filter(|_| others.is_empty())
                        .map(|checkout| header::place(checkout, &agent.cwd)),
                ),
            )
            .when(focused == Some(shown), |this| {
                this.child(div().flex_none().child(strip::edit(shown, cx)))
            })
            .when(!others.is_empty(), |this| {
                this.child(
                    h_flex()
                        .id("other-lanes")
                        .test_support()
                        .flex_none()
                        .gap(px(2.))
                        .pl_2()
                        .border_l_1()
                        .border_color(cx.hush().hairline)
                        .child(
                            div()
                                .mr_1()
                                .text_xs()
                                .text_color(cx.hush().faint)
                                .child(format!("+{}", others.len())),
                        )
                        .children(faces(&mut others.iter())),
                )
            })
            .into_any_element()
    }
}

impl Render for Lanes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::probe::rendered("lanes", cx);
        let view = cx.entity();
        container_query(move |size, window, cx| {
            view.update(cx, |this, cx| this.layout(size.width, window, cx))
        })
    }
}
