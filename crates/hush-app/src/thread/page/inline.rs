//! The words of a block and how they look, read from Markdown and written back to it.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
    /// What stands between the brackets: the address, and a title if there is one.
    Link(String),
}

impl Mark {
    /// Whether it is the same but for the address.
    pub fn is_like(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// The outer ones first.
    fn depth(&self) -> u8 {
        match self {
            Self::Link(_) => 0,
            Self::Bold => 1,
            Self::Italic => 2,
            Self::Strike => 3,
            Self::Code => 4,
        }
    }
}

pub type Marks = Vec<(Range<usize>, Mark)>;

/// Words without the characters that are only Markdown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rich {
    pub text: String,
    /// By where they start. Those of one kind do not touch.
    pub marks: Marks,
}

impl Rich {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            marks: Marks::new(),
        }
    }

    /// A part of it, with its looks.
    pub fn part(&self, range: Range<usize>) -> Self {
        let marks = self.marks.iter().filter_map(|(mark, kind)| {
            let start = mark.start.max(range.start);
            let end = mark.end.min(range.end);
            (start < end).then(|| (start - range.start..end - range.start, kind.clone()))
        });
        Self {
            text: self.text[range.clone()].to_string(),
            marks: marks.collect(),
        }
    }

    pub fn push(&mut self, other: Self) {
        let at = self.text.len();
        self.text.push_str(&other.text);
        let moved = other.marks.into_iter();
        self.marks
            .extend(moved.map(|(range, mark)| (range.start + at..range.end + at, mark)));
        self.tidy();
    }

    /// Marks of one kind that touch become one. Markdown cannot say that a space at the
    /// end of bold words is bold, so it is not.
    pub fn tidy(&mut self) {
        let text = &self.text;
        let mut split = Marks::new();
        self.marks.retain_mut(|(range, mark)| {
            let words = &text[range.clone()];
            if *mark != Mark::Code {
                range.end = range.start + words.trim_end().len();
                range.start += words.len() - words.trim_start().len();
            } else if words.contains('\n') {
                // Code does not go over a line break, as `\\` means nothing in it.
                let mut at = range.start;
                for line in words.split('\n') {
                    if !line.is_empty() {
                        split.push((at..at + line.len(), Mark::Code));
                    }
                    at += line.len() + 1;
                }
                return false;
            }
            range.start < range.end
        });
        self.marks.extend(split);
        self.marks
            .sort_by_key(|(range, mark)| (mark.depth(), range.start, range.end));
        self.marks.dedup_by(|(range, mark), (last, kind)| {
            if !kind.is_like(mark) || range.start > last.end {
                return false;
            }
            if kind == mark {
                last.end = last.end.max(range.end);
                return true;
            }
            // Two addresses for one word: the first one wins.
            range.start = last.end;
            range.start >= range.end
        });
        self.marks
            .sort_by_key(|(range, mark)| (range.start, mark.depth()));
    }

    /// Whether all of `range` looks like this.
    pub fn has(&self, range: &Range<usize>, mark: &Mark) -> bool {
        self.marks.iter().any(|(marked, kind)| {
            kind.is_like(mark) && marked.start <= range.start && marked.end >= range.end
        })
    }

    /// Give `range` a look, or take it away.
    pub fn set(&mut self, range: Range<usize>, mark: Mark, on: bool) {
        self.mark(range, mark, on);
        self.tidy();
    }

    /// The same for words that are still being written, which may end in a space.
    pub fn mark(&mut self, range: Range<usize>, mark: Mark, on: bool) {
        let mut rest = Marks::new();
        for (marked, kind) in std::mem::take(&mut self.marks) {
            if !kind.is_like(&mark) || marked.end <= range.start || marked.start >= range.end {
                rest.push((marked, kind));
                continue;
            }
            if marked.start < range.start {
                rest.push((marked.start..range.start, kind.clone()));
            }
            if marked.end > range.end {
                rest.push((range.end..marked.end, kind));
            }
        }
        if on {
            let grows = |(other, kind): &&mut (Range<usize>, Mark)| {
                *kind == mark && other.end == range.start
            };
            match rest.iter_mut().find(grows) {
                Some((other, _)) => other.end = range.end,
                None => rest.push((range, mark)),
            }
        }
        self.marks = rest;
    }

    /// Follow a change of the text. What is written at the end of bold words is bold too,
    /// but a link and code end where they ended.
    pub fn edited(&mut self, text: String, old: Range<usize>, new_end: usize) {
        let typed = new_end > old.start && old.is_empty();
        let moved = |at: usize| at - old.end + new_end;
        self.marks = std::mem::take(&mut self.marks)
            .into_iter()
            .filter_map(|(range, mark)| {
                let grows = typed && !matches!(mark, Mark::Link(_) | Mark::Code);
                let start = match range.start {
                    at if at >= old.end => moved(at),
                    at if at > old.start => new_end,
                    at => at,
                };
                let end = match range.end {
                    at if at == old.start && at == old.end && !grows => at,
                    at if at >= old.end => moved(at),
                    at if at > old.start => old.start,
                    at => at,
                };
                (start < end).then_some((start..end, mark))
            })
            .collect();
        self.text = text;
        // Not tidied: a space at the end is bold for as long as one goes on writing.
    }

    /// As Markdown. Characters that would be taken for Markdown are escaped, but only if
    /// it would read differently without.
    pub fn write(&self) -> String {
        let mut rich = self.clone();
        rich.tidy();
        if rich.marks.is_empty() && !rich.text.contains(SPECIAL) {
            return rich.text;
        }
        rich.try_write(false).unwrap_or_else(|| rich.write_parts())
    }

    const MAX_RETRIES: usize = 16;

    fn try_write(&mut self, isolated: bool) -> Option<String> {
        loop {
            for (escape, italic) in [(false, "*"), (false, "_"), (true, "*"), (true, "_")] {
                if isolated && !escape {
                    continue;
                }
                if italic == "_" && !self.marks.iter().any(|(_, mark)| *mark == Mark::Italic) {
                    continue;
                }
                if escape && !isolated && !self.text.contains(SPECIAL) {
                    break;
                }
                let written = self.write_with(escape, italic);
                if read(&written) == *self {
                    return Some(written);
                }
            }
            if !isolated && self.marks.len() > Self::MAX_RETRIES {
                return None;
            }
            self.marks.pop()?;
            self.marks.truncate(Self::MAX_RETRIES);
        }
    }

    fn write_parts(mut self) -> String {
        let mut out = String::with_capacity(self.text.len());
        let mut part = Self::default();
        let mut emit = |part: &mut Self, words: &str| {
            part.text.push_str(words);
            let written = part
                .try_write(true)
                .unwrap_or_else(|| part.write_with(true, "*"));
            out.push_str(&written);
            part.marks.clear();
            part.text.clear();
        };
        let (mut start, mut end) = (0, 0);
        for (range, mark) in std::mem::take(&mut self.marks) {
            if end > 0
                && end < range.start
                && let Some(space) = self.text[end..range.start].find(char::is_whitespace)
            {
                emit(&mut part, &self.text[start..end + space]);
                start = end + space;
            }
            end = end.max(range.end);
            part.marks
                .push((range.start - start..range.end - start, mark));
        }
        if start == 0 {
            part.marks.truncate(Self::MAX_RETRIES);
        }
        emit(&mut part, &self.text[start..]);
        if read(&out).text == self.text {
            return out;
        }
        // Markdown has no way to say this. The words matter more than their looks.
        self.write_with(true, "*")
    }

    fn write_with(&self, escape: bool, italic: &str) -> String {
        let mut marks = self.marks.iter().peekable();
        let mut here: Vec<&(Range<usize>, Mark)> = Vec::new();
        let sign = |mark: &Mark| match mark {
            Mark::Bold => "**",
            Mark::Italic => italic,
            Mark::Strike => "~~",
            Mark::Code | Mark::Link(_) => "",
        };
        let mut out = String::with_capacity(self.text.len() + 8);
        let mut open: Vec<&(Range<usize>, Mark)> = Vec::new();
        let close = |mark: &Mark, out: &mut String| match mark {
            Mark::Link(address) => out.extend(["](", address, ")"]),
            mark => out.push_str(sign(mark)),
        };
        let mut start = 0;
        while start < self.text.len() {
            here.retain(|(range, _)| range.end > start);
            while let Some(mark) = marks.next_if(|(range, _)| range.start == start) {
                here.push(mark);
            }
            let mut end = marks
                .peek()
                .map_or(self.text.len(), |(range, _)| range.start);
            for (range, _) in &here {
                end = end.min(range.end);
            }
            // The ones that last longer go outside, so that they stay open.
            here.sort_by_key(|(range, mark)| {
                (
                    mark.depth() != 0,
                    *mark == Mark::Code,
                    usize::MAX - range.end,
                    mark.depth(),
                )
            });
            let kept = open.iter().zip(&here).take_while(|(a, b)| a == b).count();
            for (_, mark) in open.drain(kept..).rev() {
                close(mark, &mut out);
            }
            for new in &here[kept..] {
                match new.1 {
                    Mark::Link(_) => out.push('['),
                    _ => out.push_str(sign(&new.1)),
                }
                open.push(new);
            }
            let words = &self.text[start..end];
            match here.iter().any(|(_, mark)| *mark == Mark::Code) {
                true => write_code(words, &mut out),
                false if escape => {
                    for letter in words.chars() {
                        if SPECIAL.contains(&letter) {
                            out.push('\\');
                        }
                        out.push(letter);
                    }
                }
                false => out.push_str(words),
            }
            start = end;
        }
        for (_, mark) in open.into_iter().rev() {
            close(mark, &mut out);
        }
        out
    }
}

