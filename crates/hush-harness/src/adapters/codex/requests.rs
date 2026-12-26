//! What Codex asks its host, and how the user's answer goes back.

use super::tools::{list, relative, unwrap_shell};
use crate::approval;
use hush_core::{
    request::{Answer, Choice, Question, RequestBody},
    transcript::ToolCall,
};
use serde_json::{Map, Value, json};
use std::path::Path;

/// The shape of the reply a request expects.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// A command or a patch.
    Decision,
    /// The permissions asked for, to grant exactly those.
    Permissions(Value),
    /// An MCP tool call, which arrives as an empty form.
    McpTool {
        remember: bool,
    },
    Form(Vec<Field>),
    /// Questions from the model itself.
    Input,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    key: String,
    kind: Kind,
    /// Labels shown and the values they stand for.
    choices: Vec<(String, Value)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Number,
    List,
}

/// `item` is the call a patch approval refers to. `None` for requests hush
/// does not know.
pub fn read(
    method: &str,
    params: &Value,
    item: Option<&ToolCall>,
    cwd: &Path,
) -> Option<(RequestBody, Reply)> {
    let text = |key: &str| params[key].as_str().filter(|s| !s.is_empty());
    let reason = approval::said("Codex's reason", &params["reason"]);
    Some(match method {
        "item/commandExecution/requestApproval" => {
            let command = text("command").map(unwrap_shell).unwrap_or_default();
            let title = match params["networkApprovalContext"]["host"].as_str() {
                Some(host) => format!("Network access to {host}"),
                None if command.is_empty() => "Run a command that Codex does not show".into(),
                None if params["kind"] == "writeStdin" => format!("Type into: {command}"),
                None => command.clone(),
            };
            let more = json!({"permissions": params["additionalPermissions"]});
            let notes = [
                reason,
                approval::folder(cwd, &params["cwd"]),
                approval::also(&more, &[]),
            ];
            let same = match params["networkApprovalContext"]["host"].as_str() {
                Some(host) => format!("the same access to {}", approval::code(host)),
                None if params["kind"] == "writeStdin" => "the same input".into(),
                None => "the same command".into(),
            };
            let unclear = "in this session. Codex does not say what exactly it counts as the same";
            let always = (!command.is_empty()).then(|| approval::always(&[same], unclear));
            let body = approval::command(&title, &notes, &command, always.flatten());
            (body, Reply::Decision)
        }
        "item/fileChange/requestApproval" => {
            let root = text("grantRoot")
                .map(|r| format!("Also allows writing under {r:?} for the rest of the session"));
            let mut covers = vec!["further changes to the same files".to_string()];
            covers.extend(text("grantRoot").map(|r| format!("all files in {}", approval::code(r))));
            let always = approval::always(&covers, "in this session");
            let title = item.map_or("Edit files", |call| &call.title);
            let diff = item.and_then(|call| call.diff.as_deref());
            let body = match diff.filter(|diff| !diff.is_empty()) {
                Some(diff) => approval::change(title, &[reason, root], diff, always),
                None => {
                    let unknown = "Codex did not say what it wants to change.".into();
                    let notes = [Some(unknown), reason, root];
                    approval::arguments(title, &notes, &Value::Null, None)
                }
            };
            (body, Reply::Decision)
        }
        "item/permissions/requestApproval" => {
            let asked = &params["permissions"];
            let title = permissions(asked, cwd);
            let notes = [reason, approval::folder(cwd, &params["cwd"])];
            let reply = Reply::Permissions(asked.clone());
            let covers = ["all of this for the rest of the session".into()];
            let always = approval::always(&covers, "not only for this turn");
            (approval::arguments(&title, &notes, asked, always), reply)
        }
        "mcpServer/elicitation/request" => elicitation(params),
        "item/tool/requestUserInput" => {
            let questions = list(&params["questions"]).iter().map(|q| Question {
                key: q["id"].as_str().unwrap_or_default().into(),
                header: q["header"].as_str().map(Into::into),
                text: q["question"].as_str().unwrap_or_default().into(),
                options: list(&q["options"])
                    .iter()
                    .map(|o| Choice {
                        label: o["label"].as_str().unwrap_or_default().into(),
                        detail: o["description"].as_str().map(Into::into),
                    })
                    .collect(),
                multi: false,
                free_text: q["isOther"] == true || list(&q["options"]).is_empty(),
                secret: q["isSecret"] == true,
            });
            let questions = questions.collect();
            (RequestBody::Question { questions }, Reply::Input)
        }
        _ => return None,
    })
}

