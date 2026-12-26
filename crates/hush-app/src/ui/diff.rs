use super::CodeBlock;
use gpui_kit::{
    component::{
        ActiveTheme as _,
        diff::{Diff, DiffFile, DiffState},
    },
    prelude::*,
    *,
};
use std::iter::Peekable;

/// What the kit draws, in the size of the text around it: a file's name, and the
/// line above each hunk. Lines are 1.6 times their font.
const HEADER: f32 = 2.;
const HUNK: f32 = 1.5;

/// A unified diff of one or more files, with a header per file. As tall as its
/// lines up to a limit, then it scrolls. A diff it cannot parse is shown as text.
#[derive(IntoElement)]
pub struct DiffView {
    id: ElementId,
    patch: SharedString,
    max_height: Pixels,
}

impl DiffView {
    pub fn new(id: impl Into<ElementId>, patch: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            patch: patch.into(),
            max_height: px(360.),
        }
    }
    pub fn max_height(mut self, height: impl Into<Pixels>) -> Self {
        self.max_height = height.into();
        self
    }
}

/// A longer name may not fit in the line above a file, which cuts it off.
const NAME: usize = 60;

/// Whether all of a text is a unified diff, and drawing it as one shows all of it. What draws
/// a diff skips everything else without a word, which must not happen to something the user is
/// asked to allow.
pub fn is_only_diff(text: &str) -> bool {
    let mut lines = text.lines().peekable();
    let mut files = 0;
    while let Some(line) = lines.next() {
        let from = line.strip_prefix("--- ");
        let to = lines.next().and_then(|line| line.strip_prefix("+++ "));
        if !from.zip(to).is_some_and(|(from, to)| names(from, to)) {
            return false;
        }
        let mut hunks = 0;
        while let Some(size) = lines.peek().and_then(|line| hunk(line)) {
            lines.next();
            if !skip_hunk(&mut lines, size) {
                return false;
            }
            hunks += 1;
        }
        if hunks == 0 {
            return false;
        }
        files += 1;
    }
    files > 0
}

/// Whether both names of a file are shown as they are: what follows a tab is dropped, and
/// quotes and escapes are resolved.
fn names(from: &str, to: &str) -> bool {
    let plain = |name: &str| !name.trim().is_empty() && !name.contains(['\t', '"', '\\']);
    let shown = if from.strip_prefix("a/") == to.strip_prefix("b/") {
        to.chars().count()
    } else {
        from.chars().count() + to.chars().count()
    };
    plain(from) && plain(to) && shown <= NAME
}

/// The two lengths in `@@ -1,2 +3,4 @@`.
fn hunk(line: &str) -> Option<(usize, usize)> {
    let ranges = line.strip_prefix("@@ -")?.strip_suffix(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let length = |range: &str| {
        let (start, length) = range.split_once(',').unwrap_or((range, "1"));
        start.parse::<usize>().ok()?;
        length.parse().ok()
    };
    Some((length(old)?, length(new)?))
}

/// Takes the lines a hunk has to have of the old and the new file. False if others are there.
fn skip_hunk<'a>(
    lines: &mut Peekable<impl Iterator<Item = &'a str>>,
    (mut old, mut new): (usize, usize),
) -> bool {
    let no_newline = |line: &&str| *line == r"\ No newline at end of file";
    while (old, new) != (0, 0) {
        match lines.next().and_then(|line| line.bytes().next()) {
            Some(b' ') if old > 0 && new > 0 => (old, new) = (old - 1, new - 1),
            Some(b'-') if old > 0 => old -= 1,
            Some(b'+') if new > 0 => new -= 1,
            _ => return false,
        }
        lines.next_if(no_newline);
    }
    true
}

/// How many lines a diff adds and removes.
pub fn changed_lines(diff: &str) -> (usize, usize) {
    let (mut added, mut removed) = (0, 0);
    // What the hunk still has of the old and the new file. In there, `--- x` is a line.
    let (mut old, mut new) = (0usize, 0usize);
    let mut lines = diff.lines().peekable();
    while let Some(line) = lines.next() {
        if (old, new) == (0, 0) {
            // Some harnesses leave out the lengths.
            let ranges = line.find(" @@").and_then(|end| hunk(&line[..end + 3]));
            if let Some(lengths) = ranges {
                (old, new) = lengths;
                continue;
            }
            if line.starts_with("--- ") && lines.next_if(|l| l.starts_with("+++ ")).is_some() {
                continue;
            }
        }
        match line.bytes().next() {
            Some(b'+') => (added, new) = (added + 1, new.saturating_sub(1)),
            Some(b'-') => (removed, old) = (removed + 1, old.saturating_sub(1)),
            Some(b'\\') => {}
            _ => (old, new) = (old.saturating_sub(1), new.saturating_sub(1)),
        }
    }
    (added, removed)
}

struct Parsed {
    patch: SharedString,
    result: Option<Result<Entity<DiffState>, ()>>,
    _parsing: Task<()>,
}

impl Parsed {
    fn start(patch: SharedString, cx: &mut Context<Self>) -> Self {
        let text = patch.clone();
        let parsed = cx.background_spawn(async move { DiffFile::parse(&text) });
        let _parsing = cx.spawn(async move |this, cx| {
            let files = parsed.await.ok().filter(|files| !files.is_empty());
            let _ = this.update(cx, |this, cx| {
                this.result = Some(match files {
                    Some(files) => Ok(cx.new(|cx| DiffState::new(files, cx))),
                    None => Err(()),
                });
                cx.notify();
            });
        });
        Self {
            patch,
            result: None,
            _parsing,
        }
    }
}

impl RenderOnce for DiffView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (id, patch) = (self.id, self.patch);
        let parsed = window.use_keyed_state((id.clone(), "parsed"), cx, |_, cx| {
            Parsed::start(patch.clone(), cx)
        });
        if parsed.read(cx).patch != patch {
            parsed.update(cx, |this, cx| *this = Parsed::start(patch.clone(), cx));
        }
        let files = patch
            .lines()
            .filter(|l| l.starts_with("+++ "))
            .count()
            .max(1);
        let lines = patch
            .lines()
            .filter(|l| {
                l.starts_with([' ', '+', '-']) && !l.starts_with("+++") && !l.starts_with("---")
            })
            .count();
        let hunks = patch.lines().filter(|l| l.starts_with("@@")).count();
        let rem = window.rem_size();
        let line = rem * (f32::from(cx.theme().mono_font_size) / 16. * 1.6);
        let around = rem * (HEADER * files as f32 + HUNK * hunks as f32);
        let height = (around + line * lines as f32 + px(4.)).min(self.max_height);
        match &parsed.read(cx).result {
            Some(Err(())) => CodeBlock::new(id, patch).into_any_element(),
            result => div()
                .id(id)
                .test_support()
                .w_full()
                .h(height)
                .children(result.as_ref().and_then(|r| r.as_ref().ok()).map(Diff::new))
                .into_any_element(),
        }
    }
}
