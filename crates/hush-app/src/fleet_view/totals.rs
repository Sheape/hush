//! The top of the page: how much there is, how much of it is in use, and every core of
//! every machine at a glance.

use super::{FleetView, charts, marks::Mark};
use crate::{
    fleet::{Fleet, FleetExt as _, Of},
    theme::ActiveHush as _,
    ui::{ForFingers as _, fmt, hairline, margin},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, button::Button, h_flex, tooltip::Tooltip, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    fleet::{Machine, MachineStatus},
    ids::MachineId,
};

/// Fewer machines than this fit on the page, so the overview would only repeat them.
const OVERVIEW_FROM: usize = 4;
/// A core with less load than this has room for more.
const IDLE_BELOW: f32 = 50.;

/// Every core is in exactly one of `claimed`, `used`, `free` and `unreached`.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Totals {
    pub machines: usize,
    pub online: usize,
    pub cores: usize,
    pub claimed: usize,
    /// Not claimed, but busy.
    pub used: usize,
    /// Neither claimed nor busy, as far as is known.
    pub free: usize,
    /// Of machines that are not online.
    pub unreached: usize,
    /// How busy the cores with a reading are, in percent.
    pub load: f32,
    pub memory: u64,
    pub memory_used: u64,
    /// Of machines that are not online.
    pub memory_unreached: u64,
}

pub fn is_online(machine: &Of<Machine>) -> bool {
    machine.online && machine.status == MachineStatus::Online
}

impl Totals {
    pub fn of(fleet: &Fleet) -> Self {
        let mut sum = Self::default();
        let (mut work, mut measured) = (0., 0);
        for machine in fleet.machines() {
            let online = is_online(&machine);
            sum.machines += 1;
            sum.online += usize::from(online);
            let Some(info) = &machine.info else { continue };
            sum.cores += info.cores.len();
            sum.memory += info.memory_bytes;
            if !online {
                sum.unreached += info.cores.len();
                sum.memory_unreached += info.memory_bytes;
                continue;
            }
            let sample = fleet.samples(machine.id).and_then(|s| s.back());
            if let Some(sample) = sample {
                sum.memory_used += sample.memory_used.min(info.memory_bytes);
                work += sample.cpu_percent * info.cores.len() as f32;
                measured += info.cores.len();
            }
            let load = sample
                .map(|s| &s.cores)
                .filter(|c| c.len() == info.cores.len());
            let leases = || fleet.leases().filter(|l| l.machine == machine.id);
            for (at, core) in info.cores.iter().enumerate() {
                if leases().any(|l| l.cores.contains(core.index)) {
                    sum.claimed += 1;
                } else if load.is_some_and(|load| load[at] >= IDLE_BELOW) {
                    sum.used += 1;
                } else {
                    sum.free += 1;
                }
            }
        }
        sum.load = work / measured.max(1) as f32;
        sum
    }

    fn cores_line(&self) -> String {
        let mut parts = vec![format!("{} claimed", self.claimed)];
        if self.used > 0 {
            parts.push(format!("{} used by others", self.used));
        }
        parts.push(format!("{} free", self.free));
        if self.unreached > 0 {
            parts.push(format!("{} out of reach", self.unreached));
        }
        parts.join(", ")
    }

    fn memory_line(&self) -> String {
        let free = self.memory - self.memory_used - self.memory_unreached;
        let mut line = format!(
            "{} used, {} free",
            whole_bytes(self.memory_used),
            whole_bytes(free)
        );
        if self.memory_unreached > 0 {
            line += &format!(", {} out of reach", whole_bytes(self.memory_unreached));
        }
        line
    }
}

