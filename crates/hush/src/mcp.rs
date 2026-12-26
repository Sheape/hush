//! `hush mcp`: hush's tools as an MCP server on stdin and stdout.
//!
//! Serves both kinds of client: those that open with `initialize`, up to protocol
//! 2025-11-25, and those that send the version with each request, from 2026-07-28.
//! Which tools there are, and what they do, is up to the daemon.

use anyhow::{Context, bail};
use hush_net::{
    Endpoint,
    client::{Connection, Credential, Options},
};
use hush_protocol::{AgentTool, Failure, Request, Response};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The daemon answers within a minute, except that making a worktree of a large
/// repository can take longer. Harnesses apply limits of their own.
const TOOL_TIMEOUT: Duration = Duration::from_secs(60 * 60);

pub async fn serve() -> anyhow::Result<()> {
    let missing = "`hush mcp` is started by hush for its agents, not by hand";
    let socket = std::env::var_os("HUSH_SOCKET").context(missing)?;
    let token = std::env::var("HUSH_AGENT_TOKEN").context(missing)?;
    let endpoint = Endpoint::Unix(socket.into());
    let daemon = Connection::open(Options::new(endpoint, Credential::Agent(token), "hush mcp"));

    let (answers, mut outgoing) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(message) = outgoing.recv().await {
            let mut line = message.to_string();
            line.push('\n');
            if out.write_all(line.as_bytes()).await.is_err() || out.flush().await.is_err() {
                return;
            }
        }
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // Notifications and answers need no reply.
        let (Some(id), Some(method)) = (message.get("id").cloned(), message["method"].as_str())
        else {
            continue;
        };
        let (method, params) = (method.to_string(), message["params"].clone());
        let (daemon, answers) = (daemon.clone(), answers.clone());
        // Side by side: a waiting tool must not hold up others.
        tokio::spawn(async move {
            let reply = match answer(&daemon, &method, params).await {
                Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
            };
            let _ = answers.send(reply);
        });
    }
    drop(answers);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
    Ok(())
}

/// The result, or a JSON-RPC error object.
async fn answer(daemon: &Connection, method: &str, params: Value) -> Result<Value, Value> {
    let version = params["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str();
    if let Some(requested) = version.filter(|v| *v != MODERN) {
        let mut supported = vec![MODERN];
        supported.extend(LEGACY);
        return Err(json!({
            "code": -32022,
            "message": "Unsupported protocol version",
            "data": { "supported": supported, "requested": requested },
        }));
    }
    let me = json!({ "name": "hush", "version": env!("CARGO_PKG_VERSION") });
    let mut result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str();
            let version = LEGACY
                .iter()
                .find(|v| Some(**v) == asked)
                .unwrap_or(&LEGACY[0]);
            let instructions = offered(daemon)
                .await
                .map_or(String::new(), |(_, text)| text);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": me,
                "instructions": instructions,
            })
        }
        "server/discover" => json!({
            "supportedVersions": [MODERN],
            "capabilities": { "tools": {} },
            "_meta": { "io.modelcontextprotocol/serverInfo": me },
            "ttlMs": 0,
            "cacheScope": "private",
        }),
        "ping" => json!({}),
        "tools/list" => {
            let (tools, _) = offered(daemon)
                .await
                .map_err(|e| error(-32603, &e.to_string()))?;
            json!({ "tools": tools, "ttlMs": 0, "cacheScope": "private" })
        }
        "tools/call" => call(daemon, &params).await?,
        _ => return Err(error(-32601, "Method not found")),
    };
    if version.is_some() {
        result["resultType"] = "complete".into();
    }
    Ok(result)
}

fn error(code: i32, message: &str) -> Value {
    json!({ "code": code, "message": message })
}

async fn offered(daemon: &Connection) -> anyhow::Result<(Vec<Value>, String)> {
    match daemon.call(Request::Tool(AgentTool::Offered)).await? {
        Response::Tools {
            tools,
            instructions,
        } => {
            let tools = tools
                .into_iter()
                .map(|t| {
                    let (name, about) = (t.name, t.description);
                    json!({ "name": name, "description": about, "inputSchema": t.input_schema })
                })
                .collect();
            Ok((tools, instructions))
        }
        _ => bail!("the daemon gave an unexpected answer"),
    }
}

/// Failures of a tool are results, so that the model reads them and can react.
async fn call(daemon: &Connection, params: &Value) -> Result<Value, Value> {
    let name = params["name"].as_str().unwrap_or_default();
    let mut arguments = match params.get("arguments") {
        None => Default::default(),
        Some(Value::Object(fields)) => fields.clone(),
        Some(_) => return Err(error(-32602, "Tool arguments must be an object")),
    };
    arguments.insert("tool".into(), name.into());
    let result = |text: String, is_error: bool| json!({ "content": [{ "type": "text", "text": text }], "isError": is_error });
    let tool = match serde_json::from_value::<AgentTool>(arguments.into()) {
        Ok(AgentTool::Offered) => return Err(error(-32602, "Unknown tool")),
        Ok(tool) => tool,
        Err(e) => return Ok(result(format!("Wrong arguments for {name}: {e}"), true)),
    };
    Ok(
        match daemon.call_within(TOOL_TIMEOUT, Request::Tool(tool)).await {
            Ok(Response::Tool { text, is_error }) => result(text, is_error),
            Ok(_) => result("hush gave an unexpected answer.".into(), true),
            Err(Failure { message, .. }) => result(message, true),
        },
    )
}
