//! What changed between two texts, word by word.

use crate::theme::ActiveHush as _;
use gpui_kit::*;
use similar::{ChangeTag, TextDiff};
use std::time::Duration;

/// A longer comparison ends with a rougher answer.
const PATIENCE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Same,
    Removed,
    Added,
}

pub type Words = Vec<(Kind, String)>;

pub fn compare(old: &str, new: &str) -> Words {
    let diff = TextDiff::configure().timeout(PATIENCE).diff_words(old, new);
    if diff.ratio() < 0.35 && !old.is_empty() && !new.is_empty() {
        return vec![
            (Kind::Removed, old.trim_end_matches('\n').to_string()),
            (Kind::Same, "\n".into()),
            (Kind::Added, new.to_string()),
        ];
    }
    let mut words = Words::new();
    for change in diff.iter_all_changes() {
        let kind = match change.tag() {
            ChangeTag::Equal => Kind::Same,
            ChangeTag::Delete => Kind::Removed,
            ChangeTag::Insert => Kind::Added,
        };
        match words.last_mut() {
            Some((last, text)) if *last == kind => text.push_str(change.value()),
            _ => words.push((kind, change.value().to_string())),
        }
    }
    join(words)
}

/// Words that were replaced one after the other read better as one replacement.
fn join(words: Words) -> Words {
    let mut joined = Words::new();
    let (mut old, mut new, mut gap) = (String::new(), String::new(), String::new());
    for (kind, text) in words.into_iter().chain([(Kind::Same, String::new())]) {
        let replaces = !old.is_empty() && !new.is_empty();
        if kind == Kind::Same && replaces && !text.is_empty() && text.trim_matches(' ').is_empty() {
            gap = text;
            continue;
        }
        if kind == Kind::Same || (!gap.is_empty() && !replaces) {
            let parts = [(Kind::Removed, &mut old), (Kind::Added, &mut new)];
            for (kind, part) in parts {
                joined.push((kind, std::mem::take(part)));
            }
            joined.push((Kind::Same, std::mem::take(&mut gap)));
        }
        let gap = std::mem::take(&mut gap);
        match kind {
            Kind::Same => joined.push((kind, text)),
            Kind::Removed => {
                old.extend([gap.as_str(), &text]);
                new.push_str(&gap);
            }
            Kind::Added => {
                old.push_str(&gap);
                new.extend([gap.as_str(), &text]);
            }
        }
    }
    joined.retain(|(_, text)| !text.is_empty());
    joined
}

/// Every place where two pages differ, with a line around it.
pub fn places(old: &str, new: &str) -> Vec<Words> {
    let diff = TextDiff::configure().timeout(PATIENCE).diff_lines(old, new);
    let (before, after) = (diff.old_slices(), diff.new_slices());
    diff.grouped_ops(1)
        .iter()
        .filter_map(|ops| {
            let (first, last) = (ops.first()?, ops.last()?);
            let old = before[first.old_range().start..last.old_range().end].concat();
            let new = after[first.new_range().start..last.new_range().end].concat();
            let mut words = compare(old.trim_end(), new.trim_end());
            if let Some((Kind::Same, text)) = words.first_mut() {
                *text = text.trim_start_matches('\n').to_string();
            }
            Some(words)
        })
        .collect()
}

pub fn draw(words: &Words, cx: &App) -> StyledText {
    let (added, removed) = (cx.hush().added, cx.hush().removed);
    let mut text = String::new();
    let mut styles = Vec::new();
    for (kind, part) in words {
        let start = text.len();
        text.push_str(part);
        let range = start..text.len();
        match kind {
            Kind::Same => {}
            Kind::Added => styles.push((
                range,
                HighlightStyle {
                    color: Some(added),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(added),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            )),
            Kind::Removed => styles.push((
                range,
                HighlightStyle {
                    color: Some(removed),
                    strikethrough: Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(removed),
                    }),
                    ..Default::default()
                },
            )),
        }
    }
    StyledText::new(text).with_highlights(styles)
}
