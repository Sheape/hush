//! Commands run on fleet machines for agents, and their output.

use super::{Answered, ConnId, Hub, Msg, fleet::sentence, tools::answer};
use hush_core::{
    agent::{Message, MessageKind},
    event::Event,
    fleet::*,
    harness::Permission,
    ids::*,
    request,
    time::Timestamp,
};
use hush_fleet::{
    cores::choose,
    job::{self, JobEvent, JobHandle, JobSpec, Target},
    ssh::Host,
};
use hush_harness::approval;
use hush_protocol::{ErrorCode, Failure, Push, Response, RunJob};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Write},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::mpsc;

#[derive(Default)]
pub(super) struct Jobs {
    running: HashMap<JobId, Running>,
    next_read: u64,
    /// Jobs of agents that may only act with the user's consent.
    pub asked: HashMap<RequestId, Asked>,
    /// Agents whose jobs the user no longer wants to be asked about, until hush restarts.
    allowed: HashSet<AgentId>,
}

impl Jobs {
    pub(super) fn close_output(&mut self, conn: ConnId, job: JobId) {
        if let Some(running) = self.running.get_mut(&job) {
            running.watchers.remove(&conn);
        }
    }

    pub(super) fn disconnect(&mut self, conn: ConnId) {
        for running in self.running.values_mut() {
            running.watchers.remove(&conn);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Watch {
    Reading(u64),
    Live,
}

struct Running {
    handle: Option<JobHandle>,
    /// Bytes of output so far.
    written: u64,
    watchers: HashMap<ConnId, Watch>,
    waiting: Option<Waiting>,
    /// The agent was stopped, so the result must not wake it.
    quiet: bool,
}

pub(super) struct Asked {
    agent: AgentId,
    job: RunJob,
    waiting: Option<Waiting>,
}

/// An agent's tool call that wants to know how it ends.
struct Waiting {
    reply: Answered,
    until: Timestamp,
}

/// Longest a tool call waits. The shortest limit among the harnesses is 60 s.
const MAX_WAIT: u32 = 45;
/// Output sent to a client at once. The rest stays readable in the file.
const PAGE: u64 = 512 << 10;
const LOG_MAX: u64 = 64 << 20;
/// What the agent sees of the output: the end, where the errors are.
const TAIL: usize = 12_000;
const KEPT: usize = 50;
/// Jobs one agent may have running or waiting for the user.
const MAX_OPEN: usize = 20;

const LATER: &str = "The result will be sent to you when it ends. Do not poll or sleep. Carry on \
     with other work, or end your turn if there is none.";

impl Hub {
    fn log_path(&self, id: JobId) -> PathBuf {
        self.host.data_dir.join("jobs").join(format!("{id}.log"))
    }

    pub(super) fn run_job(&mut self, job: RunJob) -> Result<Response, Failure> {
        let job = self.start_job(job)?;
        Ok(Response::Job { job })
    }

    fn start_job(&mut self, job: RunJob) -> Result<Job, Failure> {
        let invalid = |why: &str| Err(Failure::new(ErrorCode::Invalid, why));
        let machine = self.known_machine(job.machine)?;
        if job.argv.first().is_none_or(|program| program.is_empty()) {
            return invalid("Give a program to run.");
        }
        if let MachineStatus::Offline { reason } = &machine.status {
            let why = format!("{} is offline. {reason}", machine.name);
            return Err(Failure::new(ErrorCode::Failed, why));
        }
        let target = match &machine.link {
            MachineLink::Local => Target::Local,
            MachineLink::Ssh { destination, port } => match Host::new(destination, *port) {
                Ok(host) => Target::Ssh(host),
                Err(e) => return invalid(&e.to_string()),
            },
            MachineLink::Daemon { .. } => return invalid("Ask that machine's own daemon."),
        };
        let cores = match (&job.cores, &machine.info) {
            (None, _) => job.agent.and_then(|a| self.held(a, job.machine)),
            (Some(_), None) => return invalid("The cores of that machine are not known yet."),
            (Some(request), Some(info)) => {
                let chosen = choose(info, &self.taken(job.machine, job.agent), request);
                let refused = |e| Failure::new(ErrorCode::Conflict, sentence(&format!("{e}")));
                Some(chosen.map_err(refused)?)
            }
        };
        let id = JobId::new();
        let path = self.log_path(id);
        let made = std::fs::create_dir_all(path.parent().expect("has a folder"));
        let log = made
            .and_then(|()| File::create_new(&path))
            .map_err(|e| Failure::new(ErrorCode::Failed, format!("{}: {e}", path.display())))?;

        let spec = JobSpec {
            id,
            cwd: job.cwd.into(),
            argv: job.argv.clone(),
            cores: cores.clone(),
            fetch: job.fetch,
            env: vec![],
            include: vec![],
        };
        let record = Job {
            id,
            machine: job.machine,
            agent: job.agent,
            argv: job.argv,
            cores,
            state: match target {
                Target::Local => JobState::Running,
                Target::Ssh(_) => JobState::Syncing,
            },
            started_at: Timestamp::now(),
            ended_at: None,
        };
        let (handle, events) = job::start(target, spec);
        let running = Running {
            handle: Some(handle),
            written: 0,
            watchers: HashMap::new(),
            waiting: None,
            quiet: false,
        };
        self.jobs.running.insert(id, running);
        self.commit(vec![Event::Job {
            job: record.clone(),
        }]);
        let (inbox, still_running) = (self.inbox.clone(), self.sessions.clone());
        let following = async move {
            let _still_running = still_running;
            follow(events, log, |news| {
                let work = move |hub: &mut Hub| hub.job_news(id, news);
                let _ = inbox.send(Msg::Then(Box::new(work)));
            })
            .await;
        };
        self.spawn(following, move |hub, ended| {
            if ended.is_err() {
                hub.job_news(
                    id,
                    News::lost("hush lost track of it because of a bug, see its log"),
                );
            }
        });
        Ok(record)
    }

    fn job_news(&mut self, id: JobId, news: News) {
        let Some(running) = self.jobs.running.get_mut(&id) else {
            return;
        };
        if !news.text.is_empty() {
            running.written = news.offset + news.text.len() as u64;
            let mut text = news.text;
            let mut left = running.watchers.len();
            running.watchers.retain(|conn, watch| {
                left -= 1;
                let Some(client) = self.clients.get(conn) else {
                    return false;
                };
                if *watch != Watch::Live {
                    return true;
                }
                let Ok(slot) = client.pushes.try_reserve() else {
                    self.clients.remove(conn);
                    return false;
                };
                slot.send(Push::JobOutput {
                    job: id,
                    offset: news.offset,
                    text: if left == 0 {
                        std::mem::take(&mut text)
                    } else {
                        text.clone()
                    },
                });
                true
            });
        }
        let (Some(state), Some(job)) = (news.state, self.state.jobs.get(&id)) else {
            return;
        };
        let mut job = job.clone();
        let over = state.is_over();
        job.state = state;
        job.ended_at = over.then(Timestamp::now);
        self.commit(vec![Event::Job { job: job.clone() }]);
        if !over {
            return;
        }
        let running = self.jobs.running.remove(&id).expect("found above");
        self.forget_old_jobs();
        let Some(agent) = job.agent else { return };
        let text = self.describe_end(&job, &news.tail);
        match running.waiting {
            Some(waiting) if !waiting.reply.is_closed() => {
                let failed = !matches!(job.state, JobState::Exited { code: 0 });
                answer(waiting.reply, if failed { Err(text) } else { Ok(text) });
            }
            _ if running.quiet => {}
            _ => self.tell(agent, text),
        }
    }

    /// Send an agent something hush found out for it.
    fn tell(&mut self, agent: AgentId, text: String) {
        let message = Message::from_agent(agent, MessageKind::Result, text);
        self.deliver(agent, message);
    }

    fn describe_end(&self, job: &Job, tail: &str) -> String {
        let machine = self.state.machines.get(&job.machine);
        let machine = machine.map_or("a removed machine", |m| &m.name);
        let command = hush_harness::prompt::one_line(&command_line(&job.argv), 100);
        let took = job.ended_at.unwrap_or(job.started_at).since(job.started_at);
        let how = match &job.state {
            JobState::Exited { code } => format!("exited with code {code}"),
            JobState::Cancelled => "was cancelled".into(),
            JobState::Failed { reason } => format!("failed: {reason}"),
            JobState::Syncing | JobState::Running => "is running".into(),
        };
        let cut = match tail.len() >= TAIL {
            true => format!(
                "\n(the end of it; all is in {})",
                self.log_path(job.id).display()
            ),
            false => String::new(),
        };
        let output = match tail.trim_end() {
            "" => "(no output)",
            output => output,
        };
        format!(
            "[`{command}` on {machine} {how} after {:.1} s. Job {}.]{cut}\n{output}",
            took.as_secs_f32(),
            job.id
        )
    }

    /// Output from `offset` on, or the end of it if that is much.
    pub(super) fn job_output(&mut self, conn: ConnId, id: JobId, offset: u64, reply: Answered) {
        if !self.state.jobs.contains_key(&id) {
            let why = "That job is no longer kept.";
            return drop(reply.send(Err(Failure::new(ErrorCode::NotFound, why))));
        }
        if reply.is_closed() || !self.clients.contains_key(&conn) {
            return;
        }
        let path = self.log_path(id);
        self.jobs.next_read += 1;
        let reading = Watch::Reading(self.jobs.next_read);
        let end = self.jobs.running.get_mut(&id).map(|running| {
            running.watchers.insert(conn, reading);
            running.written
        });
        let read = move || {
            let failed = |e| Failure::new(ErrorCode::Failed, format!("{}: {e}", path.display()));
            read_log(&path, offset, end).map_err(failed)
        };
        self.spawn_blocking(read, move |hub, read| {
            let done = end.is_none();
            let answer =
                read.flatten()
                    .map(|(offset, text)| Response::JobOutput { offset, text, done });
            let running = hub.jobs.running.get_mut(&id);
            // A close or another open may have overtaken this read.
            if running
                .as_ref()
                .is_some_and(|r| r.watchers.get(&conn) != Some(&reading))
            {
                return drop(reply.send(answer));
            }
            if running.as_ref().map(|r| r.written) != end {
                // More came meanwhile. What is pushed from now on must follow on the answer.
                hub.jobs.close_output(conn, id);
                return hub.job_output(conn, id, offset, reply);
            }
            let success = answer.is_ok();
            let sent = reply.send(answer);
            if let Some(running) = running {
                if success && sent.is_ok() && hub.clients.contains_key(&conn) {
                    running.watchers.insert(conn, Watch::Live);
                } else {
                    running.watchers.remove(&conn);
                }
            }
        });
    }

    pub(super) fn cancel_job(&mut self, id: JobId) {
        if let Some(running) = self.jobs.running.get_mut(&id) {
            // Its last event follows once the processes are gone.
            running.handle = None;
        }
    }

    /// End what an agent has running elsewhere, without telling it.
    pub(super) fn stop_jobs_of(&mut self, agent: AgentId) {
        for (id, running) in &mut self.jobs.running {
            let job = self.state.jobs.get(id);
            if job.is_some_and(|j| j.agent == Some(agent)) {
                running.quiet = true;
                running.handle = None;
            }
        }
        let asked = self.jobs.asked.iter().filter(|(_, a)| a.agent == agent);
        let asked: Vec<RequestId> = asked.map(|(id, _)| *id).collect();
        for id in asked {
            self.jobs.asked.remove(&id);
            self.close_request(id);
        }
    }

    /// Its tool calls are over, so results must come to it as messages.
    pub(super) fn stop_waiting(&mut self, agent: AgentId) {
        self.waits.retain(|w| w.caller != agent);
        for (id, running) in &mut self.jobs.running {
            if self
                .state
                .jobs
                .get(id)
                .is_some_and(|j| j.agent == Some(agent))
            {
                running.waiting = None;
            }
        }
        for asked in self.jobs.asked.values_mut().filter(|a| a.agent == agent) {
            asked.waiting = None;
        }
    }

    /// Jobs end with the daemon that started them.
    pub(super) fn pick_up_jobs(&mut self) {
        let jobs = self.state.jobs.values();
        let cut_off: Vec<_> = jobs.filter(|j| !j.state.is_over()).cloned().collect();
        for mut job in cut_off {
            job.state = JobState::Failed {
                reason: "hush stopped while it ran".into(),
            };
            job.ended_at = Some(Timestamp::now());
            self.commit(vec![Event::Job { job }]);
        }
    }

    fn forget_old_jobs(&mut self) {
        let jobs = self.state.jobs.values().filter(|j| j.state.is_over());
        let mut over: Vec<_> = jobs.map(|j| (j.ended_at, j.id)).collect();
        over.sort();
        let extra = over.len().saturating_sub(KEPT);
        for (_, job) in over.drain(..extra) {
            let _ = std::fs::remove_file(self.log_path(job));
            self.commit(vec![Event::JobRemoved { job }]);
        }
    }

    // From agents --------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn job_tool(
        &mut self,
        caller: AgentId,
        machine: Option<String>,
        argv: Vec<String>,
        count: Option<u16>,
        fetch: Vec<String>,
        timeout_secs: Option<u32>,
        reply: Answered,
    ) {
        let jobs = self.state.jobs.values();
        let running = jobs.filter(|j| j.agent == Some(caller) && !j.state.is_over());
        let asked = self.jobs.asked.values().filter(|a| a.agent == caller);
        if running.count() + asked.count() >= MAX_OPEN {
            let text = "You have too many jobs open. Wait for one to end, or stop one.";
            return answer(reply, Err(text.into()));
        }
        let machine = match &machine {
            Some(name) => self.machine_named(Some(name)),
            None => self.least_busy(),
        };
        let machine = match machine {
            Ok(id) if !self.state.machines[&id].accepts_jobs => {
                let name = &self.state.machines[&id].name;
                return answer(reply, Err(format!("The user keeps jobs off {name}.")));
            }
            Ok(id) => id,
            Err(why) => return answer(reply, Err(why)),
        };
        let agent = &self.state.agents[&caller];
        let job = RunJob {
            machine,
            agent: Some(caller),
            cwd: agent.cwd.clone(),
            argv,
            cores: count.map(|count| CoreRequest::Count {
                count,
                prefer: None,
            }),
            fetch,
        };
        let wait = Duration::from_secs(timeout_secs.unwrap_or(MAX_WAIT).min(MAX_WAIT).into());
        let until = Timestamp::now().plus(wait);
        let waiting = Waiting { reply, until };
        match agent.spec.permission {
            Permission::Plan => answer(
                waiting.reply,
                Err("You are planning and may not run commands.".into()),
            ),
            Permission::Ask | Permission::AcceptEdits if !self.jobs.allowed.contains(&caller) => {
                self.ask_about_job(caller, job, waiting);
            }
            _ => self.start_for(job, Some(waiting)),
        }
        self.settle_jobs();
        self.spawn(tokio::time::sleep(wait), |hub, _| hub.settle_jobs());
    }

    fn start_for(&mut self, job: RunJob, waiting: Option<Waiting>) {
        let agent = job.agent.expect("jobs of agents only");
        match self.start_job(job) {
            Ok(job) => {
                let running = self.jobs.running.get_mut(&job.id);
                running.expect("just started").waiting = waiting;
            }
            Err(failure) => match waiting {
                Some(waiting) => answer(waiting.reply, Err(failure.message)),
                None => self.tell(
                    agent,
                    format!("[The job did not start.]\n{}", failure.message),
                ),
            },
        }
    }

    /// hush runs the command, so the harness's own sandbox and approvals do not see it.
    fn ask_about_job(&mut self, agent: AgentId, job: RunJob, waiting: Waiting) {
        let id = RequestId::new();
        let machine = &self.state.machines[&job.machine].name;
        // Quoted, so that no name can pass for something else.
        let place = format!("Run on {machine}, with the files of {:?}.", job.cwd);
        let fetch = job.fetch.iter().map(|path| format!("{path:?}"));
        let fetch = fetch.collect::<Vec<_>>().join(", ");
        // These replace files here, which the command alone does not show.
        let fetch = (!fetch.is_empty()).then(|| format!("Copy back {fetch}."));
        let command = command_line(&job.argv);
        // An agent can also name the machine it runs on.
        let always = "Commands that this agent runs through hush, on any machine and this one \
                      too, until hush restarts.";
        let request = request::Request {
            id,
            agent,
            thread: self.state.agents[&agent].thread,
            at: Timestamp::now(),
            item: None,
            body: approval::command(
                &command,
                &[Some(place), fetch],
                &command,
                Some(always.into()),
            ),
        };
        self.open_request(request);
        let asked = Asked {
            agent,
            job,
            waiting: Some(waiting),
        };
        self.jobs.asked.insert(id, asked);
    }

    pub(super) fn answer_job(
        &mut self,
        id: RequestId,
        given: request::Answer,
    ) -> Result<Response, Failure> {
        use request::Answer;
        if matches!(given, Answer::Answers { .. }) {
            let why = "That answer does not fit the request.";
            return Err(Failure::new(ErrorCode::Invalid, why));
        }
        let Some(asked) = self.jobs.asked.remove(&id) else {
            return Ok(Response::Done);
        };
        self.close_request(id);
        let waiting = asked.waiting.filter(|w| !w.reply.is_closed());
        let reason = match given {
            Answer::Allow { always } => {
                if always {
                    self.jobs.allowed.insert(asked.agent);
                }
                self.start_for(asked.job, waiting);
                return Ok(Response::Done);
            }
            Answer::Deny { reason } => reason,
            _ => None,
        };
        let reason = reason
            .map(|r| format!(" They said: {r}"))
            .unwrap_or_default();
        let text = format!("The user did not allow this job.{reason}");
        match waiting {
            Some(waiting) => answer(waiting.reply, Err(text)),
            None => self.tell(asked.agent, text),
        }
        Ok(Response::Done)
    }

    /// Let go of tool calls that have waited long enough.
    pub(super) fn settle_jobs(&mut self) {
        let now = Timestamp::now();
        let due = |waiting: &mut Option<Waiting>| {
            let over = |w: &mut Waiting| w.until <= now || w.reply.is_closed();
            waiting.take_if(over).map(|w| w.reply)
        };
        for (id, running) in &mut self.jobs.running {
            if let Some(reply) = due(&mut running.waiting) {
                answer(reply, Ok(format!("Job {id} is still running. {LATER}")));
            }
        }
        for asked in self.jobs.asked.values_mut() {
            if let Some(reply) = due(&mut asked.waiting) {
                let text = "The user has not allowed this job yet.";
                answer(reply, Ok(format!("{text} {LATER}")));
            }
        }
    }

    /// Another machine for a job, by cores to spare.
    fn least_busy(&self) -> Result<MachineId, String> {
        let machines = self.state.machines.values();
        let open = machines.filter(|m| {
            m.accepts_jobs && m.id != self.host.machine && m.status == MachineStatus::Online
        });
        open.max_by(|a, b| self.spare(a).total_cmp(&self.spare(b)))
            .map(|m| m.id)
            .ok_or_else(|| "No other machine takes jobs now. Run the command here yourself.".into())
    }
}

struct News {
    /// Where `text` begins in the log.
    offset: u64,
    text: String,
    state: Option<JobState>,
    /// The end of all output. Only with the last state.
    tail: String,
}

impl News {
    /// The last there is, when nobody can say how the job ended.
    fn lost(reason: &str) -> Self {
        let reason = reason.into();
        News {
            offset: 0,
            text: String::new(),
            state: Some(JobState::Failed { reason }),
            tail: String::new(),
        }
    }
}

/// Write a job's output to its log and report it in batches.
async fn follow(mut events: mpsc::Receiver<JobEvent>, mut log: File, report: impl Fn(News)) {
    let mut batch = vec![];
    let mut written = 0;
    let mut tail = String::new();
    let mut full = false;
    loop {
        let ended = events.recv_many(&mut batch, 64).await == 0;
        let (mut text, mut state) = (String::new(), None);
        for event in batch.drain(..) {
            match event {
                JobEvent::Output(more) => text.push_str(&more),
                JobEvent::Note(note) => {
                    let so_far = if text.is_empty() { &tail } else { &text };
                    if !so_far.is_empty() && !so_far.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&format!("[hush] {note}\n"));
                }
                JobEvent::State(s) => state = Some(s),
            }
        }
        if ended {
            state = News::lost("hush lost track of it").state;
        }
        tail.push_str(&text);
        if tail.len() > TAIL {
            tail.drain(..tail.ceil_char_boundary(tail.len() - TAIL));
        }
        if full {
            text.clear();
        } else if written + text.len() as u64 > LOG_MAX {
            full = true;
            text = "\n[hush] The output is too long to keep. The rest is left out.\n".into();
        }
        if let Err(error) = log.write_all(text.as_bytes()) {
            tracing::warn!(%error, "cannot write a job's log");
            // Offsets must match the file.
            full = true;
            text.clear();
        }
        let over = state.as_ref().is_some_and(JobState::is_over);
        if !text.is_empty() || state.is_some() {
            let offset = written;
            written += text.len() as u64;
            report(News {
                offset,
                text,
                state,
                tail: if over {
                    std::mem::take(&mut tail)
                } else {
                    String::new()
                },
            });
        }
        if over {
            return;
        }
        // Joins the output of chatty commands. What piles up meanwhile slows them down.
        tokio::time::sleep(Duration::from_millis(33)).await;
    }
}

/// Text from about `offset` to `end`, or to the end of the file.
fn read_log(path: &Path, offset: u64, end: Option<u64>) -> io::Result<(u64, String)> {
    let file = File::open(path)?;
    let end = match end {
        Some(end) => end,
        None => file.metadata()?.len(),
    };
    let mut start = offset.min(end).max(end.saturating_sub(PAGE));
    let mut bytes = vec![0; (end - start) as usize];
    file.read_exact_at(&mut bytes, start)?;
    // A cut can fall inside a character.
    let inside = |b: &&u8| **b & 0b1100_0000 == 0b1000_0000;
    let skip = bytes.iter().take(3).take_while(inside).count();
    start += skip as u64;
    bytes.drain(..skip);
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
    Ok((start, text))
}
