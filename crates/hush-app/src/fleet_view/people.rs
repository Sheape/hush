//! The agents that use a machine: what each takes, and the way to its thread.

use super::marks::Mark;
use crate::{
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    thread::open_agent,
    ui::{AgentAvatar, AvatarSize, ForFingers as _, fmt},
};
use gpui_kit::{
    component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::{
    fleet::MachineSample,
    ids::{AgentId, MachineId},
};

/// Widths of the columns with numbers.
const COLUMNS: [f32; 3] = [66., 60., 34.];

fn numbers(cells: [SharedString; 3]) -> impl IntoElement {
    h_flex().flex_none().gap_2().children(
        COLUMNS
            .into_iter()
            .zip(cells)
            .map(|(width, text)| h_flex().w(px(width)).justify_end().child(text)),
    )
}

/// `7.4 cores`: the same unit as the grid above.
pub fn cores(percent: f32) -> String {
    if percent < 5. {
        "idle".into()
    } else {
        format!("{:.1} cores", percent / 100.)
    }
}

pub fn list(
    machine: MachineId,
    agents: &[AgentId],
    sample: Option<&MachineSample>,
    cx: &App,
) -> impl IntoElement + use<> {
    let fleet = cx.fleet();
    let (faint, quiet) = (cx.hush().faint, cx.theme().muted_foreground);
    let (hover, ring) = (cx.theme().muted, cx.theme().ring);
    let rows: Vec<_> = agents
        .iter()
        .filter_map(|id| {
            let agent = fleet.agent(*id)?;
            let load = sample.and_then(|s| s.agents.iter().find(|a| a.agent == *id));
            let held = fleet
                .leases()
                .find(|l| l.agent == *id && l.machine == machine);
            let thread = fleet.thread(agent.thread).map(|t| t.title.clone());
            let detail = match held {
                Some(lease) => format!("on {}, {}", lease.cores, thread.unwrap_or_default()),
                None => thread.unwrap_or_default(),
            };
            let name = agent.persona.name.clone();
            let cells = match load {
                Some(load) => [
                    cores(load.cpu_percent).into(),
                    fmt::bytes(load.memory_bytes).into(),
                    load.processes.to_string().into(),
                ],
                None => ["idle".into(), "".into(), "".into()],
            };
            let id = *id;
            Some(
                h_flex()
                    .id(("fleet-agent", id.as_uuid().as_u128() as u64))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("Open the thread of {name}"))
                    .tab_index(0)
                    .h(px(30.))
                    .for_fingers(cx)
                    .mx(px(-6.))
                    .px(px(5.))
                    .gap_2()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .hover(|this| this.bg(hover))
                    .focus_visible(|this| this.border_color(ring))
                    .child(Mark::of(id, cx).swatch())
                    .child(AgentAvatar::new(&agent).size(AvatarSize::Small))
                    .child(div().flex_none().max_w(px(140.)).truncate().child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(faint)
                            .child(detail),
                    )
                    .child(div().text_xs().text_color(quiet).child(numbers(cells)))
                    .on_click(move |_, _, cx| open_agent(id, cx)),
            )
        })
        .collect();
    v_flex()
        .child(
            h_flex()
                .h(px(24.))
                .justify_between()
                .text_xs()
                .text_color(faint)
                .child(div().font_medium().child("Agents"))
                .child(numbers(["CPU".into(), "Memory".into(), "Proc.".into()])),
        )
        .children(rows)
}
