//! Where each harness keeps its global configuration.

use hush_core::harness::HarnessKind;
use std::collections::BTreeMap;

/// Variables that move a harness's home.
pub const VARIABLES: [&str; 8] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "FREEHAND_HOME",
    "OPENCODE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "PI_CODING_AGENT_DIR",
    "DSH_HOME",
    "HOME",
];

/// The places on one machine, as absolute paths.
#[derive(Debug, Clone)]
pub struct Places {
    vars: BTreeMap<String, String>,
}

impl Places {
    /// `None` when the home folder is unknown.
    pub fn new(vars: BTreeMap<String, String>) -> Option<Self> {
        let vars: BTreeMap<_, _> = vars
            .into_iter()
            .filter(|(_, v)| v.starts_with('/'))
            .collect();
        vars.contains_key("HOME").then_some(Self { vars })
    }

    pub fn home(&self) -> &str {
        &self.vars["HOME"]
    }

    /// For people: `~` instead of the home folder.
    pub fn show(&self, path: &str) -> String {
        match path.strip_prefix(self.home()) {
            Some(rest) if rest.starts_with('/') => format!("~{rest}"),
            _ => path.into(),
        }
    }

    fn dir(&self, variable: &str, default: &str) -> String {
        match self.vars.get(variable) {
            Some(dir) => dir.trim_end_matches('/').into(),
            None => format!("{}/{default}", self.home()),
        }
    }

    pub fn harness(&self, kind: HarnessKind) -> String {
        match kind {
            HarnessKind::ClaudeCode => self.dir("CLAUDE_CONFIG_DIR", ".claude"),
            HarnessKind::Codex => self.dir("CODEX_HOME", ".codex"),
            HarnessKind::Antigravity => format!("{}/.gemini", self.home()),
            HarnessKind::Freehand => self.dir("FREEHAND_HOME", ".freehand"),
            HarnessKind::OpenCode => {
                let config = self.dir("XDG_CONFIG_HOME", ".config");
                match self.vars.get("OPENCODE_CONFIG_DIR") {
                    Some(dir) => dir.clone(),
                    None => format!("{config}/opencode"),
                }
            }
            HarnessKind::Pi => self.dir("PI_CODING_AGENT_DIR", ".pi/agent"),
            HarnessKind::DeepSeek => self.dir("DSH_HOME", ".dsh"),
        }
    }

    /// Files that may hold MCP servers, best first.
    pub fn servers(&self, kind: HarnessKind) -> Vec<String> {
        let dir = self.harness(kind);
        match kind {
            // Inside the folder only when it was moved.
            HarnessKind::ClaudeCode if self.vars.contains_key("CLAUDE_CONFIG_DIR") => {
                vec![format!("{dir}/.claude.json")]
            }
            HarnessKind::ClaudeCode => vec![format!("{}/.claude.json", self.home())],
            HarnessKind::Codex => vec![format!("{dir}/config.toml")],
            HarnessKind::Antigravity => vec![format!("{dir}/config/mcp_config.json")],
            HarnessKind::Freehand => vec![format!("{dir}/config.json")],
            HarnessKind::OpenCode => {
                vec![
                    format!("{dir}/opencode.jsonc"),
                    format!("{dir}/opencode.json"),
                ]
            }
            HarnessKind::Pi => vec![format!("{dir}/mcp.json")],
            HarnessKind::DeepSeek => vec![format!("{dir}/cordis.patch.yml")],
        }
    }

    /// Files read as global instructions, best first. The last is the one to create.
    pub fn instructions(&self, kind: HarnessKind) -> Vec<String> {
        let dir = self.harness(kind);
        match kind {
            HarnessKind::ClaudeCode => vec![format!("{dir}/CLAUDE.md")],
            HarnessKind::Codex | HarnessKind::Pi => {
                vec![
                    format!("{dir}/AGENTS.override.md"),
                    format!("{dir}/AGENTS.md"),
                ]
            }
            _ => vec![format!("{dir}/AGENTS.md")],
        }
    }

    pub fn skills(&self) -> String {
        format!("{}/.agents/skills", self.home())
    }

    /// Where a harness that does not read [`Self::skills`] needs links to it.
    pub fn skill_links(&self, kind: HarnessKind) -> Option<String> {
        matches!(kind, HarnessKind::ClaudeCode | HarnessKind::Freehand)
            .then(|| format!("{}/skills", self.harness(kind)))
    }

    /// hush's own records on that machine.
    pub fn state(&self) -> String {
        format!("{}/.local/state/hush", self.home())
    }
}
