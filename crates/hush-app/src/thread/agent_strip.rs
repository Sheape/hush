//! The faces of a thread: who takes part, how they are doing, and who the user looks
//! at and talks to.

use super::{EditAgent, Focused, ShowEveryone, forms, is_active, role, state};
use crate::{
    fleet::{self, Fleet, FleetExt as _, Of, Topic},
    probe,
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize, Chip, ForFingers as _, menu_item},
};
use gpui_kit::{
    assets::IconName,
    base::ObservedElement,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, PopupMenu},
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::{Agent, AgentOrigin, AgentStatus},
    ids::{AgentId, ThreadId},
    orchestration::Orchestration,
    project::Thread,
};
use hush_protocol::Request;
use std::collections::HashSet;

pub const HEIGHT: f32 = 52.;

/// Faces shown behind an agent before the rest becomes a number.
const CHILDREN: usize = 6;

pub struct Strip {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// Agents whose subagents are all shown.
    unfolded: HashSet<AgentId>,
    _subscriptions: [Subscription; 2],
}

impl Strip {
    pub fn new(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            unfolded: HashSet::new(),
            _subscriptions: [
                fleet::repaint_on([Topic::Threads, Topic::Agents, Topic::Status], cx),
                cx.observe(&focused, |_, _, cx| cx.notify()),
            ],
            focused,
        }
    }

    fn everyone(&self, cx: &App) -> AnyElement {
        let on = self.focused.read(cx).agent.is_none();
        let focused = self.focused.clone();
        pill("everyone", on, cx)
            .px_3()
            .aria_label("Show everyone")
            .text_color(if on {
                cx.theme().foreground
            } else {
                cx.theme().muted_foreground
            })
            .child(Icon::new(IconName::Users).size(px(15.)))
            .child("Everyone")
            .tooltip(|window, cx| {
                Tooltip::new("Show what all of them say")
                    .action(&ShowEveryone, None)
                    .build(window, cx)
            })
            .on_click(move |_, _, cx| focused.update(cx, |f, cx| f.select(None, cx)))
            .into_any_element()
    }

    /// Everyone started by `parent`, directly or not.
    fn children(
        &self,
        fleet: &Fleet,
        family: &[(AgentId, usize)],
        parent: AgentId,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let selected = self.focused.read(cx).agent;
        let below = family.iter().skip_while(|(id, _)| *id != parent).skip(1);
        let mut children: Vec<_> = below
            .take_while(|(_, depth)| *depth > 0)
            .filter_map(|(id, _)| fleet.agent(*id))
            .collect();
        let all = children.len();
        if all > CHILDREN && !self.unfolded.contains(&parent) {
            // Those that have finished make room first. The rest keep their places.
            let mut spare = all - (CHILDREN - 1);
            for active in [false, true] {
                children.retain(|agent| {
                    let goes =
                        spare > 0 && is_active(agent) == active && selected != Some(agent.id);
                    spare -= usize::from(goes);
                    !goes
                });
            }
        }
        let hidden = all - children.len();
        let mut faces: Vec<AnyElement> = children
            .iter()
            .map(|agent| match selected == Some(agent.id) {
                true => member(agent, None, &self.focused, cx),
                false => face(agent, &self.focused, cx),
            })
            .collect();
        if all > CHILDREN {
            let (label, tooltip) = match hidden {
                0 => ("Fewer".to_string(), "Show only some of them"),
                n => (format!("+{n}"), "Show all of them"),
            };
            let view = view.clone();
            faces.push(
                Button::new(SharedString::from(format!("more-{parent}")))
                    .ghost()
                    .xsmall()
                    .for_fingers(cx)
                    .label(label)
                    .tooltip(tooltip)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if !this.unfolded.remove(&parent) {
                                this.unfolded.insert(parent);
                            }
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            );
        }
        faces
    }
}

/// A rounded, selectable place for a face and words.
fn pill(id: impl Into<ElementId>, on: bool, cx: &App) -> ObservedElement<Stateful<Div>> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_selected(on)
        .tab_index(0)
        .flex_none()
        .h(px(40.))
        .for_fingers(cx)
        .gap_2()
        .rounded_full()
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .when(on, |this| this.bg(theme.list_active))
        .when(!on, |this| this.hover(|this| this.bg(theme.list_hover)))
        .focus_visible(|this| this.border_color(theme.ring))
}

/// What a mode calls the state of an agent that has not started yet.
pub fn words(agent: &Of<Agent>, thread: Option<&Thread>) -> &'static str {
    let (_, words, _) = state(agent);
    let Some(thread) = thread.filter(|_| agent.status == AgentStatus::Idle) else {
        return words;
    };
    match (&thread.orchestration, &thread.run) {
        (Orchestration::Pipeline { stages }, Some(run)) => {
            let now = stages.get(usize::from(run.stage) + 1);
            if now.is_some_and(|next| next.name == agent.role) {
                "Next"
            } else {
                "Later"
            }
        }
        _ => words,
    }
}

/// What it is at, or why it does not go on.
pub fn doing(agent: &Of<Agent>) -> Option<String> {
    let activity = agent.activity.as_ref().filter(|_| is_active(agent));
    agent.problem.as_ref().or(activity).cloned()
}

