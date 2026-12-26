//! One private `opencode serve`: how it is started, addressed and stopped.

use super::http::Client;
use crate::{HarnessError, Launch, process::JsonProcess};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};

/// A busy machine can take this long to start it.
const START: Duration = Duration::from_secs(60);
/// How long the server gets to exit by itself. It needs well under a second.
const GRACE: Duration = Duration::from_secs(5);

pub struct Server {
    pub process: JsonProcess,
    password: String,
    /// It ends when its input closes, so it cannot outlive hush.
    leased: bool,
}

/// What the event reader hands to the session.
pub enum Feed {
    /// Listening. Any time but the first, events may have been missed.
    Connected,
    Event(Value),
}

pub fn arguments(leased: bool) -> Vec<String> {
    let mut args = vec!["serve"];
    if leased {
        args.push("--stdio");
    }
    // Without a port OpenCode takes a fixed one.
    args.extend(["--hostname=127.0.0.1", "--port=0"]);
    args.into_iter().map(Into::into).collect()
}

/// Settings for this server alone, on top of the user's own.
pub fn config(launch: &Launch, instructions: Option<&str>) -> Value {
    let servers = launch.mcp.iter().map(|server| {
        let mut command = vec![server.command.clone()];
        command.extend(server.args.iter().cloned());
        let environment: serde_json::Map<String, Value> = server
            .env
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        let entry = json!({
            "type": "local",
            "command": command,
            "environment": environment,
            // Otherwise the model reaches its tools through scripts that hide them.
            "codemode": false,
        });
        (server.name.clone(), entry)
    });
    let mut config = json!({
        // Jobs it stores would run later, outside any turn hush knows of.
        "automations": false,
        "mcp": {"servers": servers.collect::<serde_json::Map<_, _>>()},
    });
    if let Some(file) = instructions {
        config["instructions"] = json!([file]);
    }
    config
}

impl Server {
    /// Start the server. `launch.env` must hold what [`prepare`] adds.
    pub fn spawn(launch: &Launch) -> Result<Self, HarnessError> {
        let password = launch.env.iter().rev().find(|(name, _)| name == PASSWORD);
        Ok(Self {
            password: password.map(|(_, p)| p.clone()).unwrap_or_default(),
            process: JsonProcess::spawn(launch, &arguments(true))?,
            leased: true,
        })
    }

    /// Wait until it listens. A version without `--stdio` is started again without it,
    /// which changes `process`.
    pub async fn connect(&mut self, launch: &Launch) -> Result<Client, HarnessError> {
        let (code, said) = match self.address().await? {
            Ok(url) => return Ok(Client::new(&url, &self.password)),
            Err(exit) => exit,
        };
        // Its help lists the option if it exists, but is printed only for bad arguments.
        if code == Some(0) || !said.contains("flag: --stdio") {
            return Err(HarnessError::Protocol(exit_message(code, &said)));
        }
        self.process = JsonProcess::spawn(launch, &arguments(false))?;
        self.leased = false;
        match self.address().await? {
            Ok(url) => Ok(Client::new(&url, &self.password)),
            Err((code, said)) => Err(HarnessError::Protocol(exit_message(code, &said))),
        }
    }

    /// The address it prints, or how it exited and what it said.
    async fn address(&mut self) -> Result<Result<String, (Option<i32>, String)>, HarnessError> {
        let deadline = Instant::now() + START;
        let mut said = String::new();
        loop {
            let line = tokio::time::timeout_at(deadline, self.process.next_line()).await;
            let Some(line) = line.map_err(|_| HarnessError::Timeout(START))?? else {
                break;
            };
            let line = String::from_utf8_lossy(&line);
            let ready: Option<Value> = serde_json::from_str(&line).ok();
            let url = match &ready {
                Some(ready) => ready["url"].as_str(),
                None => line.trim().strip_prefix("server listening on "),
            };
            if let Some(url) = url {
                return Ok(Ok(url.into()));
            }
            said.push_str(&line);
        }
        let (code, stderr) = self.process.wait().await;
        said.push_str(&stderr);
        Ok(Err((code, said)))
    }

    pub async fn stop(&mut self) {
        // An unleased one does not notice its input closing.
        let grace = if self.leased { GRACE } else { Duration::ZERO };
        self.process.shutdown(grace).await;
    }
}

pub fn exit_message(code: Option<i32>, said: &str) -> String {
    let how = match code {
        Some(code) => format!("OpenCode exited with code {code}"),
        None => "OpenCode was killed".into(),
    };
    // Its help comes first when it rejects its arguments.
    let said = said.rsplit("ERROR").next().unwrap_or_default().trim();
    match crate::prompt::one_line(said, 400) {
        said if said.is_empty() => format!("{how}."),
        said => format!("{how}: {said}"),
    }
}

const PASSWORD: &str = "OPENCODE_PASSWORD";

/// Add what the server reads from its environment.
pub fn prepare(launch: &mut Launch) -> Result<(), HarnessError> {
    let mut random = [0u8; 24];
    getrandom::fill(&mut random).map_err(std::io::Error::other)?;
    let password: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let mut file = None;
    if let Some(text) = launch
        .instructions
        .as_deref()
        .filter(|t| !t.trim().is_empty())
    {
        std::fs::create_dir_all(&launch.scratch)?;
        let path = launch.scratch.join("opencode-instructions.md");
        std::fs::write(&path, text)?;
        file = Some(path.display().to_string());
    }
    let config = config(launch, file.as_deref()).to_string();
    launch.env.extend([
        (PASSWORD.into(), password),
        ("OPENCODE_CONFIG_CONTENT".into(), config),
        // What OpenCode tells providers when they ask which client this is.
        ("OPENCODE_CLIENT".into(), "hush".into()),
    ]);
    Ok(())
}

/// Read events for as long as the receiver lives. The queue has no limit because the
/// server drops a reader that falls behind; what goes in is only what models write.
pub fn listen(client: Client) -> mpsc::UnboundedReceiver<Feed> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut failures = 0;
        while failures < 5 && !tx.is_closed() {
            failures += 1;
            if let Ok(mut events) = client.events().await {
                loop {
                    let event = tokio::select! {
                        event = events.next() => event,
                        () = tx.closed() => return,
                    };
                    let Some(event) = event else { break };
                    let kind = event["type"].as_str().unwrap_or_default();
                    let next = match kind {
                        "server.connected" => Feed::Connected,
                        // The parsed input follows in one piece.
                        "session.tool.input.delta" => continue,
                        _ if ["session.", "permission.", "form."]
                            .iter()
                            .any(|p| kind.starts_with(p)) =>
                        {
                            failures = 0;
                            Feed::Event(event)
                        }
                        _ => continue,
                    };
                    if tx.send(next).is_err() {
                        return;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    rx
}
