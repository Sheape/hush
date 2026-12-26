//! The task behind a [`Connection`](super::Connection).
//!
//! # Transcripts
//!
//! A reconnect brings the state up to date but opens no threads, so the task opens
//! each watched thread again and gets its newest page. Older items it already had
//! stay on screen, but may have changed meanwhile: it fetches those pages again too.
//! [`Watched::loaded_from`] marks how far back the transcript is known to be
//! current. Events about older items are ignored, because the page that covers them
//! will be newer.

use super::{
    DaemonInfo, Interest, Options, Status,
    greet::{self, Greeted},
    view::{JobLog, Shared, Topic, View},
};
use crate::{
    MAX_FRAME,
    link::{self, Seen, Socket},
};
use futures_util::{
    FutureExt, SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use hush_core::{
    event::{Event, Sequenced},
    ids::{ItemId, ThreadId},
    state::{State, Transcript},
};
use hush_protocol::{
    Call, DaemonRun, ErrorCode, Failure, Frame, Push, Reply, Request, Response, Sync as Synced,
    Welcome,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    pin::pin,
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{
        mpsc::{self, UnboundedReceiver, UnboundedSender},
        oneshot,
    },
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::tungstenite::{self, Message};

/// Frames folded in under one lock.
const MAX_BATCH: usize = 256;
/// A connection that lasted this long was a good one, so the next pause is short.
const STABLE: Duration = Duration::from_secs(10);
/// For the daemon to show it is there after [`Command::Wake`].
const PROBE: Duration = Duration::from_secs(3);
/// For the daemon to answer a request the task made on its own.
const OWN_CALL: Duration = Duration::from_secs(30);

type Answer<T> = oneshot::Sender<Result<T, Failure>>;

pub enum Command {
    Call {
        request: Request,
        deadline: Instant,
        answer: Answer<Response>,
    },
    Older {
        thread: ThreadId,
        answer: Answer<bool>,
    },
    Watch {
        interest: Interest,
        ready: Answer<()>,
    },
    Unwatch(Interest),
    Wake,
}

/// A request that waits for the first connection.
struct Queued {
    request: Request,
    deadline: Instant,
    answer: Answer<Response>,
}

/// A request that was sent.
struct Pending {
    deadline: Instant,
    purpose: Purpose,
}

enum Purpose {
    Caller(Answer<Response>),
    /// Starts an [`Interest`].
    Start(Interest),
    /// The page of a thread before this item.
    Older(ThreadId, ItemId),
    Nothing,
}

/// The state of an [`Interest`].
#[derive(Default)]
struct Watched {
    /// How many [`Watch`](super::Watch)es want it.
    count: usize,
    /// The daemon has answered [`Purpose::Start`] on this connection, so its pushes
    /// continue what the view holds.
    live: bool,
    /// The latest request with [`Purpose::Start`].
    started_by: Option<u64>,
    ready: Vec<Answer<()>>,

    // For threads.
    /// The transcript is current from this item on. `None` when it is current
    /// altogether.
    loaded_from: Option<ItemId>,
    older_by: Option<u64>,
    older_ready: Vec<Answer<bool>>,
}

pub struct Task {
    options: Options,
    shared: Arc<Shared>,
    commands: UnboundedReceiver<Command>,
    /// Where the state is up to.
    resume: Option<(DaemonRun, u64)>,
    interests: BTreeMap<Interest, Watched>,
    queued: VecDeque<Queued>,
    /// Empty while not connected, like `out`.
    pending: HashMap<u64, Pending>,
    out: Option<UnboundedSender<Message>>,
    next_id: u64,
}

/// How a wait ended.
enum Waited<T> {
    Done(T),
    Woken,
    /// Every handle was dropped.
    Closed,
}

enum End {
    Lost(String),
    Closed,
}

/// Whoever waits, and what to tell them.
type Told<Waiting, T> = Vec<(Waiting, Result<T, Failure>)>;

/// Consequences of a batch, carried out after the view's lock is released.
#[derive(Default)]
struct Effects {
    topics: BTreeSet<Topic>,
    answers: Told<Answer<Response>, Response>,
    ready: Told<Vec<Answer<()>>, ()>,
    older: Told<Vec<Answer<bool>>, bool>,
    start: BTreeSet<Interest>,
    fetch_older: BTreeSet<ThreadId>,
    /// Freeing a large state takes a while.
    _garbage: Vec<Garbage>,
}

#[allow(dead_code)] // Only here to be dropped.
enum Garbage {
    State(State),
    Transcript(Transcript),
}

impl Task {
    pub fn new(
        options: Options,
        shared: Arc<Shared>,
        commands: UnboundedReceiver<Command>,
    ) -> Self {
        Self {
            options,
            shared,
            commands,
            resume: None,
            interests: BTreeMap::new(),
            queued: VecDeque::new(),
            pending: HashMap::new(),
            out: None,
            next_id: 1,
        }
    }

    pub async fn run(mut self) {
        self.stay_connected().await;
        self.shared.end();
    }

    async fn stay_connected(&mut self) {
        let mut attempt = 0;
        loop {
            let options = self.options.clone();
            let auth = options.credential.into();
            let hello = greet::hello(
                &options.client,
                auth,
                self.resume.clone(),
                options.heartbeat,
            );
            let greeting = greet::greet(&options.endpoint, &hello, options.heartbeat);
            let failure = match self.wait_for(greeting).await {
                Waited::Closed => return,
                Waited::Woken => {
                    attempt = 0;
                    self.shared.set_status(Status::Connecting);
                    continue;
                }
                Waited::Done(Ok(greeted)) => {
                    let since = Instant::now();
                    let end = self.online(greeted).await;
                    let End::Lost(reason) = end else { return };
                    self.disconnected();
                    if since.elapsed() >= STABLE {
                        attempt = 0;
                    }
                    Failure::new(ErrorCode::Offline, reason)
                }
                Waited::Done(Err(failure)) => {
                    // Losing a connection is worth one quick attempt before anyone is
                    // told. Failing to make one is not.
                    attempt = attempt.max(1);
                    failure
                }
            };

            let pause = self.pause(attempt);
            let unauthorized = failure.code == ErrorCode::Unauthorized;
            if unauthorized {
                self.shared.set_status(Status::Unauthorized {
                    message: failure.message.clone(),
                });
            } else if attempt > 0 {
                self.shared.set_status(Status::Offline {
                    reason: failure.message.clone(),
                });
            } else {
                self.shared.set_status(Status::Connecting);
            }
            if self.is_offline() {
                self.fail_waiting(&failure);
            }
            attempt += 1;

            let waited = if unauthorized {
                self.wait_for(std::future::pending()).await
            } else {
                self.wait_for(sleep(pause)).await
            };
            match waited {
                Waited::Closed => return,
                Waited::Done(()) => {}
                Waited::Woken => {
                    attempt = 0;
                    self.shared.set_status(Status::Connecting);
                }
            }
        }
    }

    fn pause(&self, attempt: u32) -> Duration {
        let (first, longest) = self.options.retry;
        let pause = first.saturating_mul(1 << attempt.min(16)).min(longest);
        // Without randomness every client would return in step after a restart. If
        // the system has none, that is a small loss.
        let random = getrandom::u32().unwrap_or(u32::MAX);
        pause.mul_f64(0.5 + 0.5 * f64::from(random) / f64::from(u32::MAX))
    }

    // While not connected --------------------------------------------------------

    fn is_offline(&self) -> bool {
        matches!(
            *self.shared.status.borrow(),
            Status::Offline { .. } | Status::Unauthorized { .. }
        )
    }

    /// Why requests cannot be sent now, if they should not wait either.
    fn refusal(&self) -> Option<Failure> {
        match &*self.shared.status.borrow() {
            Status::Connecting | Status::Online { .. } => None,
            Status::Offline { reason } => Some(Failure::new(ErrorCode::Offline, reason)),
            Status::Unauthorized { message } => {
                Some(Failure::new(ErrorCode::Unauthorized, message))
            }
        }
    }

    /// Wait for `work`, handling commands meanwhile.
    async fn wait_for<T>(&mut self, work: impl Future<Output = T>) -> Waited<T> {
        let mut work = pin!(work);
        loop {
            let expiry = self.queued.iter().map(|q| q.deadline).min();
            tokio::select! {
                done = &mut work => return Waited::Done(done),
                command = self.commands.recv() => match command {
                    None => return Waited::Closed,
                    Some(Command::Wake) => return Waited::Woken,
                    Some(command) => self.command(command).await,
                },
                () = until(expiry) => {
                    let now = Instant::now();
                    self.queued.retain_mut(|q| q.deadline > now || {
                        // The answer goes unread if the caller gave up.
                        let (unused, _) = oneshot::channel();
                        let answer = std::mem::replace(&mut q.answer, unused);
                        let why = "There was no connection to the daemon in time.";
                        let _ = answer.send(Err(Failure::new(ErrorCode::Offline, why)));
                        false
                    });
                }
            }
        }
    }

    fn fail_waiting(&mut self, why: &Failure) {
        for queued in self.queued.drain(..) {
            let _ = queued.answer.send(Err(why.clone()));
        }
        for watched in self.interests.values_mut() {
            for ready in watched.ready.drain(..) {
                let _ = ready.send(Err(why.clone()));
            }
        }
    }

    /// Forget what only made sense on the lost connection.
    fn disconnected(&mut self) {
        self.out = None;
        for (_, pending) in self.pending.drain() {
            if let Purpose::Caller(answer) = pending.purpose {
                let why = "The connection was lost before the daemon answered. The request may or \
                           may not have been carried out.";
                let _ = answer.send(Err(Failure::new(ErrorCode::OutcomeUnknown, why)));
            }
        }
        for watched in self.interests.values_mut() {
            watched.live = false;
            watched.started_by = None;
            watched.older_by = None;
            for answer in watched.older_ready.drain(..) {
                let _ = answer.send(Err(not_connected()));
            }
        }
    }

    // While connected ------------------------------------------------------------

    async fn online(&mut self, greeted: Greeted) -> End {
        let Greeted {
            socket,
            seen,
            exposed,
            welcome,
        } = greeted;
        self.adopt(welcome).await;
        let (sink, incoming) = socket.split();
        let (out, outgoing) = mpsc::unbounded_channel();
        self.out = Some(out);
        self.shared.set_status(Status::Online { exposed });

        for interest in self.interests.keys().copied().collect::<Vec<_>>() {
            self.start(interest);
        }
        for queued in std::mem::take(&mut self.queued) {
            self.send_call(queued);
        }

        let mut writer = pin!(write(sink, outgoing, self.options.heartbeat.ping));
        let end = tokio::select! {
            end = self.read(incoming, &seen) => end,
            reason = &mut writer => End::Lost(reason),
        };
        if let End::Closed = end {
            self.out = None;
            let _ = timeout(Duration::from_secs(1), writer).await;
        }
        end
    }

    /// Take over the state from the daemon's greeting.
    async fn adopt(&mut self, welcome: Welcome) {
        let Welcome {
            run,
            machine,
            version,
            sync,
            ..
        } = welcome;
        let info = DaemonInfo {
            run: run.clone(),
            machine,
            version,
        };
        let mut effects = Effects::default();
        let shared = self.shared.clone();
        shared
            .update(|view| {
                view.daemon = Some(info);
                match sync {
                    Synced::Snapshot { seq, state } => {
                        self.resume = Some((run, seq));
                        let old = view.reset(state);
                        effects._garbage.push(Garbage::State(old));
                        effects.topics.insert(Topic::Everything);
                    }
                    Synced::Missed { events } => {
                        for event in events {
                            self.event(view, event, &mut effects);
                        }
                    }
                    Synced::None => self.resume = None,
                }
            })
            .await;
        self.carry_out(effects);
    }

    async fn read(&mut self, mut incoming: SplitStream<Socket>, seen: &Seen) -> End {
        let heartbeat = self.options.heartbeat;
        let mut check = heartbeat.check();
        // When a ping after waking was sent.
        let mut probed: Option<Instant> = None;
        loop {
            let expiry = self.pending.values().map(|p| p.deadline).min();
            tokio::select! {
                message = incoming.next() => {
                    // Take what else is there, to fold it in together.
                    let mut frames = vec![];
                    let mut end = None;
                    let mut next = Some(message);
                    while let Some(message) = next {
                        match receive(message) {
                            Ok(frame) => frames.extend(frame),
                            Err(reason) => {
                                end = Some(End::Lost(reason));
                                break;
                            }
                        }
                        next = match frames.len() {
                            MAX_BATCH => None,
                            _ => incoming.next().now_or_never(),
                        };
                    }
                    self.fold(frames).await;
                    if let Some(end) = end {
                        return end;
                    }
                }
                command = self.commands.recv() => match command {
                    None => return End::Closed,
                    Some(Command::Wake) => {
                        self.send(Message::Ping(Default::default()));
                        probed = Some(Instant::now());
                    }
                    Some(command) => self.command(command).await,
                },
                () = until(expiry) => self.expire(),
                () = until(probed.map(|at| at + PROBE)) => {
                    if probed.take().is_some_and(|at| seen.at() <= at) {
                        return silent();
                    }
                }
                _ = check.tick() => if seen.at().elapsed() > heartbeat.dead {
                    return silent();
                },
            }
        }
    }

    fn expire(&mut self) {
        let now = Instant::now();
        let late: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in late {
            let why = "The daemon has not answered in time. The request may still be carried out.";
            let failure = Failure::new(ErrorCode::OutcomeUnknown, why);
            match self.pending.remove(&id).map(|p| p.purpose) {
                Some(Purpose::Caller(answer)) => drop(answer.send(Err(failure))),
                Some(Purpose::Start(interest)) => {
                    if let Some(watched) = self.interests.get_mut(&interest)
                        && watched.started_by == Some(id)
                    {
                        watched.started_by = None;
                        for ready in watched.ready.drain(..) {
                            let _ = ready.send(Err(failure.clone()));
                        }
                    }
                }
                Some(Purpose::Older(thread, _)) => {
                    if let Some(watched) = self.interests.get_mut(&Interest::Thread(thread))
                        && watched.older_by == Some(id)
                    {
                        watched.older_by = None;
                        for answer in watched.older_ready.drain(..) {
                            let _ = answer.send(Err(failure.clone()));
                        }
                    }
                }
                Some(Purpose::Nothing) | None => {}
            }
        }
    }

    // Requests ---------------------------------------------------------------------

    async fn command(&mut self, command: Command) {
        match command {
            Command::Call {
                request,
                deadline,
                answer,
            } => {
                let queued = Queued {
                    request,
                    deadline,
                    answer,
                };
                if let Some(failure) = self.refusal() {
                    let _ = queued.answer.send(Err(failure));
                } else if self.out.is_some() {
                    self.send_call(queued);
                } else {
                    self.queued.push_back(queued);
                }
            }
            Command::Older { thread, answer } => {
                let failure = match self.interests.get_mut(&Interest::Thread(thread)) {
                    Some(w) if w.live && w.loaded_from.is_none() => {
                        let _ = answer.send(Ok(true));
                        return;
                    }
                    Some(w) if w.live => {
                        w.older_ready.push(answer);
                        return self.fetch_older(thread);
                    }
                    Some(_) => self.refusal().unwrap_or_else(|| {
                        Failure::new(ErrorCode::Conflict, "The thread is still loading.")
                    }),
                    None => Failure::new(ErrorCode::Invalid, "The thread is not being watched."),
                };
                let _ = answer.send(Err(failure));
            }
            Command::Watch { interest, ready } => {
                let refusal = self.refusal();
                let watched = self.interests.entry(interest).or_default();
                watched.count += 1;
                if watched.live {
                    let _ = ready.send(Ok(()));
                } else if let Some(failure) = refusal {
                    let _ = ready.send(Err(failure));
                } else {
                    watched.ready.push(ready);
                    if watched.started_by.is_none() && self.out.is_some() {
                        self.start(interest);
                    }
                }
            }
            Command::Unwatch(interest) => self.unwatch(interest).await,
            Command::Wake => {}
        }
    }

    async fn unwatch(&mut self, interest: Interest) {
        let Some(watched) = self.interests.get_mut(&interest) else {
            return;
        };
        watched.count -= 1;
        if watched.count > 0 {
            return;
        }
        self.interests.remove(&interest);
        if self.out.is_some() {
            let stop = match interest {
                Interest::Thread(thread) => Request::CloseThread { thread },
                Interest::Fleet => Request::WatchFleet { on: false },
                Interest::Job(job) => Request::CloseJobOutput { job },
            };
            let _ = self.request(stop, own_deadline(), Purpose::Nothing);
        }
        let _garbage = self
            .shared
            .update(|view| match interest {
                Interest::Thread(thread) => {
                    view.complete.remove(&thread);
                    let old = view.state.transcripts.remove(&thread);
                    old.map(Garbage::Transcript)
                }
                Interest::Fleet => {
                    view.samples.clear();
                    None
                }
                Interest::Job(job) => {
                    view.logs.remove(&job);
                    None
                }
            })
            .await;
    }

    /// Ask the daemon to begin, or begin again, with an interest.
    fn start(&mut self, interest: Interest) {
        let request = match interest {
            Interest::Thread(thread) => Request::OpenThread { thread },
            Interest::Fleet => Request::WatchFleet { on: true },
            Interest::Job(job) => Request::JobOutput {
                job,
                offset: self.shared.read().logs.get(&job).map_or(0, JobLog::end),
            },
        };
        let sent = self.request(request, own_deadline(), Purpose::Start(interest));
        if let (Ok(id), Some(watched)) = (sent, self.interests.get_mut(&interest)) {
            watched.live = false;
            watched.started_by = Some(id);
        }
    }

    /// Fetch the page before [`Watched::loaded_from`], unless that is under way.
    fn fetch_older(&mut self, thread: ThreadId) {
        let interest = Interest::Thread(thread);
        let Some(before) = self
            .interests
            .get(&interest)
            .filter(|w| w.older_by.is_none())
            .and_then(|w| w.loaded_from)
        else {
            return;
        };
        let request = Request::OlderItems { thread, before };
        let sent = self.request(request, own_deadline(), Purpose::Older(thread, before));
        if let (Ok(id), Some(watched)) = (sent, self.interests.get_mut(&interest)) {
            watched.older_by = Some(id);
        }
    }

    fn send_call(&mut self, queued: Queued) {
        if queued.answer.is_closed() {
            return; // The caller gave up, so do not surprise them.
        }
        let Queued {
            request,
            deadline,
            answer,
        } = queued;
        if let Err((failure, Purpose::Caller(answer))) =
            self.request(request, deadline, Purpose::Caller(answer))
        {
            let _ = answer.send(Err(failure));
        }
    }

    fn request(
        &mut self,
        request: Request,
        deadline: Instant,
        purpose: Purpose,
    ) -> Result<u64, (Failure, Purpose)> {
        let id = self.next_id;
        self.next_id += 1;
        let text = serde_json::to_string(&Call { id, request }).expect("requests can be encoded");
        if text.len() > MAX_FRAME {
            let why = "This is too large to send. Attach fewer or smaller images.";
            return Err((Failure::new(ErrorCode::Invalid, why), purpose));
        }
        if !self.send(Message::text(text)) {
            return Err((not_connected(), purpose));
        }
        self.pending.insert(id, Pending { deadline, purpose });
        Ok(id)
    }

    fn send(&self, message: Message) -> bool {
        self.out
            .as_ref()
            .is_some_and(|out| out.send(message).is_ok())
    }

    // Changing the view --------------------------------------------------------------

    async fn fold(&mut self, frames: Vec<Frame>) {
        if frames.is_empty() {
            return;
        }
        let mut effects = Effects::default();
        let shared = self.shared.clone();
        shared
            .update(|view| {
                for frame in frames {
                    match frame {
                        Frame::Reply(reply) => self.reply(view, reply, &mut effects),
                        Frame::Push(push) => self.push(view, push, &mut effects),
                    }
                }
            })
            .await;
        self.carry_out(effects);
    }

    fn carry_out(&mut self, effects: Effects) {
        self.shared.notify(&effects.topics);
        for (answer, result) in effects.answers {
            let _ = answer.send(result);
        }
        for (ready, result) in effects.ready {
            for answer in ready {
                let _ = answer.send(result.clone());
            }
        }
        for (older, result) in effects.older {
            for answer in older {
                let _ = answer.send(result.clone());
            }
        }
        for interest in effects.start {
            self.start(interest);
        }
        for thread in effects.fetch_older {
            self.fetch_older(thread);
        }
    }

    fn push(&mut self, view: &mut View, push: Push, effects: &mut Effects) {
        match push {
            Push::Event(event) => self.event(view, event, effects),
            Push::PageChanged { thread } => {
                if self.interests.contains_key(&Interest::Thread(thread)) {
                    effects.topics.insert(Topic::Page(thread));
                }
            }
            Push::Delta { event } => self.apply(view, event, effects),
            Push::Sample { sample } => {
                if self.interests.contains_key(&Interest::Fleet) {
                    view.add_sample(sample);
                    effects.topics.insert(Topic::Samples);
                }
            }
            Push::JobOutput { job, offset, text } => {
                let interest = Interest::Job(job);
                if let Some(watched) = self.interests.get_mut(&interest)
                    && watched.live
                {
                    if view.logs.entry(job).or_default().add(offset, &text) {
                        effects.topics.insert(Topic::Log(job));
                    } else {
                        watched.live = false;
                        effects.start.insert(interest);
                    }
                }
            }
        }
    }

    fn event(&mut self, view: &mut View, event: Sequenced, effects: &mut Effects) {
        if let Some((_, known)) = &mut self.resume {
            *known = event.seq;
        }
        self.apply(view, event.event, effects);
    }

    fn apply(&mut self, view: &mut View, event: Event, effects: &mut Effects) {
        let topic = Topic::of(&event);
        if let Event::ThreadDeleted { thread } = &event {
            view.complete.remove(thread);
            if let Some(watched) = self.interests.get_mut(&Interest::Thread(*thread)) {
                // Whatever is still asked for will not come.
                let gone = Failure::new(ErrorCode::NotFound, "The thread was deleted.");
                watched.live = false;
                watched.started_by = None;
                watched.loaded_from = None;
                watched.older_by = None;
                let ready = std::mem::take(&mut watched.ready);
                effects.ready.push((ready, Err(gone.clone())));
                let older = std::mem::take(&mut watched.older_ready);
                effects.older.push((older, Err(gone)));
            }
        }
        let about = match &event {
            Event::Item { item } => Some((item.thread, item.id)),
            Event::ItemDelta { thread, item, .. } => Some((*thread, *item)),
            _ => None,
        };
        let Some((thread, item)) = about else {
            // Only transcripts can diverge.
            let _ = view.state.apply(event);
            effects.topics.insert(topic);
            return;
        };
        let interest = Interest::Thread(thread);
        let Some(watched) = self.interests.get_mut(&interest) else {
            return;
        };
        if !watched.live || watched.loaded_from.is_some_and(|from| item < from) {
            return;
        }
        if view.state.apply(event).is_ok() {
            effects.topics.insert(topic);
        } else {
            watched.live = false;
            effects.start.insert(interest);
        }
    }

    fn reply(&mut self, view: &mut View, reply: Reply, effects: &mut Effects) {
        let Reply { id, result } = reply;
        // Unknown ids are answers that came too late.
        match self.pending.remove(&id).map(|p| p.purpose) {
            Some(Purpose::Caller(answer)) => effects.answers.push((answer, result)),
            Some(Purpose::Start(interest)) => self.started(view, id, interest, result, effects),
            Some(Purpose::Older(thread, before)) => {
                self.older(view, id, (thread, before), result, effects);
            }
            Some(Purpose::Nothing) | None => {}
        }
    }

    fn started(
        &mut self,
        view: &mut View,
        id: u64,
        interest: Interest,
        result: Result<Response, Failure>,
        effects: &mut Effects,
    ) {
        let Some(watched) = self.interests.get_mut(&interest) else {
            return;
        };
        if watched.started_by != Some(id) {
            return;
        }
        watched.started_by = None;
        let result = match (interest, result) {
            (
                Interest::Thread(thread),
                Ok(Response::Transcript {
                    transcript,
                    complete,
                }),
            ) => {
                watched.older_by = None;
                let old = view.state.transcripts.entry(thread).or_default();
                watched.loaded_from = put_page(old, transcript, None, complete, effects);
                note_page(view, thread, watched, effects);
                Ok(())
            }
            (Interest::Job(job), Ok(Response::JobOutput { offset, text, .. })) => {
                let log = view.logs.entry(job).or_default();
                if !log.add(offset, &text) {
                    // The daemon no longer has what comes in between.
                    *log = JobLog {
                        start: offset,
                        text,
                    };
                }
                effects.topics.insert(Topic::Log(job));
                Ok(())
            }
            (Interest::Fleet, Ok(_)) => Ok(()),
            (_, Ok(_)) => Err(unexpected()),
            (_, Err(failure)) => Err(failure),
        };
        watched.live = result.is_ok();
        effects
            .ready
            .push((std::mem::take(&mut watched.ready), result));
    }

    fn older(
        &mut self,
        view: &mut View,
        id: u64,
        (thread, before): (ThreadId, ItemId),
        result: Result<Response, Failure>,
        effects: &mut Effects,
    ) {
        let Some(watched) = self.interests.get_mut(&Interest::Thread(thread)) else {
            return;
        };
        // Otherwise the thread was started again since, and this page may not
        // connect to what is loaded now.
        if watched.older_by != Some(id) {
            return;
        }
        watched.older_by = None;
        let transcript = view.state.transcripts.entry(thread).or_default();
        let result = match result {
            Ok(Response::Transcript {
                transcript: page,
                complete,
            }) => {
                watched.loaded_from = put_page(transcript, page, Some(before), complete, effects);
                note_page(view, thread, watched, effects);
                Ok(complete)
            }
            other => {
                // Rather show less than something out of date.
                transcript.items.retain(|i| i.id >= before);
                effects.topics.insert(Topic::Transcript(thread));
                Err(other.err().unwrap_or_else(unexpected))
            }
        };
        effects
            .older
            .push((std::mem::take(&mut watched.older_ready), result));
    }
}

/// Put a page in the place of what it covers: everything from its first item, or
/// from the beginning if it is `complete`, up to `before`. Returns the new
/// [`Watched::loaded_from`].
fn put_page(
    transcript: &mut Transcript,
    page: Transcript,
    before: Option<ItemId>,
    complete: bool,
    effects: &mut Effects,
) -> Option<ItemId> {
    let first = page.items.first().map(|i| i.id).filter(|_| !complete);
    let items = &mut transcript.items;
    let start = first.map_or(0, |first| items.partition_point(|i| i.id < first));
    let end = before.map_or(items.len(), |before| {
        items.partition_point(|i| i.id < before)
    });
    let covered = start..end.max(start);
    let old = items.splice(covered, page.items).collect();
    effects
        ._garbage
        .push(Garbage::Transcript(Transcript { items: old }));
    first
}

/// After a page arrived: note whether the transcript is complete, and fetch again
/// what is still shown from before.
fn note_page(view: &mut View, thread: ThreadId, watched: &Watched, effects: &mut Effects) {
    match watched.loaded_from {
        None => drop(view.complete.insert(thread)),
        Some(from) => {
            view.complete.remove(&thread);
            let transcript = &view.state.transcripts[&thread];
            if transcript.items.first().is_some_and(|i| i.id < from) {
                effects.fetch_older.insert(thread);
            }
        }
    }
    effects.topics.insert(Topic::Transcript(thread));
}

/// Decode one message. `Err` means the connection is over.
fn receive(message: Option<Result<Message, tungstenite::Error>>) -> Result<Option<Frame>, String> {
    let text = match message {
        Some(Ok(Message::Text(text))) => text,
        Some(Ok(Message::Close(why))) => return Err(link::closed_because(why)),
        Some(Ok(_)) => return Ok(None),
        Some(Err(e)) => return Err(format!("The connection to the daemon broke: {e}.")),
        None => return Err(link::closed_because(None)),
    };
    let error = match serde_json::from_str(&text) {
        Ok(frame) => return Ok(Some(frame)),
        Err(error) => error,
    };
    // A newer daemon may send what this client does not know. Pushes can be ignored,
    // but whoever waits for an answer must hear about it.
    #[derive(Deserialize)]
    struct Id {
        id: u64,
    }
    tracing::debug!(%error, "ignoring a frame from a newer daemon");
    let reply = serde_json::from_str(&text).ok().map(|Id { id }| {
        let why = format!("The daemon's answer is of a kind this app does not know: {error}");
        Frame::Reply(Reply {
            id,
            result: Err(Failure::new(ErrorCode::Unsupported, why)),
        })
    });
    Ok(reply)
}

/// Writes until the connection's task drops the channel. Returns why it stopped.
async fn write(
    mut sink: SplitSink<Socket, Message>,
    mut outgoing: UnboundedReceiver<Message>,
    ping: Duration,
) -> String {
    let mut ping = link::every(ping);
    loop {
        let message = tokio::select! {
            message = outgoing.recv() => message,
            _ = ping.tick() => Some(Message::Ping(Default::default())),
        };
        let Some(message) = message else {
            let _ = sink.close().await;
            return String::new();
        };
        if let Err(e) = sink.send(message).await {
            // The daemon may have said why it hung up. Leave time to read that.
            sleep(Duration::from_millis(500)).await;
            return format!("The connection to the daemon broke: {e}.");
        }
    }
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn silent() -> End {
    End::Lost("The daemon stopped answering.".into())
}

fn own_deadline() -> Instant {
    Instant::now() + OWN_CALL
}

fn not_connected() -> Failure {
    Failure::new(ErrorCode::Offline, "There is no connection to the daemon.")
}

fn unexpected() -> Failure {
    Failure::new(ErrorCode::Failed, "The daemon gave an unexpected answer.")
}
