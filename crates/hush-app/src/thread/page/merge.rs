use similar::{DiffTag, TextDiff};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Clash;

#[derive(PartialEq, Eq)]
struct Edit<'a> {
    range: Range<usize>,
    text: &'a str,
}

pub(super) fn merge(base: &str, mine: &str, theirs: &str) -> Result<String, Clash> {
    if mine == theirs || base == theirs {
        return Ok(mine.into());
    }
    if base == mine {
        return Ok(theirs.into());
    }
    let mut edits = Vec::new();
    for text in [mine, theirs] {
        changes(base, text, &mut edits);
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    edits.dedup();
    let mut merged = String::new();
    let mut at = 0;
    let mut insertion = None;
    for Edit { range, text } in edits {
        if range.start < at || (range.is_empty() && insertion == Some(range.start)) {
            return Err(Clash);
        }
        insertion = range.is_empty().then_some(range.start);
        merged.push_str(&base[at..range.start]);
        merged.push_str(text);
        at = range.end;
    }
    merged.push_str(&base[at..]);
    Ok(merged)
}

fn changes<'a>(base: &str, text: &'a str, edits: &mut Vec<Edit<'a>>) {
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut config = TextDiff::configure();
    config.timeout(Duration::from_millis(100));
    let lines = config.diff_lines(base, text);
    runs(&lines, |old, new| {
        if old.is_empty() || new.is_empty() || Instant::now() >= deadline {
            edits.push(Edit {
                range: old,
                text: &text[new],
            });
            return;
        }
        let chars = config
            .timeout(deadline.saturating_duration_since(Instant::now()))
            .diff_chars(&base[old.clone()], &text[new.clone()]);
        runs(&chars, |before, after| {
            edits.push(Edit {
                range: old.start + before.start..old.start + before.end,
                text: &text[new.start + after.start..new.start + after.end],
            });
        });
    });
}

// The diff counts tokens. The editor and the two independent diffs share byte offsets.
fn runs(diff: &TextDiff<'_, '_, '_, str>, mut change: impl FnMut(Range<usize>, Range<usize>)) {
    let (mut old, mut new) = (0, 0);
    for op in diff.ops() {
        let len = |parts: &[&str]| parts.iter().map(|s| s.len()).sum::<usize>();
        let end = old + len(&diff.old_slices()[op.old_range()]);
        let next = new + len(&diff.new_slices()[op.new_range()]);
        if op.tag() != DiffTag::Equal {
            change(old..end, new..next);
        }
        (old, new) = (end, next);
    }
}
