//! Renaming a machine and taking it out of the fleet.

use super::FleetView;
use crate::{
    fleet::{DaemonId, FleetExt as _, NOT_TOLD},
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
use hush_core::{fleet::MachineLink, ids::MachineId};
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

    /// Ask, then have its daemon forget it, or disconnect from the daemon it runs.
    pub(super) fn remove(&mut self, id: MachineId, window: &mut Window, cx: &mut Context<Self>) {
        let (name, daemon, ssh, jobs) = {
            let fleet = cx.fleet();
            let Some(machine) = fleet.machine(id) else {
                return;
            };
            let jobs = fleet
                .jobs()
                .filter(|j| j.machine == id && !j.state.is_over());
            let ssh = matches!(machine.link, MachineLink::Ssh { .. });
            (machine.name.clone(), machine.daemon, ssh, jobs.count())
        };
        let mut what = match (ssh, jobs) {
            (true, 0) => "hush stops measuring it and agents can no longer build there. Nothing \
                          on the machine itself changes."
                .to_string(),
            (true, 1) => "The job that runs there is cancelled. Nothing else on the machine \
                          changes."
                .to_string(),
            (true, n) => format!(
                "The {n} jobs that run there are cancelled. Nothing else on the machine changes."
            ),
            (false, _) => "This app disconnects from its daemon and forgets its key. Agents \
                           there keep running. To see them again, pair it again."
                .to_string(),
        };
        let told = cx
            .daemons()
            .read(cx)
            .get(daemon)
            .is_some_and(|d| d.is_online());
        if !ssh && !told {
            what += NOT_TOLD;
        }
        confirm_removal(name, what, window, cx, move |cx| {
            if ssh {
                cx.send(daemon, Request::RemoveMachine { machine: id });
            } else {
                cx.daemons()
                    .update(cx, |daemons, cx| daemons.forget(daemon, cx));
                // Another daemon may know it too.
                let other = cx.fleet().machine(id).map(|m| m.daemon);
                if let Some(other) = other {
                    cx.send(other, Request::RemoveMachine { machine: id });
                }
            }
        });
    }
}

pub(super) fn confirm_removal(
    name: String,
    what: String,
    window: &mut Window,
    cx: &mut App,
    act: impl Fn(&mut App) + Clone + 'static,
) {
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let act = act.clone();
        alert
            .title(format!("Remove {name}?"))
            .description(what.clone())
            .answers("Cancel", "Remove", ButtonVariant::Danger, cx)
            .on_ok(move |_, _, cx| {
                act(cx);
                true
            })
    });
}