fn permissions(asked: &Value, cwd: &Path) -> String {
    let mut parts = vec![];
    if asked["network"]["enabled"] == true {
        parts.push("use the network".to_string());
    }
    let files = &asked["fileSystem"];
    for access in ["read", "write"] {
        let plain = list(&files[access]).iter().filter_map(Value::as_str);
        let entries = list(&files["entries"])
            .iter()
            .filter(|e| e["access"] == access)
            .map(|e| {
                let path = &e["path"];
                let named = path["path"].as_str().or(path["pattern"].as_str());
                named.unwrap_or("a special folder")
            });
        let mut paths: Vec<_> = plain.chain(entries).map(|p| relative(p, cwd)).collect();
        paths.dedup();
        if !paths.is_empty() {
            parts.push(format!("{access} {}", paths.join(", ")));
        }
    }
    match parts.is_empty() {
        true => "Allow more permissions".into(),
        false => format!("Allow Codex to {}", parts.join(" and ")),
    }
}

fn elicitation(params: &Value) -> (RequestBody, Reply) {
    let text = |key: &str| params[key].as_str().unwrap_or_default();
    let (server, message) = (text("serverName"), text("message"));
    let meta = &params["_meta"];
    if meta["codex_approval_kind"] == "mcp_tool_call" {
        let title = match meta["tool_name"].as_str() {
            Some(tool) => format!("{server}: {tool}"),
            None => message.to_string(),
        };
        let remember = list(&meta["persist"]).iter().any(|p| p == "session");
        let tool = meta["tool_name"].as_str().map(approval::code);
        let tool = tool.unwrap_or("this tool".into());
        let covers = [format!("{tool} of {}", approval::code(server))];
        let unclear = "in this session. Codex does not say if that is with any arguments";
        let always = approval::always(&covers, unclear).filter(|_| remember);
        let body = approval::arguments(&title, &[], &meta["tool_params"], always);
        return (body, Reply::McpTool { remember });
    }
    if let Some(url) = params["url"].as_str() {
        let title = format!("{server}: {message}");
        let notes = [Some(format!("Open {url}"))];
        let body = approval::in_full(&title, &notes, "The whole request:", &title, None);
        return (body, Reply::Form(vec![]));
    }
    let properties = params["requestedSchema"]["properties"].as_object();
    let (questions, fields): (Vec<_>, Vec<_>) = properties
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(at, (key, schema))| {
            let field = Field::read(key, schema);
            let label = schema["description"].as_str().or(schema["title"].as_str());
            let label = label.unwrap_or(key);
            let question = Question {
                key: key.clone(),
                header: Some(server.to_string()),
                text: match at {
                    0 => format!("{message}\n{label}").trim().to_string(),
                    _ => label.to_string(),
                },
                options: field
                    .choices
                    .iter()
                    .map(|(label, _)| Choice {
                        label: label.clone(),
                        detail: None,
                    })
                    .collect(),
                multi: field.kind == Kind::List,
                free_text: field.choices.is_empty(),
                secret: schema["format"] == "password",
            };
            (question, field)
        })
        .unzip();
    let body = if questions.is_empty() {
        let title = format!("{server}: {message}");
        approval::in_full(&title, &[], "The whole request:", &title, None)
    } else {
        RequestBody::Question { questions }
    };
    (body, Reply::Form(fields))
}

