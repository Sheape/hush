//! The cast and their work. All names, code and numbers are invented.

use hush_core::{
    agent::*, fleet::*, harness::*, ids::*, limits::*, orchestration::*, project::*, request::*,
    state::State, time::Timestamp, transcript::*, usage::*,
};
use hush_net::client::{DaemonInfo, JobLog, View};
use hush_protocol::DaemonRun;
use std::collections::VecDeque;
use uuid::Uuid;

mod showcase;
pub(super) use showcase::populate as showcase;

pub const ORCHESTRATOR: &str = "Stream texture uploads without stalling the frame";
pub const LANES: &str = "Three designs for the asset cache";
pub const TEAM: &str = "Move sessions to the new store";
pub const PIPELINE: &str = "Release 0.9";
pub const REVIEW: &str = "Retry uploads with backoff";
pub const SOLO: &str = "Why does the login test fail on Mondays";
pub const BUSY: &str = "Port the shader tests to the new runner";

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// The Mac's daemon with an SSH worker, and the Linux box's own daemon.
pub fn views() -> Vec<View> {
    let mut ids = Ids(0);
    let machines = [ids.next(), ids.next(), ids.next()].map(MachineId::from);
    vec![mac(&mut ids, machines), linux(&mut ids, machines)]
}

/// Ids that are the same on every run and older than any made later.
struct Ids(u128);

impl Ids {
    fn next(&mut self) -> Uuid {
        self.0 += 1;
        Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000 + self.0)
    }
}

struct Builder<'a> {
    ids: &'a mut Ids,
    now: Timestamp,
    machine: MachineId,
    state: State,
}

struct Cast<'a> {
    thread: ThreadId,
    parent: Option<AgentId>,
    origin: AgentOrigin,
    role: &'a str,
    seed: u64,
    spec: AgentSpec,
    status: AgentStatus,
    task: Option<&'a str>,
    activity: Option<&'a str>,
    /// Thousands of tokens.
    spent: u64,
}

fn spec(harness: HarnessKind, model: &str, effort: Option<Effort>) -> AgentSpec {
    AgentSpec {
        harness,
        model: Some(model.into()),
        effort,
        permission: Permission::AcceptEdits,
    }
}

fn claude() -> AgentSpec {
    spec(HarnessKind::ClaudeCode, "opus", Some(Effort::High))
}
fn codex() -> AgentSpec {
    spec(HarnessKind::Codex, "gpt-6.2-sol", Some(Effort::Medium))
}
fn antigravity() -> AgentSpec {
    spec(HarnessKind::Antigravity, "gemini-pro", None)
}
fn freehand() -> AgentSpec {
    spec(HarnessKind::Freehand, "default", None)
}
fn open_code() -> AgentSpec {
    spec(HarnessKind::OpenCode, "qwen-coder", None)
}
fn pi() -> AgentSpec {
    spec(HarnessKind::Pi, "sonnet", Some(Effort::Low))
}
fn deep_seek() -> AgentSpec {
    spec(HarnessKind::DeepSeek, "deepseek-reasoner", None)
}

