//! What differs, at a glance and in full: the matrix, then every machine's changes.

use super::{
    change::{self, choice, verb},
    daemon_name,
    matrix::{Cell, Installed, Matrix, Row, SUBJECTS},
    model::{Config, Count, Notice},
    name_of,
    review::Review,
};
use crate::{
    fleet::{self, DaemonId, FleetExt as _, Topic},
    probe,
    theme::ActiveHush as _,
    ui::{Ago, CodeBlock, Mascot, MascotKind, Mood, fmt},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    harness::HarnessKind,
    ids::MachineId,
    sync::{ChangeId, Run, Step, StepState, Subject},
};
use hush_protocol::sync::Change;
use std::collections::BTreeSet;

actions!(config_overview, [Up, Down, Left, Right, Open, Pick]);

/// Rows of one kind that are the same everywhere are shown up to this many.
const FEW: usize = 4;
const NAME: Pixels = px(168.);
/// Room for two versions and an arrow.
const COLUMN: Pixels = px(116.);
/// The content does not get wider than is good to read.
const WIDEST: Pixels = px(920.);

pub(super) fn init(cx: &mut App) {
    let context = Some("ConfigOverview");
    crate::bind("up", Up, context, cx);
    crate::bind("down", Down, context, cx);
    crate::bind("left", Left, context, cx);
    crate::bind("right", Right, context, cx);
    crate::bind("enter", Open, context, cx);
    crate::bind("space", Pick, context, cx);
}

/// Show where the manifest speaks of this.
pub struct Find {
    pub subject: Subject,
    pub harness: Option<HarnessKind>,
    pub name: String,
}

/// One line of the list. Two equal lines look alike as long as the plan is the same.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    Headline,
    /// The plan is about the saved manifest, not the one in the editor.
    Unsaved,
    Notice(usize),
    /// A machine that nothing is known about, and why.
    LeftOut(usize),
    Imported(usize),
    Report,
    /// Its daemon went away or stopped in the middle.
    Broken(DaemonId),
    Step(DaemonId, usize),
    Columns,
    Group(Subject),
    Row(usize),
    Quiet {
        subject: Subject,
        count: usize,
        open: bool,
    },
    Machine(usize),
    Note(usize, usize),
    Change {
        machine: usize,
        change: usize,
        open: bool,
    },
}

/// Where the keyboard is, whatever line that is on.
#[derive(Debug, Clone, PartialEq)]
enum Spot {
    Row(Subject, String),
    Change(MachineId, ChangeId),
}

