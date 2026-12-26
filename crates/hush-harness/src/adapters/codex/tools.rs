//! How Codex's thread items are shown.

use crate::prompt::one_line;
use hush_core::transcript::{ToolCall, ToolClass, ToolStatus};
use serde_json::{Value, json};
use std::path::Path;

const TITLE: usize = 200;

/// The tool call a thread item describes, or `None` for items that are not calls.
pub fn call(item: &Value, cwd: &Path) -> Option<ToolCall> {
    let text = |key: &str| item[key].as_str().unwrap_or_default();
    let name = text("type");
    let mut call = ToolCall {
        call_id: text("id").into(),
        name: name.into(),
        class: ToolClass::Other,
        title: String::new(),
        input: Value::Null,
        output: String::new(),
        diff: None,
        status: status(text("status")),
        exit_code: None,
    };
    match name {
        "commandExecution" => {
            let command = unwrap_shell(text("command"));
            (call.class, call.title) = command_row(&item["commandActions"], &command, cwd);
            call.input = json!({"command": command, "cwd": item["cwd"]});
            call.output = text("aggregatedOutput").into();
            call.exit_code = item["exitCode"].as_i64().map(|c| c as i32);
        }
        "fileChange" => {
            let changes = list(&item["changes"]);
            let paths: Vec<_> = changes
                .iter()
                .map(|c| json!({"path": c["path"], "kind": c["kind"]["type"]}))
                .collect();
            call.class = ToolClass::Edit;
            call.title = changed_paths(item, cwd);
            call.input = json!({ "changes": paths });
            call.diff = Some(changes.iter().map(|c| diff(c, cwd)).collect());
        }
        "mcpToolCall" => {
            call.name = text("tool").into();
            call.class = ToolClass::Mcp;
            call.title = format!("{}: {}", text("server"), text("tool"));
            call.input = item["arguments"].clone();
            call.output = match item["error"]["message"].as_str() {
                Some(error) => error.into(),
                None => plain(&item["result"]["content"]),
            };
        }
        "dynamicToolCall" => {
            call.name = text("tool").into();
            call.title = call.name.clone();
            call.input = item["arguments"].clone();
            call.output = plain(&item["contentItems"]);
        }
        "collabAgentToolCall" => {
            call.name = text("tool").into();
            call.class = ToolClass::Agent;
            let action = match text("tool") {
                "spawnAgent" => "Start agent",
                "wait" => "Wait for agents",
                "sendInput" | "sendMessage" | "followupTask" => "Message agent",
                "resumeAgent" => "Resume agent",
                "interruptAgent" => "Interrupt agent",
                "closeAgent" => "Close agent",
                "listAgents" => "List agents",
                other => other,
            };
            call.title = match text("prompt") {
                "" => action.into(),
                prompt => format!("{action}: {prompt}"),
            };
            call.input = json!({"prompt": item["prompt"], "agents": item["receiverThreadIds"]});
            let states = item["agentsStates"].as_object().into_iter().flatten();
            let said: Vec<_> = states.filter_map(|(_, s)| s["message"].as_str()).collect();
            call.output = said.join("\n\n");
        }
        "webSearch" => {
            let action = &item["action"];
            let target = action["url"].as_str().or(action["query"].as_str());
            call.class = ToolClass::Web;
            call.title = target.unwrap_or(text("query")).into();
            call.input = action.clone();
        }
        "imageView" => {
            call.class = ToolClass::Read;
            call.title = relative(text("path"), cwd);
            call.input = json!({"path": item["path"]});
        }
        "imageGeneration" => {
            call.title = "Generate an image".into();
            call.output = text("savedPath").into();
        }
        "sleep" => {
            let seconds = item["durationMs"].as_f64().unwrap_or(0.0) / 1000.0;
            call.title = format!("Wait {seconds} s");
        }
        _ => return None,
    }
    call.title = one_line(&call.title, TITLE);
    if call.title.is_empty() {
        call.title = call.name.clone();
    }
    Some(call)
}

/// Items without a status, such as a web search, report only that they ended.
fn status(status: &str) -> ToolStatus {
    match status {
        "inProgress" | "in_progress" | "generating" => ToolStatus::Running,
        "failed" => ToolStatus::Failed,
        "declined" => ToolStatus::Declined,
        "interrupted" => ToolStatus::Cancelled,
        _ => ToolStatus::Ok,
    }
}

/// Codex reads and searches through shell commands and says what each one does.
fn command_row(actions: &Value, command: &str, cwd: &Path) -> (ToolClass, String) {
    let actions = list(actions);
    let kind = |a: &Value| a["type"].as_str().unwrap_or_default().to_string();
    let all = |wanted: &[&str]| {
        !actions.is_empty() && actions.iter().all(|a| wanted.contains(&kind(a).as_str()))
    };
    if all(&["read"]) {
        let paths: Vec<_> = actions
            .iter()
            .filter_map(|a| a["path"].as_str())
            .map(|p| relative(p, cwd))
            .collect();
        (ToolClass::Read, paths.join(", "))
    } else if all(&["read", "search", "listFiles"]) {
        (ToolClass::Search, command.into())
    } else {
        (ToolClass::Command, command.into())
    }
}

pub fn changed_paths(item: &Value, cwd: &Path) -> String {
    let paths: Vec<_> = list(&item["changes"])
        .iter()
        .filter_map(|c| {
            let path = relative(c["path"].as_str()?, cwd);
            Some(match c["kind"]["move_path"].as_str() {
                Some(new) => format!("{path} → {}", relative(new, cwd)),
                None => path,
            })
        })
        .collect();
    paths.join(", ")
}