impl Builder<'_> {
    fn ago(&self, ms: i64) -> Timestamp {
        Timestamp(self.now.0 - ms)
    }

    fn project(&mut self, name: &str, path: &str, trusted: bool) -> ProjectId {
        let id = self.ids.next().into();
        let project = Project {
            id,
            name: name.into(),
            path: path.into(),
            workspace: None,
            is_git: true,
            trusted,
            created_at: self.ago(40 * DAY),
            archived: false,
        };
        self.state.projects.insert(id, project);
        id
    }

    fn thread(
        &mut self,
        project: ProjectId,
        title: &str,
        orchestration: Orchestration,
        updated: i64,
    ) -> ThreadId {
        let id = self.ids.next().into();
        let thread = Thread {
            id,
            project,
            title: title.into(),
            orchestration,
            lead: self.ids.next().into(), // replaced by the first agent
            run: None,
            watch: None,
            links: Vec::new(),
            page_shared: false,
            created_at: self.ago(updated + 3 * HOUR),
            updated_at: self.ago(updated),
            archived: false,
        };
        self.state.threads.insert(id, thread);
        self.state.transcripts.insert(id, Default::default());
        id
    }

    fn link(&mut self, thread: ThreadId, url: &str, title: Option<&str>) {
        let link = Link::new(url, title.map(Into::into)).expect("a web address");
        let thread = self.state.threads.get_mut(&thread).expect("made before");
        thread.links.push(link);
    }

    fn agent(&mut self, cast: Cast) -> AgentId {
        let id = self.ids.next().into();
        let first = self.state.thread_agents(cast.thread).next().is_none();
        let taken: Vec<String> = self
            .state
            .thread_agents(cast.thread)
            .map(|a| a.persona.name.clone())
            .collect();
        let persona = Persona::generate(cast.seed, taken.iter().map(String::as_str));
        let thread = self
            .state
            .threads
            .get_mut(&cast.thread)
            .expect("made before");
        if first {
            thread.lead = id;
        }
        let (created_at, updated_at) = (thread.created_at, thread.updated_at);
        let project = &self.state.projects[&thread.project];
        let lanes = matches!(thread.orchestration, Orchestration::Lanes { .. });
        let used = cast.spent * 1_000;
        let running = cast.status.is_active();
        let agent = Agent {
            id,
            thread: cast.thread,
            parent: cast.parent,
            origin: cast.origin,
            role: cast.role.into(),
            task: cast.task.map(Into::into),
            status: cast.status,
            activity: cast.activity.map(Into::into),
            machine: self.machine,
            cwd: project.path.clone(),
            model_in_use: cast.spec.model.clone(),
            session: Some(format!("demo-{}", cast.seed)),
            process: running.then_some(ProcessId {
                pid: 40_000 + cast.seed as u32,
                started: 1,
            }),
            context: Some(ContextUse {
                used: (used / 6).min(168_000),
                window: Some(200_000),
            }),
            problem: None,
            queued: Vec::new(),
            checkout: Some(Checkout {
                branch: Some(match (lanes, cast.parent) {
                    (true, _) => format!("hush/{}", persona.name.to_lowercase()),
                    (_, Some(_)) => "texture-streaming".into(),
                    _ => "main".into(),
                }),
                worktree: lanes || cast.parent.is_some(),
            }),
            persona,
            created_at,
            updated_at,
            spec: cast.spec,
        };
        let harness = agent.spec.harness;
        self.state.agents.insert(id, agent);
        let total = UsageTotal {
            tokens: Tokens {
                input: used / 12,
                cache_read: used * 9 / 12,
                cache_write: used / 12,
                output: used / 12,
                reasoning: used / 30,
            },
            micro_usd: used * 2,
            estimated: harness != HarnessKind::ClaudeCode,
            unpriced: harness == HarnessKind::Freehand,
        };
        self.state.usage.insert(id, total);
        id
    }

    fn item(&mut self, agent: AgentId, ago: i64, streaming: bool, body: ItemBody) -> ItemId {
        let id = self.ids.next().into();
        let took = match &body {
            ItemBody::Tool(call) if call.status != ToolStatus::Running => match call.class {
                ToolClass::Command => Some((3 + call.title.len() as i64 % 40) * SECOND),
                ToolClass::Web | ToolClass::Mcp | ToolClass::Agent => Some(2 * SECOND),
                _ => Some(SECOND / 5),
            },
            _ => None,
        };
        let item = Item {
            id,
            agent,
            thread: self.state.agents[&agent].thread,
            turn: None,
            at: self.ago(ago),
            started_at: None,
            ended_at: took.map(|took| self.ago((ago - took).max(0))),
            reactions: Vec::new(),
            reply_to: None,
            streaming,
            body,
        };
        let transcript = self.state.transcripts.get_mut(&item.thread);
        transcript.expect("made with the thread").upsert(item);
        id
    }

    fn prompt(&mut self, agent: AgentId, ago: i64, text: &str) {
        let body = ItemBody::Prompt {
            text: text.into(),
            from: None,
            images: Vec::new(),
        };
        self.item(agent, ago, false, body);
    }

    fn message(&mut self, from: AgentId, to: AgentId, ago: i64, text: &str) {
        let body = ItemBody::Prompt {
            text: text.into(),
            from: Some(from),
            images: Vec::new(),
        };
        self.item(to, ago, false, body);
    }

    fn says(&mut self, agent: AgentId, ago: i64, text: &str) {
        self.item(agent, ago, false, ItemBody::Text { text: text.into() });
    }

    fn thinks(&mut self, agent: AgentId, ago: i64, text: &str) {
        self.item(agent, ago, false, ItemBody::Reasoning { text: text.into() });
    }

    fn tool(&mut self, agent: AgentId, ago: i64, class: ToolClass, title: &str, output: &str) {
        self.call(agent, ago, class, title, output, None, ToolStatus::Ok);
    }

    #[allow(clippy::too_many_arguments)] // all of them differ from call to call
    fn call(
        &mut self,
        agent: AgentId,
        ago: i64,
        class: ToolClass,
        title: &str,
        output: &str,
        diff: Option<&str>,
        status: ToolStatus,
    ) -> ItemId {
        let (name, key) = match class {
            ToolClass::Command => ("Bash", "command"),
            ToolClass::Read => ("Read", "path"),
            ToolClass::Edit => ("Edit", "path"),
            ToolClass::Search => ("Grep", "pattern"),
            ToolClass::Web => ("WebFetch", "url"),
            ToolClass::Mcp => ("run_job", "argv"),
            ToolClass::Agent => ("hush.spawn_agent", "task"),
            ToolClass::Other => ("Tool", "input"),
        };
        let exit_code = match (class, status) {
            (ToolClass::Command, ToolStatus::Ok) => Some(0),
            (ToolClass::Command, ToolStatus::Failed) => Some(101),
            _ => None,
        };
        let call = ToolCall {
            call_id: format!("call-{}", self.ids.0),
            name: name.into(),
            class,
            title: title.into(),
            input: serde_json::json!({ key: title }),
            output: output.into(),
            diff: diff.map(Into::into),
            status,
            exit_code,
        };
        self.item(
            agent,
            ago,
            status == ToolStatus::Running,
            ItemBody::Tool(call),
        )
    }

    fn started(&mut self, by: AgentId, agent: AgentId, ago: i64) {
        self.item(by, ago, false, ItemBody::AgentStarted { agent });
    }

    /// `item` is the tool call it is about.
    fn asks(&mut self, agent: AgentId, ago: i64, item: Option<ItemId>, body: RequestBody) {
        let id = self.ids.next().into();
        let request = Request {
            id,
            agent,
            thread: self.state.agents[&agent].thread,
            at: self.ago(ago),
            item,
            body,
        };
        self.state.requests.insert(id, request);
    }

    fn task(
        &mut self,
        thread: ThreadId,
        title: &str,
        state: TaskState,
        owner: Option<AgentId>,
        blocked_by: Vec<TaskId>,
    ) -> TaskId {
        let id = self.ids.next().into();
        let task = Task {
            id,
            thread,
            title: title.into(),
            detail: String::new(),
            state,
            owner,
            blocked_by,
            updated_at: self.ago(9 * MINUTE),
        };
        self.state.tasks.insert(id, task);
        id
    }

    fn lease(&mut self, machine: MachineId, agent: AgentId, cores: &str, reason: &str) {
        let id = self.ids.next().into();
        let lease = CoreLease {
            id,
            machine,
            agent,
            cores: cores.parse().expect("a core list"),
            reason: Some(reason.into()),
            since: self.ago(7 * MINUTE),
            by_user: false,
        };
        self.state.leases.insert(id, lease);
    }

    fn job(
        &mut self,
        machine: MachineId,
        agent: AgentId,
        command: &str,
        cores: &str,
        state: JobState,
        started: i64,
    ) -> JobId {
        let id = self.ids.next().into();
        let over = !matches!(state, JobState::Running | JobState::Syncing);
        let job = Job {
            id,
            machine,
            agent: Some(agent),
            argv: command.split(' ').map(Into::into).collect(),
            cores: Some(cores.parse().expect("a core list")),
            state,
            started_at: self.ago(started),
            ended_at: over.then(|| self.ago(started - 96 * SECOND)),
        };
        self.state.jobs.insert(id, job);
        id
    }

    fn limits(
        &mut self,
        harness: HarnessKind,
        account: &str,
        plan: &str,
        windows: &[(&str, f32, i64, i64)],
        credits: &[&str],
        age: i64,
    ) {
        let windows = windows
            .iter()
            .map(|(label, used, resets, length)| LimitWindow {
                label: (*label).into(),
                used_percent: *used,
                resets_at: Some(Timestamp(self.now.0 + resets)),
                length_secs: Some((length / SECOND) as u64),
            });
        let limits = AccountLimits {
            harness,
            machine: self.machine,
            account: Some(account.into()),
            plan: Some(plan.into()),
            windows: windows.collect(),
            credits: credits.iter().map(|c| (*c).into()).collect(),
            fetched_at: self.ago(age),
            error: None,
        };
        self.state.limits.push(limits);
    }

    /// Two minutes of history ending now, and everything else a client keeps.
    fn finish(self, samples: &[MachineId]) -> View {
        let mut view = View {
            daemon: Some(DaemonInfo {
                run: DaemonRun(format!("demo-{}", self.machine)),
                machine: self.machine,
                version: "0.9.0".into(),
            }),
            complete: self.state.threads.keys().copied().collect(),
            state: self.state,
            ..View::default()
        };
        for machine in samples {
            let mut history = VecDeque::new();
            for second in (0..120).rev() {
                let at = Timestamp(self.now.0 - second * SECOND);
                if let Some(sample) = super::live::sample(&view, *machine, at) {
                    history.push_back(sample);
                }
            }
            view.samples.insert(*machine, history);
        }
        let running = view
            .state
            .jobs
            .values()
            .filter(|j| j.state == JobState::Running);
        let logs: Vec<JobId> = running.map(|j| j.id).collect();
        for job in logs {
            let log = JobLog {
                start: 0,
                text: JOB_OUTPUT.into(),
            };
            view.logs.insert(job, log);
        }
        view
    }
}

