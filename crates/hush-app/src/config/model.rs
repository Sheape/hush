//! The manifest, its plan and applying it. Lives as long as the app, so that applying
//! and unsaved edits survive leaving the page.

use super::{
    review::{Accepted, Order, Review, Share},
    share::{Known, Shares, Why},
};
use crate::{
    fleet::{self, DaemonId, Daemons, Fleet, FleetExt as _, Of, Topic},
    nav::{self, Route},
    prefs, toast,
    ui::fmt,
};
use futures_util::{StreamExt as _, future::join_all, stream::FuturesUnordered};
use gpui_kit::*;
use hush_core::{
    fleet::MachineLink,
    ids::MachineId,
    sync::{ChangeId, PlanId, Run, StepState},
    time::Timestamp,
};
use hush_protocol::{ErrorCode, Failure, Request, Response, sync::MachinePlan};
use hush_sync::{Manifest, ManifestError};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

/// Looking at machines over ssh, and asking installers for their newest version.
const LOOK: Duration = Duration::from_secs(2 * 60);
/// Typing rests this long before the text is checked.
const PAUSE: Duration = Duration::from_millis(150);
/// The preference that names the runs the user has put away.
const HIDDEN: &str = "config_hidden_runs";

#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub toml: String,
    /// Changes with every edit. Empty when there is no file.
    pub revision: String,
}

pub enum Saved {
    Loading,
    Failed(Failure),
    /// `None` when this daemon keeps no manifest yet.
    Known(Option<Text>),
}

/// How far the daemons in reach are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Applying {
    pub since: Timestamp,
    pub done: usize,
    pub total: usize,
}

/// A run that is waited for, whoever began it.
struct Awaited {
    daemon: DaemonId,
    plan: PlanId,
    /// The run its daemon had before. As long as it has that one, this one is to come.
    before: Option<PlanId>,
    since: Timestamp,
    changes: usize,
}

pub enum Notice {
    /// Nothing was sent: the plans are other ones than the user agreed to.
    Outdated,
    /// A daemon made none of its changes, and why.
    Refused {
        by: DaemonId,
        changes: usize,
        why: String,
    },
    /// The plan was sent there, and it is not known whether it arrived.
    Unknown {
        by: DaemonId,
        changes: usize,
        plan: PlanId,
    },
}

/// The text in the editor was replaced by something other than typing.
pub struct Replaced;

pub struct Config {
    home: DaemonId,
    daemons: WeakEntity<Daemons>,
    pub saved: Saved,
    pub draft: SharedString,
    /// What is wrong with the draft.
    pub problem: Option<ManifestError>,
    pub saving: bool,
    /// Saved by someone else while there were unsaved edits here.
    pub theirs: Option<Text>,
    /// The daemon's reason for not saving.
    pub save_failed: Option<String>,
    pub importing: bool,
    pub import_notes: Vec<String>,

    pub review: Option<Review>,
    pub looked_at: Option<Instant>,
    pub looking: bool,
    pub look_failed: Option<String>,

    /// The daemons that were asked for a plan and have been there since.
    asked: BTreeSet<DaemonId>,

    /// Follows from the daemons' runs, see [`Self::follow`].
    pub applying: Option<Applying>,
    pub notices: Vec<Notice>,
    awaited: Vec<Awaited>,
    /// Whether the user began here what is awaited.
    asked_here: bool,
    /// Runs that were put away, newest last.
    hidden: Vec<PlanId>,

    _subscription: Subscription,
    // One of each: starting another drops the one before.
    _load: Task<()>,
    _check: Task<()>,
    _save: Task<()>,
    _look: Task<()>,
    _apply: Task<()>,
}

impl EventEmitter<Replaced> for Config {}

struct GlobalConfig(Entity<Config>);
impl Global for GlobalConfig {}

