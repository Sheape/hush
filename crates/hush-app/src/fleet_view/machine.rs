//! One machine: who it is, its cores, its memory, and what runs there.

use super::{
    FleetView,
    change::confirm_removal,
    charts,
    grid::{self, CoreGrid},
    jobs, people,
    totals::{is_online, whole_bytes},
};
use crate::{
    fleet::{DaemonId, Fleet, FleetExt as _, NOT_TOLD, Of, Status},
    theme::ActiveHush as _,
    ui::{
        Chip, ForFingers as _, Markdown, Mascot, MascotKind, Mood, fmt, is_touch, menu_item,
        status::Tone,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::DropdownMenu as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    fleet::{Machine, MachineLink, MachineSample, MachineStatus, Os},
    ids::MachineId,
};

/// Above this share of its memory a machine starts to suffer.
const TIGHT: f32 = 0.93;

fn key(id: MachineId) -> u64 {
    id.as_uuid().as_u128() as u64
}

/// Asleep when out of reach, at work when an agent or a job is there, worried when its
/// memory runs out. Not from the load, which would have it change its face every second.
fn mood(machine: &Of<Machine>, sample: Option<&MachineSample>, fleet: &Fleet) -> Mood {
    if !is_online(machine) {
        return match machine.status {
            MachineStatus::Connecting if machine.online => Mood::Idle,
            _ => Mood::Asleep,
        };
    }
    let used = sample.map_or(0., |s| s.memory_used as f32 / s.memory_total.max(1) as f32);
    let jobs = || {
        fleet
            .jobs()
            .any(|j| j.machine == machine.id && !j.state.is_over())
    };
    let busy = || sample.is_some_and(|s| s.agents.iter().any(|a| a.cpu_percent >= 5.)) || jobs();
    if used > TIGHT {
        Mood::Worried
    } else if busy() {
        Mood::Working
    } else {
        Mood::Idle
    }
}

fn link(machine: &Machine) -> (IconName, String) {
    match &machine.link {
        MachineLink::Local => (IconName::Laptop, "This machine".into()),
        MachineLink::Daemon { .. } => (IconName::Server, "hush daemon".into()),
        MachineLink::Ssh { destination, port } => {
            let port = port.map(|p| format!(":{p}")).unwrap_or_default();
            (IconName::SquareTerminal, format!("ssh {destination}{port}"))
        }
    }
}

/// How the app reaches a machine that runs its own daemon.
fn paired_address(daemon: DaemonId, cx: &App) -> Option<String> {
    let daemons = cx.daemons();
    let paired = daemons.read(cx).get(daemon)?.paired.as_ref()?;
    Some(paired.address.trim_start_matches("ws://").to_string())
}

/// Why nothing is known about a machine now, and whether pairing again would help.
fn trouble(machine: &Of<Machine>, cx: &App) -> Option<(SharedString, bool)> {
    if !machine.online {
        let daemons = cx.daemons();
        return Some(match daemons.read(cx).get(machine.daemon)?.status() {
            Status::Offline { reason } => (reason.into(), false),
            Status::Unauthorized { message } => (message.into(), true),
            Status::Connecting | Status::Online { .. } => {
                ("Connecting to its daemon.".into(), false)
            }
        });
    }
    match &machine.status {
        MachineStatus::Offline { reason } => Some((reason.clone().into(), false)),
        MachineStatus::Connecting | MachineStatus::Online => None,
    }
}

/// `note_macos` is for the first Mac on the page: it explains what cannot be known.
pub fn card(
    id: MachineId,
    grid: &Entity<CoreGrid>,
    note_macos: bool,
    view: &FleetView,
    cx: &mut Context<FleetView>,
) -> AnyElement {
    let agents = grid::agents_on(id, cx);
    let jobs = jobs::list(id, view, cx).map(IntoElement::into_any_element);
    let menu = menu(id, cx);
    let fleet = cx.fleet();
    let Some(machine) = fleet.machine(id) else {
        return div().into_any_element();
    };
    let online = is_online(&machine);
    let sample = fleet.samples(id).and_then(|s| s.back()).filter(|_| online);
    let trouble = trouble(&machine, cx);
    let info = machine.info.as_ref();
    let quiet = cx.theme().muted_foreground;
    let connecting = machine.online && machine.status == MachineStatus::Connecting;

    let who = match info.map(|i| i.os) {
        Some(Os::MacOs) => MascotKind::Ferris,
        Some(Os::Linux) => MascotKind::Penguin,
        None => MascotKind::HermitCrab,
    };
    let about = match info {
        Some(info) => {
            let system = match info.os {
                Os::MacOs => "macOS",
                Os::Linux => "Linux",
            };
            let cores = fmt::plural(info.cores.len(), "core");
            let memory = whole_bytes(info.memory_bytes);
            format!("{system}, {}, {cores}, {memory}", info.cpu_model)
        }
        None if connecting => "Reaching it and looking at its cores".into(),
        None => "Its cores are not known yet".into(),
    };
    let (icon, mut how) = link(&machine);
    if let Some(address) = paired_address(machine.daemon, cx)
        && !matches!(machine.link, MachineLink::Ssh { .. })
    {
        how = format!("hush daemon, {address}");
    }
    let state = if trouble.is_some() {
        Some(Chip::new("Offline").color(Tone::Waiting.color(cx)))
    } else if connecting {
        Some(Chip::new("Connecting").color(Tone::Done.color(cx)))
    } else {
        None
    };
    let exposed = {
        let daemons = cx.daemons();
        let status = daemons.read(cx).get(machine.daemon).map(|d| d.status());
        matches!(status, Some(Status::Online { exposed: true }))
    };
    let load = sample.map(|sample| {
        h_flex()
            .flex_none()
            .gap_3()
            .children(
                fleet
                    .samples(id)
                    .filter(|_| !is_touch(cx)) // no room for it beside the name
                    .map(|samples| charts::history(samples, cx)),
            )
            .child(
                v_flex()
                    .w(px(58.))
                    .items_end()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .child(fmt::percent(sample.cpu_percent)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(quiet)
                            .child(format!("load {:.1}", sample.load1)),
                    ),
            )
    });
    let header = h_flex()
        .gap_3()
        .child(
            Mascot::new(who, mood(&machine, sample, &fleet))
                .size(px(44.))
                .into_any_element(),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_2()
                        .when(is_touch(cx), |this| this.flex_wrap().gap_y_1())
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_base()
                                .font_semibold()
                                .child(machine.name.clone()),
                        )
                        .children(state)
                        .when(machine.accepts_jobs, |this| {
                            this.child(Chip::new("Accepts jobs").icon(IconName::Hammer))
                        }),
                )
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_wrap()
                        .gap_x_2()
                        .text_xs()
                        .text_color(quiet)
                        .child(div().max_w_full().truncate().child(about))
                        .child(
                            h_flex()
                                .min_w_0()
                                .flex_shrink_0()
                                .max_w(px(240.))
                                .gap_1()
                                .text_color(cx.hush().faint)
                                .child(Icon::new(icon).with_size(px(12.)))
                                .child(div().min_w_0().truncate().child(how)),
                        ),
                ),
        )
        .children(load)
        .child(menu);

    let cores_known = info.is_some_and(|i| !i.cores.is_empty());
    let measured = sample.is_some_and(|s| info.is_some_and(|i| s.cores.len() == i.cores.len()));
    let hint = if trouble.is_some() || connecting {
        None
    } else if info.is_none() || sample.is_none() {
        Some("Not measured yet. The first reading comes in a moment.")
    } else if !measured {
        Some("This machine reports its load as a whole, not by core.")
    } else if note_macos && info.is_some_and(|i| i.os == Os::MacOs) {
        Some("macOS does not tell which program runs on which core, so Macs show load only.")
    } else {
        None
    };
    let memory = sample.map(|sample| {
        let used = whole_bytes(sample.memory_used);
        let total = whole_bytes(sample.memory_total);
        v_flex()
            .gap(px(5.))
            .child(
                h_flex()
                    .justify_between()
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .child("Memory")
                    .child(div().text_color(quiet).child(format!("{used} of {total}"))),
            )
            .child(charts::memory(sample, &agents, cx))
    });
    let has_agents = !agents.is_empty();
    let people = (has_agents).then(|| people::list(id, &agents, sample, cx));
    let column = |content: AnyElement| {
        div()
            .flex_1()
            .flex_basis(px(330.))
            .min_w(px(300.))
            .child(content)
    };
    // What ran there when it went away says nothing about now.
    let columns: Vec<AnyElement> = people
        .map(IntoElement::into_any_element)
        .into_iter()
        .chain(jobs)
        .filter(|_| trouble.is_none())
        .collect();
    v_flex()
        .id(("machine", key(id)))
        .test_support()
        .w_full()
        .p_4()
        .gap_4()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().sidebar)
        .child(header)
        .children(trouble.map(|(reason, pair)| problem(id, reason, pair, &machine, cx)))
        .when(exposed, |this| {
            let text = "It is not reached over Tailscale, so others on that network could read \
                        what hush sends. Pair it again by its Tailscale address.";
            this.child(
                div()
                    .text_xs()
                    .text_color(Tone::Waiting.color(cx))
                    .child(text),
            )
        })
        .when(cores_known && (online || connecting), |this| {
            this.child(
                v_flex()
                    .gap_2()
                    .child(grid.clone())
                    .children(hint.map(|text| note(text, cx))),
            )
        })
        .when(!cores_known && online, |this| {
            this.children(hint.map(|text| note(text, cx)))
        })
        .children(memory)
        .when(!columns.is_empty(), |this| {
            this.child(
                h_flex()
                    .items_start()
                    .flex_wrap()
                    .gap_x_8()
                    .gap_y_3()
                    .children(columns.into_iter().map(column)),
            )
        })
        .into_any_element()
}