fn machine(id: MachineId, kind: usize, local: bool, harnesses: &[HarnessKind]) -> Machine {
    let cores = |classes: &[(CoreClass, u16, u16)]| {
        let mut out = Vec::new();
        for (class, count, threads) in classes {
            for i in 0..*count {
                let index = out.len() as u16;
                out.push(Core {
                    index,
                    physical: index - i % threads,
                    class: *class,
                });
            }
        }
        out
    };
    let gb = 1 << 30;
    let (name, os, arch, cpu, cores, memory, link) = match kind {
        0 => (
            "juniper",
            Os::MacOs,
            "aarch64",
            "Apple M1 Pro",
            cores(&[
                (CoreClass::Efficiency, 2, 1),
                (CoreClass::Performance, 8, 1),
            ]),
            32 * gb,
            MachineLink::Daemon {
                address: "ws://juniper:7717".into(),
            },
        ),
        1 => (
            "basalt",
            Os::Linux,
            "x86_64",
            "Intel Core Ultra 5 125H",
            cores(&[
                (CoreClass::Performance, 8, 2),
                (CoreClass::Efficiency, 8, 1),
                (CoreClass::LowPower, 2, 1),
            ]),
            64 * gb,
            MachineLink::Daemon {
                address: "ws://basalt:7717".into(),
            },
        ),
        _ => (
            "cirrus",
            Os::Linux,
            "x86_64",
            "AMD EPYC 9B14",
            cores(&[(CoreClass::Uniform, 8, 1)]),
            16 * gb,
            MachineLink::Ssh {
                destination: "build@cirrus".into(),
                port: None,
            },
        ),
    };
    Machine {
        id,
        name: name.into(),
        link: if local { MachineLink::Local } else { link },
        accepts_jobs: kind > 0,
        info: Some(MachineInfo {
            hostname: name.into(),
            os,
            arch: arch.into(),
            cpu_model: cpu.into(),
            cores,
            memory_bytes: memory,
        }),
        status: MachineStatus::Online,
        harnesses: harnesses
            .iter()
            .map(|harness_kind| {
                let mut found = harness(*harness_kind);
                if kind == 1 && *harness_kind == HarnessKind::ClaudeCode {
                    found.version = Some("3.3.8".into()); // for the config page to update
                }
                found
            })
            .collect(),
    }
}

fn harness(kind: HarnessKind) -> HarnessStatus {
    let model = |id: &str, label: &str, efforts: &[Effort], default: bool| ModelInfo {
        id: id.into(),
        label: label.into(),
        efforts: efforts.to_vec(),
        default_effort: efforts.get(efforts.len() / 2).copied(),
        context_window: Some(200_000),
        is_default: default,
    };
    use Effort::{High, Low, Max, Medium, XHigh};
    let signed_in = |method: &str| AuthState::SignedIn {
        method: Some(method.into()),
    };
    let (version, auth, models, problem) = match kind {
        HarnessKind::ClaudeCode => (
            "3.4.1",
            signed_in("Max plan"),
            vec![
                model("opus", "Opus", &[Low, Medium, High, Max], true),
                model("sonnet", "Sonnet", &[Low, Medium, High], false),
                model("haiku", "Haiku", &[], false),
            ],
            None,
        ),
        HarnessKind::Codex => (
            "1.12.0",
            signed_in("ChatGPT plan"),
            vec![
                model(
                    "gpt-6.2-astra",
                    "GPT-6.2 Astra",
                    &[Low, Medium, High, XHigh],
                    false,
                ),
                model("gpt-6.2-sol", "GPT-6.2 Sol", &[Low, Medium, High], true),
            ],
            None,
        ),
        HarnessKind::Antigravity => (
            "1.6.4",
            AuthState::Unknown,
            vec![model("gemini-pro", "Gemini Pro", &[], true)],
            None,
        ),
        HarnessKind::Freehand => ("0.8.2", signed_in("API key"), Vec::new(), None),
        HarnessKind::OpenCode => (
            "2.1.7",
            signed_in("Go plan"),
            vec![model("qwen-coder", "Qwen Coder", &[], true)],
            None,
        ),
        HarnessKind::Pi => (
            "0.61.0",
            AuthState::SignedOut,
            Vec::new(),
            Some("Not signed in. Run `pi auth login`."),
        ),
        HarnessKind::DeepSeek => (
            "0.3.9",
            signed_in("API key"),
            vec![model("deepseek-reasoner", "DeepSeek Reasoner", &[], true)],
            None,
        ),
    };
    HarnessStatus {
        kind,
        path: Some(format!("/usr/local/bin/{}", kind.binary())),
        version: Some(version.into()),
        auth,
        capabilities: Capabilities {
            interrupt: true,
            steer: kind != HarnessKind::Pi,
            approvals: kind != HarnessKind::Pi,
            questions: matches!(kind, HarnessKind::ClaudeCode | HarnessKind::Codex),
            native_subagents: kind == HarnessKind::ClaudeCode,
            mcp: true,
            resume: true,
            fork: kind == HarnessKind::ClaudeCode,
            images: kind != HarnessKind::DeepSeek,
            reports_cost: kind == HarnessKind::ClaudeCode,
            reports_limits: !matches!(kind, HarnessKind::Pi | HarnessKind::Freehand),
        },
        models,
        problem: problem.map(Into::into),
    }
}

