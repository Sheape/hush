//! How Antigravity's tools are named and shown.

use crate::{approval, prompt::one_line};
use hush_core::transcript::ToolClass;
use serde_json::Value;
use std::path::{Path, PathBuf};

const TITLE: usize = 200;

/// Both the current names and the older ones `init` still lists.
pub fn is_edit(name: &str) -> bool {
    matches!(
        name,
        "write_file"
            | "edit_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "sed_file"
            | "notebook_edit"
    )
}

pub fn is_read(name: &str) -> bool {
    matches!(
        name,
        "read_file" | "view_file" | "list_dir" | "find_by_name" | "grep_search"
    )
}

/// The file or folder a tool works on.
pub fn target(args: &Value) -> Option<&str> {
    let is_path = |key: &str| {
        ["Path", "Directory", "File"]
            .iter()
            .any(|end| key.ends_with(end))
    };
    let mut args = args.as_object()?.iter();
    args.find_map(|(key, value)| value.as_str().filter(|_| is_path(key)))
}

/// What is needed to name a call the way the user knows it.
#[derive(Debug, Clone, Default)]
pub struct Names {
    pub cwd: PathBuf,
    /// MCP servers hush attached.
    pub servers: Vec<String>,
}

impl Names {
    /// The server and tool of an MCP call, which comes in two shapes.
    pub fn mcp(&self, name: &str, args: &Value) -> Option<(String, String)> {
        let arg = |key: &str| args[key].as_str().unwrap_or_default().to_string();
        match name {
            "call_mcp_tool" => return Some((arg("ServerName"), arg("ToolName"))),
            "list_resources" | "read_resource" => return Some((arg("ServerName"), name.into())),
            _ => {}
        }
        let rest = name.strip_prefix("mcp_")?;
        // Server names may contain underscores as well, so try the known ones first.
        let known = self
            .servers
            .iter()
            .filter_map(|s| {
                Some((
                    s.as_str(),
                    rest.strip_prefix(s.as_str())?.strip_prefix('_')?,
                ))
            })
            .max_by_key(|(server, _)| server.len());
        let (server, tool) = known.or_else(|| rest.split_once('_'))?;
        Some((server.into(), tool.into()))
    }

    pub fn describe(&self, name: &str, args: &Value) -> (ToolClass, String) {
        let field = |key: &str| args[key].as_str().filter(|s| !s.is_empty());
        let (class, title) = if let Some((server, tool)) = self.mcp(name, args) {
            (ToolClass::Mcp, Some(format!("{server}: {tool}")))
        } else if is_edit(name) {
            (ToolClass::Edit, target(args).map(|p| self.relative(p)))
        } else {
            match name {
                "read_file" | "view_file" | "list_dir" => {
                    (ToolClass::Read, target(args).map(|p| self.relative(p)))
                }
                "find_by_name" | "grep_search" => {
                    let query = ["Query", "Pattern"].iter().find_map(|k| field(k));
                    (ToolClass::Search, query.map(Into::into))
                }
                "run_command" => (ToolClass::Command, field("CommandLine").map(Into::into)),
                "search_web" => (ToolClass::Web, field("query").map(Into::into)),
                "invoke_subagent" => (ToolClass::Agent, field("Role").map(Into::into)),
                _ => match ["Url", "url"].iter().find_map(|k| field(k)) {
                    Some(url) => (ToolClass::Web, Some(url.into())),
                    None => {
                        let first = ["toolSummary", "Prompt", "Message", "Action"];
                        let detail = first.iter().find_map(|k| field(k));
                        (ToolClass::Other, detail.map(|d| format!("{name}: {d}")))
                    }
                },
            }
        };
        let title = title.map(|t| one_line(&t, TITLE));
        (class, title.unwrap_or_else(|| name.to_string()))
    }

    pub fn relative(&self, path: &str) -> String {
        match Path::new(path).strip_prefix(&self.cwd) {
            Ok(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
            _ => path.to_string(),
        }
    }

    /// What an edit would do to its file, as a unified diff. The stream names only the
    /// file, so this comes from the hook's arguments and must run before the edit.
    pub fn preview(&self, name: &str, args: &Value) -> Option<String> {
        let text = |key: &str| args[key].as_str();
        approval::diff_of(approval::read_file, &self.cwd, target(args)?, |old| {
            Some(match name {
                "write_file" if args["Append"] == true => {
                    format!("{}{}", old.unwrap_or_default(), text("Content")?)
                }
                "write_file" => text("Content")?.to_string(),
                "edit_file" => {
                    let (from, old) = (text("Target")?, old?);
                    if from.is_empty() || !old.contains(from) {
                        return None;
                    }
                    old.replacen(from, text("Replacement")?, 1)
                }
                _ => return None,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn titles() {
        let names = Names {
            cwd: "/repo".into(),
            servers: vec!["my_server".into()],
        };
        let title = |name: &str, args: Value| names.describe(name, &args).1;
        assert_eq!(
            title("edit_file", json!({"Path": "/repo/a/b.rs"})),
            "a/b.rs"
        );
        assert_eq!(
            title("read_file", json!({"Path": "/etc/hosts"})),
            "/etc/hosts"
        );
        assert_eq!(title("run_command", json!({"CommandLine": "a\n b"})), "a b");
        assert_eq!(
            title("mcp_my_server_get_it", json!({})),
            "my_server: get_it"
        );
        assert_eq!(title("mcp_other_get_it", json!({})), "other: get_it");
        assert_eq!(title("brand_new", Value::Null), "brand_new");
        assert_eq!(
            title("read_url", json!({"Url": "https://a.b"})),
            "https://a.b"
        );
    }
}
