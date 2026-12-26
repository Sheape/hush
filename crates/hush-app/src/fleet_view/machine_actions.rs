//! Renaming a machine and taking it out of the fleet.

use super::FleetView;
use crate::{
    fleet::{DaemonId, FleetExt as _, Removal},
    ui::{Answers as _, ForFingers as _},
};
use gpui_kit::{
    component::{
        WindowExt as _,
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

struct Rename {
    machine: MachineId,
    daemon: DaemonId,
    name: Entity<InputState>,
}

impl Rename {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let request = Request::UpdateMachine {
            machine: self.machine,
            name: Some(name),
            accepts_jobs: None,
        };
        cx.send(self.daemon, request);
        window.close_dialog(cx);
    }
}

impl Render for Rename {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_4().child(Input::new(&self.name)).child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("cancel-rename")
                        .for_fingers(cx)
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("save-name")
                        .for_fingers(cx)
                        .primary()
                        .label("Rename")
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
        )
    }
}

impl FleetView {
    pub(super) fn rename(&mut self, id: MachineId, window: &mut Window, cx: &mut Context<Self>) {
        let known = cx.fleet().machine(id).map(|m| (m.daemon, m.name.clone()));
        let Some((daemon, old)) = known else { return };
        let title = format!("Rename {old}");
        let form = cx.new(|cx| {
            let name = cx.new(|cx| InputState::new(window, cx).default_value(old));
            Rename {
                machine: id,
                daemon,
                name,
            }
        });
        let name = form.read(cx).name.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let on_enter = form.clone();
            dialog
                .title(title.clone())
                .w(px(380.))
                .child(form.clone())
                .on_ok(move |_, window, cx| {
                    on_enter.update(cx, |form, cx| form.save(window, cx));
                    false
                })
        });
        name.update(cx, |name, cx| name.focus(window, cx));
    }

    pub(super) fn remove(&mut self, id: MachineId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((name, removal)) = Removal::machine(id, cx) {
            confirm_removal(name, removal, "Remove", false, window, cx);
        }
    }
}

pub(crate) fn disconnect(daemon: DaemonId, name: &str, window: &mut Window, cx: &mut App) {
    if let Some(removal) = Removal::pairing(daemon, cx) {
        confirm_removal(name.to_owned(), removal, "Disconnect", false, window, cx);
    }
}

fn confirm_removal(
    name: String,
    removal: Removal,
    action: &'static str,
    changed: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let mut what = String::new();
    match &removal {
        Removal::Pairing { online, .. } => {
            if changed {
                what += "The connection changed. ";
            }
            what += "This app forgets its key and stops showing its threads. Agents and jobs \
                     keep running. To see them again, pair it again.";
            if !online {
                what += " It cannot be reached now, so also remove this device there with \
                         `hush devices`.";
            }
        }
        Removal::Worker { worker, .. } => {
            if changed {
                what += "The jobs changed. ";
            }
            let port = worker.port.map(|p| format!(":{p}")).unwrap_or_default();
            let impact = match worker.jobs.len() {
                0 => "stops monitoring and builds over this link".to_string(),
                1 => "cancels the job running over this link".to_string(),
                n => format!("cancels the {n} jobs running over this link"),
            };
            what += &format!(
                "Removing the SSH worker at {}{port} {impact}. Nothing else on the machine changes.",
                worker.destination
            );
        }
    }
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let removal = removal.clone();
        let name = name.clone();
        alert
            .title(format!("{action} {name}?"))
            .description(what.clone())
            .answers("Cancel", action, ButtonVariant::Danger, cx)
            .on_ok(move |_, window, cx| {
                if let Some(updated) = removal.confirm(cx) {
                    let name = name.clone();
                    window.defer(cx, move |window, cx| {
                        confirm_removal(name, updated, action, true, window, cx)
                    });
                }
                true
            })
    });
}