fn mac(ids: &mut Ids, machines: [MachineId; 3]) -> View {
    let mut b = Builder {
        ids,
        now: Timestamp::now(),
        machine: machines[0],
        state: State::default(),
    };
    let mac = machine(machines[0], 0, true, &HarnessKind::ALL);
    let worker = machine(machines[2], 2, false, &[]);
    b.state.machines.insert(mac.id, mac);
    b.state.machines.insert(worker.id, worker);

    let engine = b.project("lanternfish", "/Users/robin/code/lanternfish", true);
    let api = b.project("tidepool-api", "/Users/robin/code/tidepool-api", true);

    let lead = texture_streaming(&mut b, engine, &machines);
    asset_cache(&mut b, engine);
    shader_tests(&mut b, engine);
    sessions(&mut b, api);
    release(&mut b, api);
    retries(&mut b, api);
    login_test(&mut b, api);
    quiet_threads(&mut b, engine, api);

    b.lease(machines[0], lead, "2-5", "cargo test with a warm cache");
    b.limits(
        HarnessKind::ClaudeCode,
        "a1",
        "Max",
        &[
            ("Session", 61.0, 2 * HOUR + 11 * MINUTE, 5 * HOUR),
            ("Weekly", 34.0, 4 * DAY + 3 * HOUR, 7 * DAY),
            ("Opus weekly", 78.0, 4 * DAY + 3 * HOUR, 7 * DAY),
        ],
        &["1 banked reset"],
        2 * MINUTE,
    );
    b.limits(
        HarnessKind::Codex,
        "b7",
        "Plus",
        &[
            ("Session", 12.0, 4 * HOUR + 2 * MINUTE, 5 * HOUR),
            ("Weekly", 57.0, 2 * DAY + 20 * HOUR, 7 * DAY),
        ],
        &["2 banked resets"],
        4 * MINUTE,
    );
    b.limits(
        HarnessKind::Antigravity,
        "c2",
        "Pro",
        &[
            ("Gemini, 5 hours", 100.0, 48 * MINUTE, 5 * HOUR),
            ("Gemini, weekly", 66.0, 5 * DAY, 7 * DAY),
            ("Claude and GPT, weekly", 8.0, 5 * DAY, 7 * DAY),
        ],
        &[],
        11 * MINUTE,
    );
    b.limits(
        HarnessKind::OpenCode,
        "d9",
        "Go",
        // Reset since it was read.
        &[("Monthly", 91.0, -20 * MINUTE, 30 * DAY)],
        &[],
        3 * HOUR,
    );
    b.limits(
        HarnessKind::DeepSeek,
        "e4",
        "Prepaid",
        &[],
        &["$14.20 credit"],
        26 * MINUTE,
    );
    b.finish(&[machines[0], machines[2]])
}

fn linux(ids: &mut Ids, machines: [MachineId; 3]) -> View {
    let mut b = Builder {
        ids,
        now: Timestamp::now(),
        machine: machines[1],
        state: State::default(),
    };
    let own = machine(machines[1], 1, true, &HarnessKind::ALL[..4]);
    b.state.machines.insert(machines[1], own);

    let orchard = b.project("orchard", "/home/robin/orchard", true);
    let thread = b.thread(
        orchard,
        "Cut cold start below 400 ms",
        Orchestration::Orchestrator {
            lead: codex(),
            workers: vec![freehand()],
            limits: SpawnLimits::default(),
        },
        40 * SECOND,
    );
    let lead = b.agent(Cast {
        thread,
        parent: None,
        origin: AgentOrigin::Thread,
        role: "Lead",
        seed: 61,
        spec: codex(),
        status: AgentStatus::Working,
        task: None,
        activity: Some("Reading the flame graph"),
        spent: 412,
    });
    let worker = b.agent(Cast {
        thread,
        parent: Some(lead),
        origin: AgentOrigin::Delegated,
        role: "Worker",
        seed: 72,
        spec: freehand(),
        status: AgentStatus::Working,
        task: Some("Lazy-load the plugin registry"),
        activity: Some("cargo build --release"),
        spent: 96,
    });
    b.prompt(
        lead,
        22 * MINUTE,
        "Startup takes 1.1 s on the small box. Get it below 400 ms.",
    );
    b.says(
        lead,
        21 * MINUTE,
        "Two thirds of the time goes to opening plugins nobody uses at startup. I will have \
         the registry load them on first use, and look at the config parser myself.",
    );
    b.started(lead, worker, 20 * MINUTE);
    b.tool(
        lead,
        19 * MINUTE,
        ToolClass::Command,
        "perf record -g target/release/orchard --version",
        "[ perf record: Captured and wrote 2.114 MB perf.data (13204 samples) ]",
    );
    b.lease(machines[1], worker, "0-7", "cargo build --release");
    b.lease(machines[1], lead, "8-11", "perf");
    b.job(
        machines[1],
        worker,
        "cargo build --release",
        "0-7",
        JobState::Running,
        3 * MINUTE,
    );
    // The same accounts as on the Mac, read at another time.
    b.limits(
        HarnessKind::Codex,
        "b7",
        "Plus",
        &[
            ("Session", 14.0, 4 * HOUR, 5 * HOUR),
            ("Weekly", 57.0, 2 * DAY + 20 * HOUR, 7 * DAY),
        ],
        &[],
        MINUTE,
    );
    b.limits(
        HarnessKind::ClaudeCode,
        "a1",
        "Max",
        &[("Session", 55.0, 2 * HOUR + 40 * MINUTE, 5 * HOUR)],
        &[],
        34 * MINUTE,
    );
    b.state.limits.push(AccountLimits {
        harness: HarnessKind::Antigravity,
        machine: machines[1],
        account: None,
        plan: None,
        windows: Vec::new(),
        credits: Vec::new(),
        fetched_at: b.now,
        error: Some("agy did not answer in 60 seconds. Check that it starts in a terminal.".into()),
    });
    b.finish(&machines[1..2])
}

