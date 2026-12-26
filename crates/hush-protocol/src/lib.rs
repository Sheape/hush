//! Messages between hush daemons and their clients (the app, the CLI, the Android
//! viewer, the MCP bridge and other daemons), as JSON text frames.
//!
//! A connection starts with [`Hello`] and [`Welcome`]. After that the client sends
//! [`Call`]s and the daemon answers each with one [`Reply`] in any order, mixed
//! with [`Push`]es.
//!
//! # Compatibility
//!
//! Machines update at different times. Free to add are fields with
//! `#[serde(default)]`, requests, which an older daemon answers with
//! [`ErrorCode::Unsupported`], and pushes, which an older client ignores. Raise
//! [`PROTOCOL`] for anything else: a new variant of something in the state, such as
//! an event, a harness or a status, makes the whole greeting unreadable to an older
//! client, and it should say that it needs an update instead.

pub mod page;
mod page_media;
pub mod sync;
pub mod usage;

use hush_core::{
    agent::AgentSpec,
    event::{Event, Sequenced},
    fleet::{CoreClass, CoreRequest, CoreSet, Job, MachineLink, MachineSample},
    harness::{Effort, HarnessKind, Permission},
    ids::*,
    orchestration::{Orchestration, TaskState},
    project::{Link, WorkspaceKind},
    request::Answer,
    state::{State, Transcript},
    transcript::Reaction,
    watch::WatchSpec,
};
use serde::{Deserialize, Serialize};

/// Raised only for changes an older peer would misread.
pub const PROTOCOL: u32 = 1;

/// Default TCP port on the tailnet address.
pub const PORT: u16 = 7717;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    /// Shown in the daemon's device list, e.g. "hush for Mac on m1-pro".
    pub client: String,
    pub auth: Auth,
    /// The last `seq` this client applied and the daemon run it came from, to
    /// receive only what it missed.
    #[serde(default)]
    pub resume: Option<(DaemonRun, u64)>,
    /// How often this client pings. The daemon pings no more often than that and
    /// waits three times as long before it gives the client up. For phones, whose
    /// radio wakes for every ping. Zero leaves it to the daemon.
    #[serde(default)]
    pub ping_secs: u32,
}

