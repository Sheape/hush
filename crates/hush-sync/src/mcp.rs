//! One MCP server in each harness's spelling.

use crate::{
    edit::{Entry, Format, YAML},
    manifest::{Name, Transport, Value},
    secret,
};
use hush_core::harness::HarnessKind;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// The keys that say how a server is reached. Others, such as timeouts, are the user's.
fn managed(kind: HarnessKind) -> &'static [&'static str] {
    match kind {
        HarnessKind::ClaudeCode => &["type", "command", "args", "env", "url", "headers"],
        HarnessKind::Codex => &[
            "command",
            "args",
            "env",
            "env_vars",
            "cwd",
            "url",
            "bearer_token_env_var",
            "http_headers",
            "env_http_headers",
        ],
        HarnessKind::Antigravity => &[
            "command",
            "args",
            "env",
            "cwd",
            "serverUrl",
            "url",
            "headers",
        ],
        HarnessKind::Freehand | HarnessKind::Pi => {
            &["command", "args", "env", "cwd", "url", "headers"]
        }
        HarnessKind::OpenCode => &["type", "command", "environment", "cwd", "url", "headers"],
        HarnessKind::DeepSeek => &[
            "serverName",
            "transport",
            "command",
            "args",
            "env",
            "cwd",
            "url",
            "headers",
        ],
    }
}

/// The part of an entry hush manages, in a form that can be compared.
pub fn normal(kind: HarnessKind, mut entry: Entry) -> Entry {
    let empty = |v: &Json| match v {
        Json::Object(o) => o.is_empty(),
        Json::Array(a) => a.is_empty(),
        other => other.is_null(),
    };
    entry.retain(|k, v| managed(kind).contains(&k.as_str()) && !empty(v));
    if kind == HarnessKind::ClaudeCode
        && !entry.contains_key("type")
        && entry.contains_key("command")
    {
        entry.insert("type".into(), "stdio".into());
    }
    entry
}

/// The keys of an entry that are the user's.
pub fn own(kind: HarnessKind, entry: &Entry) -> Vec<&str> {
    let keys = entry.keys().map(String::as_str);
    keys.filter(|k| !managed(kind).contains(k)).collect()
}

/// Why a harness cannot have this server.
pub fn render(kind: HarnessKind, name: &str, server: &Transport) -> Result<Entry, String> {
    let texts = |values: &BTreeMap<String, Value>| -> Result<Json, String> {
        let texts: Result<Entry, String> = values
            .iter()
            .map(|(k, v)| Ok((k.clone(), text(kind, v)?.into())))
            .collect();
        Ok(Json::Object(texts?))
    };
    let entry = match (kind, server) {
        (HarnessKind::Codex, _) => return codex(server).map(|e| normal(kind, e)),
        (HarnessKind::OpenCode, Transport::Stdio { command, args, env }) => {
            let argv: Vec<_> = std::iter::once(command).chain(args).collect();
            json!({"type": "local", "command": argv, "environment": texts(env)?})
        }
        (HarnessKind::OpenCode, Transport::Http { url, headers }) => {
            json!({"type": "remote", "url": url, "headers": texts(headers)?})
        }
        (HarnessKind::Antigravity, Transport::Http { url, headers }) => {
            json!({"serverUrl": url, "headers": texts(headers)?})
        }
        (_, Transport::Stdio { command, args, env }) => {
            json!({"command": command, "args": args, "env": texts(env)?})
        }
        (_, Transport::Http { url, headers }) => json!({"url": url, "headers": texts(headers)?}),
    };
    let Json::Object(mut entry) = entry else {
        unreachable!("every arm is an object")
    };
    let stdio = matches!(server, Transport::Stdio { .. });
    match kind {
        HarnessKind::ClaudeCode => {
            entry.insert("type".into(), if stdio { "stdio" } else { "http" }.into());
        }
        HarnessKind::DeepSeek => {
            if name.len() > 32 || name.contains('.') {
                return Err("dsh server names have at most 32 letters, digits, `_` and `-`".into());
            }
            let transport = if stdio { "stdio" } else { "streamable-http" };
            entry.insert("serverName".into(), name.into());
            entry.insert("transport".into(), transport.into());
        }
        _ => {}
    }
    Ok(normal(kind, entry))
}

fn text(kind: HarnessKind, value: &Value) -> Result<String, String> {
    let (name, before) = match value {
        Value::Plain(text) => return Ok(text.clone()),
        Value::Secret(name) => (name, ""),
        Value::Bearer(name) => (name, "Bearer "),
    };
    Ok(match kind {
        // Its documentation names no way to refer to a variable.
        HarnessKind::Antigravity => {
            return Err("Antigravity can only store secrets in the file itself".into());
        }
        HarnessKind::OpenCode => format!("{before}{{env:{name}}}"),
        HarnessKind::DeepSeek => format!("{before}${{credential:{name}}}"),
        _ => format!("{before}${{{name}}}"),
    })
}