pub fn get(cx: &mut App) -> Entity<Config> {
    let daemons = cx.daemons();
    if let Some(known) = cx.try_global::<GlobalConfig>() {
        let config = known.0.clone();
        if config.read(cx).daemons == daemons.downgrade() {
            return config;
        }
    }
    let config = cx.new(Config::new);
    cx.set_global(GlobalConfig(config.clone()));
    config
}

impl Config {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            home: remembered_home(cx),
            daemons: cx.daemons().downgrade(),
            saved: Saved::Loading,
            draft: SharedString::default(),
            problem: None,
            saving: false,
            theirs: None,
            save_failed: None,
            importing: false,
            import_notes: Vec::new(),
            review: None,
            looked_at: None,
            looking: false,
            look_failed: None,
            applying: None,
            notices: Vec::new(),
            awaited: Vec::new(),
            asked_here: false,
            hidden: prefs::get(HIDDEN, cx),
            asked: BTreeSet::new(),
            _subscription: fleet::on_change(
                [Topic::Status, Topic::Sync],
                cx,
                |this, changed, cx| {
                    this.follow(false, cx);
                    if !changed.changes.touches(Topic::Status) {
                        return;
                    }
                    let daemons = cx.daemons();
                    let online = |id| daemons.read(cx).get(id).map(|d| d.is_online());
                    this.asked.retain(|id| online(*id) == Some(true));
                    match online(this.home) {
                        // It failed to answer, and is back.
                        Some(true) if matches!(this.saved, Saved::Failed(_)) => this.load(cx),
                        Some(_) if nav::current(cx) == Route::Config => this.look_at_new(cx),
                        Some(_) => {}
                        // Forgotten in the settings.
                        None => {
                            *this = Self::new(cx);
                            cx.emit(Replaced);
                            cx.notify();
                        }
                    }
                },
            ),
            _load: Task::ready(()),
            _check: Task::ready(()),
            _save: Task::ready(()),
            _look: Task::ready(()),
            _apply: Task::ready(()),
        };
        this.follow(false, cx);
        this.load(cx);
        this
    }

    /// The daemon that keeps the manifest.
    pub fn home(&self) -> DaemonId {
        self.home
    }

    pub fn move_home(&mut self, home: DaemonId, cx: &mut Context<Self>) {
        if home == self.home || self.applying.is_some() {
            return;
        }
        let paired = cx.daemons().read(cx).get(home).map(|d| d.paired.clone());
        let machine = paired.flatten().map(|paired| paired.machine);
        prefs::set("config_home", &machine, cx);
        *self = Self::new(cx);
        cx.emit(Replaced);
        cx.notify();
    }

    pub fn text(&self) -> Option<&Text> {
        match &self.saved {
            Saved::Known(text) => text.as_ref(),
            _ => None,
        }
    }

    pub fn is_edited(&self) -> bool {
        self.draft != self.text().map_or("", |text| &text.toml)
    }

    pub fn can_save(&self) -> bool {
        let ready = self.problem.is_none() && !self.saving && self.theirs.is_none();
        ready && self.is_edited() && !self.draft.trim().is_empty()
    }

    pub fn can_save_mine(&self) -> bool {
        self.theirs.is_some() && self.problem.is_none() && !self.saving
    }

    pub fn can_apply(&self) -> bool {
        let changes = self.review.as_ref().map_or(0, |r| r.accept().total());
        changes > 0 && !self.looking && self.applying.is_none()
    }

    /// Fetch the manifest, for the first time or to notice a change made elsewhere.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let answer = cx.call(self.home, Request::GetManifest);
        self._load = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(Response::Manifest { toml, revision }) => {
                        this.arrived(Text { toml, revision }, cx)
                    }
                    Ok(_) => {}
                    // What was known stays on screen.
                    Err(_) if matches!(this.saved, Saved::Known(_)) => {}
                    Err(failure) => this.saved = Saved::Failed(failure),
                }
                this.look_at_new(cx);
                cx.notify();
            });
        });
    }

    fn arrived(&mut self, text: Text, cx: &mut Context<Self>) {
        let known = self.text().map_or("", |text| &text.revision).to_owned();
        let first = !matches!(self.saved, Saved::Known(_));
        if !first && known == text.revision {
            self.theirs = None;
            return;
        }
        // A manifest begun here is not lost to one that appeared meanwhile.
        if !first && self.is_edited() {
            self.theirs = (self.draft != text.toml).then(|| text.clone());
            if self.theirs.is_some() {
                return;
            }
        }
        self.adopt(text, cx);
    }

    /// Show what is saved, and what it would change.
    fn adopt(&mut self, text: Text, cx: &mut Context<Self>) {
        self.theirs = None;
        self.save_failed = None;
        let exists = !text.revision.is_empty();
        self.saved = Saved::Known(exists.then_some(text));
        self.revert(cx);
        if exists {
            self.look(cx);
        } else {
            self.review = None;
        }
    }

    /// Drop unsaved edits.
    pub fn revert(&mut self, cx: &mut Context<Self>) {
        let toml = self.text().map(|text| text.toml.clone());
        self.write(toml.unwrap_or_default(), cx);
    }

    /// Replace the text in the editor.
    pub fn write(&mut self, toml: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.typed(toml.into(), cx);
        cx.emit(Replaced);
    }

    pub fn typed(&mut self, text: SharedString, cx: &mut Context<Self>) {
        if self.draft == text {
            return;
        }
        let before = (self.is_edited(), self.save_failed.take());
        self.draft = text.clone();
        // The editor shows the text itself. Everyone else hears only of what they show.
        if before != (self.is_edited(), None) {
            cx.notify();
        }
        self._check = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let parsed = cx.background_spawn(async move { Manifest::parse(&text).err() });
            let problem = parsed.await;
            let _ = this.update(cx, |this, cx| {
                // An empty page is not a mistake yet.
                let problem = problem.filter(|_| !this.draft.trim().is_empty());
                if this.problem != problem {
                    this.problem = problem;
                    cx.notify();
                }
            });
        });
    }

    /// Save the draft unless the manifest changed since `self.saved` was read.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        let base = self.text().map_or("", |text| &text.revision).to_owned();
        self.save_over(base, cx);
    }

    /// Keep the draft although someone saved something else. The user has seen that.
    pub fn save_mine(&mut self, cx: &mut Context<Self>) {
        if let Some(theirs) = self.theirs.as_ref().filter(|_| self.can_save_mine()) {
            self.save_over(theirs.revision.clone(), cx);
        }
    }

    pub fn take_theirs(&mut self, cx: &mut Context<Self>) {
        if let Some(theirs) = self.theirs.take() {
            self.adopt(theirs, cx);
            cx.notify();
        }
    }

    fn save_over(&mut self, base: String, cx: &mut Context<Self>) {
        let toml = self.draft.to_string();
        let request = Request::SetManifest {
            toml: toml.clone(),
            base: Some(base),
        };
        let answer = cx.call(self.home, request);
        self.saving = true;
        self.save_failed = None;
        self._save = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match answer {
                    Ok(Response::Manifest { toml, revision }) => {
                        this.theirs = None;
                        // Not `adopt`: the user may have typed on.
                        this.saved = Saved::Known(Some(Text { toml, revision }));
                        this.look(cx);
                    }
                    Ok(_) => {}
                    Err(failure) if failure.code == ErrorCode::Conflict => this.load(cx),
                    Err(failure) => this.save_failed = Some(failure.message),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Make a first manifest from how a machine is set up.
    pub fn import(&mut self, machine: MachineId, cx: &mut Context<Self>) {
        let answer = cx.call_within(self.home, LOOK, Request::ImportManifest { machine });
        self.importing = true;
        self._save = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.importing = false;
                match answer {
                    Ok(Response::Imported { notes }) => this.import_notes = notes,
                    Ok(_) => {}
                    Err(failure) => toast::failed(failure.message, cx),
                }
                // Also after a failure: without an answer it may be there all the same.
                this.load(cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Look again if a daemon has come that was not asked yet.
    fn look_at_new(&mut self, cx: &mut Context<Self>) {
        let daemons = cx.daemons();
        let mut online = daemons.read(cx).list().iter().filter(|d| d.is_online());
        if online.any(|daemon| !self.asked.contains(&daemon.id)) {
            self.look(cx);
        }
    }

    /// Work out what the saved manifest would change on every machine. Changes nothing.
    ///
    /// Only the daemon that keeps the manifest has it, so the others are handed a copy.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        if self.text().is_none() || self.applying.is_some() {
            return;
        }
        let home = self.home;
        let shares = Shares::new(&known(home, cx));
        let left_out = shares.left_out.iter();
        let left_out: Vec<MachinePlan> = left_out
            .map(|(machine, why)| unseen(*machine, why_not(*machine, *why, cx)))
            .collect();
        self.asked = cx
            .daemons()
            .read(cx)
            .list()
            .iter()
            .filter(|d| d.is_online())
            .map(|d| d.id)
            .collect();
        let copy = shares.asked.iter().any(|(daemon, _)| *daemon != home);
        let copy = copy.then(|| cx.call_within(home, LOOK, Request::GetConfiguration));
        self.looking = true;
        self._look = cx.spawn(async move |this, cx| {
            let copy = match copy {
                Some(copy) => Some(copy.await),
                None => None,
            };
            let answers = shares.asked.into_iter().map(|(daemon, machines)| {
                let configuration = match &copy {
                    _ if daemon == home => Ok(None),
                    Some(Ok(Response::Configuration(copy))) => Ok(Some(copy.clone())),
                    Some(Err(failure)) => Err(failure.clone()),
                    _ => Err(unexpected()),
                };
                let request = configuration.map(|configuration| Request::PlanSync {
                    machines: machines.clone(),
                    configuration,
                });
                let answer = request.map(|r| cx.update(|cx| cx.call_within(daemon, LOOK, r)));
                async move {
                    let answer = match answer {
                        Ok(answer) => answer.await,
                        Err(failure) => Err(failure),
                    };
                    (daemon, machines, answer)
                }
            });
            let answers = join_all(answers.collect::<Vec<_>>()).await;

            let (mut plans, mut failed) = (Vec::new(), Vec::new());
            for (daemon, machines, answer) in answers {
                let (plan, why) = match answer {
                    // It would apply all of its plan, so there must be no more in it.
                    Ok(Response::SyncPlan(plan))
                        if plan.machines.iter().all(|p| machines.contains(&p.machine)) =>
                    {
                        (Some(plan), "Its daemon says nothing about it.".to_owned())
                    }
                    Ok(_) => (None, unexpected().message),
                    Err(failure) if failure.code == ErrorCode::OutcomeUnknown => {
                        (None, "It took too long to answer.".into())
                    }
                    Err(failure) => (None, failure.message),
                };
                let planned = plan.iter().flat_map(|plan| &plan.machines);
                let planned: BTreeSet<_> = planned.map(|part| part.machine).collect();
                let silent = machines.into_iter().filter(|m| !planned.contains(m));
                failed.extend(silent.map(|machine| unseen(machine, why.clone())));
                plans.extend(plan.map(|plan| Share { daemon, plan }));
            }
            let _ = this.update(cx, |this, cx| {
                failed.extend(left_out);
                this.looked(plans, failed, cx.background_executor().now());
                cx.notify();
            });
        });
        cx.notify();
    }

    fn looked(&mut self, plans: Vec<Share>, left_out: Vec<MachinePlan>, at: Instant) {
        self.looking = false;
        self.look_failed = None;
        if plans.is_empty() {
            // A daemon may have a newer plan by now, so those on screen are void.
            self.review = None;
            let why = left_out.into_iter().find_map(|part| part.error);
            self.look_failed = Some(why.unwrap_or("No machine is connected.".into()));
            return;
        }
        // A daemon that has made a plan since would show the run if it had begun.
        for notice in &mut self.notices {
            if let Notice::Unknown { by, changes, .. } = *notice
                && plans.iter().any(|share| share.daemon == by)
            {
                let why = "The plan did not reach it.".into();
                *notice = Notice::Refused { by, changes, why };
            }
        }
        self.looked_at = Some(at);
        let review = self.review.get_or_insert_default();
        review.renew(plans, left_out);
    }

    pub fn pick(
        &mut self,
        machine: MachineId,
        change: &ChangeId,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(review) = &mut self.review
            && self.applying.is_none()
        {
            review.pick(machine, change, on);
            cx.notify();
        }
    }

    /// Carry out what the user agreed to, unless the plans on screen are others by now.
    pub fn apply(&mut self, accepted: Accepted, cx: &mut Context<Self>) {
        let current = self.review.as_ref().map(Review::accept);
        if !self.can_apply() || current.as_ref() != Some(&accepted) {
            self.notices = vec![Notice::Outdated];
            cx.notify();
            return;
        }
        // What came of earlier ones makes room.
        self.hide(cx);
        self.notices.clear();
        self.import_notes.clear();
        self.asked_here = true;
        let (now, orders) = (Timestamp::now(), accepted.orders());
        for order in orders {
            let fleet = cx.fleet();
            let before = fleet.runs().find(|run| run.daemon == order.daemon);
            let before = before.map(|run| run.plan.clone());
            self.awaited.push(Awaited {
                daemon: order.daemon,
                plan: order.plan.clone(),
                before,
                since: now,
                changes: order.changes,
            });
        }
        let answers = orders.iter().cloned().map(|order| {
            let request = Request::ApplySync {
                plan: order.plan.clone(),
                picked: order.picked.clone(),
            };
            let answer = cx.call(order.daemon, request);
            async move { (order, answer.await) }
        });
        let mut answers: FuturesUnordered<_> = answers.collect();
        self._apply = cx.spawn(async move |this, cx| {
            while let Some((order, answer)) = answers.next().await {
                let _ = this.update(cx, |this, cx| this.answered(order, answer, cx));
            }
        });
        self.follow(false, cx);
    }

    /// Whether the daemon took the plan. How it goes comes with its state.
    fn answered(
        &mut self,
        order: Order,
        answer: Result<Response, Failure>,
        cx: &mut Context<Self>,
    ) {
        let (by, plan) = (order.daemon, order.plan);
        let notice = match answer {
            Ok(Response::Done) => return,
            // It arrived all the same.
            _ if cx.fleet().runs().any(|run| run.plan == plan) => return,
            Err(failure) if failure.code == ErrorCode::OutcomeUnknown => Notice::Unknown {
                by,
                changes: order.changes,
                plan: plan.clone(),
            },
            answer => Notice::Refused {
                by,
                changes: order.changes,
                why: answer.err().unwrap_or_else(unexpected).message,
            },
        };
        self.awaited.retain(|awaited| awaited.plan != plan);
        self.notices.push(notice);
        self.follow(true, cx);
    }

    /// Bring what is awaited in line with what the daemons say. Their state is all that
    /// counts, so this is also right after a lost connection or a start of the app.
    ///
    /// `news` says that something was settled, so that the plans are out of date. More of
    /// it may turn up here.
    fn follow(&mut self, mut news: bool, cx: &mut Context<Self>) {
        news |= self.applying.is_some();
        {
            let (fleet, daemons) = (cx.fleet(), cx.daemons());
            let daemons = daemons.read(cx);
            self.awaited.retain(|awaited| {
                let is_open = match fleet.runs().find(|run| run.daemon == awaited.daemon) {
                    Some(run) if run.plan == awaited.plan => run.ended_at.is_none(),
                    Some(run) => awaited.before.as_ref() == Some(&run.plan),
                    None => daemons.get(awaited.daemon).is_some(),
                };
                news |= !is_open;
                is_open
            });
            self.notices.retain(|notice| {
                let Notice::Unknown { plan, .. } = notice else {
                    return true;
                };
                let is_known = fleet.runs().any(|run| run.plan == *plan);
                news |= is_known;
                !is_known
            });
            for run in fleet.runs().filter(|run| run.ended_at.is_none()) {
                if self.awaited.iter().all(|awaited| awaited.plan != run.plan) {
                    self.awaited.push(Awaited {
                        daemon: run.daemon,
                        plan: run.plan.clone(),
                        before: None,
                        since: run.started_at,
                        changes: 0,
                    });
                }
            }
            // One that is away must not keep the others from being set up.
            let in_reach = |id| daemons.get(id).is_some_and(|daemon| daemon.is_online());
            let mut applying: Option<Applying> = None;
            for awaited in self.awaited.iter().filter(|a| in_reach(a.daemon)) {
                let run = fleet.runs().find(|run| run.plan == awaited.plan);
                let count = run.map(|run| Count::of(&run));
                let count = count.unwrap_or(Count {
                    waiting: awaited.changes,
                    ..Count::default()
                });
                let so_far = applying.get_or_insert(Applying {
                    since: awaited.since,
                    done: 0,
                    total: 0,
                });
                so_far.since = so_far.since.min(awaited.since);
                so_far.done += count.done + count.failed;
                so_far.total += count.tried();
            }
            self.applying = applying;
        }
        if self.applying.is_none() && news {
            self.applied(cx);
        }
        cx.notify();
    }

    /// Nothing is waited for any more, except for daemons that went away.
    fn applied(&mut self, cx: &mut Context<Self>) {
        let is_unknown = |notice: &Notice| matches!(notice, Notice::Unknown { .. });
        if self.notices.iter().any(is_unknown) {
            // Not tried again: it may still be at work.
            self.review = None;
        } else {
            self.look(cx);
        }
        // Someone else's is not news here, and on the page itself it is there to see.
        if !std::mem::take(&mut self.asked_here) || nav::current(cx) == Route::Config {
            return;
        }
        let mut count = Count::default();
        for run in self.runs(&cx.fleet()) {
            count.add(&run);
        }
        let unknown = count.waiting > 0 || self.notices.iter().any(is_unknown);
        let all = fmt::plural(count.tried(), "change");
        let words = match (count.failed, self.notices.is_empty()) {
            _ if unknown => {
                "It is not known yet whether all changes were made. Config says more.".into()
            }
            (0, true) if count.skipped == 0 => return toast::done(format!("{all} applied."), cx),
            (0, true) => format!("{all} applied, {} skipped. Config says why.", count.skipped),
            (failed, true) => {
                format!("{failed} of {all} could not be applied. Config says what to do.")
            }
            (_, false) if count.done == 0 => {
                "The changes were not applied. Config says why.".into()
            }
            (_, false) => "Some changes were not applied. Config says why.".into(),
        };
        toast::failed(words, cx);
    }

    /// The runs to show: what is going on, and what came of the last ones until the user
    /// puts them away.
    pub fn runs<'a>(&self, fleet: &'a Fleet) -> Vec<Of<'a, Run>> {
        let mut runs: Vec<Of<Run>> = Vec::new();
        for run in fleet.runs() {
            // The same daemon can be connected twice.
            let is_new = runs.iter().all(|known| known.plan != run.plan);
            let is_going = run.ended_at.is_none() && run.online;
            if is_new && (is_going || !self.hidden.contains(&run.plan)) {
                runs.push(run);
            }
        }
        // Not in the order of who is connected, which changes.
        runs.sort_by_key(|run| run.daemon);
        runs
    }

    /// Put away everything but what is going on.
    fn hide(&mut self, cx: &mut Context<Self>) {
        let fleet = cx.fleet();
        let over = fleet
            .runs()
            .filter(|run| run.ended_at.is_some() || !run.online);
        let over: Vec<PlanId> = over.map(|run| run.plan.clone()).collect();
        drop(fleet);
        // Those put away before too: only runs that are no daemon's latest any more may
        // be forgotten.
        self.hidden.retain(|known| !over.contains(known));
        self.hidden.extend(over);
        let old = self.hidden.len().saturating_sub(32);
        self.hidden.drain(..old);
        prefs::set(HIDDEN, &self.hidden, cx);
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.hide(cx);
        self.notices.clear();
        self.import_notes.clear();
        cx.notify();
    }
}

