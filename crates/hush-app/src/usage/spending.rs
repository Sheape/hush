//! The Cost and Tokens tabs: asks every daemon for the period, once, and keeps the
//! bars, the totals and the table made from the answers.

use super::{
    chart::{Bars, Picked},
    choice::{Choice, Tab},
    days,
    ledger::{self, Ledger, Measure, Table},
    limits::note,
    summary, table,
};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    nav,
    prefs::Prefs,
    probe,
    ui::{Empty, ForFingers as _, MascotKind, Mood, margin},
};
use gpui_kit::{
    component::{ActiveTheme as _, button::Button, v_flex},
    prelude::*,
    *,
};
use hush_core::{harness::HarnessKind, time::Timestamp};
use hush_protocol::Response;
use jiff::{civil::Date, tz::TimeZone};
use std::{collections::HashSet, time::Duration};

/// Agents report usage many times a minute; the history is asked for less often.
const PACE: Duration = Duration::from_secs(5);
/// What comes before the table's lines in the list: the summary and the table's head.
const ABOVE: usize = 2;

pub struct SpendingTab {
    pub(super) choice: Choice,
    pub(super) ledger: Option<Ledger>,
    /// Everything the choice lets through.
    pub(super) whole: Table,
    /// The same for the picked day.
    pub(super) shown: Table,
    pub(super) day: Option<Date>,
    pub(super) bars: Entity<Bars>,
    /// What a screen reader says about the picked day. Only set when it is picked, or it
    /// would speak up whenever an agent spends something.
    pub(super) spoken: SharedString,
    /// Daemons whose usage is not in the sums, and why.
    absent: Vec<String>,
    list: ListState,
    active: bool,
    /// There is something newer than the ledger.
    stale: bool,
    asking: Option<Task<()>>,
    _midnight: Task<()>,
    _subscriptions: [Subscription; 4],
}