fn codex(server: &Transport) -> Result<Entry, String> {
    let mut entry = Entry::new();
    let mut plain = Entry::new();
    match server {
        Transport::Stdio { command, args, env } => {
            let mut forwarded = vec![];
            for (key, value) in env {
                match value {
                    Value::Plain(text) => {
                        plain.insert(key.clone(), text.clone().into());
                    }
                    Value::Secret(name) if name == key => forwarded.push(name.clone()),
                    _ => {
                        return Err(format!(
                            "Codex passes a secret on only under its own name; \
                             name the secret `{key}`"
                        ));
                    }
                }
            }
            entry.insert("command".into(), command.clone().into());
            entry.insert("args".into(), args.clone().into());
            entry.insert("env".into(), plain.into());
            entry.insert("env_vars".into(), forwarded.into());
        }
        Transport::Http { url, headers } => {
            let mut from_env = Entry::new();
            entry.insert("url".into(), url.clone().into());
            for (key, value) in headers {
                match value {
                    Value::Plain(text) => {
                        plain.insert(key.clone(), text.clone().into());
                    }
                    Value::Secret(name) => {
                        from_env.insert(key.clone(), name.clone().into());
                    }
                    Value::Bearer(name) if key.eq_ignore_ascii_case("authorization") => {
                        entry.insert("bearer_token_env_var".into(), name.clone().into());
                    }
                    Value::Bearer(_) => {
                        return Err("Codex sends `bearer` only as Authorization".into());
                    }
                }
            }
            entry.insert("http_headers".into(), plain.into());
            entry.insert("env_http_headers".into(), from_env.into());
        }
    }
    Ok(entry)
}

/// The file text's shape: where the entries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Table {
    kind: HarnessKind,
    /// OpenCode 1 has servers directly under `mcp`. Version 2 reads both shapes, version
    /// 1 only its own, so hush keeps the one a file has.
    flat: bool,
}

impl Table {
    pub fn new(kind: HarnessKind, text: &str, version: Option<&str>) -> Self {
        let flat = kind == HarnessKind::OpenCode && {
            let mcp = Format::Json.entries(text, &["mcp"]).unwrap_or_default();
            // A server that happens to be called `servers` has a type.
            let nested = mcp.get("servers").is_some_and(|s| s.get("type").is_none());
            let old = version.is_some_and(|v| v.starts_with("0.") || v.starts_with("1."));
            !nested && (!mcp.is_empty() || old)
        };
        Self { kind, flat }
    }

    fn format(self) -> Format {
        match self.kind {
            HarnessKind::Codex => Format::Toml,
            _ => Format::Json,
        }
    }

    fn path(self) -> &'static [&'static str] {
        match self.kind {
            HarnessKind::Codex | HarnessKind::Freehand => &["mcp_servers"],
            HarnessKind::OpenCode if self.flat => &["mcp"],
            HarnessKind::OpenCode => &["mcp", "servers"],
            _ => &["mcpServers"],
        }
    }

    /// Every server in the file, whole.
    pub fn servers(self, text: &str) -> Result<BTreeMap<String, Entry>, String> {
        if self.kind == HarnessKind::DeepSeek {
            return dsh_servers(text);
        }
        let entries = self.format().entries(text, self.path())?;
        Ok(entries
            .into_iter()
            .filter_map(|(name, entry)| match entry {
                Json::Object(entry) => Some((name, entry)),
                _ => None,
            })
            .collect())
    }

    pub fn set(self, text: &str, name: &str, want: Option<&Entry>) -> Result<String, String> {
        if self.kind == HarnessKind::DeepSeek {
            return dsh_set(text, name, want);
        }
        self.format()
            .set(text, self.path(), name, want, managed(self.kind))
    }
}

const DSH_PLUGIN: &str = "@deepseek-ai/dsh-mcp-manager/server";

/// dsh's file is YAML with tags no library keeps. hush has a block of its own there, one
/// server to a line, written as JSON, which is also YAML.
fn dsh_servers(text: &str) -> Result<BTreeMap<String, Entry>, String> {
    let mut servers = BTreeMap::new();
    for line in YAML.get(text)?.unwrap_or_default().lines().skip(1) {
        let row = line.trim().strip_prefix("- ");
        let row = row.and_then(|r| serde_json::from_str::<Json>(r).ok());
        let config = row.as_ref().and_then(|r| r["config"].as_object());
        let name = config.and_then(|c| c.get("serverName")?.as_str());
        let (Some(config), Some(name)) = (config, name) else {
            return Err("a line in the hush block that hush did not write".into());
        };
        servers.insert(name.into(), config.clone());
    }
    Ok(servers)
}