const SPECIAL: &[char] = &['\\', '`', '*', '_', '~', '[', ']', '!'];

fn write_code(words: &str, out: &mut String) {
    let longest = words.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(longest.unwrap_or(0) + 1);
    let edge = |at: Option<char>| at == Some('`');
    let blank = words.trim_matches(' ').is_empty();
    let spaced = words.starts_with(' ') && words.ends_with(' ') && !blank;
    let pad = match edge(words.chars().next()) || edge(words.chars().last()) || spaced {
        true => " ",
        false => "",
    };
    out.extend([&fence, pad, words, pad, &fence]);
}

/// The words of some Markdown, and where all of it is in the source.
pub struct Trace {
    pub rich: Rich,
    /// For every byte of the words where it starts and ends, with a sign that escapes it.
    pub from: Vec<Range<usize>>,
    /// For every mark which words it is on, and where it is with its signs.
    pub marks: Vec<(Range<usize>, Range<usize>)>,
}

pub fn read(source: &str) -> Rich {
    parse(source, false).rich
}

pub fn trace(source: &str) -> Trace {
    parse(source, true)
}

fn parse(source: &str, tracing: bool) -> Trace {
    let mut reader = Reader {
        tracing,
        source,
        trace: Trace {
            rich: Rich::plain(String::with_capacity(source.len())),
            from: Vec::with_capacity(if tracing { source.len() } else { 0 }),
            marks: Vec::new(),
        },
    };
    reader.read(0..source.len(), &[]);
    reader.trace.rich.tidy();
    reader.trace
}