pub struct Overview {
    config: Entity<Config>,
    installed: Installed,
    matrix: Matrix,
    lines: Vec<Line>,
    list: ListState,
    /// Shared by all rows of the matrix, so that they move together.
    across: ScrollHandle,
    /// Whether there are more machines than fit.
    overflows: bool,
    open: BTreeSet<(MachineId, ChangeId)>,
    unfolded: Vec<Subject>,
    spot: Option<Spot>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Find> for Overview {}

impl Overview {
    pub fn new(config: Entity<Config>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            _subscriptions: [
                cx.observe(&config, |this, _, cx| this.lay_out(cx)),
                fleet::on_change([Topic::Machines], cx, |this, _, cx| this.lay_out(cx)),
            ],
            config,
            installed: Installed::new(),
            matrix: Matrix::default(),
            lines: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(300.)),
            across: ScrollHandle::new(),
            overflows: false,
            open: BTreeSet::new(),
            unfolded: Vec::new(),
            spot: None,
            focus: cx.focus_handle(),
        };
        this.lay_out(cx);
        this
    }

    fn review<'a>(&self, cx: &'a App) -> Option<&'a Review> {
        self.config.read(cx).review.as_ref()
    }

    /// Work out the lines. Those that stay keep their place on screen.
    fn lay_out(&mut self, cx: &mut Context<Self>) {
        self.installed = installed(cx);
        self.matrix = self
            .review(cx)
            .map(|review| Matrix::new(review.machines(), &self.installed))
            .unwrap_or_default();
        let lines = self.lines(cx);
        let same = |(a, b): &(&Line, &Line)| a == b;
        let (old, new) = (&self.lines, &lines);
        let before = old.iter().zip(new).take_while(same).count();
        let left = old.len().min(new.len()) - before;
        let after = old.iter().rev().zip(new.iter().rev()).take(left);
        let after = after.take_while(same).count();
        let (replaced, by) = (before..old.len() - after, new.len() - after - before);
        self.list.splice(replaced, by);
        // A line of the same kind may say more or less than before.
        self.list.remeasure();
        let told = |lines: &[Line]| {
            lines
                .iter()
                .any(|l| matches!(l, Line::Report | Line::Notice(_)))
        };
        let news = told(&lines) && !told(&self.lines);
        self.lines = lines;
        if news {
            // What came of it is at the top, and was asked for.
            self.list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let config = self.config.read(cx);
        let mut lines = Vec::new();
        lines.extend((0..config.notices.len()).map(Line::Notice));
        let fleet = cx.fleet();
        let runs = config.runs(&fleet);
        if !runs.is_empty() {
            lines.push(Line::Report);
            let broken = runs.iter().filter(|run| broken(run, run.online).is_some());
            lines.extend(broken.map(|run| Line::Broken(run.daemon)));
            let steps = runs.iter().flat_map(|run| {
                let steps = run.steps.iter().enumerate();
                steps.map(|(at, step)| (Line::Step(run.daemon, at), &step.state))
            });
            let mut steps: Vec<_> = steps.collect();
            // Nothing moves about while it goes on. Then what needs the user comes first.
            if runs.iter().all(|run| run.ended_at.is_some()) {
                steps.sort_by_key(|(_, state)| match state {
                    StepState::Failed { .. } => 0,
                    StepState::Skipped { .. } => 1,
                    _ => 2,
                });
            }
            lines.extend(steps.into_iter().map(|(line, _)| line));
        }
        lines.extend((0..config.import_notes.len()).map(Line::Imported));
        let Some(review) = &config.review else {
            return lines;
        };
        lines.push(Line::Headline);
        lines.extend(config.is_edited().then_some(Line::Unsaved));
        let parts = review.machines().enumerate();
        let left_out = parts.filter(|(_, part)| part.error.is_some());
        lines.extend(left_out.map(|(at, _)| Line::LeftOut(at)));
        if !self.matrix.rows.is_empty() {
            lines.push(Line::Columns);
        }
        for subject in SUBJECTS {
            let rows = self.matrix.rows.iter().enumerate();
            let rows: Vec<_> = rows.filter(|(_, row)| row.subject == subject).collect();
            if rows.is_empty() {
                continue;
            }
            lines.push(Line::Group(subject));
            let quiet = rows.iter().filter(|(_, row)| !row.differs()).count();
            let open = quiet <= FEW || self.unfolded.contains(&subject);
            let shown = rows.iter().filter(|(_, row)| open || row.differs());
            lines.extend(shown.map(|(at, _)| Line::Row(*at)));
            lines.extend((quiet > FEW).then_some(Line::Quiet {
                subject,
                count: quiet,
                open,
            }));
        }
        for (machine, part) in review.machines().enumerate() {
            if part.error.is_some() || (part.notes.is_empty() && part.changes.is_empty()) {
                continue;
            }
            lines.push(Line::Machine(machine));
            let changes = part.changes.iter().enumerate();
            lines.extend(changes.map(|(change, it)| Line::Change {
                machine,
                change,
                open: self.open.contains(&(part.machine, it.id.clone())),
            }));
            lines.extend((0..part.notes.len()).map(|note| Line::Note(machine, note)));
        }
        lines
    }

    fn change<'a>(
        &self,
        machine: usize,
        change: usize,
        cx: &'a App,
    ) -> Option<(MachineId, &'a Change)> {
        let part = self.review(cx)?.machines().nth(machine)?;
        Some((part.machine, part.changes.get(change)?))
    }

    // The keyboard.

    fn spot_of(&self, line: &Line, cx: &App) -> Option<Spot> {
        match line {
            Line::Row(at) => {
                let row = self.matrix.rows.get(*at)?;
                Some(Spot::Row(row.subject, row.name.clone()))
            }
            Line::Change {
                machine, change, ..
            } => {
                let (machine, change) = self.change(*machine, *change, cx)?;
                Some(Spot::Change(machine, change.id.clone()))
            }
            _ => None,
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let spots: Vec<(usize, Spot)> = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(at, line)| Some((at, self.spot_of(line, cx)?)))
            .collect();
        let now = spots
            .iter()
            .position(|(_, spot)| Some(spot) == self.spot.as_ref());
        let next = match now {
            None if forward => 0,
            None => spots.len().saturating_sub(1),
            Some(at) if forward => (at + 1).min(spots.len() - 1),
            Some(at) => at.saturating_sub(1),
        };
        if let Some((line, spot)) = spots.into_iter().nth(next) {
            self.list.scroll_to_reveal_item(line);
            self.spot = Some(spot);
            cx.notify();
        }
    }

    /// Bring the next machine to the left or right into view.
    fn slide(&mut self, right: bool, cx: &mut Context<Self>) {
        let mut offset = self.across.offset();
        let by = if right { -COLUMN } else { COLUMN };
        offset.x = (offset.x + by).clamp(-self.across.max_offset().x, px(0.));
        self.across.set_offset(offset);
        cx.notify();
    }

    fn act(&mut self, cx: &mut Context<Self>) {
        match self.spot.clone() {
            Some(Spot::Change(machine, change)) => self.toggle(machine, change, cx),
            Some(Spot::Row(subject, name)) => {
                let mut rows = self.matrix.rows.iter();
                if let Some(row) = rows.find(|r| r.subject == subject && r.name == name) {
                    cx.emit(find(row));
                }
            }
            None => {}
        }
    }

    fn toggle_pick(&mut self, cx: &mut Context<Self>) {
        let Some(Spot::Change(machine, change)) = self.spot.clone() else {
            return;
        };
        self.config.update(cx, |config, cx| {
            let review = config.review.as_ref();
            let picked = review.is_some_and(|r| r.is_picked(machine, &change));
            config.pick(machine, &change, !picked, cx);
        });
    }

    fn toggle(&mut self, machine: MachineId, change: ChangeId, cx: &mut Context<Self>) {
        let key = (machine, change);
        if !self.open.remove(&key) {
            self.open.insert(key);
        }
        self.lay_out(cx);
    }

    /// Go to the first of these changes and open it.
    fn show(&mut self, machine: usize, changes: &[usize], cx: &mut Context<Self>) {
        let Some(first) = changes.first() else {
            return;
        };
        let Some((id, change)) = self.change(machine, *first, cx) else {
            return;
        };
        let key = (id, change.id.clone());
        self.spot = Some(Spot::Change(id, key.1.clone()));
        self.open.insert(key);
        self.lay_out(cx);
        let wanted = |line: &Line| matches!(line, Line::Change { machine: m, change: c, .. } if (m, c) == (&machine, first));
        if let Some(at) = self.lines.iter().position(wanted) {
            // Not only just inside: what it opens to should be seen too.
            self.list.scroll_to(ListOffset {
                item_ix: at.saturating_sub(1),
                offset_in_item: px(0.),
            });
        }
    }

    /// How wide the matrix is, is known once the list is laid out.
    fn look_for_overflow(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, across, before) = (cx.entity().downgrade(), self.across.clone(), self.overflows);
        let look = move |_, window: &mut Window, cx: &mut App| {
            let now = across.max_offset().x > px(0.);
            if now != before {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.overflows = now;
                        cx.notify();
                    });
                });
            }
        };
        canvas(look, |_, _, _, _| {}).absolute().size_0()
    }

    // The lines.

    fn line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(at).cloned() else {
            return div().into_any_element();
        };
        let here = self.focus.is_focused(window)
            && self.spot.is_some()
            && self.spot_of(&line, cx) == self.spot;
        let inner = match line {
            Line::Headline => self.headline(cx),
            Line::Unsaved => strip(
                IconName::Pencil,
                cx.theme().muted_foreground,
                "Your unsaved edits are not part of this yet.",
                cx,
            )
            .into_any_element(),
            Line::Notice(at) => self.notice(at, cx),
            Line::Imported(at) => {
                let note = self.config.read(cx).import_notes.get(at).cloned();
                note_line(note.unwrap_or_default(), cx).into_any_element()
            }
            Line::Report => self.report(cx),
            Line::Broken(daemon) => self.broken(daemon, cx),
            Line::Step(daemon, at) => self.step_line(daemon, at, cx),
            Line::Columns => self.columns(cx),
            Line::Group(subject) => heading(group(subject), cx).into_any_element(),
            Line::Row(at) => self.row(at, here, cx),
            Line::Quiet {
                subject,
                count,
                open,
            } => self.quiet(subject, count, open, cx),
            Line::Machine(at) => self.machine(at, cx),
            Line::LeftOut(at) => self.left_out(at, cx),
            Line::Note(machine, note) => {
                let review = self.review(cx);
                let part = review.and_then(|r| r.machines().nth(machine));
                let note = part.and_then(|part| part.notes.get(note)).cloned();
                note_line(note.unwrap_or_default(), cx).into_any_element()
            }
            Line::Change {
                machine,
                change,
                open,
            } => self.change_line(machine, change, open, here, cx),
        };
        h_flex()
            .w_full()
            .px_4()
            .justify_center()
            .child(div().w_full().max_w(WIDEST).child(inner))
            .into_any_element()
    }

    fn headline(&self, cx: &App) -> AnyElement {
        let Some(review) = self.review(cx) else {
            return div().into_any_element();
        };
        let accepted = review.accept();
        let count = review.machines().count();
        let all_seen = review.machines().all(|part| part.error.is_none());
        let open = match (accepted.total(), accepted.kept) {
            (_, 0) => None,
            (0, 1) => Some("1 change needs".into()),
            (0, n) => Some(format!("{n} changes need")),
            (_, 1) => Some("1 more needs".into()),
            (_, n) => Some(format!("{n} more need")),
        };
        let title = match accepted.total() {
            0 if accepted.kept == 0 && all_seen => match count {
                0 => "No machine to set up".into(),
                1 => "This machine is as the manifest says".into(),
                _ => "All machines are as the manifest says".into(),
            },
            0 => "Nothing to apply yet".into(),
            n => format!(
                "{} for {}",
                fmt::plural(n, "change"),
                fmt::plural(accepted.counts.len(), "machine")
            ),
        };
        v_flex()
            .pt_4()
            .pb_2()
            .child(div().text_base().font_semibold().child(title))
            .children(open.map(|open| {
                div().text_color(cx.theme().muted_foreground).child(format!(
                    "{open} your choice: until then the machine keeps what it has."
                ))
            }))
            .into_any_element()
    }

    fn notice(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let (color, text) = match self.config.read(cx).notices.get(at) {
            Some(Notice::Outdated) => (
                cx.hush().failed,
                "Not applied: the plan changed while you were deciding. Look at it again.".into(),
            ),
            Some(Notice::Refused { by, changes, why }) => {
                let (name, changes) = (daemon_name(*by, cx), fmt::plural(*changes, "change"));
                let text = format!("Nothing was applied by hush on {name} ({changes}). {why}");
                (cx.hush().failed, text)
            }
            Some(Notice::Unknown { by, .. }) => {
                let name = daemon_name(*by, cx);
                let text = format!(
                    "No answer came from {name}, so it is not known whether its changes are \
                     being made. Check again to see what is left."
                );
                (cx.hush().waiting, text)
            }
            None => return div().into_any_element(),
        };
        strip(IconName::TriangleAlert, color, text, cx)
            .children((at == 0 && !self.is_applying(cx)).then(|| self.dismiss(cx)))
            .into_any_element()
    }

    fn is_applying(&self, cx: &App) -> bool {
        self.config.read(cx).applying.is_some()
    }

    fn dismiss(&self, cx: &mut Context<Self>) -> Button {
        Button::new("dismiss")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .accessibility_label("Hide this")
            .tooltip("Hide this")
            .on_click(cx.listener(|this, _, _, cx| {
                this.config.update(cx, |config, cx| config.dismiss(cx));
            }))
    }

    fn report(&self, cx: &mut Context<Self>) -> AnyElement {
        let config = self.config.read(cx);
        let fleet = cx.fleet();
        let runs = config.runs(&fleet);
        let mut count = Count::default();
        runs.iter().for_each(|run| count.add(run));
        let all = fmt::plural(count.tried(), "change");
        let title = match count {
            _ if runs.iter().any(|run| run.ended_at.is_none()) => {
                let over = count.done + count.failed;
                format!("{over} of {all} done")
            }
            Count {
                failed: 0, done: 0, ..
            } => "Nothing was applied".into(),
            Count { failed: 0, .. } => format!("{all} applied"),
            Count { failed, .. } => format!("{failed} of {all} failed"),
        };
        let skipped = (count.skipped > 0).then(|| faint(format!("{} skipped", count.skipped), cx));
        // It may be from last week, or from another device.
        let ended = runs.iter().filter_map(|run| run.ended_at).max();
        let ended = ended.filter(|_| runs.iter().all(|run| run.ended_at.is_some()));
        let ended = ended.map(|at| {
            let age = Ago::new("applied-ago", at);
            div().text_xs().text_color(cx.hush().faint).child(age)
        });
        // Once, and not from under what is still to come.
        let is_quiet = config.notices.is_empty() && config.applying.is_none();
        drop(runs);
        drop(fleet);
        h_flex()
            .pt_4()
            .pb_1()
            .gap_2()
            .child(div().text_base().font_semibold().child(title))
            .children(skipped)
            .children(ended)
            .child(div().flex_1())
            .children(is_quiet.then(|| self.dismiss(cx)))
            .into_any_element()
    }

    fn broken(&self, daemon: DaemonId, cx: &App) -> AnyElement {
        let fleet = cx.fleet();
        let run = fleet.runs().find(|run| run.daemon == daemon);
        let Some(why) = run.and_then(|run| broken(&run, run.online)) else {
            return div().into_any_element();
        };
        let text = format!("hush on {} {why}", daemon_name(daemon, cx));
        strip(IconName::TriangleAlert, cx.hush().waiting, text, cx).into_any_element()
    }

    fn step_line(&self, daemon: DaemonId, at: usize, cx: &App) -> AnyElement {
        let fleet = cx.fleet();
        let run = fleet.runs().find(|run| run.daemon == daemon);
        let Some((step, online)) = run.and_then(|run| Some((run.it.steps.get(at)?, run.online)))
        else {
            return div().into_any_element();
        };
        let machine = name_of(step.machine, cx);
        let (failed, quiet) = (cx.hush().failed, cx.hush().faint);
        let icon = |icon, color| Icon::new(icon).size(px(14.)).text_color(color);
        let icon = match &step.state {
            // Of one that is away, only what was last known.
            StepState::Running if online => Spinner::new().xsmall().into_any_element(),
            StepState::Running | StepState::Waiting => {
                icon(IconName::CircleDashed, quiet).into_any_element()
            }
            StepState::Done => icon(IconName::CircleCheck, cx.hush().added).into_any_element(),
            StepState::Failed { .. } => icon(IconName::CircleX, failed).into_any_element(),
            StepState::Skipped { .. } => icon(IconName::CircleMinus, quiet).into_any_element(),
        };
        let is_quiet = matches!(step.state, StepState::Waiting | StepState::Skipped { .. });
        let name = title(step.subject, step.harness, &step.name);
        let what = format!("{} {name}", verb(step.action));
        let muted = cx.theme().muted_foreground;
        // Beside it if there is room: of these there can be many.
        let skipped = match &step.state {
            StepState::Skipped { reason } => {
                Some(div().text_xs().text_color(muted).child(reason.clone()))
            }
            _ => None,
        };
        let failure = match &step.state {
            StepState::Failed { reason } => Some(self.failure(daemon, at, step, reason, cx)),
            _ => None,
        };
        v_flex()
            .id(SharedString::from(format!("step-{}-{at}", daemon.0)))
            .test_support()
            .py(px(5.))
            .gap_1()
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(h_flex().flex_none().h(rems(1.5)).w(px(14.)).child(icon))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap_x_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(is_quiet, |this| this.text_color(muted))
                                    .child(what),
                            )
                            .child(faint(format!("on {machine}"), cx))
                            .children(skipped),
                    ),
            )
            .children(failure.map(|failure| div().pl(px(22.)).child(failure)))
            .into_any_element()
    }

    /// Why it failed, and what to do.
    fn failure(
        &self,
        daemon: DaemonId,
        at: usize,
        step: &Step,
        reason: &str,
        cx: &App,
    ) -> AnyElement {
        let (runs, machine) = (change::runs(step.action), name_of(step.machine, cx));
        let next = match runs {
            true => format!("Run it yourself on {machine} to see more, then check again."),
            false => format!("Look at {} on {machine}, then check again.", step.target),
        };
        let command = runs.then(|| {
            let id = SharedString::from(format!("command-{}-{at}", daemon.0));
            CodeBlock::new(id, step.target.clone())
        });
        v_flex()
            .gap_2()
            .child(div().text_color(cx.hush().failed).child(reason.to_owned()))
            .child(div().text_color(cx.theme().muted_foreground).child(next))
            .children(command)
            .into_any_element()
    }

    fn across(&self, id: SharedString) -> Stateful<Div> {
        let mut cells = div()
            .id(id)
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.across);
        cells.style().restrict_scroll_to_axis = Some(true);
        cells
    }

    /// Room for every machine: a row that is only as wide as its box does not scroll.
    fn wide(&self) -> Div {
        let columns = COLUMN * self.matrix.machines.len();
        h_flex().flex_none().w(columns).min_w_full()
    }

    /// Says that there are more machines than fit, and goes to them.
    fn slider(&self, cx: &mut Context<Self>) -> Div {
        let count = faint(fmt::plural(self.matrix.machines.len(), "machine"), cx);
        let button = |id, icon, label: &'static str, right| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .accessibility_label(label)
                .tooltip(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.slide(right, cx);
                }))
        };
        h_flex()
            .w_full()
            .child(count)
            .child(div().flex_1())
            .child(button(
                "slide-left",
                IconName::ChevronLeft,
                "Machines to the left",
                false,
            ))
            .child(button(
                "slide-right",
                IconName::ChevronRight,
                "Machines to the right",
                true,
            ))
    }

    fn columns(&self, cx: &mut Context<Self>) -> AnyElement {
        let slider = self.overflows.then(|| self.slider(cx));
        let fleet = cx.fleet();
        let machines = self.matrix.machines.iter().map(|id| {
            let machine = fleet.machine(*id);
            let mascot = match &machine {
                Some(machine) => Mascot::of_machine(machine),
                None => Mascot::new(MascotKind::HermitCrab, Mood::Asleep),
            };
            let name = name_of(*id, cx);
            column()
                .gap(px(6.))
                .child(div().flex_none().child(mascot.size(px(20.))))
                .child(div().min_w_0().truncate().font_medium().child(name))
        });
        h_flex()
            .h(px(44.))
            .child(h_flex().flex_none().w(NAME).pr_3().children(slider))
            .child(
                self.across("columns".into())
                    .child(self.wide().children(machines)),
            )
            .into_any_element()
    }

    fn row(&self, at: usize, here: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.matrix.rows.get(at) else {
            return div().into_any_element();
        };
        let cells = row.cells.iter().enumerate();
        let cells: Vec<_> = cells
            .map(|(machine, cell)| self.cell(row, machine, cell, cx))
            .collect();
        let name = SharedString::from(row.name.clone());
        h_flex()
            .h(px(28.))
            .rounded(cx.theme().radius)
            .when(here, |this| this.bg(cx.theme().list_active))
            .child(
                h_flex()
                    .id(SharedString::from(format!(
                        "row-{:?}-{}",
                        row.subject, row.name
                    )))
                    .test_support()
                    .flex_none()
                    .w(NAME)
                    .h_full()
                    .pr_3()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|this| this.text_color(cx.theme().primary))
                    .child(change::icon(row.subject, row.harness, cx))
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .tooltip(move |window, cx| {
                        let text = format!("Find {name} in the manifest");
                        gpui_kit::component::tooltip::Tooltip::new(text).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(row) = this.matrix.rows.get(at) {
                            cx.emit(find(row));
                        }
                    })),
            )
            .child(
                self.across(format!("cells-{at}").into())
                    .h_full()
                    .child(self.wide().h_full().children(cells)),
            )
            .into_any_element()
    }

    fn cell(&self, row: &Row, machine: usize, cell: &Cell, cx: &mut Context<Self>) -> AnyElement {
        let quiet = cx.hush().faint;
        let id = self.matrix.machines[machine];
        let version = row.harness.and_then(|kind| {
            let known = self.installed.get(&id)?.get(&kind)?;
            Some(SharedString::from(known.clone()))
        });
        let column = column().h_full().gap(px(6.)).text_xs();
        match cell {
            Cell::Unknown => column.text_color(quiet).child("Not checked"),
            Cell::Absent => column
                .text_color(quiet)
                .child(version.unwrap_or_else(|| "–".into())),
            Cell::Agrees => column
                .text_color(cx.theme().muted_foreground)
                .child(
                    Icon::new(IconName::Check)
                        .size(px(13.))
                        .text_color(cx.hush().added),
                )
                .children(version),
            Cell::Differs(changes) => {
                let badges = self.badges(id, machine, changes, cx);
                let changes = changes.clone();
                return column
                    .child(
                        h_flex()
                            .id(SharedString::from(format!(
                                "cell-{:?}-{}-{machine}",
                                row.subject, row.name
                            )))
                            .test_support()
                            .gap(px(6.))
                            .cursor_pointer()
                            .hover(|this| this.opacity(0.8))
                            .children(badges)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show(machine, &changes, cx);
                            })),
                    )
                    .into_any_element();
            }
        }
        .into_any_element()
    }

    /// One badge if all of them say the same.
    fn badges(
        &self,
        id: MachineId,
        machine: usize,
        changes: &[usize],
        cx: &App,
    ) -> Option<AnyElement> {
        let review = self.review(cx)?;
        let changes: Vec<&Change> = changes
            .iter()
            .filter_map(|at| Some(self.change(machine, *at, cx)?.1))
            .collect();
        let first = *changes.first()?;
        let open = changes.iter().find(|c| !review.includes(id, c));
        if let Some(open) = open {
            return Some(change::badge(open, false, cx).into_any_element());
        }
        if changes.iter().any(|c| c.action != first.action) {
            let count = fmt::plural(changes.len(), "change");
            return Some(change::pill(count, cx.hush().done).into_any_element());
        }
        let color = change::color(first.action, cx);
        Some(match change::versions(first) {
            (Some(before), Some(after)) => h_flex()
                .gap_1()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(before.to_owned()),
                )
                .child(
                    Icon::new(IconName::ArrowRight)
                        .size(px(10.))
                        .text_color(cx.hush().faint),
                )
                .child(change::pill(after.to_owned(), color))
                .into_any_element(),
            _ => change::badge(first, true, cx).into_any_element(),
        })
    }

    fn quiet(
        &self,
        subject: Subject,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let all = self.matrix.rows.iter().filter(|row| row.subject == subject);
        let label = match (open, count == all.count()) {
            (true, true) => "Show less".into(),
            (true, false) => "Show only what differs".into(),
            (false, true) => format!("{count} without changes"),
            (false, false) => format!("{count} more without changes"),
        };
        let icon = match open {
            true => IconName::ChevronUp,
            false => IconName::ChevronDown,
        };
        h_flex()
            .h(px(28.))
            .child(
                Button::new(SharedString::from(format!("quiet-{}", group(subject))))
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .label(label)
                    .ml(px(-6.))
                    .text_color(cx.theme().muted_foreground)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match this.unfolded.iter().position(|s| *s == subject) {
                            Some(at) => drop(this.unfolded.remove(at)),
                            None => this.unfolded.push(subject),
                        }
                        this.lay_out(cx);
                    })),
            )
            .into_any_element()
    }

    fn machine(&self, at: usize, cx: &App) -> AnyElement {
        let Some(review) = self.review(cx) else {
            return div().into_any_element();
        };
        let Some(part) = review.machines().nth(at) else {
            return div().into_any_element();
        };
        let mine = part.changes.iter();
        let included = mine.filter(|c| review.includes(part.machine, c)).count();
        let waiting = part.changes.len() - included;
        let mut words = Vec::new();
        if included > 0 {
            words.push(fmt::plural(included, "change"));
        }
        if waiting > 0 {
            words.push(format!("{waiting} to choose"));
        }
        if part.changes.is_empty() {
            words.push("nothing to change".into());
        }
        let fleet = cx.fleet();
        let mascot = match fleet.machine(part.machine) {
            Some(machine) => Mascot::of_machine(&machine),
            None => Mascot::new(MascotKind::HermitCrab, Mood::Asleep),
        };
        h_flex()
            .pt_6()
            .pb_1()
            .gap_2()
            .child(mascot.size(px(22.)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(name_of(part.machine, cx)),
            )
            .child(faint(words.join(", "), cx))
            .into_any_element()
    }

    fn left_out(&self, at: usize, cx: &App) -> AnyElement {
        let review = self.review(cx);
        let Some(part) = review.and_then(|r| r.machines().nth(at)) else {
            return div().into_any_element();
        };
        let why = part.error.clone().unwrap_or_default();
        let name = name_of(part.machine, cx);
        let text = format!("{name} is not covered. {}", sentence(&why));
        strip(IconName::CircleAlert, cx.hush().failed, text, cx).into_any_element()
    }

    fn change_line(
        &self,
        machine: usize,
        at: usize,
        open: bool,
        here: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((id, change)) = self.change(machine, at, cx) else {
            return div().into_any_element();
        };
        let picked = self.review(cx).is_some_and(|r| r.is_picked(id, &change.id));
        let included = change.conflict.is_none() || picked;
        let busy = self.config.read(cx).applying.is_some();
        let key = change.id.clone();
        let name = |what: &str| SharedString::from(format!("{what}-{machine}-{}", change.id));
        let harness = change
            .harness
            .filter(|_| change.subject != Subject::Harness);
        let (before, after) = change::versions(change);
        let versions = after.map(|after| match before {
            Some(before) => format!("{before} to {after}"),
            None => after.to_owned(),
        });
        let muted = cx.theme().muted_foreground;
        let chevron = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let summary = h_flex()
            .id(name("change"))
            .test_support()
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(format!(
                "{} {}",
                verb(change.action),
                title(change.subject, change.harness, &change.name)
            ))
            .h(px(32.))
            .px(px(6.))
            .gap_2()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .hover(|this| this.bg(cx.theme().list_hover))
            .when(here, |this| this.bg(cx.theme().list_active))
            .child(
                Icon::new(chevron)
                    .flex_none()
                    .size(px(12.))
                    .text_color(cx.hush().faint),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(58.))
                    .child(change::badge(change, included, cx)),
            )
            .child(change::icon(change.subject, change.harness, cx))
            .child(
                div()
                    .flex_none()
                    .max_w(px(260.))
                    .truncate()
                    .child(change.name.clone()),
            )
            .children(harness.map(|kind| faint(format!("for {}", kind.label()), cx)))
            .children(versions.map(|versions| faint(versions, cx)))
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .child(change.target.clone()),
            )
            .on_click(cx.listener({
                let key = key.clone();
                move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.spot = Some(Spot::Change(id, key.clone()));
                    this.toggle(id, key.clone(), cx);
                }
            }));
        let choice = change.conflict.map(|conflict| {
            let (why, take) = choice(conflict, change.action, &name_of(id, cx));
            h_flex()
                .flex_wrap()
                .pl(px(26.))
                .pr(px(6.))
                .pb_1()
                .gap_x_4()
                .gap_y_1()
                .child(div().text_color(muted).child(why))
                .child(
                    Checkbox::new(name("pick"))
                        .label(take)
                        .checked(picked)
                        .disabled(busy)
                        .tab_stop(false) // space picks where the keyboard is
                        .on_change(cx.listener(move |this, on: &bool, _, cx| {
                            let on = *on;
                            this.config
                                .update(cx, |config, cx| config.pick(id, &key, on, cx));
                        })),
                )
        });
        v_flex()
            .ml(px(-6.))
            .child(summary)
            .children(choice)
            .children(change.note.as_ref().map(|note| {
                h_flex()
                    .items_start()
                    .pl(px(26.))
                    .pb_1()
                    .gap_2()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .flex_none()
                            .mt(px(3.))
                            .size(px(13.))
                            .text_color(cx.hush().waiting),
                    )
                    .child(div().min_w_0().child(note.clone()))
            }))
            .children(open.then(|| {
                div()
                    .pl(px(26.))
                    .pr(px(6.))
                    .pt_1()
                    .pb_2()
                    .child(change::detail(name("detail"), change))
            }))
            .into_any_element()
    }
}

