//! An agent in a few strokes: its colour, what it runs with, how it is doing, and who is
//! busy right now. The chat, the map and the side panel draw them alike.

use super::state;
use crate::{
    fleet::{Fleet, Of},
    theme::ActiveHush as _,
    ui::{AgentAvatar, agent_spec},
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, h_flex},
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentSpec, AgentStatus},
    fleet::Machine,
    harness::{Effort, HarnessKind},
    ids::{AgentId, ThreadId},
    transcript::{Item, ItemBody},
};
use std::time::Duration;

/// Faces beside the words that say who is busy.
const FACES: usize = 3;
/// What is being written now is among the latest items.
const LATEST: usize = 64;

/// The colour behind its face.
pub fn color(agent: &Agent) -> Hsla {
    let [r, g, b] = hush_avatar::background(agent.persona.avatar_seed);
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// What is written on that colour, which is a light one in every theme.
pub fn ink(cx: &App) -> Hsla {
    let (paper, ink) = (cx.hush().paper, cx.hush().paper_ink);
    if paper.l < ink.l { paper } else { ink }
}

/// Harness, model and effort. Wraps where there is little room.
pub fn spec(agent: &Of<Agent>, fleet: &Fleet, color: Hsla) -> Div {
    let model = agent.spec.model.as_ref().or(agent.model_in_use.as_ref());
    let machine = fleet.machine_of(agent.daemon);
    spec_of(&agent.spec, model, machine.as_ref(), color)
}

pub fn spec_of(
    spec: &AgentSpec,
    model: Option<&String>,
    machine: Option<&Of<Machine>>,
    color: Hsla,
) -> Div {
    let harness = Some(spec.harness.label());
    details(harness, spec, model, machine, color)
}

/// The same where its harness is said already.
pub fn tuning(spec: &AgentSpec, machine: Option<&Of<Machine>>, color: Hsla) -> Div {
    details(None, spec, spec.model.as_ref(), machine, color)
}

fn details(
    harness: Option<&'static str>,
    spec: &AgentSpec,
    model: Option<&String>,
    machine: Option<&Of<Machine>>,
    color: Hsla,
) -> Div {
    let model = model.map(|id| model_name(spec.harness, id, machine));
    h_flex()
        .min_w_0()
        .flex_wrap()
        .gap_x(px(8.))
        .text_size(rems(0.775))
        .line_height(relative(1.4))
        .text_color(color)
        .children(harness)
        .children(model.map(|model| div().min_w_0().truncate().child(model)))
        .children(spec.effort.map(|level| effort(level, color)))
}

/// The name of its model, as the harness calls it.
pub fn model(agent: &Of<Agent>, fleet: &Fleet) -> Option<String> {
    let id = agent.spec.model.as_ref().or(agent.model_in_use.as_ref())?;
    let machine = fleet.machine_of(agent.daemon);
    Some(model_name(agent.spec.harness, id, machine.as_ref()))
}

fn model_name(harness: HarnessKind, id: &str, machine: Option<&Of<Machine>>) -> String {
    let status = machine.and_then(|m| m.harnesses.iter().find(|h| h.kind == harness));
    let known = status.and_then(|h| h.models.iter().find(|m| m.id == id));
    known.map_or_else(|| id.to_string(), |m| m.label.clone())
}

pub fn effort(level: Effort, color: Hsla) -> Div {
    let words = agent_spec::effort(level).to_lowercase();
    h_flex()
        .flex_none()
        .gap(px(5.))
        .child(bars(level, color))
        .child(format!("{words} effort"))
}

fn bars(effort: Effort, color: Hsla) -> Div {
    let level = match effort {
        Effort::None | Effort::Minimal | Effort::Low => 1,
        Effort::Medium => 2,
        Effort::High | Effort::XHigh | Effort::Max => 3,
    };
    h_flex()
        .items_end()
        .gap(px(1.5))
        .children([5., 8., 11.].into_iter().enumerate().map(|(at, high)| {
            let color = if at < level {
                color
            } else {
                color.opacity(0.28)
            };
            div().w(px(3.)).h(px(high)).rounded(px(1.)).bg(color)
        }))
}

fn is_turning(agent: &Of<Agent>) -> bool {
    matches!(state(agent).2, AgentStatus::Starting | AgentStatus::Working)
}

/// How an agent is doing, as a sign that stands still.
pub fn sign(agent: &Of<Agent>, ink: Option<Hsla>, cx: &App) -> Icon {
    let (tone, _, status) = state(agent);
    let icon = match status {
        AgentStatus::Starting | AgentStatus::Working => IconName::LoaderCircle,
        AgentStatus::Waiting => IconName::Bell,
        AgentStatus::Done => IconName::Check,
        AgentStatus::Failed | AgentStatus::Interrupted => IconName::CircleX,
        AgentStatus::Stopped => IconName::CircleStop,
        AgentStatus::Idle => IconName::Circle,
    };
    let color = ink.unwrap_or(match is_turning(agent) {
        true => cx.theme().primary,
        false => tone.color(cx),
    });
    Icon::new(icon).size(px(16.)).flex_none().text_color(color)
}

/// The same, turning while the agent works. Not for a view that is costly to draw.
pub fn turning_sign(agent: &Of<Agent>, ink: Option<Hsla>, cx: &App) -> AnyElement {
    let icon = sign(agent, ink, cx);
    if !is_turning(agent) {
        return icon.into_any_element();
    }
    // In few steps: each one redraws the view around it.
    let turn = Animation::new(Duration::from_millis(1200))
        .repeat_synced()
        .with_steps(10);
    let id = (ElementId::from("turning"), agent.id.to_string());
    icon.with_animation(ElementId::from(id), turn, |icon, t| {
        icon.transform(Transformation::rotate(percentage(t)))
    })
    .into_any_element()
}

/// Three dots that bob while someone writes.
pub fn dots(id: impl Into<ElementId>, color: Hsla) -> AnyElement {
    let bob = Animation::new(Duration::from_millis(1800))
        .repeat_synced()
        .with_max_fps(12.);
    h_flex()
        .flex_none()
        .h(px(10.))
        .gap(px(3.))
        .with_animation(id, bob, move |row, t| {
            row.children((0..3).map(|at| {
                let wave = ((t - at as f32 * 0.1) * std::f32::consts::TAU).sin();
                div()
                    .mt(px(-2. * wave))
                    .size(px(5.))
                    .rounded_full()
                    .bg(color.opacity(0.75 + 0.25 * wave))
            }))
        })
        .into_any_element()
}

/// Who is busy, in words: "Mira is typing", "Mira and Theo are working".
pub struct Busy<'a> {
    agents: Vec<Of<'a, Agent>>,
    words: String,
}

