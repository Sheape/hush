//! A daemon that answers what the test tells it to, behind a real server.
#![allow(dead_code)] // The pictures and the tests each use their own part.

use gpui_kit::Task;
use hush_app::fleet::{self, DaemonId, FleetExt as _, Secrets};
use hush_core::{
    event::{Event, Sequenced},
    ids::{AgentId, MachineId},
    state::State,
    sync::{Run, Step, StepState},
    time::Timestamp,
};
use hush_net::{
    Endpoint,
    server::{Answer, Caller, Config, ConnId, Daemon, Limits, Server},
};
use hush_protocol::sync::{Configuration, Pick, Plan};
use hush_protocol::{DaemonRun, ErrorCode, Failure, Push, Request, Response, Sync as Synced};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, oneshot},
};

/// A manifest.
pub const TOML: &str = "version = 1\n\n[harness.claude]\nversion = \"latest\"\n";

/// `None` keeps the app waiting until [`Scripted::release`].
type Script = Box<dyn FnMut(&Request) -> Option<Answer> + Send>;

#[derive(Default)]
struct Inside {
    state: State,
    script: Option<Script>,
    asked: Vec<Request>,
    waiting: Vec<(Request, oneshot::Sender<Answer>)>,
    clients: Vec<mpsc::Sender<Push>>,
    seq: u64,
    /// The latest it answered with.
    plan: Option<Plan>,
}

impl Inside {
    fn set_run(&mut self, run: Run) {
        self.seq += 1;
        self.state.sync = Some(run.clone());
        let (seq, event) = (self.seq, Event::Sync { run });
        let push = Push::Event(Sequenced { seq, event });
        self.clients
            .retain(|client| client.try_send(push.clone()).is_ok());
    }

    /// What follows from an answer, before the app gets it.
    fn note(&mut self, request: &Request, answer: &Answer) {
        match (request, answer) {
            (_, Ok(Response::SyncPlan(plan))) => self.plan = Some(plan.clone()),
            (Request::ApplySync { plan, picked }, Ok(Response::Done)) => {
                // Unless the test has begun it.
                if self.state.sync.as_ref().is_none_or(|run| run.plan != *plan) {
                    let latest = self.plan.take().expect("planned before");
                    self.set_run(ended(begun(&latest, picked)));
                }
            }
            _ => {}
        }
    }
}

struct Behind(Arc<Mutex<Inside>>);

pub struct Scripted {
    inside: Arc<Mutex<Inside>>,
    pub dir: tempfile::TempDir,
    machine: MachineId,
    server: Server,
    runtime: Runtime,
}

fn serve(
    machine: MachineId,
    dir: &tempfile::TempDir,
    inside: &Arc<Mutex<Inside>>,
) -> (Server, Runtime) {
    let config = Config {
        run: DaemonRun(uuid::Uuid::new_v4().to_string()),
        machine,
        version: "0.0.1".into(),
        devices: dir.path().join("devices.json"),
        advertise: None,
        limits: Limits::default(),
    };
    let runtime = Runtime::new().unwrap();
    let server = runtime.block_on(async {
        let server = Server::new(config, Arc::new(Behind(inside.clone()))).unwrap();
        server.listen_unix(socket(dir)).await.unwrap();
        server
    });
    (server, runtime)
}

impl Scripted {
    /// A daemon on `machine` with this state.
    pub fn new(
        machine: MachineId,
        state: State,
        script: impl FnMut(&Request) -> Option<Answer> + Send + 'static,
    ) -> Self {
        // Directly below /tmp: a socket path has room for about 100 characters.
        let dir = tempfile::Builder::new()
            .prefix("hush-config")
            .tempdir_in("/tmp")
            .unwrap();
        let inside = Arc::new(Mutex::new(Inside {
            state,
            script: Some(Box::new(script)),
            seq: 1,
            ..Inside::default()
        }));
        let (server, runtime) = serve(machine, &dir, &inside);
        Self {
            inside,
            dir,
            machine,
            server,
            runtime,
        }
    }

    pub fn connect(&self, cx: &mut gpui_kit::App) {
        let secrets = Secrets::File(self.dir.path().join("tokens.json"));
        fleet::connect(socket(&self.dir), secrets, cx);
    }

    /// Pair with it as with a daemon on another machine.
    pub fn pair(&self, cx: &mut gpui_kit::App) -> Task<Result<DaemonId, Failure>> {
        let address = "127.0.0.1:0".parse().unwrap();
        let listening = self.runtime.block_on(self.server.listen_tcp(address));
        let endpoint = Endpoint::Tcp {
            host: "127.0.0.1".into(),
            port: listening.unwrap().port(),
        };
        let Ok(Response::PairingCode { code, .. }) = self.server.create_pairing_code() else {
            panic!("no pairing code");
        };
        cx.daemons()
            .update(cx, |daemons, cx| daemons.pair(endpoint, code, cx))
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap()
    }