/// An orchestrator with a long transcript, busy workers and an approval to give.
fn texture_streaming(b: &mut Builder, project: ProjectId, machines: &[MachineId; 3]) -> AgentId {
    let thread = b.thread(
        project,
        ORCHESTRATOR,
        Orchestration::Orchestrator {
            lead: claude(),
            workers: vec![codex(), deep_seek(), open_code()],
            limits: SpawnLimits::default(),
        },
        20 * SECOND,
    );
    b.link(
        thread,
        "https://github.com/lanternfish-engine/lanternfish/issues/412",
        None,
    );
    b.link(
        thread,
        "https://github.com/lanternfish-engine/lanternfish/pull/431",
        None,
    );
    let lead = b.agent(Cast {
        thread,
        parent: None,
        origin: AgentOrigin::Thread,
        role: "Lead",
        seed: 3,
        spec: claude(),
        status: AgentStatus::Working,
        task: None,
        activity: Some("Reviewing the ring buffer"),
        spent: 1_840,
    });
    let ring = b.agent(Cast {
        thread,
        parent: Some(lead),
        origin: AgentOrigin::Delegated,
        role: "Worker",
        seed: 17,
        spec: codex(),
        status: AgentStatus::Waiting,
        task: Some("Write the staging ring buffer and its tests"),
        activity: Some("cargo bench upload_ring"),
        spent: 310,
    });
    let evict = b.agent(Cast {
        thread,
        parent: Some(lead),
        origin: AgentOrigin::Delegated,
        role: "Worker",
        seed: 28,
        spec: deep_seek(),
        status: AgentStatus::Working,
        task: Some("Evict the coldest mip levels under memory pressure"),
        activity: Some("Editing src/texture/evict.rs"),
        spent: 205,
    });
    let docs = b.agent(Cast {
        thread,
        parent: Some(lead),
        origin: AgentOrigin::Delegated,
        role: "Worker",
        seed: 35,
        spec: open_code(),
        status: AgentStatus::Done,
        task: Some("Describe the streaming budget in the guide"),
        activity: None,
        spent: 88,
    });
    b.agent(Cast {
        thread,
        parent: Some(lead),
        origin: AgentOrigin::Native,
        role: "Explore",
        seed: 46,
        spec: claude(),
        status: AgentStatus::Working,
        task: Some("Find every caller of upload_now"),
        activity: Some("rg upload_now crates"),
        spent: 41,
    });

    b.prompt(
        lead,
        58 * MINUTE,
        "Loading a level freezes for about 90 ms while textures upload. Stream them over \
         several frames instead. Keep `upload_now` for tools, and measure before and after.",
    );
    b.thinks(
        lead,
        57 * MINUTE,
        "The freeze is most likely one large staging copy on the render thread. I should \
         check how uploads are batched before planning anything.",
    );
    b.says(
        lead,
        57 * MINUTE,
        "I'll start by finding out where the 90 ms go, then split the work.",
    );
    for (class, title, output) in [
        (
            ToolClass::Search,
            "upload_now",
            "crates/render/src/texture/mod.rs:88\ncrates/render/src/level.rs:210\ncrates/tools/src/atlas.rs:31",
        ),
        (
            ToolClass::Read,
            "crates/render/src/texture/mod.rs",
            "312 lines",
        ),
        (ToolClass::Read, "crates/render/src/level.rs", "540 lines"),
        (
            ToolClass::Command,
            "cargo bench -p render --bench level_load",
            "level_load/coast     time: [91.204 ms 92.118 ms 93.377 ms]\nlevel_load/cavern    time: [64.020 ms 64.551 ms 65.190 ms]",
        ),
        (
            ToolClass::Web,
            "https://docs.example.com/wgpu/queue-write-texture",
            "queue.write_texture copies into an internal staging buffer…",
        ),
    ] {
        b.tool(lead, 55 * MINUTE, class, title, output);
    }
    b.says(
        lead,
        52 * MINUTE,
        "The whole freeze is one copy: `level.rs` uploads **every mip of every texture** \
         before the first frame.\n\n\
         | Level | Textures | Upload | Share of the freeze |\n\
         |---|---|---|---|\n\
         | coast | 214 | 81 ms | 88% |\n\
         | cavern | 131 | 52 ms | 81% |\n\n\
         The plan:\n\n\
         1. A staging ring that hands out at most **8 MB per frame**.\n\
         2. Smallest mips first, so nothing is ever missing, only blurry.\n\
         3. Eviction when the pool is full.\n\n\
         The ring and the eviction don't depend on each other, so two workers can take them.",
    );
    b.item(
        lead,
        51 * MINUTE,
        false,
        ItemBody::Plan {
            steps: [
                ("Measure where the time goes", StepState::Done),
                ("Staging ring with a per-frame budget", StepState::Active),
                ("Evict the coldest mips", StepState::Active),
                ("Explain the budget in the guide", StepState::Done),
                ("Measure again and remove the old path", StepState::Pending),
            ]
            .map(|(text, state)| PlanStep {
                text: text.into(),
                state,
            })
            .to_vec(),
        },
    );
    b.started(lead, ring, 50 * MINUTE);
    b.started(lead, evict, 50 * MINUTE);
    b.started(lead, docs, 49 * MINUTE);
    b.message(
        lead,
        ring,
        50 * MINUTE,
        "Write `StagingRing` in `crates/render/src/texture/ring.rs`. It hands out slices of \
         one mapped buffer, never more than the frame's budget, and frees them once the GPU \
         has passed their fence. Property tests, please.",
    );
    b.tool(
        ring,
        48 * MINUTE,
        ToolClass::Read,
        "crates/render/src/fence.rs",
        "96 lines",
    );
    b.call(
        ring,
        44 * MINUTE,
        ToolClass::Edit,
        "crates/render/src/texture/ring.rs",
        "",
        Some(RING_DIFF),
        ToolStatus::Ok,
    );
    b.call(
        ring,
        41 * MINUTE,
        ToolClass::Command,
        "cargo test -p render ring",
        "running 3 tests\ntest ring::frees_after_fence ... ok\ntest ring::never_over_budget ... FAILED\ntest ring::wraps ... ok\n\nfailures:\n  a 12 MB request was split across two frames but counted twice\n\ntest result: FAILED. 2 passed; 1 failed",
        None,
        ToolStatus::Failed,
    );
    b.says(
        ring,
        40 * MINUTE,
        "A request larger than one frame's budget is counted again on its second frame. I'll \
         charge only the part that is copied.",
    );
    b.call(
        ring,
        38 * MINUTE,
        ToolClass::Edit,
        "crates/render/src/texture/ring.rs",
        "",
        Some(BUDGET_DIFF),
        ToolStatus::Ok,
    );
    b.tool(
        ring,
        37 * MINUTE,
        ToolClass::Command,
        "cargo test -p render ring",
        "running 3 tests\ntest ring::frees_after_fence ... ok\ntest ring::never_over_budget ... ok\ntest ring::wraps ... ok\n\ntest result: ok. 3 passed; 0 failed",
    );
    b.tool(
        evict,
        34 * MINUTE,
        ToolClass::Search,
        "last_used",
        "crates/render/src/texture/pool.rs:41\ncrates/render/src/texture/pool.rs:77",
    );
    b.says(
        evict,
        33 * MINUTE,
        "The pool already tracks `last_used` per texture, but not per mip. I'll keep one \
         counter per level: 4 bytes each, about 9 KB for the coast level.",
    );
    b.says(
        docs,
        30 * MINUTE,
        "The guide now has a page on the streaming budget, with the table of defaults:\n\n\
         ```toml\n[streaming]\nbudget_mb = 8   # per frame\npool_mb = 512\nfirst_mip = 5   # always resident\n```",
    );
    b.prompt(
        docs,
        30 * MINUTE,
        "What happens if I lower the frame budget?",
    );
    b.says(
        docs,
        30 * MINUTE,
        "You get smaller uploads each frame. The level is playable just as soon, but the \
         textures stay blurry a little longer.",
    );
    let turn = b.ids.next().into();
    let transcript = b
        .state
        .transcripts
        .get_mut(&thread)
        .expect("texture thread");
    if let [.., head, question, answer] = transcript.items.as_mut_slice() {
        head.reactions.push(Reaction::Like);
        for item in [question, answer] {
            item.turn = Some(turn);
            item.reply_to = Some(head.id);
        }
    }
    b.message(
        docs,
        lead,
        30 * MINUTE,
        "Done: `docs/guide/streaming.md`, linked from the performance chapter.",
    );
    b.says(
        lead,
        26 * MINUTE,
        "The page reads well. While the ring is being benchmarked I'm checking its fence \
         handling, because that is where a mistake would corrupt textures silently.",
    );
    b.item(
        lead,
        25 * MINUTE,
        false,
        ItemBody::Notice {
            level: NoticeLevel::Info,
            text: "The context was summarised to make room.".into(),
        },
    );
    for (class, title, output) in [
        (
            ToolClass::Read,
            "crates/render/src/texture/ring.rs",
            "188 lines",
        ),
        (
            ToolClass::Command,
            "git diff --stat main",
            " crates/render/src/texture/ring.rs | 188 ++++\n crates/render/src/level.rs        |  41 +-\n 2 files changed, 214 insertions(+), 15 deletions(-)",
        ),
        (
            ToolClass::Mcp,
            "hush: run_job",
            "ok. 412 passed; 0 failed; finished in 96 s",
        ),
    ] {
        b.tool(lead, 12 * MINUTE, class, title, output);
    }
    let bench = b.call(
        ring,
        50 * SECOND,
        ToolClass::Command,
        "cargo bench -p render --bench upload_ring",
        "",
        None,
        ToolStatus::Running,
    );
    b.call(
        lead,
        40 * SECOND,
        ToolClass::Command,
        "cargo bench -p render --bench level_load -- --save-baseline ring",
        "Compiling render v0.9.0\nBenchmarking level_load/coast: Warming up for 3.0000 s\n",
        None,
        ToolStatus::Running,
    );
    let text = "The ring holds up: slices are freed only after `Fence::passed`, and wrapping \
                never overlaps a slice still in flight. One thing I want changed";
    b.item(
        lead,
        20 * SECOND,
        true,
        ItemBody::Text { text: text.into() },
    );
    b.asks(
        ring,
        50 * SECOND,
        Some(bench),
        RequestBody::Approval {
            title: "cargo bench -p render --bench upload_ring".into(),
            detail: Some("Runs for about 2 minutes and uses all performance cores.".into()),
            always: Some("Commands that start with `cargo bench`, in this session.".into()),
        },
    );
    b.lease(machines[2], evict, "0-3", "cargo test on Linux");
    b.job(
        machines[2],
        lead,
        "cargo test --workspace",
        "0-7",
        JobState::Exited { code: 0 },
        12 * MINUTE,
    );
    b.job(
        machines[2],
        evict,
        "cargo test -p render evict",
        "0-3",
        JobState::Running,
        70 * SECOND,
    );
    b.state.agents.get_mut(&lead).expect("cast").queued = vec![Message {
        id: Uuid::nil().into(),
        from: None,
        authored: None,
        reply_to: None,
        text: "Also check the cavern level, it has the odd texture sizes.".into(),
        images: Vec::new(),
        kind: MessageKind::Said,
    }];
    lead
}