/// The changes of a run by what became of them.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Count {
    /// Or being made right now.
    pub waiting: usize,
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl Count {
    pub fn of(run: &Run) -> Self {
        let mut count = Self::default();
        count.add(run);
        count
    }

    pub fn add(&mut self, run: &Run) {
        for step in &run.steps {
            *match step.state {
                StepState::Waiting | StepState::Running => &mut self.waiting,
                StepState::Done => &mut self.done,
                StepState::Failed { .. } => &mut self.failed,
                StepState::Skipped { .. } => &mut self.skipped,
            } += 1;
        }
    }

    /// All but the skipped ones.
    pub fn tried(&self) -> usize {
        self.waiting + self.done + self.failed
    }
}

fn remembered_home(cx: &App) -> DaemonId {
    let machine: Option<MachineId> = prefs::get("config_home", cx);
    let daemons = cx.daemons();
    let mut list = daemons.read(cx).list().iter();
    let found = machine.and_then(|machine| {
        list.find(|daemon| daemon.paired.as_ref().is_some_and(|p| p.machine == machine))
    });
    found.map_or(DaemonId::LOCAL, |daemon| daemon.id)
}

/// Every daemon and the machines it knows, first the one that keeps the manifest.
fn known(home: DaemonId, cx: &App) -> Vec<Known> {
    let fleet = cx.fleet();
    let daemons = cx.daemons();
    let known = |daemon: &fleet::Daemon| {
        let own = own_machine(daemon, &fleet);
        let others = fleet.known_to(daemon.id).filter(|m| Some(m.id) != own);
        Known {
            daemon: daemon.id,
            online: daemon.is_online(),
            own,
            others: others
                .map(|m| (m.id, matches!(m.link, MachineLink::Daemon { .. })))
                .collect(),
        }
    };
    let mut all: Vec<_> = daemons.read(cx).list().iter().map(known).collect();
    all.sort_by_key(|known| known.daemon != home); // stable
    all
}