impl SpendingTab {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let bars = cx.new(Bars::new);
        Self {
            choice: Choice::load(cx),
            ledger: None,
            whole: Table::default(),
            shown: Table::default(),
            day: None,
            spoken: SharedString::default(),
            absent: Vec::new(),
            list: ListState::new(ABOVE, ListAlignment::Top, px(200.))
                .with_uniform_item_height(table::ROW),
            active: false,
            stale: true,
            asking: None,
            _midnight: Task::ready(()),
            _subscriptions: [
                cx.observe_global::<Prefs>(|this, cx| this.follow(cx)),
                cx.subscribe(&bars, |this, _, picked: &Picked, cx| {
                    let day = picked.0.and_then(|at| Some(*this.days().get(at)?));
                    this.pick(day, cx);
                }),
                fleet::on_change([Topic::Usage, Topic::Status], cx, |this, changed, cx| {
                    this.stale = true;
                    let soon = changed.changes.touches(Topic::Status);
                    this.ask(if soon { Duration::ZERO } else { PACE }, cx);
                }),
                // Names.
                fleet::on_change([Topic::Projects, Topic::Threads], cx, |this, _, cx| {
                    if this.active {
                        cx.notify();
                    }
                }),
            ],
            bars,
        }
    }

    /// Whether it is on screen. Nothing is asked for while it is not.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active && !self.active {
            self.active = true;
            self.ask(Duration::ZERO, cx);
            cx.notify();
        }
        self.active = active;
    }

    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        self.asking = None;
        self.ask(Duration::ZERO, cx);
    }

    pub fn harnesses(&self) -> impl Iterator<Item = HarnessKind> {
        self.ledger.iter().flat_map(Ledger::harnesses)
    }

    pub fn measure(&self) -> Measure {
        match self.choice.tab {
            Tab::Tokens => Measure::Tokens,
            _ => Measure::Cost,
        }
    }

    pub fn days(&self) -> &[Date] {
        self.ledger.as_ref().map_or(&[], |ledger| &ledger.days)
    }

    /// Show one day, or all of them.
    pub fn pick(&mut self, day: Option<Date>, cx: &mut Context<Self>) {
        if self.day != day {
            self.day = day;
            self.add_up(cx);
            let words = self.bars.read(cx).selected_in_words();
            self.spoken = words.unwrap_or("All days".into());
        }
    }

    /// Move the picked day; from none, start at the end that is nearest to go.
    pub fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let days = self.days();
        let Some(last) = days.len().checked_sub(1) else {
            return;
        };
        let at = self.day.and_then(|day| days.iter().position(|d| *d == day));
        let next = match at {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        self.pick(Some(days[next]), cx);
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let choice = Choice::load(cx);
        if self.choice == choice {
            return;
        }
        let period = std::mem::replace(&mut self.choice, choice).period;
        if period != self.choice.period {
            self.refresh(cx);
        }
        self.add_up(cx);
    }

    fn ask(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if !self.active || !self.stale || self.asking.is_some() {
            return;
        }
        self.asking = Some(cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let Ok((days, calls)) = this.update(cx, |this, cx| {
                this.stale = false;
                this.calls(cx)
            }) else {
                return;
            };
            let (mut answers, mut absent) = (Vec::new(), Vec::new());
            for (name, calls) in calls {
                match rows(calls).await {
                    Ok(rows) => answers.push(rows),
                    Err(why) => absent.push(format!("{name}: {why}")),
                }
            }
            let ledger = cx
                .background_spawn(async move { Ledger::new(days, answers) })
                .await;
            let _ = this.update(cx, |this, cx| this.receive(ledger, absent, cx));
        }));
        cx.notify();
    }

    /// The same questions to every daemon that can answer.
    fn calls(&self, cx: &mut Context<Self>) -> (Vec<Date>, Vec<(String, Vec<Call>)>) {
        let zone = TimeZone::system();
        let days = self.choice.period.ending(Timestamp::now(), &zone);
        let queries = ledger::queries(&days, &zone);
        let calls = super::reachable(cx)
            .into_iter()
            .map(|daemon| {
                let machine = cx.fleet().machine_of(daemon).map(|m| m.name.clone());
                let calls = queries.iter().map(|query| {
                    let request = hush_protocol::Request::Usage(query.clone());
                    cx.call(daemon, request)
                });
                let calls = calls.collect();
                (machine.unwrap_or("A machine".into()), calls)
            })
            .collect();
        (days, calls)
    }

    fn receive(&mut self, mut ledger: Ledger, absent: Vec<String>, cx: &mut Context<Self>) {
        {
            let fleet = cx.fleet();
            ledger.forget(
                |project| fleet.project(project).is_some(),
                |thread| fleet.thread(thread).is_some(),
            );
        }
        self.asking = None;
        self.absent = absent;
        if let Some(today) = ledger.days.last() {
            let ends = days::day_end(*today, &TimeZone::system());
            let left = ends.since(Timestamp::now());
            self._midnight = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |this, cx| {
                    this.stale = true;
                    this.ask(Duration::ZERO, cx);
                });
            });
        }
        self.ledger = Some(ledger);
        self.add_up(cx);
        // Something may have happened meanwhile.
        self.ask(PACE, cx);
    }

    /// Bring the sums in line with the ledger and the choice.
    fn add_up(&mut self, cx: &mut Context<Self>) {
        let (measure, choice) = (self.measure(), &self.choice);
        let Some(ledger) = &self.ledger else {
            return;
        };
        let at = |day: Date| ledger.days.iter().position(|d| *d == day);
        let day = self.day.and_then(at);
        if day.is_none() {
            self.day = None; // it has left the period
        }
        let (group, filter) = (choice.group, choice.filter());
        self.whole = ledger.table(group, measure, filter, None);
        self.shown = match day {
            Some(_) => ledger.table(group, measure, filter, day),
            None => self.whole.clone(),
        };
        let chart = ledger.chart(group, filter, &self.whole);
        let mixed = measure == Measure::Cost && summary::kinds(&self.whole.total).count() > 1;
        self.bars.update(cx, |bars, cx| {
            bars.show(&ledger.days, chart, measure, mixed, cx);
            bars.select(day, cx);
        });
        let lines = self.shown.lines.len().max(1);
        let known = self.list.item_count();
        self.list.splice(0..known, ABOVE + lines);
        cx.notify();
    }

    fn item(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let content = match at {
            0 => summary::summary(self, window, cx).into_any_element(),
            1 => table::head(self, cx).into_any_element(),
            _ => table::line(self, at - ABOVE, cx),
        };
        div()
            .w_full()
            .max_w(px(1200.))
            .px(margin(cx))
            .child(content)
            .into_any_element()
    }

    /// Why sums may be too small.
    pub(super) fn notes(&self, cx: &App) -> Vec<AnyElement> {
        let mut notes: Vec<String> = Vec::new();
        for name in super::unreachable(cx) {
            notes.push(format!(
                "{name} is not connected, so its usage is missing here."
            ));
        }
        for why in &self.absent {
            notes.push(format!(
                "{why} Its usage is missing here. Refresh to try again."
            ));
        }
        let notes = notes.into_iter();
        notes.map(|n| note(n, cx).into_any_element()).collect()
    }
}

