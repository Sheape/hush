//! What the made-up daemons answer.

use super::state::said;
use hush_core::{
    agent::*,
    event::Event,
    fleet::*,
    harness::{AuthState, HarnessKind},
    ids::*,
    project::*,
    request::Answer,
    state::Transcript,
    time::Timestamp,
    transcript::*,
    usage::*,
};
use hush_net::client::{Changes, JobLog, Topic, View};
use hush_protocol::{
    ErrorCode, Failure, Folder, Peer, Request, Response, RunJob, SearchHit,
    usage::{Group, Row},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

thread_local! {
    static HEARD: RefCell<VecDeque<Request>> = const { RefCell::new(VecDeque::new()) };
}

/// What the daemons were asked since the last call, oldest first, at most the last 64.
/// For tests: an answer leaves no other trace here.
pub fn heard() -> Vec<Request> {
    HEARD.take().into()
}

pub(crate) fn answer(view: &mut View, request: Request) -> (Result<Response, Failure>, Changes) {
    HEARD.with_borrow_mut(|heard| {
        heard.push_back(request.clone());
        if heard.len() > 64 {
            heard.pop_front();
        }
    });
    let mut desk = Desk {
        view,
        topics: Vec::new(),
    };
    let answer = desk.handle(request);
    (answer, desk.topics.into_iter().collect())
}

struct Desk<'a> {
    view: &'a mut View,
    topics: Vec<Topic>,
}

fn not_found(what: &str) -> Failure {
    Failure::new(ErrorCode::NotFound, format!("That {what} is gone."))
}

fn find<'a, K: Ord, T>(table: &'a BTreeMap<K, T>, id: &K, what: &str) -> Result<&'a T, Failure> {
    table.get(id).ok_or_else(|| not_found(what))
}