impl Focusable for Overview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("config_overview", cx);
        let focused = self.focus.is_focused(window) && self.spot.is_none();
        div()
            .id("config-overview")
            .test_support()
            .key_context("ConfigOverview")
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::List)
            .aria_label("What differs")
            .size_full()
            .relative()
            .border_1()
            .border_color(transparent_black())
            // With a row marked, that is where the keyboard is.
            .when(focused, |this| {
                this.focus_visible(|this| this.border_color(cx.theme().ring))
            })
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &Left, _, cx| this.slide(false, cx)))
            .on_action(cx.listener(|this, _: &Right, _, cx| this.slide(true, cx)))
            .on_action(cx.listener(|this, _: &Open, _, cx| this.act(cx)))
            .on_action(cx.listener(|this, _: &Pick, _, cx| this.toggle_pick(cx)))
            .child(list(self.list.clone(), cx.processor(Self::line)).size_full())
            .child(self.look_for_overflow(cx))
            .vertical_scrollbar(&self.list)
    }
}

/// What the daemons found on their machines.
fn installed(cx: &App) -> Installed {
    let fleet = cx.fleet();
    let mut all = Installed::new();
    for machine in fleet.machines() {
        let versions = machine.harnesses.iter().filter_map(|harness| {
            let version = harness.version.clone()?;
            Some((harness.kind, version))
        });
        all.insert(machine.id, versions.collect());
    }
    all
}