fn asset_cache(b: &mut Builder, project: ProjectId) {
    let lanes = vec![claude(), codex(), antigravity()];
    let thread = b.thread(
        project,
        LANES,
        Orchestration::Lanes {
            lanes: lanes.clone(),
        },
        3 * MINUTE,
    );
    let ideas = [
        (
            54,
            AgentStatus::Working,
            "An index of open-addressed slots over one arena. Lookups touch a single cache \
             line; the cost is a rebuild when it grows past 80%.",
        ),
        (
            63,
            AgentStatus::Working,
            "Sharded maps, one lock per shard. Simple, and contention stays low with 16 shards.",
        ),
        (
            74,
            AgentStatus::Done,
            "**Result:** a sorted array with binary search is fastest below 4,000 assets, which \
             covers every level we ship. 38 lines, no `unsafe`.",
        ),
    ];
    for (i, ((seed, status, idea), spec)) in ideas.into_iter().zip(lanes).enumerate() {
        let role = format!("Lane {}", i + 1);
        let agent = b.agent(Cast {
            thread,
            parent: None,
            origin: AgentOrigin::Thread,
            role: &role,
            seed,
            spec,
            status,
            task: None,
            activity: status.is_active().then_some("cargo bench asset_cache"),
            spent: 120 + 40 * i as u64,
        });
        b.prompt(
            agent,
            31 * MINUTE,
            "Design a cache that maps asset ids to handles. Reads happen thousands of times per \
             frame, writes only while loading. Implement it and benchmark it.",
        );
        b.tool(
            agent,
            29 * MINUTE,
            ToolClass::Read,
            "crates/assets/src/registry.rs",
            "204 lines",
        );
        b.says(agent, 27 * MINUTE, idea);
        b.tool(
            agent,
            9 * MINUTE,
            ToolClass::Command,
            "cargo bench -p assets --bench cache",
            "lookup/hot           time: [4.1 ns 4.2 ns 4.4 ns]",
        );
    }
}

