//! A whole daemon on loopback whose agents do what the message says, so that no real
//! harness, account or token is needed:
//!
//! - `run <command>` asks to run that command. The rest of the message is its detail.
//! - `ask <question>` asks the user.
//! - `talk` writes a long answer, slowly.
//! - Anything else is repeated.

use async_trait::async_trait;
use hush_core::{
    harness::{AuthState, Capabilities, HarnessKind, HarnessStatus},
    ids::ItemId,
    request::{Answer, Choice, Question, RequestBody},
    transcript::ItemBody,
};
use hush_daemon::service::{self, Options};
use hush_harness::{
    Command, Event, Harness, HarnessError, Launch, PlanLimits, Session, TurnOutcome,
};
use std::{future::Future, net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

/// The daemon looks for harnesses by their names before it asks [`Obedient`] about them.
/// These files are never run.
pub fn pretend_installed(bin: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(bin).unwrap();
    for kind in [HarnessKind::ClaudeCode, HarnessKind::Codex] {
        let program = bin.join(kind.binary());
        std::fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Keeps everything in `dir`, whose path must be short enough for a socket.
pub async fn serve(
    dir: &Path,
    listen: SocketAddr,
    stop: impl Future<Output = ()>,
) -> Result<(), service::Error> {
    let options = Options {
        data_dir: dir.join("data"),
        socket: dir.join("run/hush.sock"),
        exe: "/bin/hush".into(),
        config_dir: dir.join("config"),
        tailnet: None,
        listen: vec![listen],
    };
    let harnesses = [HarnessKind::ClaudeCode, HarnessKind::Codex];
    let harnesses = harnesses.map(|kind| Arc::new(Obedient(kind)) as Arc<dyn Harness>);
    service::run(options, harnesses.to_vec(), stop).await
}

struct Obedient(HarnessKind);

#[async_trait]
impl Harness for Obedient {
    fn kind(&self) -> HarnessKind {
        self.0
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            approvals: true,
            questions: true,
            resume: true,
            images: true,
            steer: false,
            native_subagents: false,
            mcp: false,
            fork: false,
            reports_cost: false,
            reports_limits: false,
        }
    }

    async fn probe(&self, _: &Path) -> HarnessStatus {
        HarnessStatus {
            kind: self.0,
            path: Some("/bin/true".into()),
            version: None,
            auth: AuthState::SignedIn { method: None },
            capabilities: self.capabilities(),
            models: vec![],
            problem: None,
        }
    }

    async fn limits(&self, _: &Path) -> Result<Option<PlanLimits>, HarnessError> {
        Ok(None)
    }

    async fn open(&self, launch: Launch) -> Result<Session, HarnessError> {
        let (session, mut io) = Session::channel();
        tokio::spawn(async move {
            let events = io.events.clone();
            let id = launch.resume.unwrap_or_else(|| ItemId::new().to_string());
            let ready = Event::Ready {
                session: Some(id),
                model: Some("pretend".into()),
            };
            let _ = events.send(ready).await;
            while let Some(command) = io.commands.recv().await {
                let prompt = match command {
                    Command::Prompt { text, .. } => text,
                    Command::Close => break,
                    _ => continue,
                };
                let _ = events.send(Event::TurnStarted).await;
                let (answers, answer) = oneshot::channel();
                let mut answers = Some(answers);
                let turn = turn(prompt, events.clone(), answer);
                tokio::pin!(turn);
                let outcome = loop {
                    tokio::select! {
                        () = &mut turn => break TurnOutcome::Completed,
                        command = io.commands.recv() => match command {
                            None => return,
                            Some(Command::Interrupt) => break TurnOutcome::Interrupted,
                            Some(Command::Answer { answer, .. }) => {
                                let _ = answers.take().map(|answers| answers.send(answer));
                            }
                            Some(_) => {}
                        }
                    }
                };
                let _ = events.send(Event::TurnEnded(outcome)).await;
            }
            let _ = events.send(Event::Closed { error: None }).await;
        });
        Ok(session)
    }
}

async fn turn(prompt: String, events: mpsc::Sender<Event>, answer: oneshot::Receiver<Answer>) {
    let (word, rest) = prompt.split_once(' ').unwrap_or((&prompt, ""));
    let body = match word {
        "run" => {
            let (title, detail) = rest.split_once('\n').unwrap_or((rest, ""));
            RequestBody::Approval {
                title: title.into(),
                detail: Some(detail.to_string()).filter(|detail| !detail.is_empty()),
                always: None,
            }
        }
        "ask" => {
            let choice = |label: &str| Choice {
                label: label.into(),
                detail: None,
            };
            RequestBody::Question {
                questions: vec![Question {
                    key: "question".into(),
                    header: None,
                    text: rest.into(),
                    options: vec![choice("Yes"), choice("No")],
                    multi: false,
                    free_text: true,
                    secret: false,
                }],
            }
        }
        "talk" => {
            let lines = (1..=40).map(|n| {
                format!("{n}. The crab moves into shell number **{n}** and looks `around`.\n")
            });
            return say(
                &lines.collect::<String>(),
                Duration::from_millis(40),
                &events,
            )
            .await;
        }
        _ => return say(&prompt, Duration::ZERO, &events).await,
    };
    let key = ItemId::new().to_string();
    let request = Event::Request {
        key: key.clone(),
        agent: None,
        call: None,
        body,
    };
    let _ = events.send(request).await;
    let words = match answer.await {
        Ok(Answer::Allow { .. }) => "Allowed.".into(),
        Ok(Answer::Deny { .. }) => "Denied.".into(),
        Ok(Answer::Answers { answers }) => format!("You said {:?}.", answers[0].1),
        Ok(Answer::Dismiss) | Err(_) => "No answer.".into(),
    };
    let _ = events.send(Event::RequestClosed { key }).await;
    say(&words, Duration::ZERO, &events).await;
}

async fn say(text: &str, pause: Duration, events: &mpsc::Sender<Event>) {
    let key = ItemId::new().to_string();
    let item = |text: &str, streaming| Event::Item {
        key: key.clone(),
        agent: None,
        body: ItemBody::Text { text: text.into() },
        streaming,
    };
    let _ = events.send(item("", true)).await;
    for word in text.split_inclusive(' ') {
        let delta = Event::Delta {
            key: key.clone(),
            text: word.into(),
        };
        let _ = events.send(delta).await;
        tokio::time::sleep(pause).await;
    }
    let _ = events.send(item(text, false)).await;
}