impl Desk<'_> {
    fn apply(&mut self, event: Event) {
        self.topics.push(Topic::of(&event));
        // Only a delta can diverge, and none are made here.
        let _ = self.view.state.apply(event);
    }

    fn agent(&mut self, id: AgentId, change: impl FnOnce(&mut Agent)) -> Result<(), Failure> {
        let mut agent = find(&self.view.state.agents, &id, "agent")?.clone();
        change(&mut agent);
        self.apply(Event::Agent { agent });
        Ok(())
    }

    fn interrupt(&mut self, id: AgentId) -> Result<(), Failure> {
        self.agent(id, |agent| {
            if agent.status.is_active() {
                agent.status = AgentStatus::Interrupted;
                agent.activity = None;
            }
        })
    }

    fn handle(&mut self, request: Request) -> Result<Response, Failure> {
        let state = &self.view.state;
        match request {
            Request::AddProject {
                path,
                name,
                trusted,
            } => {
                if let Some(known) = state.projects.values().find(|p| p.path == path) {
                    // The daemon looks at it again, and someone ran `git init` meanwhile.
                    let project = Project {
                        is_git: true,
                        ..known.clone()
                    };
                    let id = project.id;
                    self.apply(Event::Project { project });
                    return Ok(Response::Project { project: id });
                }
                let folder = path.rsplit('/').next().unwrap_or(&path).to_string();
                let project = Project {
                    id: ProjectId::new(),
                    name: name.unwrap_or(folder),
                    path,
                    is_git: true,
                    trusted,
                    created_at: Timestamp::now(),
                    archived: false,
                };
                let id = project.id;
                self.apply(Event::Project { project });
                return Ok(Response::Project { project: id });
            }
            Request::UpdateProject {
                project,
                name,
                trusted,
                archived,
            } => {
                let mut project = find(&state.projects, &project, "project")?.clone();
                project.name = name.unwrap_or(project.name);
                project.trusted = trusted.unwrap_or(project.trusted);
                project.archived = archived.unwrap_or(project.archived);
                self.apply(Event::Project { project });
            }
            Request::ListFolders { path } => return Ok(folders(path)),
            Request::CreateThread {
                project,
                title,
                orchestration,
                prompt,
                worktree,
                ..
            } => {
                orchestration
                    .validate()
                    .map_err(|e| Failure::new(ErrorCode::Invalid, e.0))?;
                let cwd = find(&state.projects, &project, "project")?.path.clone();
                let machine = self.view.daemon.as_ref().expect("a demo daemon").machine;
                let (id, now) = (ThreadId::new(), Timestamp::now());
                let mut agents: Vec<Agent> = Vec::new();
                for (role, spec) in orchestration.initial_agents() {
                    let taken = agents.iter().map(|a| a.persona.name.as_str());
                    let agent = AgentId::new();
                    let persona = Persona::generate(agent.as_uuid().as_u128() as u64, taken);
                    agents.push(Agent {
                        id: agent,
                        thread: id,
                        parent: None,
                        origin: AgentOrigin::Thread,
                        persona,
                        role,
                        task: None,
                        spec: spec.clone(),
                        status: AgentStatus::Working,
                        activity: Some("Reading the project".into()),
                        machine,
                        cwd: cwd.clone(),
                        model_in_use: spec.model.clone(),
                        session: None,
                        process: None,
                        context: None,
                        problem: None,
                        queued: Vec::new(),
                        checkout: Some(Checkout {
                            branch: Some("main".into()),
                            worktree,
                        }),
                        created_at: now,
                        updated_at: now,
                    });
                }
                let title = title.unwrap_or_else(|| {
                    let line = prompt.lines().next().unwrap_or("New thread");
                    line.chars().take(60).collect()
                });
                let lead = agents[0].id;
                let thread = Thread {
                    id,
                    project,
                    title,
                    orchestration,
                    lead,
                    run: None,
                    links: Vec::new(),
                    created_at: now,
                    updated_at: now,
                    archived: false,
                };
                self.apply(Event::Thread { thread });
                for agent in agents {
                    let id = agent.id;
                    self.apply(Event::Agent { agent });
                    self.say(id, &prompt)?;
                }
                self.view.complete.insert(id);
                return Ok(Response::Thread { thread: id });
            }
            Request::UpdateThread {
                thread,
                title,
                archived,
                links,
            } => {
                let mut thread = find(&state.threads, &thread, "thread")?.clone();
                thread.title = title.unwrap_or(thread.title);
                thread.archived = archived.unwrap_or(thread.archived);
                thread.links = links.unwrap_or(thread.links);
                self.apply(Event::Thread { thread });
            }
            Request::DeleteThread { thread } => self.apply(Event::ThreadDeleted { thread }),
            Request::OpenThread { thread } => {
                let transcript = state.transcripts.get(&thread).cloned();
                return Ok(Response::Transcript {
                    transcript: transcript.ok_or_else(|| not_found("thread"))?,
                    complete: true,
                });
            }
            Request::OlderItems { .. } => {
                return Ok(Response::Transcript {
                    transcript: Transcript::default(),
                    complete: true,
                });
            }
            Request::CloseThread { .. } | Request::WatchFleet { .. } => {}
            Request::Search { text } => return Ok(self.search(&text)),

            Request::Send { agent, text, .. } => {
                self.usable(agent)?;
                self.say(agent, &text)?;
                self.agent(agent, |agent| {
                    agent.status = AgentStatus::Working;
                    agent.problem = None;
                    agent.activity = Some("Thinking".into());
                })?;
            }
            Request::Interrupt { agent } => self.interrupt(agent)?,
            Request::StopThread { thread } => {
                let agents: Vec<_> = state.thread_agents(thread).map(|a| a.id).collect();
                for agent in agents {
                    self.interrupt(agent)?;
                }
            }
            Request::Answer { request, answer } => {
                let request = find(&state.requests, &request, "question")?.clone();
                self.apply(Event::RequestClosed {
                    request: request.id,
                    thread: request.thread,
                });
                let call = request.item.and_then(|id| {
                    let items = &self.view.state.transcripts.get(&request.thread)?.items;
                    items.iter().find(|item| item.id == id).cloned()
                });
                if let Some(mut item) = call {
                    match (&answer, &mut item.body) {
                        (Answer::Allow { .. }, _) => item.started_at = Some(Timestamp::now()),
                        (_, ItemBody::Tool(call)) => {
                            call.status = ToolStatus::Declined;
                            item.streaming = false;
                        }
                        _ => {}
                    }
                    self.apply(Event::Item { item });
                }
                let activity = match answer {
                    Answer::Allow { .. } | Answer::Answers { .. } => "Carrying on",
                    Answer::Deny { .. } | Answer::Dismiss => "Looking for another way",
                };
                self.agent(request.agent, |agent| {
                    agent.status = AgentStatus::Working;
                    agent.activity = Some(activity.into());
                })?;
            }
            Request::SetAgent {
                agent,
                model,
                effort,
                permission,
            } => self.agent(agent, |agent| {
                agent.spec.model = model.apply(agent.spec.model.take());
                agent.spec.effort = effort.apply(agent.spec.effort);
                agent.spec.permission = permission.unwrap_or(agent.spec.permission);
            })?,
            Request::RemoveQueued { agent, message } => {
                let queued = &find(&state.agents, &agent, "agent")?.queued;
                if !queued.iter().any(|m| m.id == message) {
                    return Err(Failure::new(
                        ErrorCode::Conflict,
                        "That message is no longer waiting, so it is too late to remove it.",
                    ));
                }
                self.agent(agent, |agent| agent.queued.retain(|m| m.id != message))?;
            }
            Request::RenameAgent {
                agent,
                name,
                avatar_seed,
            } => self.agent(agent, |agent| {
                agent.persona.name = name;
                agent.persona.avatar_seed = avatar_seed.unwrap_or(agent.persona.avatar_seed);
            })?,

            Request::DiscoverMachines => return Ok(peers()),
            Request::AddMachine {
                name,
                link,
                accepts_jobs,
            } => {
                let address = match &link {
                    MachineLink::Local => "this machine".to_string(),
                    MachineLink::Daemon { address } => address.clone(),
                    MachineLink::Ssh { destination, .. } => destination.clone(),
                };
                if address.starts_with("root@") {
                    let why = format!(
                        "{address} refused the login (Permission denied (publickey)). hush cannot \
                         type passwords: set up a key so that `ssh {address}` works without asking."
                    );
                    return Err(Failure::new(ErrorCode::Failed, why));
                }
                let id = MachineId::new();
                let machine = Machine {
                    id,
                    name: name.unwrap_or(address),
                    link,
                    accepts_jobs,
                    info: None,
                    status: MachineStatus::Offline {
                        reason: "Not reached yet".into(),
                    },
                    harnesses: Vec::new(),
                };
                self.apply(Event::Machine { machine });
                return Ok(Response::Machine { machine: id });
            }
            Request::UpdateMachine {
                machine,
                name,
                accepts_jobs,
            } => {
                let mut machine = find(&state.machines, &machine, "machine")?.clone();
                machine.name = name.unwrap_or(machine.name);
                machine.accepts_jobs = accepts_jobs.unwrap_or(machine.accepts_jobs);
                self.apply(Event::Machine { machine });
            }
            Request::RemoveMachine { machine } => self.apply(Event::MachineRemoved { machine }),
            Request::ClaimCores {
                agent,
                machine,
                request,
                reason,
            } => return self.claim(agent, machine, request, reason),
            Request::ReleaseCores { lease } => self.apply(Event::LeaseReleased { lease }),
            Request::RunJob(job) => return self.run(job),
            Request::CancelJob { job } => {
                let mut job = find(&state.jobs, &job, "job")?.clone();
                job.state = JobState::Cancelled;
                job.ended_at = Some(Timestamp::now());
                self.apply(Event::Job { job });
            }
            Request::JobOutput { job, .. } => {
                let done = find(&state.jobs, &job, "job")?.state.is_over();
                let log = self.view.logs.get(&job);
                return Ok(Response::JobOutput {
                    offset: 0,
                    text: log.map(|l| l.text.clone()).unwrap_or_default(),
                    done,
                });
            }

            Request::Usage(query) => return Ok(self.usage(&query)),
            Request::RefreshLimits => {
                for mut limits in state.limits.clone() {
                    limits.fetched_at = Timestamp::now();
                    self.apply(Event::Limits { limits });
                }
            }
            Request::RefreshHarnesses => {}

            Request::GetManifest
            | Request::GetConfiguration
            | Request::SetManifest { .. }
            | Request::PlanSync { .. }
            | Request::ApplySync { .. }
            | Request::ImportManifest { .. }
            | Request::ListDevices
            | Request::RevokeDevice { .. }
            | Request::Unpair
            | Request::CreatePairingCode => {
                let (answer, events) = super::config::answer(self.view, request);
                for event in events {
                    self.apply(event);
                }
                return answer;
            }
            Request::Tool(_) => {
                return Err(Failure::new(
                    ErrorCode::Forbidden,
                    "Only agents use these tools.",
                ));
            }
        }
        Ok(Response::Done)
    }

    /// A signed-out harness takes no messages.
    fn usable(&self, agent: AgentId) -> Result<(), Failure> {
        let state = &self.view.state;
        let agent = find(&state.agents, &agent, "agent")?;
        let machine = find(&state.machines, &agent.machine, "machine")?;
        let harness = machine.harnesses.iter();
        let mut signed_out = harness.filter(|h| h.auth == AuthState::SignedOut);
        match signed_out.find(|h| h.kind == agent.spec.harness) {
            Some(harness) => Err(Failure::new(
                ErrorCode::Failed,
                harness.problem.clone().unwrap_or("Not signed in.".into()),
            )),
            None => Ok(()),
        }
    }

    fn say(&mut self, agent: AgentId, text: &str) -> Result<(), Failure> {
        let thread = find(&self.view.state.agents, &agent, "agent")?.thread;
        let item = said(agent, thread, text);
        self.apply(Event::Item { item });
        Ok(())
    }

    fn search(&self, text: &str) -> Response {
        let wanted = text.to_lowercase();
        let items = self.view.state.transcripts.values().flat_map(|t| &t.items);
        let hits = items.filter_map(|item| {
            let (ItemBody::Text { text } | ItemBody::Prompt { text, .. }) = &item.body else {
                return None;
            };
            let line = text.lines().find(|l| l.to_lowercase().contains(&wanted))?;
            Some(SearchHit {
                thread: item.thread,
                item: item.id,
                snippet: line.chars().take(160).collect(),
            })
        });
        Response::SearchHits {
            hits: hits.take(50).collect(),
        }
    }

    fn claim(
        &mut self,
        agent: AgentId,
        machine: MachineId,
        request: CoreRequest,
        reason: Option<String>,
    ) -> Result<Response, Failure> {
        let state = &self.view.state;
        let info = find(&state.machines, &machine, "machine")?.info.as_ref();
        let info = info.ok_or_else(|| Failure::new(ErrorCode::Conflict, "It is offline."))?;
        // A new claim replaces the agent's last one on that machine.
        let mut leases = state.leases.values();
        let own = leases.find(|l| l.machine == machine && l.agent == agent);
        let own = own.map(|l| l.id);
        let free = |core: &u16| {
            let mut leases = state.leases.values();
            !leases.any(|l| l.machine == machine && Some(l.id) != own && l.cores.contains(*core))
        };
        let cores: CoreSet = match request {
            CoreRequest::Exact { cores } => {
                if let Some(taken) = cores.iter().find(|core| !free(core)) {
                    let why = format!("Core {taken} is taken.");
                    return Err(Failure::new(ErrorCode::Conflict, why));
                }
                cores
            }
            CoreRequest::Count { count, prefer } => {
                let mut open: Vec<&Core> = info.cores.iter().filter(|c| free(&c.index)).collect();
                open.sort_by_key(|core| Some(core.class) != prefer);
                if open.len() < usize::from(count) {
                    let why = format!("Only {} cores are free.", open.len());
                    return Err(Failure::new(ErrorCode::Conflict, why));
                }
                open.iter().take(count.into()).map(|c| c.index).collect()
            }
        };
        let enforced = info.os.enforces_leases();
        let lease = CoreLease {
            id: own.unwrap_or_else(LeaseId::new),
            machine,
            agent,
            cores: cores.clone(),
            reason,
            since: Timestamp::now(),
            by_user: true,
        };
        let id = lease.id;
        self.apply(Event::Lease { lease });
        Ok(Response::Lease {
            lease: id,
            cores,
            enforced,
        })
    }

    fn run(&mut self, run: RunJob) -> Result<Response, Failure> {
        find(&self.view.state.machines, &run.machine, "machine")?;
        let job = Job {
            id: JobId::new(),
            machine: run.machine,
            agent: run.agent,
            argv: run.argv,
            cores: None,
            state: JobState::Running,
            started_at: Timestamp::now(),
            ended_at: None,
        };
        let log = JobLog {
            start: 0,
            text: "Starting…\n".into(),
        };
        self.view.logs.insert(job.id, log);
        self.apply(Event::Job { job: job.clone() });
        Ok(Response::Job { job })
    }

    /// Splits what each agent spent over the days asked for, more on some than others.
    fn usage(&self, query: &hush_protocol::usage::Query) -> Response {
        let state = &self.view.state;
        let day = Duration::from_secs(86_400).as_millis() as i64;
        let offset = i64::from(query.utc_offset_secs) * 1000;
        let first = (query.from.0 + offset).div_euclid(day);
        let last = (query.to.0 - 1 + offset).div_euclid(day).min(first + 400);
        let mut rows: Vec<Row> = Vec::new();
        for (id, total) in &state.usage {
            let Some(agent) = state.agents.get(id) else {
                continue;
            };
            let project = state.threads.get(&agent.thread).map(|t| t.project);
            if query.thread.is_some_and(|t| t != agent.thread)
                || query.project.is_some_and(|p| Some(p) != project)
            {
                continue;
            }
            // Without days it is everything the agent spent.
            let daily = query.by.contains(&Group::Day);
            for date in if daily { first } else { last }..=last {
                let weekend = (date + 4).rem_euclid(7) % 6 == 0;
                let share = mix(agent.persona.avatar_seed ^ date as u64) % 100;
                if daily && (share < 45 || weekend && share < 85) {
                    continue;
                }
                // At one moment of the day, or a day asked for in two parts, as when the
                // clocks change, would count twice.
                let at = date * day - offset + day / 2 + i64::from(share as u32) * 60_000;
                if daily && !(query.from.0..query.to.0).contains(&at) {
                    continue;
                }
                let share = if daily { share } else { 400 };
                let part = |n: u64| n * share / 400;
                let has = |group| query.by.contains(&group);
                let row = Row {
                    day: has(Group::Day).then(|| civil(date)),
                    harness: has(Group::Harness).then_some(agent.spec.harness),
                    model: agent.spec.model.clone().filter(|_| has(Group::Model)),
                    project: project.filter(|_| has(Group::Project)),
                    machine: has(Group::Machine).then_some(agent.machine),
                    thread: has(Group::Thread).then_some(agent.thread),
                    agent: has(Group::Agent).then_some(agent.id),
                    on_plan: match agent.spec.harness {
                        HarnessKind::Freehand => None, // never says
                        harness => Some(harness != HarnessKind::DeepSeek),
                    }
                    .filter(|_| has(Group::OnPlan)),
                    total: UsageTotal {
                        tokens: Tokens {
                            input: part(total.tokens.input),
                            cache_read: part(total.tokens.cache_read),
                            cache_write: part(total.tokens.cache_write),
                            output: part(total.tokens.output),
                            reasoning: part(total.tokens.reasoning),
                        },
                        micro_usd: total.micro_usd * share / 400,
                        ..*total
                    },
                };
                let same = |old: &&mut Row| {
                    Row {
                        total: row.total,
                        ..(**old).clone()
                    } == row
                };
                match rows.iter_mut().find(same) {
                    Some(old) => old.total.merge(&row.total),
                    None => rows.push(row),
                }
            }
        }
        Response::Usage { rows }
    }
}

