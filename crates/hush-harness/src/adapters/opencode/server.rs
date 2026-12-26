use super::http::Client;
use crate::{HarnessError, Launch, process::JsonProcess};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};

const START: Duration = Duration::from_secs(60);
const GRACE: Duration = Duration::from_secs(5);

pub struct Server {
    pub process: JsonProcess,
    password: String,
    leased: bool,
}

pub enum Feed {
    Connected,
    Event(Value),
}

pub fn arguments(leased: bool) -> Vec<String> {
    let mut args = vec!["serve"];
    if leased {
        args.push("--stdio");
    }
    args.extend(["--hostname=127.0.0.1", "--port=0"]);
    args.into_iter().map(Into::into).collect()
}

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
            "codemode": false,
        });
        (server.name.clone(), entry)
    });
    let mut config = json!({
        "automations": false,
        "mcp": {"servers": servers.collect::<serde_json::Map<_, _>>()},
    });
    if let Some(file) = instructions {
        config["instructions"] = json!([file]);
    }
    config
}

impl Server {
    pub fn spawn(launch: &Launch) -> Result<Self, HarnessError> {
        let password = launch.env.iter().rev().find(|(name, _)| name == PASSWORD);
        Ok(Self {
            password: password.map(|(_, p)| p.clone()).unwrap_or_default(),
            process: JsonProcess::spawn(launch, &arguments(true))?,
            leased: true,
        })
    }

    pub async fn connect(&mut self, launch: &Launch) -> Result<Client, HarnessError> {
        let (code, said) = match self.address().await? {
            Ok(url) => return Ok(Client::new(&url, &self.password)),
            Err(exit) => exit,
        };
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
        let grace = if self.leased { GRACE } else { Duration::ZERO };
        self.process.shutdown(grace).await;
    }
}

pub fn exit_message(code: Option<i32>, said: &str) -> String {
    let how = match code {
        Some(code) => format!("OpenCode exited with code {code}"),
        None => "OpenCode was killed".into(),
    };
    let said = said.rsplit("ERROR").next().unwrap_or_default().trim();
    match crate::prompt::one_line(said, 400) {
        said if said.is_empty() => format!("{how}."),
        said => format!("{how}: {said}"),
    }
}

const PASSWORD: &str = "OPENCODE_PASSWORD";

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
        ("OPENCODE_CLIENT".into(), "hush".into()),
    ]);
    Ok(())
}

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