/// One run of a daemon. A client that sees a new value starts afresh, because after a
/// power cut the daemon may have forgotten its last events and given their numbers to
/// others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DaemonRun(pub String);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Auth {
    /// Unix socket, where file permissions already identified the user.
    Local,
    /// A long-lived secret issued by pairing.
    Device { token: String },
    /// A single-use code from `hush pair`; [`Welcome::issued_token`] replaces it.
    Pairing { code: String },
    /// An agent's MCP bridge. Limits the connection to agent requests.
    Agent { token: String },
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Local => "Local",
            Self::Device { .. } => "Device(..)",
            Self::Pairing { .. } => "Pairing(..)",
            Self::Agent { .. } => "Agent(..)",
        })
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Greeting {
    Welcome(Welcome),
    Refused { code: ErrorCode, message: String },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    pub protocol: u32,
    pub version: String,
    pub run: DaemonRun,
    /// The machine this daemon runs on.
    pub machine: MachineId,
    pub sync: Sync,
    /// Set once, after pairing. Keep it in the system keychain.
    #[serde(default)]
    pub issued_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Sync {
    Snapshot {
        seq: u64,
        state: State,
    },
    /// Everything after the client's last `seq`.
    Missed {
        events: Vec<Sequenced>,
    },
    /// Agents' bridges keep no state.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: u64,
    pub request: Request,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum Frame {
    Reply(Reply),
    Push(Push),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub id: u64,
    pub result: Result<Response, Failure>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "push", rename_all = "snake_case")]
pub enum Push {
    Event(Sequenced),
    PageChanged {
        thread: ThreadId,
    },
    /// Streaming text. Not sequenced: a client that detects a gap reopens the thread.
    Delta {
        event: Event,
    },
    /// A machine reading, once a second or so, only while the client watches the fleet.
    Sample {
        sample: MachineSample,
    },
    JobOutput {
        job: JobId,
        offset: u64,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub code: ErrorCode,
    /// For the user: what went wrong and what to do about it.
    pub message: String,
}

impl Failure {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Wrong or revoked token, or an expired pairing code.
    Unauthorized,
    /// Known, but not allowed for this kind of connection.
    Forbidden,
    NotFound,
    /// The request does not fit the current state, e.g. a prompt to a busy agent.
    Conflict,
    /// What was asked for is out of date: look again, then decide.
    Outdated,
    /// The same kind of work is still going on.
    Busy,
    Invalid,
    /// The peer speaks an older or newer protocol.
    Unsupported,
    /// A harness, ssh or the disk failed.
    Failed,
    /// Made by the client itself: there is no connection and the request was never
    /// sent, so trying again is safe.
    Offline,
    /// Made by the client itself: the request was sent but no answer came, so it may
    /// or may not have happened.
    OutcomeUnknown,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
    // Projects and threads.
    AddProject {
        path: String,
        name: Option<String>,
        trusted: bool,
    },
    CreateWorkspace {
        kind: WorkspaceKind,
        name: String,
    },
    SetWorkspace {
        project: ProjectId,
        kind: Option<WorkspaceKind>,
    },
    UpdateProject {
        project: ProjectId,
        name: Option<String>,
        trusted: Option<bool>,
        archived: Option<bool>,
    },
    /// Folders on the daemon's machine, for picking a project from another device.
    ListFolders {
        path: Option<String>,
    },
    CreateThread {
        project: ProjectId,
        title: Option<String>,
        orchestration: Orchestration,
        prompt: String,
        #[serde(default)]
        images: Vec<ImageUpload>,
        /// Work in a new git worktree on a new branch instead of the project folder.
        /// Lanes always do.
        #[serde(default)]
        worktree: bool,
    },
    UpdateThread {
        thread: ThreadId,
        title: Option<String>,
        archived: Option<bool>,
        /// Replaces all links when given.
        #[serde(default)]
        links: Option<Vec<Link>>,
    },
    SetWatch {
        thread: ThreadId,
        spec: Option<WatchSpec>,
    },
    PauseWatch {
        thread: ThreadId,
        paused: bool,
    },
    CheckWatch {
        thread: ThreadId,
    },
    DeleteThread {
        thread: ThreadId,
    },
    /// Start receiving the thread's transcript. Answers with its newest page.
    OpenThread {
        thread: ThreadId,
    },
    CloseThread {
        thread: ThreadId,
    },
    OlderItems {
        thread: ThreadId,
        before: ItemId,
    },
    StartPageUpload {
        thread: ThreadId,
        name: String,
        len: u64,
    },
    /// Consecutive chunks, standard base64. The last returns the attachment.
    UploadPageChunk {
        thread: ThreadId,
        id: AttachmentId,
        offset: u64,
        data: String,
    },
    CancelPageUpload {
        thread: ThreadId,
        id: AttachmentId,
    },
    ReadPageAttachment {
        thread: ThreadId,
        id: AttachmentId,
    },
    ReadPageChunk {
        thread: ThreadId,
        id: AttachmentId,
        offset: u64,
    },
    SetPageSharing {
        thread: ThreadId,
        enabled: bool,
    },
    ReadPage {
        thread: ThreadId,
        /// The latest when omitted.
        revision: Option<u64>,
    },
    SavePage {
        thread: ThreadId,
        /// Must still be the latest revision, or zero for the first save.
        base: u64,
        markdown: String,
        /// Only for an agent response the user accepted.
        agent: Option<AgentId>,
    },
    Search {
        text: String,
    },

    // Agents.
    StartWorker {
        parent: AgentId,
        worker: AgentSpec,
        task: String,
    },
    /// Starts a turn, steers a running one, or queues, whichever the harness allows.
    Send {
        agent: AgentId,
        text: String,
        #[serde(default)]
        images: Vec<ImageUpload>,
    },
    React {
        thread: ThreadId,
        item: ItemId,
        reaction: Reaction,
        active: bool,
    },
    ReplyTo {
        agent: AgentId,
        head: ItemId,
        text: String,
        #[serde(default)]
        images: Vec<ImageUpload>,
    },
    /// Take back a message of the user that waits in [`Agent::queued`]. Fails with
    /// [`ErrorCode::Conflict`] when it does not wait any more.
    ///
    /// [`Agent::queued`]: hush_core::agent::Agent::queued
    RemoveQueued {
        agent: AgentId,
        message: MessageId,
    },
    Interrupt {
        agent: AgentId,
    },
    /// Interrupt every agent of the thread.
    StopThread {
        thread: ThreadId,
    },
    Answer {
        request: RequestId,
        answer: Answer,
    },
    SetAgent {
        agent: AgentId,
        #[serde(default)]
        model: Setting<String>,
        #[serde(default)]
        effort: Setting<Effort>,
        permission: Option<Permission>,
    },
    RenameAgent {
        agent: AgentId,
        name: String,
        avatar_seed: Option<u64>,
    },

    // Fleet.
    WatchFleet {
        on: bool,
    },
    /// The other machines on the tailnet.
    DiscoverMachines,
    AddMachine {
        name: Option<String>,
        link: MachineLink,
        accepts_jobs: bool,
    },
    UpdateMachine {
        machine: MachineId,
        name: Option<String>,
        accepts_jobs: Option<bool>,
    },
    /// For older clients. New clients must not fall back to this unchecked request.
    RemoveMachine {
        machine: MachineId,
    },
    RemoveWorker(WorkerRemoval),
    ClaimCores {
        agent: AgentId,
        machine: MachineId,
        request: CoreRequest,
        reason: Option<String>,
    },
    ReleaseCores {
        lease: LeaseId,
    },
    RunJob(RunJob),
    CancelJob {
        job: JobId,
    },
    /// The output from `offset` on, or its end if that is long. What follows is pushed.
    JobOutput {
        job: JobId,
        offset: u64,
    },
    /// Stop pushing this job's output without cancelling the job.
    CloseJobOutput {
        job: JobId,
    },

    // Usage.
    Usage(usage::Query),
    RefreshLimits,
    RefreshHarnesses,

    // Configuration sync.
    GetManifest,
    SetManifest {
        toml: String,
        base: Option<String>,
    },
    /// The manifest with every file it needs, to hand to other daemons' [`Self::PlanSync`].
    GetConfiguration,
    /// Work out what applying the manifest would change, and change nothing. Only hush's own
    /// record of what agrees already is brought up to date on each machine.
    PlanSync {
        /// All that this daemon configures if empty, which leaves out machines with a
        /// daemon of their own.
        machines: Vec<MachineId>,
        /// Another daemon's, to plan with instead of this daemon's own. It is not stored.
        #[serde(default)]
        configuration: Option<sync::Configuration>,
    },
    /// Answers with [`Response::Done`] as soon as the work has begun. How it goes is in
    /// `State::sync`, whether or not anybody is connected. Fails with
    /// [`ErrorCode::Outdated`] if this is not the latest plan and with
    /// [`ErrorCode::Busy`] while another one is carried out.
    ApplySync {
        plan: sync::PlanId,
        /// Changes with a conflict that the user chose to make all the same.
        #[serde(default)]
        picked: Vec<sync::Pick>,
    },
    /// Write a first manifest from how a machine is set up now. Fails if there is one.
    ImportManifest {
        machine: MachineId,
    },

    // Paired devices.
    ListDevices,
    RevokeDevice {
        device: String,
    },
    /// Revoke the device that asks. The answer is the last thing it hears.
    Unpair,
    CreatePairingCode,

    /// From an agent's MCP bridge. The daemon knows which agent by its token.
    Tool(AgentTool),
}

/// What to do with a setting that the harness has a default for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting<T> {
    /// Leave it as it is.
    #[default]
    Keep,
    /// Back to the harness's own default.
    Default,
    Set(T),
}

impl<T> Setting<T> {
    /// The new value for a setting that is `now`, where `None` is the harness's default.
    pub fn apply(self, now: Option<T>) -> Option<T> {
        match self {
            Self::Keep => now,
            Self::Default => None,
            Self::Set(value) => Some(value),
        }
    }
}

/// The SSH link and the exact jobs the user agreed to cancel on its owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRemoval {
    pub owner: MachineId,
    pub machine: MachineId,
    pub destination: String,
    pub port: Option<u16>,
    pub jobs: std::collections::BTreeSet<JobId>,
}