fn note(text: &'static str, cx: &App) -> impl IntoElement {
    div().text_xs().text_color(cx.hush().faint).child(text)
}

/// The reason in full: it says what to do, down to the command to type.
fn problem(
    id: MachineId,
    reason: SharedString,
    pair: bool,
    machine: &Of<Machine>,
    cx: &Context<FleetView>,
) -> impl IntoElement + use<> {
    let ssh = matches!(machine.link, MachineLink::Ssh { .. }) && machine.online;
    let button = if pair {
        Button::new(("pair-again", key(id)))
            .for_fingers(cx)
            .label("Pair again")
            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
    } else {
        Button::new(("try-now", key(id)))
            .for_fingers(cx)
            .label("Try now")
            .loading(false)
            .on_click(cx.listener(move |this, _, _, cx| this.reach(id, cx)))
    };
    v_flex()
        .gap_2()
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(Markdown::new(("offline", key(id)), reason)),
        )
        .child(h_flex().gap_3().child(button.small().outline()).when(
            ssh || !machine.online,
            |this| {
                this.child(div().text_xs().text_color(cx.hush().faint).child(if pair {
                    "The daemon no longer accepts this app."
                } else {
                    "hush also keeps trying by itself."
                }))
            },
        ))
}

fn menu(id: MachineId, cx: &mut Context<FleetView>) -> impl IntoElement + use<> {
    let view = cx.entity();
    Button::new(("machine-menu", key(id)))
        .for_fingers(cx)
        .ghost()
        .small()
        .icon(IconName::Ellipsis)
        .accessibility_label("Change this machine")
        .tooltip("Rename, jobs, remove")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
            let fleet = cx.fleet();
            let Some(machine) = fleet.machine(id) else {
                return menu;
            };
            let accepts = machine.accepts_jobs;
            let mine = machine.daemon == DaemonId::LOCAL && machine.link == MachineLink::Local;
            let menu = menu
                .item(menu_item("Rename", cx).icon(IconName::Pencil).on_click(
                    window.listener_for(&view, move |this, _, window, cx| {
                        this.rename(id, window, cx)
                    }),
                ))
                .item(
                    menu_item(
                        if accepts {
                            "Stop accepting jobs"
                        } else {
                            "Accept jobs from agents"
                        },
                        cx,
                    )
                    .icon(IconName::Hammer)
                    .on_click(
                        window.listener_for(&view, move |this, _, _, cx| {
                            this.accept_jobs(id, !accepts, cx)
                        }),
                    ),
                );
            if mine {
                return menu; // the machine the app runs on is always there
            }
            menu.separator().item(
                menu_item("Remove", cx)
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(window.listener_for(&view, move |this, _, window, cx| {
                        this.remove(id, window, cx)
                    })),
            )
        })
}

