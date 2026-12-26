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

pub const PROTOCOL: u32 = 1;

pub const PORT: u16 = 7717;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub client: String,
    pub auth: Auth,
    #[serde(default)]
    pub resume: Option<(DaemonRun, u64)>,
    #[serde(default)]
    pub ping_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DaemonRun(pub String);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Auth {
    Local,
    Device { token: String },
    Pairing { code: String },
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
    pub machine: MachineId,
    pub sync: Sync,
    #[serde(default)]
    pub issued_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Sync {
    Snapshot { seq: u64, state: State },
    Missed { events: Vec<Sequenced> },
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
    Delta {
        event: Event,
    },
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
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    Outdated,
    Busy,
    Invalid,
    Unsupported,
    Failed,
    Offline,
    OutcomeUnknown,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Request {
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
        #[serde(default)]
        worktree: bool,
    },
    UpdateThread {
        thread: ThreadId,
        title: Option<String>,
        archived: Option<bool>,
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
        revision: Option<u64>,
    },
    SavePage {
        thread: ThreadId,
        base: u64,
        markdown: String,
        agent: Option<AgentId>,
    },
    Search {
        text: String,
    },

    StartWorker {
        parent: AgentId,
        worker: AgentSpec,
        task: String,
    },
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
    RemoveQueued {
        agent: AgentId,
        message: MessageId,
    },
    Interrupt {
        agent: AgentId,
    },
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

    WatchFleet {
        on: bool,
    },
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
    JobOutput {
        job: JobId,
        offset: u64,
    },
    CloseJobOutput {
        job: JobId,
    },

    Usage(usage::Query),
    RefreshLimits,
    RefreshHarnesses,

    GetManifest,
    SetManifest {
        toml: String,
        base: Option<String>,
    },
    GetConfiguration,
    PlanSync {
        machines: Vec<MachineId>,
        #[serde(default)]
        configuration: Option<sync::Configuration>,
    },
    ApplySync {
        plan: sync::PlanId,
        #[serde(default)]
        picked: Vec<sync::Pick>,
    },
    ImportManifest {
        machine: MachineId,
    },

    ListDevices,
    RevokeDevice {
        device: String,
    },
    Unpair,
    CreatePairingCode,

    Tool(AgentTool),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting<T> {
    #[default]
    Keep,
    Default,
    Set(T),
}

impl<T> Setting<T> {
    pub fn apply(self, now: Option<T>) -> Option<T> {
        match self {
            Self::Keep => now,
            Self::Default => None,
            Self::Set(value) => Some(value),
        }
    }
}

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
    pub cwd: String,
    pub argv: Vec<String>,
    #[serde(default)]
    pub cores: Option<CoreRequest>,
    #[serde(default)]
    pub fetch: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AgentTool {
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
    WaitAgents {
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
    LinkThread {
        url: String,
        title: Option<String>,
    },
    Verdict {
        accept: bool,
        notes: String,
    },
    FleetStatus,
    ClaimCores {
        machine: Option<String>,
        count: Option<u16>,
        cores: Option<CoreSet>,
        prefer: Option<CoreClass>,
        reason: Option<String>,
    },
    ReleaseCores,
    RunJob {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub name: String,
    pub address: String,
    pub os: String,
    pub online: bool,
    pub owner: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

pub fn harness_install_hint(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::ClaudeCode => "curl -fsSL https://claude.ai/install.sh | bash",
        HarnessKind::Codex => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        HarnessKind::Antigravity => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        HarnessKind::Freehand => "uv tool install freehand-ai",
        HarnessKind::OpenCode => "curl -fsSL https://opencode.ai/v2/install | bash",
        HarnessKind::Pi => "curl -fsSL https://pi.dev/install.sh | sh",
        HarnessKind::DeepSeek => "npm install --global @deepseek-ai/dsh",
    }
}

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