fn find(row: &Row) -> Find {
    Find {
        subject: row.subject,
        harness: row.harness,
        name: row.name.clone(),
    }
}

fn title(subject: Subject, harness: Option<HarnessKind>, name: &str) -> String {
    match harness {
        Some(kind) if subject != Subject::Harness => format!("{name} for {}", kind.label()),
        _ => name.to_owned(),
    }
}

/// Why a run does not say all there is to know, for after the name of its machine.
fn broken(run: &Run, online: bool) -> Option<&'static str> {
    if run.interrupted {
        let why = "stopped in the middle. The change it was making may be done, in part or not \
                   at all.";
        return Some(why);
    }
    let is_open = run.ended_at.is_none() && !online;
    is_open.then_some(
        "cannot be reached right now. It carries on by itself, and how it went shows here once \
         it is back.",
    )
}

fn group(subject: Subject) -> &'static str {
    match subject {
        Subject::Harness => "Harnesses",
        Subject::Skill => "Skills",
        Subject::McpServer => "MCP servers",
        Subject::Tool => "Tools",
        Subject::Instructions => "Instructions",
    }
}

/// Errors come with and without their full stop.
fn sentence(text: &str) -> String {
    let text = text.trim_end();
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{text}{end}")
}

fn column() -> Div {
    h_flex().flex_1().min_w(COLUMN).max_w(px(200.)).pr_2()
}

fn heading(title: &'static str, cx: &App) -> Div {
    div()
        .pt_3()
        .pb_1()
        .text_xs()
        .font_medium()
        .text_color(cx.hush().faint)
        .child(title)
}

fn faint(text: String, cx: &App) -> Div {
    div()
        .flex_none()
        .text_xs()
        .text_color(cx.hush().faint)
        .child(text)
}

fn note_line(note: String, cx: &App) -> Div {
    h_flex()
        .items_start()
        .py(px(3.))
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(
            Icon::new(IconName::Info)
                .flex_none()
                .mt(px(3.))
                .size(px(13.))
                .text_color(cx.hush().faint),
        )
        .child(div().min_w_0().flex_1().child(note))
}

/// Something to know before the rest, on a ground of its own.
pub fn strip(icon: IconName, color: Hsla, text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .my_1()
        .px_3()
        .py_2()
        .gap_2()
        .items_start()
        .rounded(cx.theme().radius)
        .bg(color.opacity(0.1))
        .child(
            Icon::new(icon)
                .flex_none()
                .mt(px(3.))
                .size(px(14.))
                .text_color(color),
        )
        .child(div().flex_1().min_w_0().child(text.into()))
}