fn dsh_set(text: &str, name: &str, want: Option<&Entry>) -> Result<String, String> {
    let outside = YAML.outside(text)?;
    let mut top = outside
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with([' ', '\t', '#']) && *l != "---");
    if !top.all(|l| l == "-" || l.starts_with("- ")) {
        return Err("not a plain list of patches, so hush cannot add to it".into());
    }
    let same = |rest: &str| {
        let value = rest.split([',', '}', '\n', '#']).next().unwrap_or_default();
        value.trim().trim_matches(['"', '\'']) == name
    };
    if want.is_some() && outside.split("serverName:").skip(1).any(same) {
        return Err(format!(
            "it has a server `{name}` outside the hush block already"
        ));
    }
    let mut servers = dsh_servers(text)?;
    match want {
        Some(entry) => {
            // Keys the user added to hush's line stay.
            let line = servers.entry(name.into()).or_default();
            line.retain(|k, _| !managed(HarnessKind::DeepSeek).contains(&k.as_str()));
            line.extend(entry.clone());
        }
        None => {
            servers.remove(name);
        }
    }
    let rows: String = servers
        .iter()
        .map(|(name, config)| {
            let row =
                json!({"id": format!("mcp-server-{name}"), "name": DSH_PLUGIN, "config": config});
            format!("    - {row}\n")
        })
        .collect();
    let block = (!rows.is_empty()).then(|| format!("- insert:\n{rows}"));
    YAML.set(text, block.as_deref())
}

/// A server read back into the manifest's terms, with secrets replaced by names.
pub struct Import {
    pub server: Transport,
    /// Variables that must now be set, because the value itself was in the file.
    pub lifted: Vec<String>,
}

/// `None` when the manifest cannot say what the entry says.
pub fn import(kind: HarnessKind, name: &Name, entry: &Entry) -> Option<Import> {
    let entry = normal(kind, entry.clone());
    let mut lifted = vec![];
    let mut values = |key: &str| -> Option<BTreeMap<String, Value>> {
        let Some(all) = entry.get(key) else {
            return Some(BTreeMap::new());
        };
        let all = all.as_object()?.iter();
        all.map(|(k, v)| Some((k.clone(), import_value(name, k, v.as_str()?, &mut lifted)?)))
            .collect()
    };
    let text = |key: &str| Some(entry.get(key)?.as_str()?.to_owned());
    let list = |key: &str| -> Option<Vec<String>> {
        let Some(all) = entry.get(key) else {
            return Some(vec![]);
        };
        let all = all.as_array()?.iter();
        all.map(|v| Some(v.as_str()?.to_owned())).collect()
    };
    let url = text("url").or_else(|| text("serverUrl"));
    let server = match url {
        Some(url) => {
            let mut headers = values("headers")?;
            headers.extend(values("http_headers")?);
            if let Some(named) = entry.get("env_http_headers") {
                for (key, variable) in named.as_object()? {
                    headers.insert(key.clone(), Value::Secret(variable.as_str()?.into()));
                }
            }
            if let Some(variable) = text("bearer_token_env_var") {
                headers.insert("Authorization".into(), Value::Bearer(variable));
            }
            Transport::Http { url, headers }
        }
        None => {
            let (command, args) = match kind {
                HarnessKind::OpenCode => {
                    let mut argv = list("command")?.into_iter();
                    (argv.next()?, argv.collect())
                }
                _ => (text("command")?, list("args")?),
            };
            let mut env = values("env")?;
            env.extend(values("environment")?);
            for variable in list("env_vars")? {
                env.insert(variable.clone(), Value::Secret(variable));
            }
            Transport::Stdio { command, args, env }
        }
    };
    let shown = match &server {
        Transport::Http { url, .. } => !secret::url_has_login(url),
        Transport::Stdio { args, .. } => {
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            secret::mask_args(&args) == args
        }
    };
    // Anything the manifest has no word for shows up when writing it back.
    let same = match render(kind, name.as_str(), &server) {
        Ok(back) if lifted.is_empty() => back == entry,
        Ok(back) => ["cwd", "type"]
            .iter()
            .all(|k| back.get(*k) == entry.get(*k)),
        // Antigravity cannot refer to the variable, but the others can.
        Err(_) => !lifted.is_empty() && !entry.contains_key("cwd"),
    };
    (shown && same).then_some(Import { server, lifted })
}

fn import_value(server: &Name, key: &str, text: &str, lifted: &mut Vec<String>) -> Option<Value> {
    if let Some((name, bearer)) = secret::reference(text) {
        return Some(match bearer {
            true => Value::Bearer(name.into()),
            false => Value::Secret(name.into()),
        });
    }
    if !secret::is_sensitive_name(key) && !secret::looks_like_key(text) {
        return Some(Value::Plain(text.into()));
    }
    let variable: String = match key.eq_ignore_ascii_case("authorization") {
        true => format!("{}_token", server.as_str()),
        false => key.into(),
    };
    let variable: String = variable
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if !secret::is_variable(&variable) {
        return None;
    }
    lifted.push(variable.clone());
    Some(match text.starts_with("Bearer ") {
        true => Value::Bearer(variable),
        false => Value::Secret(variable),
    })
}