struct Reader<'a> {
    tracing: bool,
    source: &'a str,
    trace: Trace,
}

impl Reader<'_> {
    fn words(&mut self, range: Range<usize>) {
        self.trace.rich.text.push_str(&self.source[range.clone()]);
        if self.tracing {
            self.trace.from.extend(range.map(|at| at..at + 1));
        }
    }

    /// `whole` is `range` with the signs around it.
    fn marked(&mut self, range: Range<usize>, whole: Range<usize>, mark: Mark, within: &[&str]) {
        let start = self.trace.rich.text.len();
        match mark {
            Mark::Code => self.words(range),
            _ => self.read(range, within),
        }
        let words = start..self.trace.rich.text.len();
        self.trace.rich.marks.push((words.clone(), mark));
        if self.tracing {
            self.trace.marks.push((words, whole));
        }
    }

    fn read(&mut self, range: Range<usize>, within: &[&str]) {
        let bytes = self.source.as_bytes();
        let mut at = range.start;
        let links = !within.contains(&"[");
        let mut search = Search::default();
        while at < range.end {
            let rest = &self.source[at..range.end];
            let first = bytes[at];
            if first == b'\\'
                && bytes.get(at + 1).is_some_and(u8::is_ascii_punctuation)
                && rest.len() > 1
            {
                self.words(at + 1..at + 2);
                if let Some(from) = self.trace.from.last_mut() {
                    from.start = at;
                }
                at += 2;
                continue;
            }
            if first == b'`' {
                let ticks = run(rest, '`');
                if let Some((words, end)) = code(rest) {
                    let words = at + words.start..at + words.end;
                    self.marked(words, at..at + end, Mark::Code, within);
                    at += end;
                } else {
                    self.words(at..at + ticks);
                    at += ticks;
                }
                continue;
            }
            if first == b'!'
                && let Some((_, _, end)) = link(&rest[1..], &mut search)
            {
                self.words(at..at + 1 + end); // a picture among words stays as it is written
                at += 1 + end;
                continue;
            }
            if first == b'['
                && (links || !search.missing.is_empty())
                && let Some((words, address, end)) = link(rest, &mut search)
            {
                if links && !words.is_empty() {
                    let address = rest[address].to_string();
                    let within = [within, &["["]].concat();
                    let words = at + words.start..at + words.end;
                    self.marked(words, at..at + end, Mark::Link(address), &within);
                    at += end;
                    continue;
                }
                if rest[1..end].contains(['[', '`', '*', '_', '~']) {
                    search.missing.clear();
                }
            }
            if matches!(first, b'*' | b'_' | b'~')
                && let Some((sign, mark)) = opens(rest, self.source[..at].chars().last())
                && !within.contains(&sign)
                && let Some(len) = closes(
                    &rest[sign.len()..],
                    sign,
                    self.source[range.end..].chars().next(),
                    &mut search,
                )
            {
                let inner = at + sign.len()..at + sign.len() + len;
                let whole = at..inner.end + sign.len();
                at = whole.end;
                let within = match sign {
                    "*" | "_" => [within, &["*", "_"]].concat(),
                    "**" | "__" => [within, &["**", "__"]].concat(),
                    _ => [within, &[sign]].concat(),
                };
                self.marked(inner, whole, mark, &within);
                continue;
            }
            // A run of signs that mean nothing is taken as a whole.
            let len = match first {
                b'*' | b'_' | b'~' => run(rest, first as char),
                _ => rest.as_bytes()[1..]
                    .iter()
                    .position(|c| matches!(c, b'\\' | b'`' | b'!' | b'[' | b'*' | b'_' | b'~'))
                    .map_or(rest.len(), |n| n + 1),
            };
            self.words(at..at + len);
            at += len;
        }
    }
}