/// An agent by face, name and state. A click shows only what concerns it; another
/// click, everyone.
pub fn member(
    agent: &Of<Agent>,
    thread: Option<&Thread>,
    focused: &Entity<Focused>,
    cx: &App,
) -> AnyElement {
    let id = agent.id;
    let on = focused.read(cx).agent == Some(id);
    let (tone, _, ring) = state(agent);
    let words = words(agent, thread);
    let surface = if on {
        cx.theme().background.blend(cx.theme().list_active)
    } else {
        cx.theme().background
    };
    let to = focused.clone();
    pill(ElementId::Uuid(id.as_uuid()), on, cx)
        .aria_label(format!("{}, {words}", agent.persona.name))
        .pl_1()
        .pr_3()
        .child(AgentAvatar::new(agent).ring(ring).on(surface))
        .child(
            v_flex()
                .max_w(px(190.))
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_medium()
                        .line_height(px(17.))
                        .child(agent.persona.name.clone()),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_1()
                        .text_xs()
                        .line_height(px(14.))
                        .children(role(agent).map(|role| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{role} ·"))
                        }))
                        .child(div().flex_none().text_color(tone.color(cx)).child(words)),
                ),
        )
        .on_click(move |_, _, cx| {
            to.update(cx, |focused, cx| focused.select((!on).then_some(id), cx))
        })
        .context_menu(menu(agent))
        .into_any_element()
}

/// Changes who the chosen agent is. Stands apart from the faces, so that they stay
/// where they are when it appears.
pub fn edit(agent: AgentId, cx: &App) -> Button {
    Button::new("edit-agent")
        .ghost()
        .small()
        .for_fingers(cx)
        .icon(IconName::Pencil)
        .accessibility_label("Rename or change the face")
        .tooltip_with_action("Rename or change the face", &EditAgent, None)
        .on_click(move |_, window, cx| forms::persona(agent, window, cx))
}

/// A subagent, or a lane that does not fit: a small face, named on hover here and by
/// the tree in the side panel.
pub fn face(agent: &Of<Agent>, focused: &Entity<Focused>, cx: &App) -> AnyElement {
    let id = agent.id;
    let (_, words, ring) = state(agent);
    let title = format!("{}, {}", agent.persona.name, words.to_lowercase());
    let task = agent.task.clone().unwrap_or_else(|| agent.role.clone());
    let focused = focused.clone();
    div()
        .id(ElementId::Uuid(id.as_uuid()))
        .test_support()
        .role(Role::Button)
        .aria_label(title.clone())
        .tab_index(0)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .for_fingers(cx)
        .p(px(2.))
        .rounded_full()
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .hover(|this| this.bg(cx.theme().list_hover))
        .focus_visible(|this| this.border_color(cx.theme().ring))
        .child(AgentAvatar::new(agent).size(AvatarSize::Small).ring(ring))
        .tooltip(move |window, cx| Tooltip::new(format!("{title}: {task}")).build(window, cx))
        .on_click(move |_, _, cx| focused.update(cx, |f, cx| f.select(Some(id), cx)))
        .context_menu(menu(agent))
        .into_any_element()
}

pub fn menu(
    agent: &Of<Agent>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let (id, daemon) = (agent.id, agent.daemon);
    // hush cannot stop what runs inside another agent's harness.
    let can_stop = is_active(agent) && agent.origin != AgentOrigin::Native;
    move |menu, _, cx| {
        menu.item(
            menu_item("Rename or change the face", cx)
                .icon(IconName::Pencil)
                .on_click(move |_, window, cx| forms::persona(id, window, cx)),
        )
        .item(
            menu_item("Interrupt", cx)
                .icon(IconName::CircleStop)
                .disabled(!can_stop)
                .on_click(move |_, _, cx| cx.send(daemon, Request::Interrupt { agent: id })),
        )
    }
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("strip", cx);
        let view = cx.weak_entity();
        let cx: &App = cx;
        let fleet = cx.fleet();
        let thread = fleet.thread(self.thread);
        let family = super::family(&fleet, self.thread);
        let divider = || {
            let line = div().flex_none().w(px(1.)).h(px(20.)).mx_1();
            line.bg(cx.hush().hairline).into_any_element()
        };
        let sign = |icon: IconName| {
            let sign = Icon::new(icon).size(px(14.)).flex_none();
            sign.text_color(cx.hush().faint).into_any_element()
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        if family.len() > 1 {
            parts.extend([self.everyone(cx), divider()]);
        }
        let mode = thread.map(|t| &t.it.orchestration);
        let mut members = 0;
        for (id, depth) in &family {
            let Some(agent) = fleet.agent(*id).filter(|_| *depth == 0) else {
                continue;
            };
            if members > 0 {
                match mode {
                    Some(Orchestration::Pipeline { .. }) => {
                        parts.push(sign(IconName::ChevronRight));
                    }
                    Some(Orchestration::ReviewLoop { .. }) => {
                        parts.push(sign(IconName::ArrowLeftRight));
                    }
                    _ => {}
                }
            }
            members += 1;
            parts.push(member(&agent, thread.map(|t| t.it), &self.focused, cx));
            let children = self.children(&fleet, &family, *id, &view, cx);
            if !children.is_empty() {
                let children = h_flex().flex_none().gap(px(2.)).children(children);
                parts.push(children.into_any_element());
            }
        }
        if let Some(thread) = thread
            && let Orchestration::ReviewLoop { max_rounds, .. } = &thread.orchestration
            && let Some(run) = &thread.run
        {
            let round = Chip::new(format!("Round {} of {max_rounds}", run.round));
            parts.push(round.icon(IconName::Repeat).into_any_element());
        }
        let chosen = self.focused.read(cx).agent;
        if let ([(only, _)], None) = (&family[..], chosen) {
            parts.push(edit(*only, cx).into_any_element());
        }
        h_flex()
            .size_full()
            .pr_3()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .child(
                h_flex()
                    .id("agents")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_3()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(parts),
            )
            .children(chosen.map(|agent| div().flex_none().child(edit(agent, cx))))
    }
}