impl Field {
    fn read(key: &str, schema: &Value) -> Self {
        let named = |value: &Value, label: &Value| {
            let label = label.as_str().or(value.as_str()).unwrap_or_default();
            (label.to_string(), value.clone())
        };
        let is_list = schema["type"] == "array";
        let options = if is_list { &schema["items"] } else { schema };
        let titled = list(&options["oneOf"])
            .iter()
            .chain(list(&options["anyOf"]))
            .map(|o| named(&o["const"], &o["title"]));
        let plain = list(&options["enum"])
            .iter()
            .enumerate()
            .map(|(at, value)| named(value, &options["enumNames"][at]));
        let mut choices: Vec<_> = titled.chain(plain).collect();
        if schema["type"] == "boolean" {
            choices = vec![("Yes".into(), true.into()), ("No".into(), false.into())];
        }
        Self {
            key: key.into(),
            kind: match schema["type"].as_str() {
                Some("number" | "integer") => Kind::Number,
                _ if is_list => Kind::List,
                _ => Kind::Text,
            },
            choices,
        }
    }

    fn value(&self, answers: &[String]) -> Option<Value> {
        let one = |answer: &String| {
            let choice = self.choices.iter().find(|(label, _)| label == answer);
            match choice {
                Some((_, value)) => value.clone(),
                None if self.kind == Kind::Number => {
                    serde_json::from_str(answer.trim()).unwrap_or_else(|_| json!(answer))
                }
                None => json!(answer),
            }
        };
        match self.kind {
            Kind::List => Some(answers.iter().map(one).collect()),
            _ => answers.first().map(one),
        }
    }
}

impl Reply {
    /// The `result` to send. An answer that does not fit the question refuses.
    pub fn result(&self, answer: &Answer) -> Value {
        let allowed = matches!(answer, Answer::Allow { .. });
        let always = matches!(answer, Answer::Allow { always: true });
        match self {
            // "Always" lasts for the session. Codex could also write a permanent rule
            // to the user's settings, which hush does not do on their behalf.
            Self::Decision => json!({"decision": match (allowed, always) {
                (true, true) => "acceptForSession",
                (true, false) => "accept",
                _ => "decline",
            }}),
            Self::Permissions(asked) => {
                let granted: Map<String, Value> = match asked {
                    Value::Object(all) if allowed => all
                        .iter()
                        .filter(|(_, v)| !v.is_null())
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    _ => Map::new(),
                };
                let scope = if always { "session" } else { "turn" };
                json!({"permissions": granted, "scope": scope})
            }
            Self::McpTool { remember } => {
                let meta = (always && *remember).then(|| json!({"persist": "session"}));
                elicited(answer, allowed.then(|| json!({})), meta)
            }
            Self::Form(fields) => {
                let content = match answer {
                    Answer::Answers { answers } => {
                        let given = fields.iter().filter_map(|f| {
                            let (_, given) = answers.iter().find(|(key, _)| *key == f.key)?;
                            Some((f.key.clone(), f.value(given)?))
                        });
                        Some(Value::Object(given.collect()))
                    }
                    Answer::Allow { .. } if fields.is_empty() => Some(json!({})),
                    _ => None,
                };
                elicited(answer, content, None)
            }
            Self::Input => {
                let answers: Map<String, Value> = match answer {
                    Answer::Answers { answers } => answers
                        .iter()
                        .map(|(key, given)| (key.clone(), json!({"answers": given})))
                        .collect(),
                    _ => Map::new(),
                };
                json!({ "answers": answers })
            }
        }
    }
}

fn elicited(answer: &Answer, content: Option<Value>, meta: Option<Value>) -> Value {
    let action = match (&content, answer) {
        (Some(_), _) => "accept",
        (None, Answer::Dismiss) => "cancel",
        _ => "decline",
    };
    json!({"action": action, "content": content, "_meta": meta})
}
