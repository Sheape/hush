//! What OpenCode's tools are called and how their calls read in a list.

use crate::{approval, prompt::one_line};
use hush_core::transcript::{PlanStep, StepState, ToolCall, ToolClass, ToolStatus};
use serde_json::Value;
use std::path::Path;

const TITLE: usize = 200;

/// The prefix OpenCode puts before the names of an MCP server's tools.
pub fn mcp_prefix(server: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let name: String = server
        .chars()
        .map(|c| if plain(c) { c } else { '_' })
        .collect();
    name + "_"
}

pub fn class(name: &str, mcp: &[String]) -> ToolClass {
    match name {
        "shell" => ToolClass::Command,
        "read" => ToolClass::Read,
        "edit" | "write" | "patch" => ToolClass::Edit,
        "grep" | "glob" => ToolClass::Search,
        "webfetch" | "websearch" => ToolClass::Web,
        "subagent" => ToolClass::Agent,
        _ if mcp.iter().any(|prefix| name.starts_with(prefix)) => ToolClass::Mcp,
        _ => ToolClass::Other,
    }
}

pub fn title(name: &str, input: &Value, cwd: &Path, mcp: &[String]) -> String {
    let text = |key: &str| input[key].as_str().filter(|s| !s.trim().is_empty());
    let title = match name {
        "shell" => text("command").map(Into::into),
        "read" | "edit" | "write" => text("path").map(|p| relative(p, cwd)),
        "patch" => text("patchText").and_then(|p| patched(p, cwd)),
        "grep" | "glob" => text("pattern").map(Into::into),
        "webfetch" => text("url").map(Into::into),
        "websearch" => text("query").map(Into::into),
        "subagent" => text("description").map(Into::into),
        "skill" => text("name").or(text("id")).map(Into::into),
        "question" => input["questions"][0]["question"].as_str().map(Into::into),
        "execute" => text("code").map(Into::into),
        _ => server_and_tool(name, mcp),
    };
    one_line(title.as_deref().unwrap_or(name), TITLE)
}

/// The name of an MCP tool as `server: tool`. One server's prefix can begin another's.
fn server_and_tool(name: &str, mcp: &[String]) -> Option<String> {
    let prefixes = mcp.iter().filter(|prefix| name.starts_with(*prefix));
    let (server, tool) = name.split_at(prefixes.map(String::len).max()?);
    Some(format!("{}: {tool}", server.strip_suffix('_')?))
}

/// What the rules for "Always allow" cover, in words.
pub fn covered(rules: &[Value], call: Option<&ToolCall>) -> Option<String> {
    let asked = call.and_then(|call| call.input["command"].as_str());
    let covers = rules.iter().map(|rule| {
        let [action, pattern] = ["action", "resource"].map(|key| rule[key].as_str().unwrap_or(""));
        match (action, pattern) {
            ("shell", _) => approval::commands(pattern, &['*', '?'], asked),
            (_, all) if approval::is_everything(all) => {
                format!("every use of {}", approval::code(action))
            }
            ("edit", _) => format!("changes to files like {}", approval::like(pattern)),
            ("external_directory", _) => {
                format!("files outside the project like {}", approval::like(pattern))
            }
            _ => format!("{} for {}", approval::code(action), approval::like(pattern)),
        }
    });
    approval::always(&covers.collect::<Vec<_>>(), "in this session")
}

pub fn relative(path: &str, cwd: &Path) -> String {
    let inside = Path::new(path).strip_prefix(cwd).ok();
    match inside.filter(|p| !p.as_os_str().is_empty()) {
        Some(p) => p.display().to_string(),
        None => path.into(),
    }
}

/// The files a patch touches, from lines such as `*** Update File: src/a.rs`.
fn patched(patch: &str, cwd: &Path) -> Option<String> {
    let files: Vec<String> = patch
        .lines()
        .filter_map(|l| l.strip_prefix("*** ")?.split_once(" File: "))
        .map(|(_, file)| relative(file.trim(), cwd))
        .collect();
    (!files.is_empty()).then(|| files.join(", "))
}

/// The unified diffs of `{files: [{patch}]}`.
pub fn diff(metadata: &Value) -> Option<String> {
    let files = metadata["files"].as_array()?;
    let patches: Vec<&str> = files.iter().filter_map(|f| f["patch"].as_str()).collect();
    (!patches.is_empty()).then(|| patches.join("\n"))
}

/// Text of a tool's `content`, with a word for what is not text.
fn output(content: &Value) -> String {
    let parts = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let parts = parts.iter().map(|part| match part["type"].as_str() {
        Some("text") => part["text"].as_str().unwrap_or_default().to_string(),
        _ => format!("[{}]", part["mime"].as_str().unwrap_or("file")),
    });
    parts.collect::<Vec<_>>().join("\n")
}

/// Fill in the result, from `session.tool.success` or `.failed` or the same fields in
/// a stored message.
pub fn settle(call: &mut ToolCall, result: &Value) {
    let metadata = &result["metadata"];
    call.diff = diff(metadata);
    call.exit_code = metadata["exit"].as_i64().and_then(|c| c.try_into().ok());
    call.output = output(&result["content"]);
    let error = &result["error"];
    call.status = match error["type"].as_str() {
        None if call.exit_code.is_some_and(|c| c != 0) => ToolStatus::Failed,
        None => ToolStatus::Ok,
        Some("permission.rejected") => ToolStatus::Declined,
        Some("aborted") => ToolStatus::Cancelled,
        Some(_) => ToolStatus::Failed,
    };
    if call.output.is_empty() {
        call.output = error["message"].as_str().unwrap_or_default().into();
    }
}

pub fn plan(input: &Value) -> Option<Vec<PlanStep>> {
    let steps = input["todos"].as_array()?.iter().map(|todo| PlanStep {
        text: todo["content"].as_str().unwrap_or_default().into(),
        state: match todo["status"].as_str() {
            Some("in_progress") => StepState::Active,
            Some("completed" | "cancelled") => StepState::Done,
            _ => StepState::Pending,
        },
    });
    Some(steps.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn titles_name_what_a_call_is_about() {
        let cwd = Path::new("/w");
        let title = |name, input| title(name, &input, cwd, &["a_".into(), "a_b_".into()]);
        assert_eq!(title("shell", json!({"command": "a\nb"})), "a b");
        assert_eq!(title("read", json!({"path": "/w/src/a.rs"})), "src/a.rs");
        assert_eq!(title("write", json!({"path": "/etc/x"})), "/etc/x");
        let patch = "*** Begin Patch\n*** Update File: /w/a\n@@\n*** Add File: b\n*** End Patch";
        assert_eq!(title("patch", json!({"patchText": patch})), "a, b");
        assert_eq!(title("other", Value::Null), "other");
        assert_eq!(title("a_c", Value::Null), "a: c");
        assert_eq!(title("a_b_c", Value::Null), "a_b: c");
    }
}