/// `YYYY-MM-DD` of a day counted from 1970, after Howard Hinnant's `civil_from_days`.
fn civil(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, (mp + 2) % 12 + 1);
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn folders(path: Option<String>) -> Response {
    let home = "/Users/robin";
    let path = path.unwrap_or_else(|| home.into());
    let names: &[(&str, bool)] = match path.as_str() {
        "/Users/robin" => &[("code", false), ("Documents", false), ("Downloads", false)],
        "/Users/robin/code" => &[
            ("lanternfish", true),
            ("tidepool-api", true),
            ("kelp-notes", true),
            ("sketches", false),
        ],
        _ => &[("docs", false), ("src", false), ("tests", false)],
    };
    let folder = |(name, is_git): &(&str, bool)| Folder {
        name: (*name).into(),
        path: format!("{path}/{name}"),
        is_git: *is_git,
    };
    Response::Folders {
        folders: names.iter().map(folder).collect(),
        parent: (path != home)
            .then(|| path.rsplit_once('/').map(|(up, _)| up.to_string()))
            .flatten(),
        path,
    }
}

fn peers() -> Response {
    let peer = |name: &str, os: &str, online, has_daemon| Peer {
        name: name.into(),
        address: format!("{name}.demo-tailnet.example"),
        os: os.into(),
        online,
        owner: Some("robin@example.com".into()),
        has_daemon,
    };
    Response::Peers {
        peers: vec![
            peer("granite", "linux", true, true),
            peer("nimbus-2", "linux", true, false),
            peer("robins-phone", "android", false, false),
        ],
    }
}