fn shader_tests(b: &mut Builder, project: ProjectId) {
    let thread = b.thread(
        project,
        BUSY,
        Orchestration::Orchestrator {
            lead: claude(),
            workers: vec![codex(), open_code()],
            limits: SpawnLimits {
                max_running: 10,
                ..SpawnLimits::default()
            },
        },
        10 * SECOND,
    );
    let mut lead = None;
    let specs = [claude(), codex(), open_code(), deep_seek(), antigravity()];
    for i in 0..10_u64 {
        let agent = b.agent(Cast {
            thread,
            parent: lead,
            origin: if lead.is_none() {
                AgentOrigin::Thread
            } else {
                AgentOrigin::Delegated
            },
            role: if lead.is_none() { "Lead" } else { "Worker" },
            seed: 200 + i * 7,
            spec: specs[i as usize % specs.len()].clone(),
            status: AgentStatus::Working,
            task: lead.is_some().then_some("Port four shader tests"),
            activity: Some("Writing"),
            spent: 60 + 11 * i,
        });
        if let Some(lead) = lead {
            b.started(lead, agent, 8 * MINUTE);
        } else {
            lead = Some(agent);
            b.prompt(
                agent,
                9 * MINUTE,
                "There are 40 shader tests on the old runner. Port them all, four per worker.",
            );
        }
        b.tool(
            agent,
            7 * MINUTE,
            ToolClass::Read,
            "tests/shaders/runner.rs",
            "140 lines",
        );
        b.item(
            agent,
            10 * SECOND,
            true,
            ItemBody::Text {
                text: "The first test compares".into(),
            },
        );
    }
}

fn sessions(b: &mut Builder, project: ProjectId) {
    let roles = [
        ("Architect", claude(), 81, AgentStatus::Waiting),
        ("Backend", codex(), 92, AgentStatus::Working),
        ("Data", deep_seek(), 103, AgentStatus::Working),
        ("Tester", open_code(), 115, AgentStatus::Idle),
    ];
    let thread = b.thread(
        project,
        TEAM,
        Orchestration::Team {
            members: roles
                .iter()
                .map(|(role, agent, ..)| Member {
                    role: (*role).into(),
                    brief: format!("Own the {} side.", role.to_lowercase()),
                    agent: agent.clone(),
                })
                .collect(),
            limits: SpawnLimits::default(),
        },
        2 * MINUTE,
    );
    b.link(
        thread,
        "https://linear.app/tidepool/issue/TP-88/sessions",
        Some("TP-88 Sessions"),
    );
    let team: Vec<AgentId> = roles
        .into_iter()
        .map(|(role, spec, seed, status)| {
            b.agent(Cast {
                thread,
                parent: None,
                origin: AgentOrigin::Thread,
                role,
                seed,
                spec,
                status,
                task: None,
                activity: status.is_active().then_some("Working on the board"),
                spent: 90 + seed,
            })
        })
        .collect();
    let [architect, backend, data, tester] = team[..] else {
        unreachable!("four roles")
    };
    b.prompt(
        architect,
        70 * MINUTE,
        "Sessions live in memory and vanish on every deploy. Move them to the new store \
         without logging anyone out.",
    );
    b.says(
        architect,
        68 * MINUTE,
        "We write to both stores first, then switch reads, then drop the old one. The tasks are \
         on the board.",
    );
    b.message(
        architect,
        data,
        66 * MINUTE,
        "Can you make the expiry index partial? Most rows never expire.",
    );
    b.says(
        data,
        61 * MINUTE,
        "Yes, that takes it from 1.2 GB to 90 MB.",
    );
    b.message(
        data,
        backend,
        30 * MINUTE,
        "The table is there. `expires_at` is nullable on purpose.",
    );
    let schema = b.task(
        thread,
        "Create the sessions table",
        TaskState::Done,
        Some(data),
        vec![],
    );
    let both = b.task(
        thread,
        "Write to both stores",
        TaskState::Claimed,
        Some(backend),
        vec![schema],
    );
    let reads = b.task(thread, "Switch reads", TaskState::Open, None, vec![both]);
    b.task(
        thread,
        "Test a deploy with live sessions",
        TaskState::Open,
        Some(tester),
        vec![both],
    );
    b.task(
        thread,
        "Remove the old store",
        TaskState::Open,
        None,
        vec![reads],
    );
    b.asks(
        architect,
        6 * MINUTE,
        None,
        RequestBody::Question {
            questions: vec![Question {
                key: "ttl".into(),
                header: Some("Expiry".into()),
                text: "How long should a session last without activity?".into(),
                options: [
                    ("30 days", "What the old store does"),
                    ("7 days", "Fewer rows, more sign-ins"),
                    ("Never", "Until the user signs out"),
                ]
                .map(|(label, detail)| Choice {
                    label: label.into(),
                    detail: Some(detail.into()),
                })
                .to_vec(),
                multi: false,
                free_text: true,
                secret: false,
            }],
        },
    );
}

fn release(b: &mut Builder, project: ProjectId) {
    let stages = [
        ("Changelog", claude(), 126, AgentStatus::Done),
        ("Version bump", open_code(), 137, AgentStatus::Working),
        ("Release checks", codex(), 148, AgentStatus::Idle),
    ];
    let thread = b.thread(
        project,
        PIPELINE,
        Orchestration::Pipeline {
            stages: stages
                .iter()
                .map(|(name, agent, ..)| Stage {
                    name: (*name).into(),
                    instructions: "Hand over a short summary.".into(),
                    agent: agent.clone(),
                })
                .collect(),
        },
        5 * MINUTE,
    );
    b.state.threads.get_mut(&thread).expect("just made").run = Some(ModeRun {
        request: "Prepare release 0.9".into(),
        stage: 1,
        round: 0,
    });
    let mut previous = None;
    for (role, spec, seed, status) in stages {
        let agent = b.agent(Cast {
            thread,
            parent: None,
            origin: AgentOrigin::Thread,
            role,
            seed,
            spec,
            status,
            task: None,
            activity: status.is_active().then_some("Editing Cargo.toml"),
            spent: 34,
        });
        match previous {
            None => b.prompt(agent, 24 * MINUTE, "Prepare release 0.9."),
            Some(before) if status != AgentStatus::Idle => b.message(
                before,
                agent,
                9 * MINUTE,
                "The changelog covers 31 merged pull requests in four sections.",
            ),
            Some(_) => {}
        }
        if status == AgentStatus::Done {
            b.says(
                agent,
                10 * MINUTE,
                "The changelog is written: 4 sections, 31 entries.",
            );
        }
        previous = Some(agent);
    }
}

