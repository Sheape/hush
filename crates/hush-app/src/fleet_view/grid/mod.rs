//! The cores of one machine: who holds them, what runs on them, and claiming them by
//! mouse or keyboard. Painted as one element, because many machines change every second.

mod details;
pub mod layout;
pub mod load;
mod paint;

use super::marks::Mark;
use crate::{
    bind,
    fleet::{DaemonId, FleetExt as _},
    probe, ui,
};
use details::Claiming;
use gpui_kit::{prelude::*, *};
use hush_core::{
    fleet::{Core, MachineInfo, MachineStatus},
    ids::{AgentId, LeaseId, MachineId},
};
use layout::{Layout, Step, layout};
use load::Parts;
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// How long the levels take to reach a new reading.
const EASE: Duration = Duration::from_millis(300);
/// A pointer on its way across the page should not set off every machine.
const HOVER: Duration = Duration::from_millis(140);

const CONTEXT: &str = "CoreGrid";
actions!(core_grid, [SelectAll, Open, Close]);

/// Move to the next cell, or stretch the selection to it.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = core_grid, no_json)]
struct Walk {
    step: Step,
    extend: bool,
}

pub(super) fn init(cx: &mut App) {
    for (key, step) in [
        ("left", Step::Left),
        ("right", Step::Right),
        ("up", Step::Up),
        ("down", Step::Down),
    ] {
        let walk = |extend| Walk { step, extend };
        bind(key, walk(false), Some(CONTEXT), cx);
        bind(&format!("shift-{key}"), walk(true), Some(CONTEXT), cx);
    }
    bind("secondary-a", SelectAll, Some(CONTEXT), cx);
    bind("enter", Open, Some(CONTEXT), cx);
    bind("space", Open, Some(CONTEXT), cx);
    bind("escape", Close, Some(CONTEXT), cx);
}

/// The claim on a core.
#[derive(Clone)]
struct Holder {
    lease: LeaseId,
    seed: Option<u64>,
    mark: Mark,
}

pub struct CoreGrid {
    machine: MachineId,
    daemon: DaemonId,
    info: Option<Rc<MachineInfo>>,
    /// By position in [`MachineInfo::cores`], like the loads.
    holders: Vec<Option<Holder>>,
    /// Empty until the machine has reported its cores.
    now: Vec<Parts>,
    before: Vec<Parts>,
    changed: Option<Instant>,
    /// As laid out last, for where the pointer is and where the details go.
    layout: Rc<Layout>,
    width: Pixels,
    hovered: Option<usize>,
    /// The details of the hovered core are shown.
    lingered: bool,
    _linger: Option<Task<()>>,
    /// Where the keyboard is, and the other end of what it or a drag selects.
    cursor: usize,
    anchor: Option<usize>,
    /// The keyboard has moved the cursor, so its core's details are shown.
    walked: bool,
    dragging: bool,
    /// The details stay and offer what can be done.
    claiming: Option<Claiming>,
    focus: FocusHandle,
    _blur: Subscription,
}