fn run(text: &str, letter: char) -> usize {
    text.len() - text.trim_start_matches(letter).len()
}

/// Code at the start of `text`: its words, and where it ends.
fn code(text: &str) -> Option<(Range<usize>, usize)> {
    let ticks = run(text, '`');
    let mut at = ticks;
    loop {
        at += text[at..].find('`')?;
        let found = run(&text[at..], '`');
        if found == ticks {
            break;
        }
        at += found;
    }
    let words = &text[ticks..at];
    let padded = words.len() > 2 && words.starts_with(' ') && words.ends_with(' ');
    let pad = usize::from(padded && !words.trim_matches(' ').is_empty());
    (!words.is_empty()).then_some((ticks + pad..at - pad, at + ticks))
}

#[derive(Default)]
struct Search {
    nested_by_remaining: std::collections::HashMap<usize, Option<usize>>,
    missing: Vec<&'static str>,
}

/// A link at the start of `text`: its words, its address, and where it ends.
fn link(text: &str, search: &mut Search) -> Option<(Range<usize>, Range<usize>, usize)> {
    let close = balanced(text, '[', ']', search)?;
    let address = &text[close + 1..];
    let end = balanced(address, '(', ')', search)?;
    let start = close + 2;
    let whole = &address[1..end];
    // `[a](b c)` is no link, but `[a](b "c")` is.
    let plain = whole.split_once(' ').is_none_or(|(_, title)| {
        let title = title.trim();
        title.len() > 1 && title.starts_with(['"', '\'']) && title.ends_with(['"', '\''])
    });
    let fine = plain && !whole.is_empty() && !whole.contains('\n') && !whole.starts_with(' ');
    fine.then_some((1..close, start..start + whole.len(), start + end))
}