/// Codex sends hunks without file headers for an update, and for a new or deleted
/// file its bare content.
fn diff(change: &Value, cwd: &Path) -> String {
    let path = relative(change["path"].as_str().unwrap_or_default(), cwd);
    let body = change["diff"].as_str().unwrap_or_default();
    let whole = |sign: char| {
        let mut text: String = body
            .split_terminator('\n')
            .map(|l| format!("{sign}{l}\n"))
            .collect();
        if !body.is_empty() && !body.ends_with('\n') {
            text.push_str("\\ No newline at end of file\n");
        }
        text
    };
    let range = match body.lines().count() {
        0 => "0,0".to_string(),
        n => format!("1,{n}"),
    };
    match change["kind"]["type"].as_str() {
        Some("add") => format!(
            "--- /dev/null\n+++ b/{path}\n@@ -0,0 +{range} @@\n{}",
            whole('+')
        ),
        Some("delete") => format!(
            "--- a/{path}\n+++ /dev/null\n@@ -{range} +0,0 @@\n{}",
            whole('-')
        ),
        _ => {
            let moved = change["kind"]["move_path"].as_str();
            let new = moved.map_or(path.clone(), |p| relative(p, cwd));
            // A move is also spelled out behind the hunks.
            let hunks = body.split("\n\nMoved to: ").next().unwrap_or(body);
            let end = if hunks.is_empty() || hunks.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            format!("--- a/{path}\n+++ b/{new}\n{hunks}{end}")
        }
    }
}

pub fn relative(path: &str, cwd: &Path) -> String {
    match Path::new(path).strip_prefix(cwd) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => path.to_string(),
    }
}

/// The text of a list of content blocks.
fn plain(content: &Value) -> String {
    let parts: Vec<_> = list(content)
        .iter()
        .filter_map(|b| match b["type"].as_str()? {
            "text" | "inputText" => b["text"].as_str(),
            "image" | "inputImage" => Some("[image]"),
            "audio" | "inputAudio" => Some("[audio]"),
            _ => None,
        })
        .collect();
    parts.join("\n")
}

pub fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

const SHELLS: [&str; 9] = [
    "sh",
    "bash",
    "zsh",
    "/bin/sh",
    "/bin/bash",
    "/bin/zsh",
    "/usr/bin/sh",
    "/usr/bin/bash",
    "/usr/bin/zsh",
];

/// `/bin/zsh -lc 'touch x'` to `touch x`. Anything of another form stays as it is, so
/// that an approval never shows less than what will run.
pub fn unwrap_shell(command: &str) -> String {
    let inner = [" -lc ", " -c "].iter().find_map(|flag| {
        let (shell, rest) = command.split_once(flag)?;
        // The whole of what comes before, or a command could hide its beginning.
        let known = SHELLS.contains(&shell);
        known.then(|| one_word(rest)).flatten()
    });
    inner.unwrap_or_else(|| command.to_string())
}

/// Undo POSIX quoting, if `text` is a single shell word.
fn one_word(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    c => out.push(c),
                }
            },
            '"' => loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => match chars.next()? {
                        c @ ('"' | '\\' | '$' | '`') => out.push(c),
                        c => out.extend(['\\', c]),
                    },
                    c => out.push(c),
                }
            },
            '\\' => out.push(chars.next()?),
            c if c.is_whitespace() => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_wrappers_come_off_only_when_nothing_is_lost() {
        for (wrapped, plain) in [
            ("/bin/zsh -lc 'touch made.txt'", "touch made.txt"),
            (r#"bash -lc "echo \"a\\n\" $HOME""#, r#"echo "a\n" $HOME"#),
            (r"/bin/sh -c 'it'\''s'", "it's"),
            ("/bin/zsh -lc ls", "ls"),
            ("/bin/zsh -lc 'ls' extra", "/bin/zsh -lc 'ls' extra"),
            ("/bin/zsh -lc 'open", "/bin/zsh -lc 'open"),
            ("python3 -c 'print(1)'", "python3 -c 'print(1)'"),
        ] {
            assert_eq!(unwrap_shell(wrapped), plain);
        }
    }

    #[test]
    fn rows_say_what_a_command_reads() {
        let cwd = Path::new("/w");
        let row = |actions: Value| command_row(&actions, "the command", cwd);
        let read = json!({"type": "read", "command": "cat a", "name": "a", "path": "/w/src/a"});
        let search = json!({"type": "search", "command": "rg x", "query": "x", "path": null});
        let other = json!({"type": "unknown", "command": "make"});
        assert_eq!(row(json!([read])), (ToolClass::Read, "src/a".into()));
        assert_eq!(row(json!([read, search])).0, ToolClass::Search);
        assert_eq!(row(json!([read, other])).0, ToolClass::Command);
        assert_eq!(row(json!([])), (ToolClass::Command, "the command".into()));
    }

    #[test]
    fn deletions_and_moves_become_real_diffs() {
        let cwd = Path::new("/w");
        let gone = json!({"path": "/w/a", "kind": {"type": "delete"}, "diff": "x\ny"});
        assert_eq!(
            diff(&gone, cwd),
            "--- a/a\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-x\n-y\n\\ No newline at end of file\n"
        );
        let moved = json!({
            "path": "/w/a", "kind": {"type": "update", "move_path": "/w/b"},
            "diff": "@@ -1 +1 @@\n-x\n+y\n\n\nMoved to: /w/b",
        });
        assert_eq!(diff(&moved, cwd), "--- a/a\n+++ b/b\n@@ -1 +1 @@\n-x\n+y\n");
        let item = json!({"changes": [moved, gone]});
        assert_eq!(changed_paths(&item, cwd), "a → b, a");
    }
}
