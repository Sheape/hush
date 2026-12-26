//! How Claude Code's tools are shown.

use crate::prompt::one_line;
use hush_core::transcript::{ToolCall, ToolClass, ToolStatus};
use serde_json::Value;
use std::{fmt::Write, path::Path};

const TITLE: usize = 200;

/// A call that has started. While its input is still being written, `input` is null.
pub fn start(id: &str, name: &str, input: &Value, cwd: &Path) -> ToolCall {
    let (class, title) = describe(name, input, cwd);
    ToolCall {
        call_id: id.into(),
        name: name.into(),
        class,
        title,
        input: input.clone(),
        output: String::new(),
        diff: None,
        status: ToolStatus::Running,
        exit_code: None,
    }
}

pub fn describe(name: &str, input: &Value, cwd: &Path) -> (ToolClass, String) {
    let field = |key: &str| input[key].as_str().filter(|s| !s.is_empty());
    let path = |key: &str| field(key).map(|p| relative(p, cwd));
    let (class, title) = match name {
        "Bash" => (ToolClass::Command, field("command").map(Into::into)),
        "Read" => (ToolClass::Read, path("file_path")),
        "Edit" | "MultiEdit" | "Write" => (ToolClass::Edit, path("file_path")),
        "NotebookEdit" => (ToolClass::Edit, path("notebook_path")),
        "Grep" | "Glob" => {
            let title = field("pattern").map(|p| match path("path") {
                Some(path) => format!("{p} in {path}"),
                None => p.to_string(),
            });
            (ToolClass::Search, title)
        }
        "WebFetch" => (ToolClass::Web, field("url").map(Into::into)),
        "WebSearch" => (ToolClass::Web, field("query").map(Into::into)),
        "Agent" | "Task" => (ToolClass::Agent, field("description").map(Into::into)),
        "AskUserQuestion" => {
            let question = input["questions"][0]["question"].as_str();
            (ToolClass::Other, question.map(Into::into))
        }
        "ExitPlanMode" => (ToolClass::Other, Some("Leave plan mode".into())),
        _ => match name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
            Some((server, tool)) => (ToolClass::Mcp, Some(format!("{server}: {tool}"))),
            None => {
                let first = ["description", "query", "command", "skill", "message"];
                let detail = first.iter().find_map(|key| field(key));
                (ToolClass::Other, detail.map(|d| format!("{name}: {d}")))
            }
        },
    };
    let title = title.map(|t| one_line(&t, TITLE));
    (class, title.unwrap_or_else(|| name.to_string()))
}

fn relative(path: &str, cwd: &Path) -> String {
    match Path::new(path).strip_prefix(cwd) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => path.to_string(),
    }
}

/// Fill in what a `tool_result` block reports. `result` is the frame's structured
/// `tool_use_result` and `meta` its entry in `tool_result_meta`.
pub fn finish(call: &mut ToolCall, block: &Value, result: &Value, meta: &Value) {
    let failed = block["is_error"] == true;
    let refused = meta["permission_decision"]["decision"] == "reject"
        || matches!(
            meta["non_execution_kind"].as_str(),
            Some("permission-rule" | "user-rejected")
        );
    call.status = if !failed {
        ToolStatus::Ok
    } else if meta["call_ended"] == "stopped_before_run" || result["interrupted"] == true {
        ToolStatus::Cancelled
    } else if refused {
        ToolStatus::Declined
    } else {
        ToolStatus::Failed
    };
    let text = plain(&block["content"]);
    call.output = match call.class {
        // Around a subagent's report the harness puts notes meant for the model.
        ToolClass::Agent if !failed => plain(&result["content"]),
        _ => text
            .strip_prefix("<tool_use_error>")
            .and_then(|t| t.strip_suffix("</tool_use_error>"))
            .unwrap_or(&text)
            .to_string(),
    };
    if call.class == ToolClass::Command {
        call.exit_code = match call.status {
            ToolStatus::Ok if result["backgroundTaskId"].is_null() => Some(0),
            ToolStatus::Failed => text
                .strip_prefix("Exit code ")
                .and_then(|t| t.lines().next()?.trim().parse().ok()),
            _ => None,
        };
    }
    if call.class == ToolClass::Edit && call.status == ToolStatus::Ok {
        call.diff = diff(&call.title, result);
    }
}

/// The text of a `content` value: a string, or a list of blocks.
pub fn plain(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_string();
    }
    let blocks = content.as_array().into_iter().flatten();
    let parts: Vec<_> = blocks
        .filter_map(|b| match b["type"].as_str()? {
            "text" => b["text"].as_str().map(Into::into),
            "image" => Some("[image]".to_string()),
            "tool_reference" => b["tool_name"].as_str().map(Into::into),
            _ => None,
        })
        .collect();
    parts.join("\n")
}

fn diff(path: &str, result: &Value) -> Option<String> {
    let new = result["type"] == "create";
    let old_path = if new {
        "/dev/null".into()
    } else {
        format!("a/{path}")
    };
    let mut out = format!("--- {old_path}\n+++ b/{path}\n");
    if new {
        let lines: Vec<_> = result["content"].as_str()?.lines().collect();
        let _ = writeln!(out, "@@ -0,0 +1,{} @@", lines.len());
        lines.iter().for_each(|line| {
            let _ = writeln!(out, "+{line}");
        });
        return Some(out);
    }
    let hunks = result["structuredPatch"]
        .as_array()
        .filter(|h| !h.is_empty())?;
    for hunk in hunks {
        let n = |key: &str| hunk[key].as_u64().unwrap_or(0);
        let (old, new) = (n("oldStart"), n("newStart"));
        let _ = writeln!(
            out,
            "@@ -{old},{} +{new},{} @@",
            n("oldLines"),
            n("newLines")
        );
        for line in hunk["lines"].as_array().into_iter().flatten() {
            let _ = writeln!(out, "{}", line.as_str().unwrap_or_default());
        }
    }
    Some(out)
}
