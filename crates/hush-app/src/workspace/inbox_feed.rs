use crate::{fleet::FleetExt as _, prefs};
use gpui_kit::{App, Global};
use hush_core::{
    agent::AgentStatus,
    fleet::JobState,
    ids::{AgentId, RequestId, ThreadId},
    project::WorkspaceKind,
    request::RequestBody,
    time::Timestamp,
    watch::Outcome,
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxKind {
    Request(RequestId),
    Change,
    Report,
    Blocked,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxItem {
    pub thread: ThreadId,
    pub agent: AgentId,
    pub at: Timestamp,
    pub kind: InboxKind,
    pub title: String,
    pub detail: String,
    pub unread: bool,
}

const READ_THROUGH: &str = "inbox_read_through";

pub(crate) struct ReadThrough(BTreeMap<ThreadId, Timestamp>);
impl Global for ReadThrough {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(ReadThrough(prefs::get(READ_THROUGH, cx)));
}

enum Detail<'a> {
    Request(&'a RequestBody),
    Text(&'a str),
}

fn visit(
    cx: &App,
    mut see: impl FnMut(ThreadId, AgentId, Timestamp, InboxKind, &str, Detail<'_>, bool),
) {
    let fleet = cx.fleet();
    for request in fleet.requests() {
        let Some(thread) = fleet.thread(request.thread) else {
            continue;
        };
        see(
            thread.id,
            request.agent,
            request.at,
            InboxKind::Request(request.id),
            &thread.title,
            Detail::Request(&request.body),
            true,
        );
    }
    let read = &cx.global::<ReadThrough>().0;
    let mut post = |thread, agent, at, kind, title: &str, detail: &str| {
        let unread = read.get(&thread).is_none_or(|last| at > *last);
        see(thread, agent, at, kind, title, Detail::Text(detail), unread);
    };
    let experiments: BTreeSet<_> = fleet
        .projects()
        .filter(|p| !p.archived && p.workspace == Some(WorkspaceKind::Experiment))
        .map(|p| p.id)
        .collect();
    for thread in fleet.threads().filter(|t| !t.archived) {
        if let Some(watch) = &thread.watch {
            for entry in &watch.history {
                let kind = match entry.outcome {
                    Outcome::Quiet => continue,
                    Outcome::Changed => InboxKind::Change,
                    Outcome::Report => InboxKind::Report,
                    Outcome::Blocked => InboxKind::Blocked,
                };
                post(
                    thread.id,
                    thread.lead,
                    entry.at,
                    kind,
                    &watch.spec.name,
                    &entry.summary,
                );
            }
        } else if experiments.contains(&thread.project)
            && let Some(lead) = fleet.agent(thread.lead)
        {
            let (kind, detail) = match lead.status {
                AgentStatus::Done => (InboxKind::Completed, "Experiment finished"),
                AgentStatus::Failed | AgentStatus::Interrupted => {
                    (InboxKind::Failed, "Experiment needs attention")
                }
                _ => continue,
            };
            post(
                thread.id,
                thread.lead,
                lead.updated_at,
                kind,
                &thread.title,
                detail,
            );
        }
    }
    for job in fleet.jobs() {
        let (Some(at), Some(agent)) = (job.ended_at, job.agent.and_then(|id| fleet.agent(id)))
        else {
            continue;
        };
        let Some(thread) = fleet
            .thread(agent.thread)
            .filter(|t| !t.archived && t.watch.is_none())
        else {
            continue;
        };
        let (kind, detail) = match job.state {
            JobState::Exited { code: 0 } => (InboxKind::Completed, "Remote job finished"),
            JobState::Exited { .. } | JobState::Failed { .. } => {
                (InboxKind::Failed, "Remote job failed")
            }
            _ => continue,
        };
        post(thread.id, agent.id, at, kind, &thread.title, detail);
    }
}

pub fn inbox_items(cx: &App) -> Vec<InboxItem> {
    let mut items = Vec::new();
    visit(cx, |thread, agent, at, kind, title, detail, unread| {
        items.push(InboxItem {
            thread,
            agent,
            at,
            kind,
            unread,
            title: title.into(),
            detail: match detail {
                Detail::Text(text) => text.into(),
                Detail::Request(RequestBody::Approval { title, .. }) => {
                    format!("Wants your OK: {title}")
                }
                Detail::Request(RequestBody::Question { questions }) => questions
                    .first()
                    .map(|q| q.text.clone())
                    .unwrap_or_else(|| "An agent has a question".into()),
            },
        });
    });
    items.sort_by_key(|item| Reverse(item.at));
    items
}

pub fn inbox_count(cx: &App) -> usize {
    let mut count = 0;
    visit(cx, |_, _, _, _, _, _, unread| count += usize::from(unread));
    count
}

pub fn mark_read(cx: &mut App) {
    let current = &cx.global::<ReadThrough>().0;
    let mut read = current.clone();
    visit(cx, |thread, _, at, kind, _, _, unread| {
        if unread && !matches!(kind, InboxKind::Request(_)) {
            let latest = read.entry(thread).or_default();
            *latest = at.max(*latest);
        }
    });
    if read != *current {
        prefs::set(READ_THROUGH, &read, cx);
        cx.set_global(ReadThrough(read));
    }
}