    /// Everything asked so far that `is` holds for.
    pub fn asked(&self, is: impl Fn(&Request) -> bool) -> Vec<Request> {
        let inside = self.inside();
        inside.asked.iter().filter(|r| is(r)).cloned().collect()
    }

    /// Answer the request that has waited longest.
    pub fn release(&self, answer: impl FnOnce(&Request) -> Answer) {
        let mut inside = self.inside();
        let (request, reply) = inside.waiting.remove(0);
        let answer = answer(&request);
        inside.note(&request, &answer);
        reply.send(answer).expect("the app still waits");
    }

    /// The run that goes on, or went last.
    pub fn set_run(&self, run: Run) {
        self.inside().set_run(run);
    }

    /// A run that begins as the connection breaks.
    pub fn begin_unheard(&self, run: Run) {
        let mut inside = self.inside();
        inside.clients.clear();
        inside.set_run(run);
    }

    /// Every connection is lost, and nobody hears the answers to come.
    pub fn restart(self) -> Self {
        let Self {
            inside,
            dir,
            machine,
            server,
            runtime,
        } = self;
        drop(server);
        runtime.shutdown_timeout(std::time::Duration::from_secs(5));
        inside.lock().unwrap().waiting.clear();
        let (server, runtime) = serve(machine, &dir, &inside);
        Self {
            inside,
            dir,
            machine,
            server,
            runtime,
        }
    }

    pub fn is_waited_for(&self) -> bool {
        !self.inside().waiting.is_empty()
    }
}

fn socket(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("run/hush.sock")
}

pub fn refuse(code: ErrorCode, why: &str) -> Option<Answer> {
    Some(Err(Failure::new(code, why)))
}

#[async_trait::async_trait]
impl Daemon for Behind {
    async fn connect(
        &self,
        _: ConnId,
        _: Caller,
        _: Option<(DaemonRun, u64)>,
        pushes: mpsc::Sender<Push>,
    ) -> Result<Synced, Failure> {
        let mut inside = self.0.lock().unwrap();
        inside.clients.push(pushes);
        Ok(Synced::Snapshot {
            seq: inside.seq,
            state: inside.state.clone(),
        })
    }

    fn disconnect(&self, _: ConnId) {}

    fn call(&self, _: ConnId, _: Caller, request: Request) -> oneshot::Receiver<Answer> {
        let (reply, answer) = oneshot::channel();
        let mut inside = self.0.lock().unwrap();
        inside.asked.push(request.clone());
        let mut script = inside.script.take().unwrap();
        match script(&request) {
            Some(answer) => {
                inside.note(&request, &answer);
                drop(reply.send(answer));
            }
            None => inside.waiting.push((request, reply)),
        }
        inside.script = Some(script);
        answer
    }

    async fn agent(&self, _: &str) -> Option<AgentId> {
        None
    }
}

/// What an ordinary daemon with this manifest and plan says to everything else.
pub fn usual(request: &Request, toml: &str, plan: &Plan) -> Option<Answer> {
    Some(Ok(match request {
        Request::GetManifest => Response::Manifest {
            toml: toml.into(),
            revision: if toml.is_empty() { "" } else { "r1" }.into(),
        },
        Request::GetConfiguration => Response::Configuration(copy(toml)),
        Request::PlanSync { .. } => Response::SyncPlan(plan.clone()),
        _ => Response::Done,
    }))
}

pub fn copy(toml: &str) -> Configuration {
    Configuration {
        manifest: toml.into(),
        instructions: None,
        skills: vec![],
    }
}

/// A run of this plan that has just begun.
pub fn begun(plan: &Plan, picked: &[Pick]) -> Run {
    let steps = plan.machines.iter().flat_map(|part| {
        part.changes.iter().map(|change| {
            let pick = Pick {
                machine: part.machine,
                change: change.id.clone(),
            };
            Step {
                machine: part.machine,
                change: change.id.clone(),
                harness: change.harness,
                subject: change.subject,
                action: change.action,
                name: change.name.clone(),
                target: change.target.clone(),
                state: match change.conflict.is_none() || picked.contains(&pick) {
                    true => StepState::Waiting,
                    false => StepState::Skipped {
                        reason: "You left this as it is.".into(),
                    },
                },
            }
        })
    });
    Run {
        plan: plan.id.clone(),
        started_at: Timestamp::now(),
        ended_at: None,
        interrupted: false,
        steps: steps.collect(),
    }
}

/// All that was still to do went well.
pub fn ended(mut run: Run) -> Run {
    for step in &mut run.steps {
        if !step.state.is_over() {
            step.state = StepState::Done;
        }
    }
    run.ended_at = Some(Timestamp::now());
    run
}