/// The machine a daemon runs on, also before it has connected for the first time.
fn own_machine(daemon: &fleet::Daemon, fleet: &fleet::Fleet) -> Option<MachineId> {
    let paired = daemon.paired.as_ref().map(|paired| paired.machine);
    let mut machines = fleet.known_to(daemon.id);
    paired.or_else(|| Some(machines.find(|m| m.link == MachineLink::Local)?.id))
}

/// In place of a plan for a machine that nobody could look at.
fn unseen(machine: MachineId, why: String) -> MachinePlan {
    MachinePlan {
        machine,
        changes: vec![],
        error: Some(why),
        notes: vec![],
        settled: vec![],
    }
}

fn why_not(machine: MachineId, why: Why, cx: &App) -> String {
    match why {
        Why::Unpaired => {
            "It has a hush of its own that this app does not know. Add it as a machine \
                          in Settings."
                .into()
        }
        Why::Offline(daemon) => {
            let daemons = cx.daemons();
            let known = daemons.read(cx).get(daemon);
            match known.and_then(|known| own_machine(known, &cx.fleet())) {
                Some(own) if own != machine => {
                    let name = super::name_of(own, cx);
                    format!("It is set up from {name}, which cannot be reached.")
                }
                _ => "Its hush cannot be reached.".into(),
            }
        }
    }
}

fn unexpected() -> Failure {
    let why = "hush there answered something else than was asked. Update it, then check again.";
    Failure::new(ErrorCode::Failed, why)
}
