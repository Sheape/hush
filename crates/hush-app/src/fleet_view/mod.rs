mod add;
mod charts;
pub mod grid;
mod jobs;
mod machine;
mod machine_actions;
mod marks;
mod people;
pub mod totals;

use crate::{
    command_palette::{self, Command},
    fleet::{self, DaemonId, FleetExt as _, Topic, Watching},
    nav::{self, Route},
    probe,
    ui::{Empty, ForFingers as _, is_touch, margin},
};
use add::AddMachine;
use gpui_kit::{
    assets::IconName,
    component::{WindowExt as _, button::Button, scroll::ScrollableElement as _, v_flex},
    prelude::*,
    *,
};
use grid::CoreGrid;
use hush_core::{
    fleet::{MachineLink, Os},
    ids::{AgentId, JobId, MachineId},
};
use hush_net::PairingUrl;
use hush_protocol::Request;
pub(crate) use machine_actions::disconnect;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const BEAT: Duration = Duration::from_millis(950);
const TOGETHER: Duration = Duration::from_millis(60);

#[derive(Clone, Copy, PartialEq)]
enum Goal {
    Add,
    Show(MachineId),
}

#[derive(Default)]
struct Wanted(Option<Goal>);
impl Global for Wanted {}

pub(crate) fn init(cx: &mut App) {
    grid::init(cx);
    cx.set_global(Wanted::default());
    command_palette::register(cx, |cx| {
        let go = |goal: Goal| {
            move |_: &mut Window, cx: &mut App| {
                nav::go(Route::Fleet, cx);
                cx.set_global(Wanted(Some(goal)));
            }
        };
        let mut commands = vec![
            Command::new("Add a machine", IconName::Plus, go(Goal::Add)).keywords([
                "pair",
                "worker",
                "ssh",
                "tailscale",
            ]),
        ];
        commands.extend(cx.fleet().machines().iter().map(|machine| {
            Command::new(
                machine.name.clone(),
                IconName::Cpu,
                go(Goal::Show(machine.id)),
            )
            .detail("Show its cores")
            .keywords(["claim", "release", "machine"])
            .group("Machines")
        }));
        commands
    });
}

pub fn add_machine(window: &mut Window, cx: &mut App) {
    if !window.has_active_dialog(cx) {
        AddMachine::open(None, window, cx);
    }
}

pub fn follow_link(link: PairingUrl, window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    AddMachine::open(Some(link), window, cx);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Machine(MachineId),
    Daemon(DaemonId),
}

pub struct FleetView {
    entries: Vec<Entry>,
    list: ListState,
    grids: HashMap<MachineId, Entity<CoreGrid>>,
    outputs: HashMap<JobId, Entity<jobs::Output>>,
    all_jobs: HashSet<MachineId>,
    beat: Option<Task<()>>,
    beaten: Option<Instant>,
    _watch: Watching,
    _subscriptions: [Subscription; 3],
}

