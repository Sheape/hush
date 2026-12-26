//! One change of a plan, in words and as a row.

use crate::{
    theme::ActiveHush as _,
    ui::{CodeBlock, DiffView, HarnessGlyph},
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, h_flex},
    prelude::*,
    *,
};
use hush_core::harness::HarnessKind;
use hush_protocol::sync::{Action, Change, Conflict, Subject};

pub fn verb(action: Action) -> &'static str {
    match action {
        Action::Install => "Install",
        Action::Update => "Update",
        Action::Create => "Add",
        Action::Change => "Change",
        Action::Remove => "Remove",
    }
}

pub fn color(action: Action, cx: &App) -> Hsla {
    match action {
        Action::Install | Action::Create => cx.hush().added,
        Action::Update | Action::Change => cx.hush().done,
        Action::Remove => cx.hush().removed,
    }
}

/// The word for a change on a coloured ground, `Choose` as long as it waits for that.
pub fn badge(change: &Change, included: bool, cx: &App) -> Div {
    let (word, color) = match included {
        true => (verb(change.action), color(change.action, cx)),
        false => ("Choose", cx.hush().waiting),
    };
    pill(word, color)
}

pub fn pill(word: impl Into<SharedString>, color: Hsla) -> Div {
    h_flex()
        .flex_none()
        .h(px(20.))
        .px(px(6.))
        .rounded(px(5.))
        .bg(color.opacity(0.14))
        .text_xs()
        .text_color(color)
        .child(word.into())
}

pub fn icon(subject: Subject, harness: Option<HarnessKind>, cx: &App) -> AnyElement {
    let quiet = cx.theme().muted_foreground;
    let icon = match (subject, harness) {
        (Subject::Harness, Some(kind)) => {
            let glyph = HarnessGlyph::new(kind).size(px(14.)).color(quiet);
            return glyph.into_any_element();
        }
        (Subject::Harness, None) => IconName::Terminal,
        (Subject::Skill, _) => IconName::GraduationCap,
        (Subject::McpServer, _) => IconName::Plug,
        (Subject::Tool, _) => IconName::Wrench,
        (Subject::Instructions, _) => IconName::BookOpen,
    };
    Icon::new(icon)
        .size(px(14.))
        .text_color(quiet)
        .into_any_element()
}

/// The versions before and after, of a change that installs something.
pub fn versions(change: &Change) -> (Option<&str>, Option<&str>) {
    if !runs(change.action) {
        return (None, None);
    }
    let side = |mark| {
        let mut lines = change.diff.as_deref().unwrap_or_default().lines();
        lines.find_map(|line| line.strip_prefix(mark))
    };
    // Without a version in the manifest, being there is all that counts.
    (side("- "), side("+ ").filter(|after| *after != "installed"))
}

/// Whether hush runs the target as a command, rather than writing to it.
pub fn runs(action: Action) -> bool {
    matches!(action, Action::Install | Action::Update)
}

/// What the user has to know to choose, and the words for taking the change.
pub fn choice(conflict: Conflict, action: Action, machine: &str) -> (String, &'static str) {
    let removes = action == Action::Remove;
    let why = match conflict {
        Conflict::Edited if removes => {
            format!("The manifest no longer has it, but someone edited it on {machine}.")
        }
        Conflict::Edited => format!("Someone edited it on {machine} since hush wrote it."),
        Conflict::Removed => format!("Someone removed it from {machine} since hush wrote it."),
        Conflict::Existing if removes => {
            format!("The manifest no longer has it, but it was on {machine} before hush.")
        }
        Conflict::Existing => format!("{machine} has its own, which hush did not write."),
    };
    let take = match conflict {
        _ if removes => "Remove it",
        Conflict::Removed => "Put it back",
        Conflict::Edited | Conflict::Existing => "Use the manifest's",
    };
    (why, take)
}

/// The command to be run, or before and after.
pub fn detail(id: SharedString, change: &Change) -> AnyElement {
    match &change.diff {
        Some(diff) if !runs(change.action) => {
            DiffView::new(id, unified(&change.target, diff)).into_any_element()
        }
        _ => CodeBlock::new(id, change.target.clone()).into_any_element(),
    }
}

/// The sync's diff marks each line with two characters and has no headers.
fn unified(target: &str, diff: &str) -> String {
    let count = |without: &str| diff.lines().filter(|l| !l.starts_with(without)).count();
    let (before, after) = (count("+ "), count("- "));
    let start = |lines| usize::from(lines > 0);
    let mut out = format!(
        "--- a/{target}\n+++ b/{target}\n@@ -{},{before} +{},{after} @@\n",
        start(before),
        start(after)
    );
    for line in diff.lines() {
        let mark = line.get(..1).unwrap_or(" ");
        out.extend([mark, line.get(2..).unwrap_or_default(), "\n"]);
    }
    out
}