impl<'a> Busy<'a> {
    pub fn of(fleet: &'a Fleet, thread: ThreadId, ids: &[AgentId]) -> Option<Self> {
        let agents: Vec<_> = ids
            .iter()
            .filter_map(|id| fleet.agent(*id))
            .filter(|agent| {
                let works = matches!(agent.status, AgentStatus::Starting | AgentStatus::Working);
                agent.thread == thread && agent.online && works
            })
            .collect();
        let items = fleet.transcript(thread).map_or(&[][..], |t| &t.items[..]);
        let words = match &agents[..] {
            [] => return None,
            [one] => format!("is {}", doing(items, one.id)),
            _ => "are working".into(),
        };
        Some(Self { agents, words })
    }

    fn names(&self) -> String {
        let name = |agent: &Of<'a, Agent>| agent.it.persona.name.clone();
        match &self.agents[..] {
            [] => String::new(),
            [one] => name(one),
            [first, second] => format!("{} and {}", name(first), name(second)),
            [first, second, rest @ ..] => {
                format!("{}, {} and {} more", name(first), name(second), rest.len())
            }
        }
    }

    pub fn line(&self, cx: &App) -> AnyElement {
        let quiet = cx.theme().muted_foreground;
        let names = self.names();
        let label = format!("{names} {}", self.words);
        let activity = match &self.agents[..] {
            [one] => one.it.activity.clone(),
            _ => None,
        };
        let status = h_flex()
            .min_w_0()
            .flex_wrap()
            .gap_x_1()
            .child(
                div()
                    .id("busy-names")
                    .test_support()
                    .min_w_0()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .child(names),
            )
            .child(
                h_flex()
                    .id("busy-words")
                    .test_support()
                    .min_w_0()
                    .gap(px(9.))
                    .child(div().min_w_0().child(self.words.clone()))
                    .child(dots("dots", quiet)),
            );
        h_flex()
            .id("typing")
            .test_support()
            .role(Role::Status)
            .aria_label(label)
            .w_full()
            .flex_wrap()
            .gap_x(px(9.))
            .gap_y_1()
            .text_size(rems(0.8625))
            .line_height(relative(1.3))
            .text_color(quiet)
            .child(
                h_flex().flex_none().gap_1().children(
                    self.agents
                        .iter()
                        .take(FACES)
                        .map(|a| AgentAvatar::from_seed(a.persona.avatar_seed)),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .flex_basis(rems(8.))
                    .min_w_0()
                    .gap(px(9.))
                    .child(status)
                    .children(activity.map(|activity| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.hush().faint)
                            .child(activity)
                    })),
            )
            .into_any_element()
    }
}

/// What an agent does with the item it is at.
pub fn doing(items: &[Item], agent: AgentId) -> &'static str {
    let mut latest = items.iter().rev().take(LATEST);
    let last = latest.find(|item| item.agent == agent && item.streaming);
    match last.map(|item| &item.body) {
        Some(ItemBody::Text { .. }) => "typing",
        Some(ItemBody::Reasoning { .. }) => "thinking",
        _ => "working",
    }
}