impl CoreGrid {
    pub fn new(machine: MachineId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true).tab_index(0);
        // The details are inside, so moving on to them does not count.
        let _blur = cx.on_focus_out(&focus, window, |this, _, _, cx| this.shut(cx));
        let mut grid = Self {
            machine,
            daemon: DaemonId::LOCAL,
            info: None,
            holders: Vec::new(),
            now: Vec::new(),
            before: Vec::new(),
            changed: None,
            layout: Rc::default(),
            width: px(0.),
            hovered: None,
            lingered: false,
            _linger: None,
            cursor: 0,
            anchor: None,
            walked: false,
            dragging: false,
            claiming: None,
            focus,
            _blur,
        };
        grid.refresh(cx);
        grid
    }

    /// Whether there is a reading to show.
    pub fn is_measured(&self) -> bool {
        !self.now.is_empty()
    }

    /// Take over the newest reading and claims. The page calls this for all machines at
    /// once, so that they move together.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let fleet = cx.fleet();
        let Some(machine) = fleet.machine(self.machine) else {
            return;
        };
        let online = machine.online && machine.status == MachineStatus::Online;
        let daemon = machine.daemon;
        let info = machine.info.clone();
        let sample = fleet.samples(self.machine).and_then(|s| s.back());
        let now = match (&info, sample) {
            (Some(info), Some(sample)) if online => load::split(info, sample),
            _ => Vec::new(),
        };
        let mut holders = vec![None; info.as_ref().map_or(0, |i| i.cores.len())];
        for lease in fleet.leases().filter(|l| l.machine == self.machine) {
            let holder = Holder {
                lease: lease.id,
                seed: fleet.agent(lease.agent).map(|a| a.persona.avatar_seed),
                mark: Mark::of(lease.agent, cx),
            };
            let cores = info.iter().flat_map(|i| &i.cores).enumerate();
            for (at, _) in cores.filter(|(_, core)| lease.cores.contains(core.index)) {
                holders[at] = Some(holder.clone());
            }
        }
        drop(fleet);
        if now != self.now {
            self.before = std::mem::replace(&mut self.now, now);
            self.changed = Some(cx.background_executor().now());
        }
        if self.info.as_deref() != info.as_ref() {
            self.info = info.map(Rc::new);
            self.lay_out(self.width);
            self.cursor = 0;
            self.anchor = None;
        }
        self.daemon = daemon;
        self.holders = holders;
        cx.notify();
    }

    fn cores(&self) -> &[Core] {
        self.info.as_ref().map_or(&[], |info| &info.cores)
    }

    fn lay_out(&mut self, width: Pixels) -> Rc<Layout> {
        self.width = width;
        self.layout = Rc::new(layout(self.cores(), width));
        self.layout.clone()
    }

    /// The layout at a width, kept until the width changes.
    fn layout_for(&mut self, width: Pixels) -> Rc<Layout> {
        if width == self.width && !self.layout.cells.is_empty() {
            self.layout.clone()
        } else {
            self.lay_out(width)
        }
    }

    fn holder(&self, place: usize) -> Option<&Holder> {
        self.holders
            .get(self.layout.cells.get(place)?.core)?
            .as_ref()
    }

    /// The free cores that are selected, as places in the layout.
    fn selected(&self) -> Vec<usize> {
        let Some(anchor) = self.anchor else {
            return Vec::new();
        };
        let free = |core: usize| self.holders.get(core).is_some_and(Option::is_none);
        self.layout.select(anchor, self.cursor, free)
    }

    // Gestures ---------------------------------------------------------------------

    fn hover(&mut self, place: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered == place {
            return;
        }
        self.hovered = place;
        if place.is_none() {
            self.lingered = false;
            self._linger = None;
        } else if !self.lingered && self._linger.is_none() {
            self._linger = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOVER).await;
                let _ = this.update(cx, |this, cx| {
                    this._linger = None;
                    this.lingered = this.hovered.is_some();
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn press(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.claiming = None;
        self.focus.focus(window, cx);
        self.cursor = place;
        self.anchor = Some(place);
        self.walked = false;
        self.dragging = true;
        cx.notify();
    }

    fn drag(&mut self, place: usize, cx: &mut Context<Self>) {
        if self.cursor != place {
            self.cursor = place;
            cx.notify();
        }
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging = false;
        self.open(window, cx);
    }

    fn walk(&mut self, walk: &Walk, window: &Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return cx.propagate(); // a button of the details has it
        }
        let from = self.cursor;
        self.claiming = None;
        self.cursor = self.layout.step(from, walk.step);
        self.anchor = walk.extend.then(|| self.anchor.unwrap_or(from));
        self.walked = true;
        cx.notify();
    }

    /// Offer what can be done with the selection, or with the core under the cursor.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.cells.is_empty() {
            return;
        }
        let single = self.anchor.is_none_or(|anchor| anchor == self.cursor);
        self.anchor.get_or_insert(self.cursor);
        self.claiming = if single && self.holder(self.cursor).is_some() {
            self.anchor = None;
            Some(Claiming::held(window, cx))
        } else {
            let places = self.selected();
            (!places.is_empty()).then(|| Claiming::free(places, window, cx))
        };
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.claiming.is_none() && self.anchor.is_none() && !self.walked {
            return cx.propagate();
        }
        self.shut(cx);
        self.focus.focus(window, cx);
    }

    fn shut(&mut self, cx: &mut Context<Self>) {
        self.claiming = None;
        self.anchor = None;
        self.walked = false;
        // The pointer may rest on a core still. That is no wish to read about it.
        self.lingered = false;
        self.dragging = false;
        cx.notify();
    }

    /// 0 when a reading has just come, 1 when the levels have arrived there.
    fn progress(&self, cx: &App) -> f32 {
        let Some(changed) = self.changed.filter(|_| !cx.reduce_motion()) else {
            return 1.;
        };
        let passed = cx.background_executor().now().duration_since(changed);
        let t = (passed.as_secs_f32() / EASE.as_secs_f32()).min(1.);
        1. - (1. - t).powi(3)
    }
}

impl Focusable for CoreGrid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CoreGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("core_grid", cx);
        let progress = self.progress(cx);
        if progress < 1. {
            window.request_animation_frame();
        }
        let mut faces: Vec<(LeaseId, Option<Arc<RenderImage>>)> = Vec::new();
        for holder in self.holders.iter().flatten() {
            if !faces.iter().any(|(lease, _)| *lease == holder.lease) {
                let face = holder
                    .seed
                    .and_then(|seed| ui::face(seed, px(20.), window, cx));
                faces.push((holder.lease, face));
            }
        }
        let label = self.info.as_ref().map(|info| {
            let held = self.holders.iter().flatten().count();
            format!("{} cores, {held} claimed", info.cores.len())
        });
        div()
            .id(("cores", self.machine.as_uuid().as_u128() as u64))
            .role(Role::Grid)
            .aria_label(label.unwrap_or_default())
            .test_support()
            .relative()
            .w_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, walk: &Walk, window, cx| this.walk(walk, window, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.claiming = None;
                this.anchor = Some(0);
                this.cursor = this.layout.cells.len().saturating_sub(1);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Open, window, cx| {
                if this.focus.is_focused(window) {
                    this.open(window, cx);
                } else {
                    cx.propagate(); // to the focused button of the details
                }
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close(window, cx)))
            .child(paint::GridElement {
                grid: cx.entity(),
                faces,
                progress,
            })
            .children(self.details(window, cx))
    }
}

/// The agents that hold cores of a machine or use some of it right now.
pub(super) fn agents_on(machine: MachineId, cx: &App) -> Vec<AgentId> {
    let fleet = cx.fleet();
    let holders = fleet.leases().filter(|l| l.machine == machine);
    let mut agents: Vec<AgentId> = holders.map(|l| l.agent).collect();
    let sample = fleet.samples(machine).and_then(|s| s.back());
    agents.extend(sample.iter().flat_map(|s| s.agents.iter().map(|a| a.agent)));
    agents.sort();
    agents.dedup();
    agents
}
