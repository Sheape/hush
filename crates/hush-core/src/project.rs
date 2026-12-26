//! Projects (a repository) and threads (a conversation about it).

use crate::{ids::*, orchestration::Orchestration, time::Timestamp};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceKind {
    Conversation,
    Experiment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// Absolute path on the daemon's machine.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceKind>,
    /// Whether worktrees can be made of it. Looked at again whenever a turn starts or ends.
    #[serde(default)]
    pub is_git: bool,
    /// The user said this repository may run its own hooks, skills and MCP servers.
    /// Headless harnesses skip their own trust prompt, so hush asks instead and
    /// starts nothing in a project without it.
    #[serde(default)]
    pub trusted: bool,
    pub created_at: Timestamp,
    #[serde(default)]
    pub archived: bool,
}

impl Project {
    pub fn new_workspace(
        id: ProjectId,
        path: String,
        kind: WorkspaceKind,
        name: &str,
    ) -> Result<Self, &'static str> {
        if name.trim().is_empty()
            || name.chars().any(char::is_control)
            || name.chars().count() > 200
        {
            return Err("Use a name of 1 to 200 characters on one line.");
        }
        Ok(Self {
            id,
            name: name.trim().into(),
            path,
            workspace: Some(kind),
            is_git: false,
            trusted: true,
            created_at: Timestamp::now(),
            archived: false,
        })
    }

    pub fn set_workspace(&mut self, kind: Option<WorkspaceKind>) -> Result<(), &'static str> {
        use WorkspaceKind::{Conversation, Experiment};
        match (self.workspace, kind) {
            (Some(Conversation), Some(Experiment)) | (Some(_), None) => self.workspace = kind,
            (None, _) => return Err("This is already a project."),
            _ => return Err("You can only turn a conversation into an experiment."),
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub id: ThreadId,
    pub project: ProjectId,
    pub title: String,
    pub orchestration: Orchestration,
    /// The agent the user is talking to. Lanes and teams have several
    /// top-level agents; this is the first.
    pub lead: AgentId,
    /// Where a pipeline or review loop has got to.
    #[serde(default)]
    pub run: Option<ModeRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<Box<crate::watch::Watch>>,
    /// Issues and pull requests this is about. The user edits them freely.
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub page_shared: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default)]
    pub archived: bool,
}

/// Progress of a mode that moves through steps by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeRun {
    /// What the user asked for, repeated to every step.
    pub request: String,
    /// Pipeline: index of the current stage.
    pub stage: u16,
    /// Review loop: current round, from 1.
    pub round: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub url: String,
    /// The user's own wording. Without it the UI shows [`Link::label`].
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Issue,
    PullRequest,
    Other,
}

impl Link {
    /// Accepts http(s) only, so that opening a link can never run anything. Agents add
    /// links too, so what no real one needs is refused or cut.
    pub fn new(url: &str, title: Option<String>) -> Option<Self> {
        let url = url.trim();
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))?;
        let host = rest.split(['/', '?', '#']).next()?;
        if host.is_empty()
            || url.len() > 2048
            || url.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        let title = title
            .map(|t| t.trim().chars().take(200).collect::<String>())
            .filter(|t| !t.is_empty());
        Some(Self {
            url: url.into(),
            title,
        })
    }

    fn segments(&self) -> Vec<&str> {
        let rest = self
            .url
            .split_once("://")
            .map_or(self.url.as_str(), |(_, r)| r);
        let path = rest.split(['?', '#']).next().unwrap_or(rest);
        path.split('/')
            .skip(1)
            .filter(|s| !s.is_empty() && *s != "-")
            .collect()
    }

    pub fn kind(&self) -> LinkKind {
        self.reference().map_or(LinkKind::Other, |(kind, _)| kind)
    }

    /// The kind and the number or key after `/pull/`, `/issues/` and their like. More
    /// may follow, such as `/files` or Linear's title.
    fn reference(&self) -> Option<(LinkKind, &str)> {
        self.segments().windows(2).find_map(|pair| match pair[0] {
            "pull" | "merge_requests" | "pull-requests" | "pulls" => {
                Some((LinkKind::PullRequest, pair[1]))
            }
            "issues" | "issue" => Some((LinkKind::Issue, pair[1])),
            _ => None,
        })
    }

    /// The title, else `owner/repo#12`, else the address without its scheme.
    pub fn label(&self) -> String {
        if let Some(title) = &self.title {
            return title.clone();
        }
        if let Some((_, key)) = self.reference() {
            let number = key.bytes().all(|b| b.is_ascii_digit());
            return match self.segments()[..] {
                [owner, repo, ..] if number => format!("{owner}/{repo}#{key}"),
                _ => key.to_string(),
            };
        }
        self.url
            .split_once("://")
            .map_or(self.url.clone(), |(_, rest)| rest.to_string())
    }
}