/// A paired daemon that has not answered since the app started.
pub fn unreached(id: DaemonId, cx: &mut Context<FleetView>) -> AnyElement {
    let daemons = cx.daemons();
    let daemons = daemons.read(cx);
    let Some(daemon) = daemons.get(id) else {
        return div().into_any_element();
    };
    let address = paired_address(id, cx).unwrap_or_default();
    let status = daemon.status();
    let (reason, pair) = match status {
        Status::Offline { reason } => (Some(reason), false),
        Status::Unauthorized { message } => (Some(message), true),
        Status::Connecting | Status::Online { .. } => (None, false),
    };
    let quiet = cx.theme().muted_foreground;
    let mood = if reason.is_some() {
        Mood::Asleep
    } else {
        Mood::Idle
    };
    let chip = match (&reason, pair) {
        (None, _) => Chip::new("Connecting").color(Tone::Done.color(cx)),
        (Some(_), true) => Chip::new("Not paired").color(Tone::Waiting.color(cx)),
        (Some(_), false) => Chip::new("Offline").color(Tone::Waiting.color(cx)),
    };
    let name = address.clone();
    let mut what = "This app forgets it and its key. Agents there keep running.".to_string();
    if !pair {
        what += NOT_TOLD; // one that refuses the key has forgotten this device already
    }
    v_flex()
        .id(("daemon", u64::from(id.0)))
        .test_support()
        .w_full()
        .p_4()
        .gap_3()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().sidebar)
        .child(
            h_flex()
                .gap_3()
                .child(Mascot::new(MascotKind::HermitCrab, mood).size(px(44.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_base()
                                        .font_semibold()
                                        .child(address),
                                )
                                .child(chip),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(quiet)
                                .child("hush daemon, not reached since the app started"),
                        ),
                ),
        )
        .children(reason.map(|reason| {
            div()
                .text_color(quiet)
                .child(Markdown::new(("daemon-problem", u64::from(id.0)), reason))
        }))
        .child(
            h_flex()
                .gap_2()
                .child(if pair {
                    Button::new("pair-again")
                        .for_fingers(cx)
                        .small()
                        .outline()
                        .label("Pair again")
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
                } else {
                    Button::new("try-now")
                        .for_fingers(cx)
                        .small()
                        .outline()
                        .label("Try now")
                        .on_click(|_, _, cx| cx.daemons().read(cx).wake())
                })
                .child(
                    Button::new("forget")
                        .for_fingers(cx)
                        .small()
                        .ghost()
                        .label("Remove")
                        .on_click(move |_, window, cx| {
                            confirm_removal(name.clone(), what.clone(), window, cx, move |cx| {
                                cx.daemons()
                                    .update(cx, |daemons, cx| daemons.forget(id, cx));
                            })
                        }),
                ),
        )
        .into_any_element()
}
