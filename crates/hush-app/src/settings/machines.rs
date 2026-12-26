//! The machines whose hush daemon this app talks to.

use super::heading;
use crate::{
    fleet::{self, Daemon, DaemonId, FleetExt as _, NOT_TOLD, Status, Topic},
    theme::ActiveHush as _,
    ui::{Answers as _, ForFingers as _, Mascot, MascotKind, Mood},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::ids::MachineId;
use hush_protocol::Request;

pub struct Machines {
    _subscription: Subscription,
}

impl Machines {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: fleet::repaint_on([Topic::Status, Topic::Machines], cx),
        }
    }

    fn row(&self, at: usize, daemon: &Daemon, cx: &App) -> impl IntoElement + use<> {
        let fleet = cx.fleet();
        let machine = fleet.machine_of(daemon.id);
        let id = daemon.id;
        let address = daemon.paired.as_ref().map(|p| p.address.clone());
        let known = machine.as_ref().map(|m| (m.id, m.name.clone()));
        let name = match (&known, &address) {
            (Some((_, name)), _) => name.clone(),
            (None, Some(address)) => address.clone(),
            (None, None) => "This machine".into(),
        };
        let mascot = match &machine {
            Some(machine) => Mascot::of_machine(machine),
            None => Mascot::new(MascotKind::HermitCrab, Mood::Asleep),
        };
        let (color, status) = match daemon.status() {
            Status::Online { exposed: false } => (cx.hush().working, "Connected".to_owned()),
            Status::Online { exposed: true } => (
                cx.hush().waiting,
                "Connected without encryption: others on that network can read along. Connect \
                 through Tailscale instead."
                    .to_owned(),
            ),
            Status::Connecting => (cx.hush().idle, "Connecting".to_owned()),
            Status::Offline { reason } => (cx.hush().failed, format!("Out of reach. {reason}")),
            Status::Unauthorized { message } => (
                cx.hush().failed,
                format!("{message} Pair with it again under Add a machine."),
            ),
        };
        let place = address.clone().unwrap_or_else(|| "This machine".into());
        let icon = |id: String, icon, says: String| {
            Button::new(SharedString::from(id))
                .for_fingers(cx)
                .ghost()
                .icon(icon)
                .accessibility_label(says.clone())
                .tooltip(says)
        };
        h_flex()
            .id(SharedString::from(format!("machine-{at}")))
            .test_support()
            .py_3()
            .gap_3()
            .border_b_1()
            .border_color(cx.hush().hairline)
            .child(mascot.size(px(36.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().min_w_0().truncate().font_medium().child(name.clone()))
                            .children((name != place).then(|| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.hush().faint)
                                    .child(place)
                            })),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(6.))
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                div()
                                    .flex_none()
                                    .mt(px(7.))
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(color),
                            )
                            .child(div().min_w_0().child(status)),
                    ),
            )
            .children(known.filter(|_| daemon.is_online()).map(|(machine, name)| {
                icon(
                    format!("rename-{at}"),
                    IconName::Pencil,
                    format!("Rename {name}"),
                )
                .on_click(move |_, window, cx| rename(id, machine, name.clone(), window, cx))
            }))
            .children(address.map(|_| {
                icon(
                    format!("disconnect-{at}"),
                    IconName::Unplug,
                    format!("Disconnect {name}"),
                )
                .on_click(move |_, window, cx| disconnect(id, &name, window, cx))
            }))
    }
}

impl Render for Machines {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let daemons = cx.daemons();
        let list = daemons.read(cx).list().iter().enumerate();
        let rows: Vec<_> = list.map(|(at, daemon)| self.row(at, daemon, cx)).collect();
        let add = Button::new("add-machine")
            .for_fingers(cx)
            .icon(IconName::Plus)
            .label("Add a machine")
            .on_click(|_, window, cx| crate::fleet_view::add_machine(window, cx));
        v_flex()
            .child(heading("Machines with hush", Some(add.into_any_element())))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child("This app shows the threads of all of them together."),
            )
            .children(rows)
    }
}

fn rename(daemon: DaemonId, machine: MachineId, name: String, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
    input.update(cx, |input, cx| {
        input.focus(window, cx);
        input.select_all(window, cx);
    });
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let typed = input.clone();
        alert
            .title("Rename this machine")
            .child(Input::new(&input).aria_label("Name"))
            .answers("Cancel", "Rename", ButtonVariant::Primary, cx)
            .on_ok(move |_, _, cx| {
                let name = typed.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return false;
                }
                let request = Request::UpdateMachine {
                    machine,
                    name: Some(name),
                    accepts_jobs: None,
                };
                cx.send(daemon, request);
                true
            })
    });
}

fn disconnect(daemon: DaemonId, name: &str, window: &mut Window, cx: &mut App) {
    let title = format!("Disconnect {name}?");
    let reached = cx
        .daemons()
        .read(cx)
        .get(daemon)
        .is_some_and(|d| d.is_online());
    let mut what = "Its threads leave this app. Its agents keep working there. To connect again \
                    you need a new pairing code."
        .to_string();
    if !reached {
        what += NOT_TOLD;
    }
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .title(title.clone())
            .description(what.clone())
            .answers("Cancel", "Disconnect", ButtonVariant::Danger, cx)
            .on_ok(move |_, _, cx| {
                cx.daemons()
                    .update(cx, |daemons, cx| daemons.forget(daemon, cx));
                true
            })
    });
}
