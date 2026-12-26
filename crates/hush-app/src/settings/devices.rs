//! Phones and computers that may connect to a machine.

use super::{heading, pairing::Pairing};
use crate::{
    fleet::{self, DaemonId, FleetExt as _, Topic},
    theme::ActiveHush as _,
    toast,
    ui::{Answers as _, ForFingers as _, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::time::Timestamp;
use hush_protocol::{Device, Request, Response};
use std::{collections::BTreeMap, time::Duration};

/// How often to look whether the new device has arrived, while its code is shown.
const LOOK: Duration = Duration::from_secs(2);

enum Known {
    Loading,
    Devices(Vec<Device>),
    Failed(SharedString),
}

pub struct Devices {
    of: BTreeMap<DaemonId, Known>,
    loading: BTreeMap<DaemonId, Task<()>>,
    pairing: Option<Entity<Pairing>>,
    _waiting: Task<()>,
    _subscription: Subscription,
}

impl Devices {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            of: BTreeMap::new(),
            loading: BTreeMap::new(),
            pairing: None,
            _waiting: Task::ready(()),
            _subscription: fleet::on_change([Topic::Status, Topic::Machines], cx, |this, _, cx| {
                // One that connected just now has not been asked yet.
                let asked = online(cx).iter().all(|id| this.of.contains_key(id));
                if !asked {
                    this.load(cx);
                }
                cx.notify();
            }),
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let online = online(cx);
        self.of.retain(|id, _| online.contains(id));
        for id in online {
            self.load_from(id, cx);
        }
        cx.notify();
    }

    fn load_from(&mut self, daemon: DaemonId, cx: &mut Context<Self>) {
        self.of.entry(daemon).or_insert(Known::Loading);
        let answer = cx.call(daemon, Request::ListDevices);
        let task = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.arrived(daemon, answer, cx));
        });
        self.loading.insert(daemon, task);
    }

    fn arrived(
        &mut self,
        daemon: DaemonId,
        answer: Result<Response, hush_protocol::Failure>,
        cx: &mut Context<Self>,
    ) {
        let known = match answer {
            Ok(Response::Devices { devices }) => Known::Devices(devices),
            Ok(_) => return,
            Err(failure) => Known::Failed(failure.message.into()),
        };
        let before = self.of.insert(daemon, known);
        let pairing = self.pairing.as_ref().map(|p| p.read(cx).daemon);
        if let (Some(Known::Devices(before)), Some(Known::Devices(now))) =
            (before, self.of.get(&daemon))
            && pairing == Some(daemon)
            && let Some(new) = now.iter().find(|d| before.iter().all(|b| b.id != d.id))
        {
            toast::done(format!("{} is paired.", new.name), cx);
            self.stop_pairing(cx);
        }
        cx.notify();
    }

    pub fn pair(&mut self, daemon: DaemonId, cx: &mut Context<Self>) {
        self.pairing = Some(cx.new(|cx| Pairing::new(daemon, cx)));
        self._waiting = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let look = this.update(cx, |this, cx| this.load_from(daemon, cx));
                if look.is_err() {
                    break;
                }
            }
        });
        cx.notify();
    }

    pub fn stop_pairing(&mut self, cx: &mut Context<Self>) {
        self._waiting = Task::ready(());
        if self.pairing.take().is_some() {
            cx.notify();
        }
    }

    fn revoke(
        &mut self,
        daemon: DaemonId,
        device: &Device,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, title) = (device.id.clone(), format!("Remove {}?", device.name));
        let this = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (id, this) = (id.clone(), this.clone());
            alert
                .title(title.clone())
                .description("It is disconnected at once. To come back it has to be paired again.")
                .answers("Cancel", "Remove", ButtonVariant::Danger, cx)
                .on_ok(move |_, _, cx| {
                    let request = Request::RevokeDevice { device: id.clone() };
                    let answer = cx.call(daemon, request);
                    let this = this.clone();
                    cx.spawn(async move |cx| {
                        let answer = answer.await;
                        cx.update(|cx| {
                            if let Err(failure) = answer {
                                toast::failed(failure.message, cx);
                            }
                            let _ = this.update(cx, |this, cx| this.load_from(daemon, cx));
                        });
                    })
                    .detach();
                    true
                })
        });
    }

    fn row(&self, daemon: DaemonId, device: &Device, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Timestamp::now();
        let since = |at: Timestamp| match now.since(at) {
            age if age < Duration::from_secs(60) => "just now".to_owned(),
            age => format!("{} ago", fmt::ago(age)),
        };
        let seen = match (device.connected, device.last_seen) {
            (true, _) => "Connected now".to_owned(),
            (false, Some(at)) => format!("Last connected {}", since(at)),
            (false, None) => "Never connected".to_owned(),
        };
        let words = format!("{seen}. Paired {}.", since(device.paired_at));
        let (says, device) = (format!("Remove {}", device.name), device.clone());
        h_flex()
            .py_2()
            .gap_3()
            .border_b_1()
            .border_color(cx.hush().hairline)
            .child(
                h_flex()
                    .flex_none()
                    .justify_center()
                    .size(px(36.))
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .child(
                        Icon::new(IconName::MonitorSmartphone)
                            .size(px(18.))
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_medium().child(device.name.clone()))
                    .child(
                        div()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(words),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "revoke-{}-{}",
                    daemon.0, device.id
                )))
                .for_fingers(cx)
                .ghost()
                .icon(IconName::Trash)
                .accessibility_label(says.clone())
                .tooltip(says)
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.revoke(daemon, &device, window, cx)
                    }),
                ),
            )
    }

    fn of_machine(&self, daemon: DaemonId, cx: &mut Context<Self>) -> impl IntoElement {
        let name = cx.fleet().machine_of(daemon).map(|m| m.name.clone());
        let name = name.unwrap_or_else(|| "this machine".into());
        let quiet = cx.theme().muted_foreground;
        let line = |text: SharedString| div().py_2().text_color(quiet).child(text);
        let pairing = self.pairing.clone().filter(|p| p.read(cx).daemon == daemon);
        let rows: Vec<AnyElement> = match self.of.get(&daemon) {
            Some(Known::Devices(devices)) if devices.is_empty() => vec![
                line(format!("Nothing but this app connects to {name}.").into()).into_any_element(),
            ],
            Some(Known::Devices(devices)) => devices
                .iter()
                .map(|device| self.row(daemon, device, cx).into_any_element())
                .collect(),
            Some(Known::Failed(why)) => vec![
                h_flex()
                    .gap_3()
                    .child(line(why.clone()))
                    .child(
                        Button::new("list-devices")
                            .for_fingers(cx)
                            .small()
                            .label("Try again")
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .into_any_element(),
            ],
            Some(Known::Loading) | None => vec![line("Asking".into()).into_any_element()],
        };
        let pair = Button::new(SharedString::from(format!("pair-{}", daemon.0)))
            .for_fingers(cx)
            .icon(IconName::QrCode)
            .label("Pair a device")
            .disabled(pairing.is_some())
            .on_click(cx.listener(move |this, _, _, cx| this.pair(daemon, cx)));
        v_flex()
            .child(heading(
                format!("Devices that connect to {name}"),
                Some(pair.into_any_element()),
            ))
            .children(pairing.map(|pairing| {
                div().relative().my_2().child(pairing).child(
                    div().absolute().top_2().right_2().child(
                        Button::new("stop-pairing")
                            .for_fingers(cx)
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .accessibility_label("Close")
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, _, cx| this.stop_pairing(cx))),
                    ),
                )
            }))
            .children(rows)
    }
}

impl Render for Devices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let machines: Vec<_> = online(cx)
            .into_iter()
            .map(|daemon| self.of_machine(daemon, cx).into_any_element())
            .collect();
        v_flex().gap_8().children(machines)
    }
}

fn online(cx: &App) -> Vec<DaemonId> {
    let daemons = cx.daemons();
    let list = daemons.read(cx).list().iter();
    list.filter(|d| d.is_online()).map(|d| d.id).collect()
}