impl FleetView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            entries: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(300.)),
            grids: HashMap::new(),
            outputs: HashMap::new(),
            all_jobs: HashSet::new(),
            beat: None,
            beaten: None,
            _watch: cx.watch_fleet(),
            _subscriptions: [
                fleet::on_change([Topic::Samples, Topic::Agents], cx, |this, _, cx| {
                    this.wait_for_beat(cx)
                }),
                fleet::on_change(
                    [Topic::Machines, Topic::Leases, Topic::Jobs, Topic::Status],
                    cx,
                    |this, _, cx| this.refresh(cx),
                ),
                cx.observe_global_in::<Wanted>(window, |this, window, cx| this.fulfil(window, cx)),
            ],
        };
        view.refresh(cx);
        cx.defer_in(window, |this, window, cx| this.fulfil(window, cx));
        view
    }

    fn fulfil(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<Wanted>().0.is_none() {
            return;
        }
        match std::mem::take(cx.global_mut::<Wanted>()).0 {
            Some(Goal::Add) => self.add(window, cx),
            Some(Goal::Show(machine)) => self.show(machine, window, cx),
            None => {}
        }
    }

    fn wait_for_beat(&mut self, cx: &mut Context<Self>) {
        if self.beat.is_some() {
            return;
        }
        let blank = |grid: &Entity<CoreGrid>| !grid.read(cx).is_measured();
        let now = cx.background_executor().now();
        let next = self.beaten.map(|last| last + BEAT);
        let wait = next.map_or(Duration::ZERO, |next| next.saturating_duration_since(now));
        let wait = if self.grids.values().any(blank) {
            TOGETHER
        } else {
            wait.max(TOGETHER)
        };
        self.beat = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.beat = None;
                this.beaten = Some(cx.background_executor().now());
                this.refresh(cx);
            });
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let fleet = cx.fleet();
        let machines: Vec<MachineId> = fleet.machines().iter().map(|m| m.id).collect();
        let mut present: Vec<AgentId> = Vec::new();
        for machine in &machines {
            present.extend(grid::agents_on(*machine, cx));
        }
        drop(fleet);
        marks::assign(&present, cx);

        let daemons = cx.daemons();
        let unknown = daemons.read(cx).list().iter().filter(|daemon| {
            let paired = daemon.paired.as_ref();
            paired.is_some_and(|paired| !machines.contains(&paired.machine))
        });
        let unknown: Vec<Entry> = unknown.map(|d| Entry::Daemon(d.id)).collect();
        let entries: Vec<Entry> = machines.iter().map(|id| Entry::Machine(*id)).collect();
        let entries = [entries, unknown].concat();
        if entries != self.entries {
            let same = |(a, b): &(&Entry, &Entry)| a == b;
            let start = self.entries.iter().zip(&entries).take_while(same).count();
            let rest = self.entries[start..].iter().rev();
            let end = rest
                .zip(entries[start..].iter().rev())
                .take_while(same)
                .count();
            self.list
                .splice(start..self.entries.len() - end, entries.len() - end - start);
            self.entries = entries;
            self.grids.retain(|id, _| machines.contains(id));
        }
        for grid in self.grids.values() {
            grid.update(cx, |grid, cx| grid.refresh(cx));
        }
        cx.notify();
    }

    fn grid(
        &mut self,
        machine: MachineId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<CoreGrid> {
        let grid = self.grids.entry(machine);
        grid.or_insert_with(|| cx.new(|cx| CoreGrid::new(machine, window, cx)))
            .clone()
    }

    fn entry(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let card = match self.entries.get(at) {
            Some(Entry::Machine(id)) => {
                let id = *id;
                let grid = self.grid(id, window, cx);
                let first_mac = {
                    let fleet = cx.fleet();
                    let mac = |id: MachineId| {
                        let info = fleet.machine(id).and_then(|m| m.info.clone());
                        info.is_some_and(|info| info.os == Os::MacOs)
                    };
                    self.entries.iter().find_map(|entry| match entry {
                        Entry::Machine(id) if mac(*id) => Some(*id),
                        _ => None,
                    })
                };
                machine::card(id, &grid, first_mac == Some(id), self, cx)
            }
            Some(Entry::Daemon(id)) => machine::unreached(*id, cx),
            None => return div().into_any_element(),
        };
        div().w_full().pb_4().child(card).into_any_element()
    }

    fn show(&mut self, machine: MachineId, window: &mut Window, cx: &mut Context<Self>) {
        let at = self
            .entries
            .iter()
            .position(|e| *e == Entry::Machine(machine));
        let Some(at) = at else { return };
        self.list.scroll_to(ListOffset {
            item_ix: at,
            offset_in_item: px(0.),
        });
        let grid = self.grid(machine, window, cx);
        let focus = grid.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        cx.notify();
    }

    fn toggle_output(&mut self, daemon: DaemonId, job: JobId, cx: &mut Context<Self>) {
        if self.outputs.remove(&job).is_none() {
            let output = cx.new(|cx| jobs::Output::new(daemon, job, cx));
            self.outputs.insert(job, output);
        }
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        add_machine(window, cx);
    }

    fn accept_jobs(&mut self, machine: MachineId, accepts: bool, cx: &mut Context<Self>) {
        let Some(daemon) = cx.fleet().machine(machine).map(|m| m.daemon) else {
            return;
        };
        let request = Request::UpdateMachine {
            machine,
            name: None,
            accepts_jobs: Some(accepts),
        };
        cx.send(daemon, request);
    }

    fn reach(&mut self, id: MachineId, cx: &mut Context<Self>) {
        let request = {
            let fleet = cx.fleet();
            let Some(machine) = fleet.machine(id) else {
                return;
            };
            let ssh = matches!(machine.link, MachineLink::Ssh { .. }) && machine.online;
            ssh.then(|| {
                let request = Request::AddMachine {
                    name: Some(machine.name.clone()),
                    link: machine.link.clone(),
                    accepts_jobs: machine.accepts_jobs,
                };
                (machine.daemon, request)
            })
        };
        match request {
            Some((daemon, request)) => cx.send(daemon, request),
            None => cx.daemons().read(cx).wake(),
        }
    }
}

impl Render for FleetView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("fleet", cx);
        if self.entries.is_empty() {
            return Empty::new("No machines yet")
                .detail(if is_touch(cx) {
                    "Pair with a machine to see its agents and activity."
                } else {
                    "This machine appears here as soon as its daemon has started."
                })
                .action(
                    Button::new("add-machine")
                        .for_fingers(cx)
                        .outline()
                        .icon(IconName::Plus)
                        .label("Add machine")
                        .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                )
                .into_any_element();
        }
        v_flex()
            .id("fleet")
            .size_full()
            .child(totals::header(self, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .vertical_scrollbar(&self.list)
                    .child(
                        list(self.list.clone(), cx.processor(Self::entry))
                            .size_full()
                            .px(margin(cx))
                            .pt_4(),
                    ),
            )
            .into_any_element()
    }
}