fn retries(b: &mut Builder, project: ProjectId) {
    let thread = b.thread(
        project,
        REVIEW,
        Orchestration::ReviewLoop {
            author: codex(),
            reviewer: claude(),
            max_rounds: 4,
        },
        2 * HOUR,
    );
    b.link(thread, "https://github.com/tidepool-sea/api/pull/97", None);
    b.state.threads.get_mut(&thread).expect("just made").run = Some(ModeRun {
        request: "Retry failed uploads with exponential backoff.".into(),
        stage: 0,
        round: 2,
    });
    let [author, reviewer] =
        [("Author", codex(), 159), ("Reviewer", claude(), 161)].map(|(role, spec, seed)| {
            b.agent(Cast {
                thread,
                parent: None,
                origin: AgentOrigin::Thread,
                role,
                seed,
                spec,
                status: AgentStatus::Done,
                task: None,
                activity: None,
                spent: 140,
            })
        });
    b.prompt(
        author,
        3 * HOUR,
        "Retry failed uploads with exponential backoff.",
    );
    b.says(
        author,
        170 * MINUTE,
        "Uploads retry up to five times, starting at 200 ms.",
    );
    b.message(
        reviewer,
        author,
        160 * MINUTE,
        "All clients retry at the same moment after an outage. Add jitter, and don't retry a 4xx.",
    );
    b.says(author, 140 * MINUTE, "Both done, with a test for each.");
    b.says(reviewer, 2 * HOUR, "Accepted after 2 rounds.");
}

fn login_test(b: &mut Builder, project: ProjectId) {
    let thread = b.thread(
        project,
        SOLO,
        Orchestration::Solo {
            agent: antigravity(),
        },
        26 * MINUTE,
    );
    let agent = b.agent(Cast {
        thread,
        parent: None,
        origin: AgentOrigin::Thread,
        role: "Lead",
        seed: 172,
        spec: antigravity(),
        status: AgentStatus::Failed,
        task: None,
        activity: None,
        spent: 77,
    });
    b.state.agents.get_mut(&agent).expect("cast").problem =
        Some("The plan's limit is used up. It resets in 48 minutes.".into());
    b.prompt(
        agent,
        40 * MINUTE,
        "The login test fails every Monday. Find out why.",
    );
    b.tool(
        agent,
        38 * MINUTE,
        ToolClass::Search,
        "chrono::Weekday",
        "tests/login.rs:52\nsrc/session/rotate.rs:19",
    );
    b.says(
        agent,
        36 * MINUTE,
        "Keys rotate on Mondays at 00:00 UTC. The test signs a token with yesterday's key and \
         expects it to be valid today.",
    );
    b.item(
        agent,
        26 * MINUTE,
        false,
        ItemBody::Notice {
            level: NoticeLevel::Error,
            text: "The plan's limit is used up. It resets in 48 minutes.".into(),
        },
    );
}

fn quiet_threads(b: &mut Builder, engine: ProjectId, api: ProjectId) {
    let threads = [
        (
            engine,
            "Name the render passes",
            pi(),
            AgentStatus::Stopped,
            5 * HOUR,
        ),
        (
            engine,
            "Wider brush strokes in the editor",
            freehand(),
            AgentStatus::Done,
            26 * HOUR,
        ),
        (
            api,
            "Explain the rate limiter",
            claude(),
            AgentStatus::Done,
            3 * DAY,
        ),
        (
            api,
            "Upgrade the HTTP library",
            codex(),
            AgentStatus::Interrupted,
            6 * DAY,
        ),
        (
            api,
            "First sketch of the webhooks",
            claude(),
            AgentStatus::Done,
            30 * DAY,
        ),
    ];
    for (i, (project, title, spec, status, age)) in threads.into_iter().enumerate() {
        let thread = b.thread(
            project,
            title,
            Orchestration::Solo {
                agent: spec.clone(),
            },
            age,
        );
        let agent = b.agent(Cast {
            thread,
            parent: None,
            origin: AgentOrigin::Thread,
            role: "Lead",
            seed: 183 + i as u64 * 11,
            spec,
            status,
            task: None,
            activity: None,
            spent: 20 + 9 * i as u64,
        });
        b.prompt(agent, age + HOUR, title);
        b.says(agent, age, "Done. The details are in the pull request.");
        b.state
            .threads
            .get_mut(&thread)
            .expect("just made")
            .archived = age > 20 * DAY;
    }
}

const RING_DIFF: &str = "\
diff --git a/crates/render/src/texture/ring.rs b/crates/render/src/texture/ring.rs
--- a/crates/render/src/texture/ring.rs
+++ b/crates/render/src/texture/ring.rs
@@ -1,6 +1,20 @@
 use crate::fence::Fence;
+use std::collections::VecDeque;

 /// Hands out slices of one mapped buffer.
 pub struct StagingRing {
     buffer: wgpu::Buffer,
+    head: u64,
+    in_flight: VecDeque<(Fence, u64)>,
+    /// Bytes that may still be copied this frame.
+    budget: u64,
+}
+
+impl StagingRing {
+    pub fn begin_frame(&mut self) {
+        self.budget = FRAME_BUDGET;
+        while self.in_flight.front().is_some_and(|(f, _)| f.passed()) {
+            self.in_flight.pop_front();
+        }
+    }
 }
";

const BUDGET_DIFF: &str = "\
diff --git a/crates/render/src/texture/ring.rs b/crates/render/src/texture/ring.rs
--- a/crates/render/src/texture/ring.rs
+++ b/crates/render/src/texture/ring.rs
@@ -31,6 +31,7 @@ impl StagingRing {
     pub fn take(&mut self, wanted: u64) -> Option<Slice> {
-        let size = wanted.min(self.free());
-        self.budget = self.budget.checked_sub(wanted)?;
+        let size = wanted.min(self.free()).min(self.budget);
+        if size == 0 { return None }
+        self.budget -= size;
         let at = self.head;
         self.head = (self.head + size) % self.buffer.size();
         Some(Slice { at, size })
";

const JOB_OUTPUT: &str = "   Compiling render v0.9.0 (/work/crates/render)
   Compiling assets v0.9.0 (/work/crates/assets)
    Finished `test` profile [optimized + debuginfo] target(s) in 41.20s
     Running unittests src/lib.rs
running 12 tests
test evict::keeps_the_smallest_mip ... ok
test evict::coldest_first ... ok
";

/// What the user just said to an agent.
pub(super) fn said(agent: AgentId, thread: ThreadId, text: &str) -> Item {
    Item {
        id: ItemId::new(),
        agent,
        thread,
        turn: None,
        at: Timestamp::now(),
        started_at: None,
        ended_at: None,
        reactions: Vec::new(),
        reply_to: None,
        streaming: false,
        body: ItemBody::Prompt {
            text: text.into(),
            from: None,
            images: Vec::new(),
        },
    }
}