/// Where the bracket at the start of `text` is closed.
fn balanced(text: &str, open: char, close: char, search: &mut Search) -> Option<usize> {
    if !text.starts_with(open) {
        return None;
    }
    if let Some(end) = search.nested_by_remaining.get(&text.len()) {
        return *end;
    }
    let mut nested = Vec::new();
    let mut at = open.len_utf8();
    while let Some(letter) = text[at..].chars().next() {
        match letter {
            '\\' => at += text[at + 1..].chars().next().map_or(0, char::len_utf8),
            '`' if open == '[' => {
                at += code(&text[at..]).map_or(run(&text[at..], '`'), |(_, end)| end);
                continue;
            }
            letter if letter == open => nested.push(at),
            letter if letter == close => {
                let Some(start) = nested.pop() else {
                    return Some(at);
                };
                search
                    .nested_by_remaining
                    .insert(text.len() - start, Some(at - start));
            }
            _ => {}
        }
        at += letter.len_utf8();
    }
    search
        .nested_by_remaining
        .extend(nested.into_iter().map(|start| (text.len() - start, None)));
    None
}

fn opens(text: &str, before: Option<char>) -> Option<(&'static str, Mark)> {
    let signs = [
        ("**", Mark::Bold),
        ("__", Mark::Bold),
        ("~~", Mark::Strike),
        ("*", Mark::Italic),
        ("_", Mark::Italic),
    ];
    // In `***a** b*` the bold words are the inner ones.
    let inner = run(text, '*') == 3 && {
        let next = text[3..].find('*').map(|at| run(&text[3 + at..], '*'));
        next == Some(2)
    };
    let mut signs = signs.into_iter().skip(if inner { 3 } else { 0 });
    let (sign, mark) = signs.find(|(sign, _)| text.starts_with(sign))?;
    let after = text[sign.len()..].chars().next()?;
    let inside_word = sign.starts_with('_') && before.is_some_and(char::is_alphanumeric);
    (!after.is_whitespace() && !inside_word).then_some((sign, mark))
}