impl WorkerRemoval {
    pub fn capture(owner: MachineId, machine: MachineId, state: &State) -> Option<Self> {
        let MachineLink::Ssh { destination, port } = &state.machines.get(&machine)?.link else {
            return None;
        };
        let affected = state
            .jobs
            .values()
            .filter(|j| j.machine == machine && !j.state.is_over());
        Some(Self {
            owner,
            machine,
            destination: destination.clone(),
            port: *port,
            jobs: affected.map(|j| j.id).collect(),
        })
    }

    pub fn validate(&self, owner: MachineId, state: &State) -> Result<(), Failure> {
        if Self::capture(owner, self.machine, state).as_ref() != Some(self) {
            return Err(Failure::new(
                ErrorCode::Outdated,
                "The worker or its jobs changed. Review the removal again.",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunJob {
    pub machine: MachineId,
    pub agent: Option<AgentId>,
    /// Folder on the daemon's machine whose files the job needs.
    pub cwd: String,
    /// A program and arguments, never a shell string.
    pub argv: Vec<String>,
    #[serde(default)]
    pub cores: Option<CoreRequest>,
    /// Paths under `cwd` to copy back when the command has ended, whatever its exit code.
    #[serde(default)]
    pub fetch: Vec<String>,
}

/// What hush's MCP tools let an agent do. Which of them an agent is offered depends
/// on the thread's orchestration mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AgentTool {
    /// The tools this agent may use, asked once by the bridge at start-up.
    Offered,
    ReadPage(ReadPage),
    EditPage(EditPage),
    SpawnAgent {
        task: String,
        title: Option<String>,
        worker: Option<String>,
        #[serde(default)]
        worktree: bool,
    },
    /// Returns when all have finished, or after the timeout with what is done so far.
    WaitAgents {
        /// All that the caller started if empty.
        #[serde(default)]
        agents: Vec<AgentId>,
        timeout_secs: Option<u32>,
    },
    ListAgents,
    MessageAgent {
        agent: String,
        text: String,
    },
    StopAgent {
        agent: AgentId,
    },
    ListTasks,
    AddTask {
        title: String,
        detail: Option<String>,
        #[serde(default)]
        blocked_by: Vec<TaskId>,
    },
    UpdateTask {
        task: TaskId,
        state: TaskState,
    },
    /// Attach an issue or pull request to the thread.
    LinkThread {
        url: String,
        title: Option<String>,
    },
    /// ReviewLoop: the reviewer's decision.
    Verdict {
        accept: bool,
        notes: String,
    },
    FleetStatus,
    /// Exactly `cores`, or any `count`.
    ClaimCores {
        /// Name or id. The agent's own machine if absent.
        machine: Option<String>,
        count: Option<u16>,
        cores: Option<CoreSet>,
        prefer: Option<CoreClass>,
        reason: Option<String>,
    },
    ReleaseCores,
    RunJob {
        /// Name or id. The least busy one that accepts jobs if absent.
        machine: Option<String>,
        argv: Vec<String>,
        count: Option<u16>,
        #[serde(default)]
        fetch: Vec<String>,
        timeout_secs: Option<u32>,
    },
    StopJob {
        job: JobId,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPage {
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditPage {
    pub base: u64,
    pub passage: String,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageUpload {
    pub mime: String,
    pub base64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Response {
    Done,
    Project {
        project: ProjectId,
    },
    Thread {
        thread: ThreadId,
    },
    Worker {
        agent: AgentId,
    },
    Transcript {
        transcript: Transcript,
        /** Nothing older exists. */
        complete: bool,
    },
    PageUpload {
        id: AttachmentId,
    },
    PageAttachment {
        attachment: page::Attachment,
    },
    PageChunk {
        data: String,
    },
    Page {
        page: page::Page,
    },
    Folders {
        path: String,
        parent: Option<String>,
        folders: Vec<Folder>,
    },
    SearchHits {
        hits: Vec<SearchHit>,
    },
    Peers {
        peers: Vec<Peer>,
    },
    Machine {
        machine: MachineId,
    },
    Lease {
        lease: LeaseId,
        cores: CoreSet,
        /** Bound by the kernel, not merely reserved. */
        enforced: bool,
    },
    Job {
        job: Job,
    },
    JobOutput {
        offset: u64,
        text: String,
        done: bool,
    },
    Usage {
        rows: Vec<usage::Row>,
    },
    Manifest {
        toml: String,
        revision: String,
    },
    /// What an import left out and why, and what the user has to do.
    Imported {
        notes: Vec<String>,
    },
    Configuration(sync::Configuration),
    SyncPlan(sync::Plan),
    Devices {
        devices: Vec<Device>,
    },
    PairingCode {
        code: String,
        url: String,
        expires_in_secs: u32,
    },
    /// Text for the model that called the tool.
    Tool {
        text: String,
        is_error: bool,
    },
    Tools {
        tools: Vec<ToolSpec>,
        instructions: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    pub path: String,
    pub is_git: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub thread: ThreadId,
    pub item: ItemId,
    pub snippet: String,
}

/// Another machine on the tailnet. It may be in the fleet already, through this daemon or another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub name: String,
    pub address: String,
    pub os: String,
    pub online: bool,
    /// The tailnet user or tag that owns it.
    pub owner: Option<String>,
    /// Something answers on hush's port.
    pub has_daemon: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub paired_at: hush_core::time::Timestamp,
    pub last_seen: Option<hush_core::time::Timestamp>,
    pub connected: bool,
}

/// An MCP tool definition, passed through by the bridge unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// The vendor's documented way to install a harness on macOS and Linux, for a terminal.
/// `hush-sync` has the other installers, which can bring a version of the user's choice.
pub fn harness_install_hint(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::ClaudeCode => "curl -fsSL https://claude.ai/install.sh | bash",
        HarnessKind::Codex => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        HarnessKind::Antigravity => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        HarnessKind::Freehand => "uv tool install freehand-ai",
        HarnessKind::OpenCode => "curl -fsSL https://opencode.ai/v2/install | bash",
        HarnessKind::Pi => "curl -fsSL https://pi.dev/install.sh | sh",
        // Needs Node 24.22.3 or later in 24, or 26.13.1 or later.
        HarnessKind::DeepSeek => "npm install --global @deepseek-ai/dsh",
    }
}

/// Kept here so the UI and CLI word it alike.
pub fn harness_login_hint(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::ClaudeCode => "claude auth login",
        HarnessKind::Codex => "codex login",
        HarnessKind::Antigravity => "agy login",
        HarnessKind::Freehand => "freehand login",
        HarnessKind::OpenCode => "opencode auth login",
        HarnessKind::Pi => "pi auth login",
        HarnessKind::DeepSeek => "dsh web",
    }
}