type Call = Task<Result<Response, hush_protocol::Failure>>;

/// All the rows of one daemon, or none of them.
async fn rows(calls: Vec<Call>) -> Result<Vec<hush_protocol::usage::Row>, String> {
    let mut all = Vec::new();
    for call in calls {
        match call.await {
            Ok(Response::Usage { rows }) => all.extend(rows),
            Ok(_) => return Err("The answer was not understood.".into()),
            Err(failure) => return Err(failure.message),
        }
    }
    Ok(all)
}

impl Render for SpendingTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("spending", cx);
        let Some(ledger) = &self.ledger else {
            return waiting(cx).into_any_element();
        };
        if self.whole.lines.is_empty() {
            if !ledger.is_empty() {
                return super::nothing_matches(cx).into_any_element();
            }
            let notes = self.notes(cx);
            let days = self.choice.period.days();
            return v_flex()
                .size_full()
                .child(v_flex().px(margin(cx)).gap_2().children(notes))
                .child(
                    div().flex_1().min_h_0().child(
                        Empty::new(format!("Nothing spent in {days} days"))
                            .mascot(MascotKind::HermitCrab, Mood::Asleep)
                            .detail("Once an agent has worked, its tokens and cost appear here.")
                            .action(
                                Button::new("usage-new-thread")
                                    .for_fingers(cx)
                                    .label("New thread")
                                    .on_click(|_, _, cx| nav::go(nav::Route::NewThread, cx)),
                            ),
                    ),
                )
                .into_any_element();
        }
        let this = cx.entity();
        div()
            .id("spending")
            .size_full()
            .child(
                list(self.list.clone(), move |at, window, cx| {
                    this.update(cx, |this, cx| this.item(at, window, cx))
                })
                .size_full(),
            )
            .into_any_element()
    }
}

/// Words for a machine that takes its time; most answer before they appear.
fn waiting(cx: &App) -> impl IntoElement {
    let delayed = Animation::new(Duration::from_millis(800));
    div()
        .px(margin(cx))
        .pt_2()
        .text_color(cx.theme().muted_foreground)
        .child("Asking your machines what was spent...")
        .with_animation("usage-waiting", delayed, |this, t| {
            this.opacity((t * 2. - 1.).max(0.))
        })
}

/// Daemons to ask, each machine once however often it is paired.
pub(super) fn distinct(cx: &App, online: bool) -> Vec<(fleet::DaemonId, Option<String>)> {
    let fleet = cx.fleet();
    let daemons = cx.daemons();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    // Connected ones first, so that a machine reached one way is not missing the other.
    for wanted in [true, false] {
        for daemon in daemons.read(cx).list() {
            if daemon.is_online() != wanted {
                continue;
            }
            let machine = fleet.machine_of(daemon.id);
            let id = machine.map(|m| m.id);
            let id = id.or(daemon.paired.as_ref().map(|p| p.machine));
            if id.is_none_or(|id| seen.insert(id)) && wanted == online {
                found.push((daemon.id, machine.map(|m| m.name.clone())));
            }
        }
    }
    found
}