/// How long the words are that `sign` closes again. `after` follows `text`.
fn closes(
    text: &str,
    sign: &'static str,
    after: Option<char>,
    search: &mut Search,
) -> Option<usize> {
    if search.missing.contains(&sign) {
        return None;
    }
    let letter = sign.chars().next()?;
    let mut at = 0;
    while let Some(next) = text[at..].chars().next() {
        let rest = &text[at..];
        if next == '\\' {
            at += 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
        } else if next == '`' {
            at += code(rest).map_or(run(rest, '`'), |(_, end)| end);
        } else if next == '['
            && let Some((_, _, end)) = link(rest, search)
        {
            at += end;
        } else if next == letter {
            let found = run(rest, letter);
            let enough = match sign.len() {
                1 => found != 2, // two belong to bold words inside
                _ => found >= sign.len(),
            };
            let end = at + found - sign.len().min(found);
            let before = text[..at].chars().last();
            let follows = text[at + found..].chars().next().or(after);
            let ends = before.is_some_and(|c| !c.is_whitespace());
            let inside_word = letter == '_' && follows.is_some_and(char::is_alphanumeric);
            if enough && ends && !inside_word {
                return Some(end);
            }
            at += found;
        } else {
            at += next.len_utf8();
        }
    }
    search.missing.push(sign);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_ticks_and_nested_marks_keep_their_source_bytes() {
        let source = r"🦀\`x\` [**é *🦀***](url)";
        let trace = trace(source);
        assert_eq!(trace.rich, read(source));
        assert_eq!(trace.rich.text, "🦀`x` é 🦀");
        assert_eq!(trace.rich.write(), source);
        assert_eq!(trace.from.len(), trace.rich.text.len());
        assert_eq!(&trace.from[4..8], &[4..6, 6..7, 7..9, 9..10]);
        assert_eq!(&trace.from[11..], &[17..18, 18..19, 19..20, 20..21]);
        assert_eq!(
            trace.marks,
            [(11..15, 16..22), (8..15, 11..24), (8..15, 10..30)]
        );
    }

    #[test]
    fn many_touching_links_keep_their_own_styles_after_an_edit() {
        let mut source = "[**abc**](a)[*🦀*](b) ~~c~~ `` `d` `` ".repeat(4096);
        let mut rich = read(&source);
        assert_eq!(rich.marks.len(), 6 * 4096);
        let mut text = rich.text.clone();
        text.insert(1, 'x');
        rich.edited(text, 1..1, 2);
        source.insert(4, 'x');
        assert_eq!(rich.write(), source);
    }

    #[test]
    fn unmatched_openers_do_not_hide_a_later_link() {
        let prefix = "[open **not _foo ~~bar ".repeat(8192);
        let source = format!("{prefix}[ok](u(v))");
        let rich = read(&source);
        assert_eq!(rich.text, format!("{prefix}ok"));
        assert_eq!(
            rich.marks,
            [(prefix.len()..prefix.len() + 2, Mark::Link("u(v)".into()))]
        );
        assert_eq!(rich.write(), source);
    }

    #[test]
    fn nested_pairs_respect_code_escapes_and_unfinished_addresses() {
        let traced = trace(r"[open [a `]` \] 🦀](u(v))");
        assert_eq!(traced.rich.text, "[open a ] ] 🦀");
        assert_eq!(traced.marks, [(8..9, 9..12), (6..16, 6..27)]);
        let rich = read("[outer](unclosed [ok](u(v))");
        assert_eq!(rich.text, "[outer](unclosed ok");
        assert_eq!(rich.marks, [(17..19, Mark::Link("u(v)".into()))]);
    }

    #[test]
    fn missed_emphasis_is_local_to_its_sign_and_visible_words() {
        let mixed = read(r"**a *ok* **b `**` \**");
        assert_eq!(mixed.text, "**a ok **b ** **");
        assert_eq!(mixed.marks, [(4..6, Mark::Italic), (11..13, Mark::Code)]);
        assert_eq!(read("*a [](*b*)").marks, [(6..7, Mark::Italic)]);
        assert_eq!(
            read("[*a [*b*](x)](u)").marks,
            [(0..9, Mark::Link("u".into())), (4..5, Mark::Italic)]
        );
        assert_eq!(
            read("*a [*b*](x)").marks,
            [(3..4, Mark::Link("x".into())), (3..4, Mark::Italic)]
        );
    }

    #[test]
    fn small_unrepresentable_combinations_still_drop_the_last_mark() {
        let rich = read("*a*_a_[b](a) `a`a*a*__b__ ");
        assert_eq!(rich.write(), "*aa*[b](a) `a`a*a*b ");
    }

    #[test]
    fn an_unrepresentable_prefix_keeps_later_styles_and_literal_ticks() {
        let suffix = "[**🦀 é** *👨‍👧*](url) ~~好~~ `x` ".repeat(4096);
        let rich = read(&format!(r"\` *a*_a_[b](a) `a`a*a*__b__ {suffix}\`"));
        let written = rich.write();
        assert_eq!(written, format!(r"\` *aa*[b](a) `a`a*a*b {suffix}\`"));
        assert_eq!(read(&written).text, rich.text);
    }

    #[test]
    fn unbroken_interacting_marks_do_not_lose_words_or_the_next_style() {
        let links = "[a](b)[x](y)".repeat(4096);
        let words = format!("*a*_a_[b](a)`a`a*a*__b__{links}");
        let run = read(&words);
        assert_eq!(read(&run.write()).text, run.text);
        let rich = read(&format!("{words}\u{2003}**done**"));
        let written = rich.write();
        assert!(written.ends_with("\u{2003}**done**"));
        assert_eq!(read(&written).text, rich.text);
    }

    #[test]
    fn crossing_styles_reopen_the_inner_one() {
        let mut rich = Rich::plain("abcd");
        rich.set(0..3, Mark::Bold, true);
        rich.set(1..4, Mark::Italic, true);
        assert_eq!(rich.write(), "**a**_**bc**d_");
    }

    #[test]
    fn tidy_splits_code_and_keeps_the_first_of_overlapping_links() {
        let mut rich = Rich::plain("ab\n\n 🦀 \ncd");
        let first = Mark::Link("a".into());
        let second = Mark::Link("b".into());
        rich.marks = vec![
            (0..13, Mark::Code),
            (0..5, first.clone()),
            (0..5, second.clone()),
            (1..13, second.clone()),
        ];
        rich.tidy();
        assert_eq!(
            rich.marks,
            [
                (0..2, first),
                (0..2, Mark::Code),
                (2..13, second),
                (4..10, Mark::Code),
                (11..13, Mark::Code),
            ]
        );
    }
}
