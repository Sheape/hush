//! The machines the agents of a thread work on, and how many of their cores have nothing
//! to do. Readings come only while someone looks.

use crate::{
    fleet::{self, Fleet, FleetExt as _, Of, Topic, Watching},
    nav::{self, Route},
    theme::ActiveHush as _,
    ui::{ForFingers as _, Mascot},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    fleet::Machine,
    ids::{MachineId, ThreadId},
};
use hush_protocol::Request;

/// A core with less to do than this, in percent, is idle.
const IDLE_BELOW: f32 = 50.;

/// How many cores of a machine are busy, and how many it has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cores {
    busy: usize,
    all: usize,
}

impl Cores {
    /// `None` without a reading of each core.
    pub fn of(fleet: &Fleet, machine: MachineId) -> Option<Self> {
        let known = fleet.machine(machine)?;
        let sample = fleet.samples(machine)?.back()?;
        if !known.online || sample.cores.is_empty() {
            return None;
        }
        let busy = sample.cores.iter().filter(|load| **load >= IDLE_BELOW);
        Some(Self {
            busy: busy.count(),
            all: sample.cores.len(),
        })
    }

    pub fn words(self) -> String {
        format!("{} of {} cores idle", self.all - self.busy, self.all)
    }
}

/// Keeps readings coming while the thread is on screen, and tells its view only when a
/// number it shows is another one.
pub struct Readings {
    thread: ThreadId,
    shown: Vec<(MachineId, Option<Cores>)>,
    watch: Option<Watching>,
    /// Its view was told to draw again and has not yet.
    waiting: bool,
    _subscriptions: [Subscription; 2],
}

impl Readings {
    pub fn new<V: 'static>(
        thread: ThreadId,
        of: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) -> Self {
        Self {
            thread,
            shown: Vec::new(),
            watch: None,
            waiting: false,
            _subscriptions: [
                fleet::on_change([Topic::Samples], cx, move |view, _, cx| {
                    let readings = of(view);
                    if readings.watch.is_none() {
                        return;
                    }
                    if readings.waiting {
                        return readings.hide(); // it is not on screen
                    }
                    let now = readings.read(&cx.fleet());
                    if readings.shown != now {
                        readings.shown = now;
                        readings.waiting = true;
                        cx.notify();
                    }
                }),
                cx.observe(&nav::navigator(cx), move |view, _, cx| {
                    let readings = of(view);
                    if nav::current(cx) != Route::Thread(readings.thread) {
                        readings.watch = None;
                    }
                }),
            ],
        }
    }

    fn read(&self, fleet: &Fleet) -> Vec<(MachineId, Option<Cores>)> {
        let ids = self.shown.iter().map(|(id, _)| *id);
        ids.map(|id| (id, Cores::of(fleet, id))).collect()
    }

    /// Call when it draws `machines`.
    pub fn show(&mut self, machines: Vec<MachineId>, cx: &mut App) {
        self.shown = machines.into_iter().map(|id| (id, None)).collect();
        self.shown = self.read(&cx.fleet());
        self.waiting = false;
        if self.watch.is_none() && nav::current(cx) == Route::Thread(self.thread) {
            self.watch = Some(cx.watch_fleet());
        }
    }

    /// Nobody sees them for now.
    pub fn hide(&mut self) {
        self.watch = None;
    }
}

/// Where the agents of a thread work, each machine once.
pub fn of_thread(fleet: &Fleet, thread: ThreadId) -> Vec<MachineId> {
    let mut machines: Vec<MachineId> = Vec::new();
    for agent in fleet.thread_agents(thread) {
        if !machines.contains(&agent.machine) {
            machines.push(agent.machine);
        }
    }
    machines
}

/// Whether agents may send jobs there. What runs already goes on.
fn pause(machine: &Of<Machine>, cx: &App) -> Button {
    let (id, daemon, accepts) = (machine.id, machine.daemon, machine.accepts_jobs);
    let (icon, words) = match accepts {
        true => (IconName::Pause, "Send no new jobs there"),
        false => (IconName::Play, "Let agents send jobs there"),
    };
    Button::new((ElementId::from("pause-machine"), id.to_string()))
        .ghost()
        .xsmall()
        .size(px(28.))
        .for_fingers(cx)
        .rounded(px(14.))
        .icon(Icon::new(icon).size(px(15.)))
        .accessibility_label(format!("{words}: {}", machine.name))
        .tooltip(words)
        .on_click(move |_, _, cx| {
            let request = Request::UpdateMachine {
                machine: id,
                name: None,
                accepts_jobs: Some(!accepts),
            };
            cx.send(daemon, request)
        })
}

pub fn row(machine: &Of<Machine>, fleet: &Fleet, cx: &App) -> AnyElement {
    let cores = Cores::of(fleet, machine.id);
    let words = match cores {
        Some(cores) => cores.words(),
        None if machine.online => "No reading yet".into(),
        None => "Out of reach".into(),
    };
    // An agent runs its own commands where it is, whatever this says.
    let elsewhere = fleet
        .machine_of(machine.daemon)
        .is_some_and(|own| own.id != machine.id);
    let words = match elsewhere && !machine.accepts_jobs {
        true => format!("{words}. Paused for new jobs"),
        false => words,
    };
    let (busy, idle) = (cx.theme().primary, cx.hush().wash_strong);
    h_flex()
        .id((ElementId::from("machine"), machine.id.to_string()))
        .test_support()
        .role(Role::Group)
        .aria_label(format!("{}, {words}", machine.name))
        .py(px(5.))
        .gap(px(11.))
        .child(Mascot::of_machine(machine).size(px(36.)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_semibold().child(machine.name.clone()))
                .children(cores.map(|cores| {
                    h_flex()
                        .my(px(3.))
                        .gap(px(2.))
                        .flex_wrap()
                        .children((0..cores.all).map(|at| {
                            let color = if at < cores.busy { busy } else { idle };
                            div().w(px(6.)).h(px(8.)).rounded(px(2.)).bg(color)
                        }))
                }))
                .child(
                    div()
                        .text_size(rems(0.7875))
                        .text_color(cx.theme().muted_foreground)
                        .child(words),
                ),
        )
        .when(elsewhere, |this| this.child(pause(machine, cx)))
        .tooltip(|window, cx| {
            Tooltip::new("Counts busy cores. It does not show which ones.").build(window, cx)
        })
        .into_any_element()
}