pub fn header(
    view: &FleetView,
    window: &Window,
    cx: &mut Context<FleetView>,
) -> impl IntoElement + use<> {
    let room = window.viewport_size();
    let narrow = room.width < px(900.);
    let overview_fits = room.height >= px(640.);
    let totals = Totals::of(&cx.fleet());
    let quiet = cx.theme().muted_foreground;
    let stat = |id: &'static str, number: String, unit: String, line: String| {
        v_flex()
            .id(id)
            .test_support()
            .flex_none()
            // The parts of the sum take a second line where there is little room.
            .when(narrow, |this| this.max_w(px(172.)))
            .gap(px(2.))
            .child(
                h_flex()
                    // Line heights that put both on one baseline.
                    .items_end()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .line_height(px(26.))
                            .font_semibold()
                            .child(number),
                    )
                    .child(
                        div()
                            .line_height(px(20.))
                            .when(narrow, |this| this.text_xs())
                            .text_color(quiet)
                            .child(unit),
                    ),
            )
            .child(div().text_xs().text_color(quiet).child(line))
    };
    let reached = totals.memory - totals.memory_unreached;
    let memory_share = totals.memory_used as f32 / reached.max(1) as f32 * 100.;
    let cores = if totals.cores == 1 { "core" } else { "cores" };
    let machines = if totals.online == totals.machines {
        "all online".to_string()
    } else {
        format!("{} online", totals.online)
    };
    v_flex()
        .flex_none()
        .w_full()
        .child(
            h_flex()
                .px(margin(cx))
                .pt_5()
                .pb_4()
                .map(|this| {
                    if narrow {
                        this.gap_x_3()
                    } else {
                        this.gap_x_10()
                    }
                })
                .gap_y_3()
                .flex_wrap()
                .items_start()
                .child(
                    stat(
                        "total-cores",
                        totals.cores.to_string(),
                        format!("{cores}, {} busy", fmt::percent(totals.load)),
                        totals.cores_line(),
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new(
                            "Free cores are not claimed and less than half busy. Used by others \
                             means busy without a claim.",
                        )
                        .build(window, cx)
                    }),
                )
                .child(stat(
                    "total-memory",
                    whole_bytes(totals.memory),
                    match narrow {
                        true => "memory".into(),
                        false => format!("memory, {} used", fmt::percent(memory_share)),
                    },
                    totals.memory_line(),
                ))
                .child(stat(
                    "total-machines",
                    totals.machines.to_string(),
                    if totals.machines == 1 {
                        "machine"
                    } else {
                        "machines"
                    }
                    .into(),
                    machines,
                ))
                .child(
                    Button::new("add-machine")
                        .ml_auto()
                        .for_fingers(cx)
                        .outline()
                        .icon(IconName::Plus)
                        .map(|this| match narrow {
                            true => this
                                .accessibility_label("Add machine")
                                .tooltip("Add machine"),
                            false => this.label("Add machine"),
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                ),
        )
        .children((view.entries.len() >= OVERVIEW_FROM && overview_fits).then(|| overview(cx)))
        .child(hairline(cx))
}

/// `64 GB` rather than `64.0 GB`.
pub fn whole_bytes(n: u64) -> String {
    fmt::bytes(n).replace(".0 ", " ")
}

/// A block per machine, as wide as it has cores. Click one to go to it.
fn overview(cx: &mut Context<FleetView>) -> impl IntoElement + use<> {
    let fleet = cx.fleet();
    let blocks: Vec<_> = fleet
        .machines()
        .into_iter()
        .map(|machine| {
            let online = is_online(&machine);
            let sample = fleet.samples(machine.id).and_then(|s| s.back());
            let sample = sample.filter(|_| online);
            let leases: Vec<_> = fleet.leases().filter(|l| l.machine == machine.id).collect();
            let cores = machine.info.iter().flat_map(|info| &info.cores);
            let columns: Vec<_> = cores
                .enumerate()
                .map(|(at, core)| {
                    let load = sample.and_then(|s| s.cores.get(at)).copied();
                    let holder = leases.iter().find(|l| l.cores.contains(core.index));
                    let mark = holder.map(|l| Mark::of(l.agent, cx).color);
                    (load.unwrap_or_default(), mark)
                })
                .collect();
            let connecting = machine.online && machine.status == MachineStatus::Connecting;
            (
                machine.id,
                machine.name.clone(),
                online || connecting,
                columns,
            )
        })
        .collect();
    drop(fleet);
    h_flex()
        .w_full()
        .px(px(20.))
        .pb_3()
        .gap(px(4.))
        .flex_wrap()
        .children(
            blocks
                .into_iter()
                .map(|(id, name, reached, columns)| block(id, name.into(), reached, columns, cx)),
        )
}

fn block(
    id: MachineId,
    name: SharedString,
    reached: bool,
    cores: Vec<(f32, Option<Hsla>)>,
    cx: &mut Context<FleetView>,
) -> impl IntoElement + use<> {
    let (hover, ring) = (cx.theme().muted, cx.theme().ring);
    // The square root keeps a small machine visible beside one with 192 cores.
    let grow = (cores.len().max(1) as f32).sqrt();
    let text = if reached {
        cx.theme().muted_foreground
    } else {
        cx.hush().faint
    };
    let label = format!("Go to {name}");
    v_flex()
        .id(("overview", id.as_uuid().as_u128() as u64))
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex_basis(px(0.))
        .min_w(px(64.))
        .map(|mut this| {
            this.style().flex_grow = Some(grow);
            this
        })
        .p(px(4.))
        .gap(px(4.))
        .rounded(px(5.))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .hover(|this| this.bg(hover))
        .focus_visible(|this| this.border_color(ring))
        .child(charts::skyline(cores, cx))
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(text)
                .when(!reached, |this| this.line_through())
                .child(name),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.show(id, window, cx)))
}
