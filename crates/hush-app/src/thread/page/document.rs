//! The page as blocks. Each keeps the exact Markdown it was read from, so that only what
//! is changed is ever written anew.

use super::{media, table};
use std::{collections::HashMap, ops::Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Text,
    /// 1 to 6.
    Heading(u8),
    Bullet,
    Number,
    Task(bool),
    Quote,
    Code,
    /// HTML, and what is only a definition. Shown as it is written.
    Raw,
    Divider,
    Table,
    Media,
}

impl Kind {
    pub fn is_list(self) -> bool {
        matches!(self, Self::Bullet | Self::Number | Self::Task(_))
    }

    /// Whether it has words to write in, as opposed to a part that edits itself.
    pub fn has_words(self) -> bool {
        !matches!(self, Self::Divider | Self::Table | Self::Media)
    }

    /// Whether its words can be bold or a link.
    pub fn is_rich(self) -> bool {
        self.has_words() && !self.is_verbatim()
    }

    pub fn is_verbatim(self) -> bool {
        matches!(self, Self::Code | Self::Raw)
    }

    fn marker(self) -> String {
        match self {
            Self::Heading(level) => format!("{} ", "#".repeat(level.into())),
            Self::Bullet => "- ".into(),
            Self::Number => "1. ".into(),
            Self::Task(false) => "- [ ] ".into(),
            Self::Task(true) => "- [x] ".into(),
            Self::Quote => "> ".into(),
            _ => String::new(),
        }
    }
}

pub type BlockId = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: BlockId,
    pub kind: Kind,
    /// In how many lists it is.
    pub depth: usize,
    /// The line breaks before it.
    gap: String,
    source: String,
    /// What its first line starts with: the indent, and the marker.
    prefix: String,
}

/// The words of a block, and for every byte and the end where it is in the block's source.
pub struct Body {
    pub text: String,
    pub from: Vec<usize>,
}

impl Body {
    fn lines<'a>(source: &str, lines: impl Iterator<Item = (Range<usize>, &'a str)>) -> Self {
        let mut body = Self {
            text: String::new(),
            from: Vec::new(),
        };
        let mut end = 0;
        for (at, (line, glue)) in lines.enumerate() {
            if at > 0 {
                body.text.push_str(glue);
                body.from.extend(glue.bytes().map(|_| end));
            }
            body.text.push_str(&source[line.clone()]);
            end = line.end;
            body.from.extend(line);
        }
        body.from.push(end);
        body
    }
}

impl Block {
    fn new(kind: Kind, depth: usize, body: &str) -> Self {
        let mut block = Self {
            id: 0,
            kind,
            depth,
            gap: String::new(),
            source: String::new(),
            prefix: kind.marker(),
        };
        block.write(body, "");
        block
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    fn indent(&self) -> &str {
        let marker = self.prefix.trim_start_matches([' ', '\t']);
        &self.prefix[..self.prefix.len() - marker.len()]
    }

    /// How far what belongs to this list item is indented.
    fn content(&self) -> String {
        let marker = self.prefix[self.indent().len()..].split(' ').next();
        let width = columns(self.indent()) + marker.map_or(0, str::len) + 1;
        " ".repeat(width)
    }

    fn is_blank(&self) -> bool {
        self.source.is_empty()
    }

    /// The language of code, as it is written after the fence.
    pub fn language(&self) -> &str {
        let first = self.source.lines().next().unwrap_or_default().trim();
        first.trim_start_matches(['`', '~']).trim()
    }

    /// A line without the indent that all of the block has.
    fn inner(&self, line: &Range<usize>) -> Range<usize> {
        let text = &self.source[line.clone()];
        let spaces = text.len() - text.trim_start_matches([' ', '\t']).len();
        line.start + spaces.min(self.indent().len())..line.end
    }

    pub fn body(&self) -> Body {
        let source = self.source.as_str();
        let mut lines = Vec::new();
        let mut at = 0;
        for line in source.split('\n') {
            lines.push(at..at + line.trim_end_matches('\r').len());
            at += line.len() + 1;
        }
        if source.lines().nth(1).is_some_and(is_underline) && matches!(self.kind, Kind::Heading(_))
        {
            lines.pop();
        }
        match self.kind {
            Kind::Divider => Body::lines(source, std::iter::empty()),
            Kind::Raw | Kind::Table | Kind::Media => {
                Body::lines(source, lines.iter().map(|line| (self.inner(line), "\n")))
            }
            Kind::Code => {
                let closed =
                    lines.len() > 1 && closes(&source[lines[lines.len() - 1].clone()], source);
                let last = lines.len() - usize::from(closed);
                Body::lines(
                    source,
                    lines[1..last].iter().map(|line| (self.inner(line), "\n")),
                )
            }
            _ => {
                let quote = self.kind == Kind::Quote;
                let last = lines.len() - 1;
                let mut glue = " ";
                let mut words = Vec::with_capacity(lines.len());
                for (at, line) in lines.into_iter().enumerate() {
                    let mut line = trim(source, line);
                    if at == 0 {
                        line.start = self.prefix.len().min(line.end).max(line.start);
                        line = trim(source, line);
                    } else if quote && source[line.clone()].starts_with('>') {
                        line.start += 1;
                        line = trim(source, line);
                    }
                    let text = &source[line.clone()];
                    // A list in a quote stays one line for each item.
                    if quote && at > 0 && (text.is_empty() || starts_block(text, true)) {
                        glue = "\n";
                    }
                    let slashes = text.len() - text.trim_end_matches('\\').len();
                    let broken = slashes % 2 == 1 || source[line.end..].starts_with("  ");
                    let next = match at < last && broken {
                        true => "\n",
                        false if quote && (text.is_empty() || is_callout(text)) => "\n",
                        false => " ",
                    };
                    if at < last && slashes % 2 == 1 {
                        line.end -= 1;
                    }
                    words.push((line, glue));
                    glue = next;
                }
                Body::lines(source, words.into_iter())
            }
        }
    }

    /// Give it other words and keep the marker.
    fn write(&mut self, body: &str, language: &str) {
        if matches!(self.kind, Kind::Heading(_)) && !self.prefix.contains('#') {
            self.prefix.push_str(&self.kind.marker());
        }
        if !self.prefix.is_empty() && !self.prefix.ends_with([' ', '\t']) {
            self.prefix.push(' ');
        }
        let (prefix, indent) = (self.prefix.as_str(), self.indent());
        self.source = match self.kind {
            Kind::Divider => format!("{indent}---"),
            Kind::Raw | Kind::Table | Kind::Media => {
                let lines = body.trim_matches('\n').split('\n');
                let lines = lines.map(|line| match line.is_empty() {
                    true => String::new(),
                    false => format!("{indent}{line}"),
                });
                lines.collect::<Vec<_>>().join("\n")
            }
            Kind::Code => {
                let longest = body.split(|c| c != '`').map(str::len).max();
                let fence = "`".repeat(longest.unwrap_or(0).max(2) + 1);
                let mut source = format!("{indent}{fence}{language}\n");
                if !body.is_empty() {
                    for line in body.split('\n') {
                        source.extend([if line.is_empty() { "" } else { indent }, line, "\n"]);
                    }
                }
                source + indent + &fence
            }
            Kind::Heading(_) => format!("{prefix}{}", body.trim().replace('\n', " ")),
            Kind::Quote => {
                let mut source = String::from(prefix);
                let lines: Vec<&str> = body.trim_end_matches('\n').split('\n').collect();
                for (at, line) in lines.iter().enumerate() {
                    source.push_str(line.trim());
                    let Some(next) = lines.get(at + 1) else {
                        break;
                    };
                    let (line, next) = (line.trim(), next.trim());
                    let plain = line.is_empty()
                        || next.is_empty()
                        || is_callout(line)
                        || starts_block(next, true);
                    source.push_str(if plain { "\n" } else { "\\\n" });
                    source.push_str(match next.is_empty() {
                        true => prefix.trim_end(),
                        false => prefix,
                    });
                }
                source
            }
            Kind::Text | Kind::Bullet | Kind::Number | Kind::Task(_) => {
                let words = body.trim_end_matches('\n');
                let rest = match self.kind {
                    Kind::Text => indent.to_string(),
                    _ => self.content(),
                };
                let mut source = String::new();
                for (at, line) in words.split('\n').enumerate() {
                    let line = line.trim();
                    if at > 0 {
                        source.push_str("\\\n");
                        source.push_str(&rest);
                    }
                    source.push_str(&escape(line, at > 0, prefix[indent.len()..].trim_end()));
                }
                match source.is_empty() && self.kind == Kind::Text {
                    true => source,
                    false => format!("{prefix}{source}"),
                }
            }
        };
    }

    /// Code without an end would take in what comes after it.
    fn close(&mut self) {
        let last = self.source.rsplit_once('\n').map(|(_, last)| last);
        if self.kind == Kind::Code && !last.is_some_and(|last| closes(last, &self.source)) {
            let fence = fence(first_line(&self.source)).unwrap_or("```");
            self.source = format!("{}\n{}{fence}", self.source, self.indent());
        }
    }

    fn set_indent(&mut self, indent: &str) {
        let old = self.indent().len();
        let mut source = String::with_capacity(self.source.len());
        for (at, line) in self.source.split('\n').enumerate() {
            if at > 0 {
                source.push('\n');
            }
            let spaces = line.len() - line.trim_start_matches([' ', '\t']).len();
            if !line.is_empty() {
                source.push_str(indent);
            }
            source.push_str(&line[spaces.min(old)..]);
        }
        self.source = source;
        self.prefix = format!("{indent}{}", &self.prefix[old..]);
    }

    fn number(&self) -> Option<u32> {
        let marker = self.prefix.trim_start();
        let digits = marker.len()
            - marker
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .len();
        marker[..digits].parse().ok()
    }

    fn set_number(&mut self, number: u32) -> bool {
        let indent = self.indent().len();
        let digits = self.number().map_or(0, |_| {
            let marker = &self.prefix[indent..];
            marker.len()
                - marker
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .len()
        });
        let place = indent..indent + digits;
        let number = number.to_string();
        self.source.replace_range(place.clone(), &number);
        self.prefix.replace_range(place, &number);
        digits != number.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    blocks: Vec<Block>,
    /// The line breaks after the last one.
    tail: String,
    next: BlockId,
}

impl Doc {
    pub fn read(source: &str) -> Self {
        let mut doc = Self {
            blocks: Vec::new(),
            tail: String::new(),
            next: 0,
        };
        let mut lists = Lists::default();
        let (mut at, mut gap) = (0, 0);
        while at < source.len() {
            let line = first_line(&source[at..]);
            if line.trim().is_empty() {
                at = (at + line.len() + 1).min(source.len());
                continue;
            }
            let known = doc.blocks.len();
            let before = doc.blanks(&source[gap..at], false);
            if doc.blocks.len() > known {
                lists.0.clear();
            }
            let (len, kind, marker) = take(&source[at..]);
            let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            doc.push(Block {
                id: 0,
                kind,
                depth: lists.place(kind, &line[..indent]),
                gap: before,
                source: source[at..at + len].to_string(),
                prefix: line[..(indent + marker).min(line.len())].to_string(),
            });
            at += len;
            gap = at;
        }
        doc.tail = doc.blanks(&source[gap..], true);
        doc
    }

    fn push(&mut self, mut block: Block) {
        self.next += 1;
        block.id = self.next;
        self.blocks.push(block);
    }

    /// More empty lines than a gap needs are empty blocks. Returns what is left of it.
    fn blanks(&mut self, gap: &str, end: bool) -> String {
        let start = self.blocks.is_empty();
        if gap.bytes().any(|byte| byte != b'\n') {
            if start && end {
                self.push(Block::new(Kind::Text, 0, ""));
            }
            return gap.to_string();
        }
        let pairs = gap.len() / 2;
        let (blanks, mut first) = match (start, end) {
            (true, true) => (pairs + 1, true),
            (true, false) => (pairs, true),
            (false, true) => (pairs, false),
            (false, false) => (pairs.saturating_sub(1), false),
        };
        let mut left = gap.len();
        for _ in 0..blanks {
            let mut block = Block::new(Kind::Text, 0, "");
            if !std::mem::take(&mut first) {
                block.gap = "\n\n".into();
                left -= 2;
            }
            self.push(block);
        }
        "\n".repeat(left)
    }

    pub fn source(&self) -> String {
        let mut source = String::new();
        for block in &self.blocks {
            source.extend([block.gap.as_str(), &block.source]);
        }
        source + &self.tail
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn find(&self, id: BlockId) -> Option<usize> {
        self.blocks.iter().position(|block| block.id == id)
    }

    /// Where the source of a block is in the source of the page.
    pub fn place(&self, ix: usize) -> Range<usize> {
        let before = self.blocks[..ix].iter();
        let before: usize = before.map(|b| b.gap.len() + b.source.len()).sum();
        let start = before + self.blocks[ix].gap.len();
        start..start + self.blocks[ix].source.len()
    }

    pub fn positions(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.blocks.iter().scan(0, |end, block| {
            let start = *end + block.gap.len();
            *end = start + block.source.len();
            Some(start..*end)
        })
    }

    /// The Markdown of some blocks, for the clipboard.
    pub fn part(&self, range: Range<usize>) -> String {
        let mut part = String::new();
        for (at, block) in self.blocks[range].iter().enumerate() {
            if at > 0 {
                part.push_str(&block.gap);
            }
            part.push_str(&block.source);
        }
        part
    }

    /// The words of a block, with the marker as it was.
    pub fn set_body(&mut self, ix: usize, body: &str) {
        let block = &mut self.blocks[ix];
        let (blank, language) = (block.is_blank(), block.language().to_string());
        block.write(body, &language);
        if block.is_blank() != blank {
            self.mend(ix..ix + 1);
        }
    }

    pub fn set_language(&mut self, ix: usize, language: &str) {
        let body = self.blocks[ix].body().text;
        self.blocks[ix].write(&body, language);
    }

    /// The Markdown of a part that edits itself.
    pub fn set_source(&mut self, ix: usize, source: &str) {
        self.blocks[ix].write(source, "");
    }

    pub fn set_kind(&mut self, ix: usize, kind: Kind, body: &str) {
        let block = &mut self.blocks[ix];
        block.prefix = format!("{}{}", block.indent(), kind.marker());
        block.kind = kind;
        block.write(body, "");
        self.mend(ix..ix + 1);
    }

    pub fn set_done(&mut self, ix: usize, done: bool) {
        let block = &mut self.blocks[ix];
        let Some(at) = block
            .prefix
            .find('[')
            .filter(|_| matches!(block.kind, Kind::Task(_)))
        else {
            return;
        };
        let sign = if done { "x" } else { " " };
        block.kind = Kind::Task(done);
        block.prefix.replace_range(at + 1..at + 2, sign);
        block.source.replace_range(at + 1..at + 2, sign);
    }

    /// Move blocks into or out of the list above them, with everything that is in them.
    pub fn shift(&mut self, range: Range<usize>, inwards: bool) -> bool {
        let Some(top) = self.blocks.get(range.start) else {
            return false;
        };
        let most = self.deepest(range.start);
        if (inwards && top.depth >= most) || (!inwards && top.depth == 0) {
            return false;
        }
        let range = range.start..self.family(range.end - 1).end;
        for block in &mut self.blocks[range.clone()] {
            block.depth = match inwards {
                true => block.depth + 1,
                false => block.depth.saturating_sub(1),
            };
        }
        self.mend(range);
        true
    }

    /// A block and all that is in it.
    pub fn family(&self, ix: usize) -> Range<usize> {
        let depth = self.blocks[ix].depth;
        let inner = self.blocks[ix + 1..].iter();
        let inner = inner.take_while(|b| b.depth > depth && !b.is_blank());
        match self.blocks[ix].kind.is_list() {
            true => ix..ix + 1 + inner.count(),
            false => ix..ix + 1,
        }
    }

    pub fn insert(&mut self, ix: usize, kind: Kind, depth: usize, body: &str) -> BlockId {
        self.put(ix, vec![Block::new(kind, depth, body)])
    }

    /// They get names of their own, so they may be from here.
    pub fn insert_blocks(&mut self, ix: usize, blocks: Vec<Block>) {
        if !blocks.is_empty() {
            self.put(ix, blocks);
        }
    }

    /// Move blocks as a whole into or out of lists, as far as there are any.
    pub fn set_depth(&mut self, range: Range<usize>, depth: usize) {
        let Some(top) = self.blocks.get(range.start).map(|block| block.depth) else {
            return;
        };
        for block in &mut self.blocks[range.clone()] {
            block.depth = (block.depth + depth).saturating_sub(top);
        }
        self.mend(range);
    }

    /// Put other Markdown there, such as from the clipboard. Returns how many blocks it was.
    pub fn insert_source(&mut self, ix: usize, source: &str) -> usize {
        let blocks = Self::read(source.trim_matches('\n')).blocks;
        let count = blocks.len();
        self.put(ix, blocks);
        count
    }

    fn put(&mut self, ix: usize, mut blocks: Vec<Block>) -> BlockId {
        for block in &mut blocks {
            self.next += 1;
            block.id = self.next;
        }
        let (first, count) = (blocks[0].id, blocks.len());
        self.blocks.splice(ix..ix, blocks);
        self.mend(ix..ix + count);
        first
    }

    /// There is always a block to write in.
    pub fn remove(&mut self, range: Range<usize>) {
        self.blocks.drain(range.clone());
        if self.blocks.is_empty() {
            self.push(Block::new(Kind::Text, 0, ""));
        }
        self.mend(range.start..range.start);
    }

    /// Move blocks before the one that is at `to` now. Returns where they are then.
    pub fn relocate(&mut self, range: Range<usize>, to: usize) -> Range<usize> {
        if range.contains(&to) || to == range.end {
            return range;
        }
        let count = range.len();
        let moved: Vec<Block> = self.blocks.drain(range.clone()).collect();
        let to = if to > range.end { to - count } else { to };
        self.blocks.splice(to..to, moved);
        self.mend(range.start..range.start);
        self.mend(to..to + count);
        // The gap that was closed is in another place now.
        let old = if to <= range.start {
            range.end
        } else {
            range.start
        };
        self.mend(old..old);
        to..to + count
    }

    /// Take over another text. Blocks that are in both stay the same ones, and one that
    /// was changed in its place keeps its name.
    pub fn adopt(&mut self, source: &str) {
        let mut new = Self::read(source);
        new.next = self.next;
        for block in &mut new.blocks {
            new.next += 1;
            block.id = new.next;
        }
        keep_ids(&self.blocks, &mut new.blocks);
        *self = new;
    }

    fn deepest(&self, ix: usize) -> usize {
        match ix.checked_sub(1).map(|above| &self.blocks[above]) {
            Some(above) if above.is_blank() => 0,
            Some(above) => above.depth + usize::from(above.kind.is_list()),
            None => 0,
        }
    }

    /// Bring gaps, indents and numbers in line after blocks were changed.
    fn mend(&mut self, range: Range<usize>) {
        let last = range.end.min(self.blocks.len() - 1);
        if !matches!(self.tail.as_str(), "" | "\n") {
            self.tail.clear();
        }
        for ix in range.start..=last {
            self.blocks[ix].gap = self.gap(ix);
        }
        if !self.nest(&range, false) {
            self.nest(&range, true);
        }
        let mut counted = Vec::new();
        for ix in range.start.saturating_sub(1)..=last {
            let block = &self.blocks[ix];
            if block.kind == Kind::Number {
                let depth = block.depth;
                if depth >= counted.len() {
                    counted.resize(depth + 1, 0);
                }
                if ix >= counted[depth] {
                    counted[depth] = self.count(ix);
                }
            }
            if ix + 1 < self.blocks.len() {
                self.blocks[ix].close();
            }
        }
    }

    /// Indent the blocks so that they are read as deep as they are, `all` of them or only
    /// those that need it. Returns whether that was enough.
    fn nest(&mut self, range: &Range<usize>, all: bool) -> bool {
        let above = self.blocks[..range.start].iter();
        let start = above.rev().take_while(|b| b.depth > 0 || b.kind.is_list());
        let start = range.start - start.count();
        let mut lists = Lists::default();
        let mut parents: Vec<(usize, bool)> = Vec::new();
        for ix in start..self.blocks.len() {
            let block = &self.blocks[ix];
            if block.is_blank() {
                lists.0.clear();
                parents.clear();
                self.blocks[ix].depth = 0;
                if ix > range.end {
                    break;
                }
                continue;
            }
            let depth = block.depth.min(self.deepest(ix));
            parents.truncate(depth);
            let parent = parents.last();
            let mut moved = false;
            if all
                || range.contains(&ix)
                || parent.is_some_and(|&(_, moved)| moved)
                || block.depth != depth
                || lists.depth(block.kind, columns(block.indent())) != depth
            {
                let indent = parent.map_or_else(String::new, |&(ix, _)| self.blocks[ix].content());
                moved = block.indent() != indent;
                self.blocks[ix].depth = depth;
                if moved || self.blocks[ix].source.contains('\n') {
                    self.blocks[ix].set_indent(&indent);
                }
            }
            let block = &self.blocks[ix];
            if lists.place(block.kind, block.indent()) != depth {
                return false;
            }
            if block.kind.is_list() {
                parents.push((ix, moved));
            }
            if ix > range.end && depth == 0 && !moved {
                break;
            }
        }
        true
    }

    fn gap(&self, ix: usize) -> String {
        let Some(above) = ix.checked_sub(1).map(|above| &self.blocks[above]) else {
            return String::new();
        };
        let block = &self.blocks[ix];
        let lists = above.kind.is_list() && block.kind.is_list();
        match block.gap.as_str() {
            "\n\n" => "\n\n".into(),
            _ if lists => "\n".into(),
            _ => "\n\n".into(),
        }
    }

    /// Number the list this item is in from its first number on.
    fn count(&mut self, ix: usize) -> usize {
        let depth = self.blocks[ix].depth;
        let same = |block: &Block| block.kind == Kind::Number && block.depth == depth;
        let mut first = ix;
        for at in (0..ix).rev() {
            match &self.blocks[at] {
                block if same(block) => first = at,
                block if block.depth > depth => {}
                _ => break,
            }
        }
        let mut number = self.blocks[first].number().unwrap_or(1);
        for at in first..self.blocks.len() {
            if self.blocks[at].depth > depth {
                continue;
            }
            if !same(&self.blocks[at]) {
                return at;
            }
            if at > first && self.blocks[at].number() != Some(number) {
                let resized = self.blocks[at].set_number(number);
                // Right below other words a large number is only a number.
                if number > 99 && !self.blocks[at - 1].kind.is_list() {
                    self.blocks[at].gap = "\n\n".into();
                }
                if resized {
                    self.follow(at);
                }
            }
            number = number.saturating_add(1);
        }
        self.blocks.len()
    }

    /// The marker of a list item got longer or shorter, so what is in it moves.
    fn follow(&mut self, ix: usize) {
        let depth = self.blocks[ix].depth;
        let mut parents = Vec::new();
        for at in ix + 1..self.blocks.len() {
            let block = &self.blocks[at];
            if block.depth <= depth || block.is_blank() {
                break;
            }
            parents.truncate(block.depth - depth - 1);
            let parent = parents.last().copied().unwrap_or(ix);
            let indent = self.blocks[parent].content();
            self.blocks[at].set_indent(&indent);
            if self.blocks[at].kind.is_list() {
                parents.push(at);
            }
        }
    }

    /// The number a list item is shown with.
    pub fn number(&self, ix: usize) -> u32 {
        self.blocks[ix].number().unwrap_or(1)
    }
}

/// The lists that are open: where their markers are.
#[derive(Default)]
struct Lists(Vec<usize>);

impl Lists {
    fn depth(&self, kind: Kind, column: usize) -> usize {
        let limit = column.saturating_sub(usize::from(!kind.is_list()));
        self.0.partition_point(|&list| list < limit)
    }

    /// In how many of them the next block is.
    fn place(&mut self, kind: Kind, indent: &str) -> usize {
        let column = columns(indent);
        let depth = self.depth(kind, column);
        self.0.truncate(depth);
        if kind.is_list() {
            self.0.push(column);
        }
        depth
    }
}

fn keep_ids(old: &[Block], new: &mut [Block]) {
    fn pair(old: &[Block], new: &mut [Block]) {
        for (before, after) in old.iter().zip(new) {
            if std::mem::discriminant(&before.kind) == std::mem::discriminant(&after.kind) {
                after.id = before.id;
            }
        }
    }

    if matches!(old, [b] if b.is_blank()) || matches!(new, [b] if b.is_blank()) {
        return pair(old, new);
    }

    let same = |(a, b): &(&Block, &Block)| a.kind == b.kind && a.source == b.source;
    let start = old.iter().zip(new.iter()).take_while(same).count();
    let (head, new) = new.split_at_mut(start);
    pair(old, head);
    let old = &old[start..];
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(same)
        .count();
    let (old, tail) = old.split_at(old.len() - end);
    let (new, last) = new.split_at_mut(new.len() - end);
    pair(tail, last);
    if old.is_empty() || new.is_empty() {
        return;
    }

    const DIFF_LIMIT: usize = 512;
    if old.len().max(new.len()) <= DIFF_LIMIT {
        fn parts(blocks: &[Block]) -> Vec<(Kind, &str)> {
            blocks.iter().map(|b| (b.kind, b.source())).collect()
        }
        let ops =
            similar::capture_diff_slices(similar::Algorithm::Patience, &parts(old), &parts(new));
        for op in ops {
            pair(&old[op.old_range()], &mut new[op.new_range()]);
        }
        return;
    }

    let mut places = HashMap::new();
    for (ix, block) in old.iter().enumerate() {
        places
            .entry((block.kind, block.source()))
            .or_insert_with(Vec::new)
            .push(ix);
    }
    let (mut from, mut to) = (0, 0);
    for ix in 0..new.len() {
        let block = &new[ix];
        let Some(indices) = places.get(&(block.kind, block.source())) else {
            continue;
        };
        let next = indices.partition_point(|&at| at < from);
        if let Some(&at) = indices.get(next) {
            pair(&old[from..at], &mut new[to..ix]);
            new[ix].id = old[at].id;
            (from, to) = (at + 1, ix + 1);
        }
    }
    pair(&old[from..], &mut new[to..]);
}

fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or_default()
}

fn columns(indent: &str) -> usize {
    let width = |columns, letter| match letter {
        '\t' => columns / 4 * 4 + 4,
        _ => columns + 1,
    };
    indent.chars().fold(0, width)
}

fn trim(source: &str, range: Range<usize>) -> Range<usize> {
    let text = &source[range.clone()];
    let start = range.start + text.len() - text.trim_start().len();
    start..start + text.trim().len()
}

fn is_callout(line: &str) -> bool {
    line.starts_with("[!") && line.ends_with(']')
}

fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let letter = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = line.len() - line.trim_start_matches(letter).len();
    let fits = len >= 3 && !(letter == '`' && line[len..].contains('`'));
    fits.then_some(&line[..len])
}

fn closes(line: &str, source: &str) -> bool {
    let line = line.trim();
    fence(first_line(source)).is_some_and(|open| {
        line.starts_with(open) && line.trim_start_matches(&open[..1]).is_empty()
    })
}

fn is_divider(line: &str) -> bool {
    let line = line.trim();
    let sign = line.chars().next().filter(|c| matches!(c, '-' | '*' | '_'));
    sign.is_some_and(|sign| {
        line.chars().all(|c| c == sign || c == ' ') && line.matches(sign).count() >= 3
    })
}

/// Turns the line above into a heading.
fn is_underline(line: &str) -> bool {
    let line = line.trim();
    let all = |sign| line.len() > 1 && line.chars().all(|c| c == sign);
    all('=') || all('-')
}

fn heading(line: &str) -> Option<u8> {
    let level = line.len() - line.trim_start_matches('#').len();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' '))).then_some(level as u8)
}

/// The marker of a list item with the space after it, and what kind of item it is.
fn item(line: &str) -> Option<(usize, Kind)> {
    if let Some(rest) = line.strip_prefix(['-', '*', '+']) {
        let rest = match rest.strip_prefix(' ') {
            Some(rest) => rest,
            None => return rest.is_empty().then_some((1, Kind::Bullet)),
        };
        return Some(match rest.get(..3) {
            Some("[ ]") if rest[3..].is_empty() || rest[3..].starts_with(' ') => {
                (5 + usize::from(rest.len() > 3), Kind::Task(false))
            }
            Some("[x]" | "[X]") if rest[3..].is_empty() || rest[3..].starts_with(' ') => {
                (5 + usize::from(rest.len() > 3), Kind::Task(true))
            }
            _ => (2, Kind::Bullet),
        });
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let rest = line[digits..].strip_prefix(['.', ')'])?;
    let spaced = rest.is_empty() || rest.starts_with(' ');
    ((1..=9).contains(&digits) && spaced)
        .then_some((digits + 1 + usize::from(!rest.is_empty()), Kind::Number))
}

fn is_raw(line: &str) -> bool {
    let html = line.strip_prefix('<').is_some_and(|rest| {
        let name = rest.trim_start_matches(['/', '!']);
        let end = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        let after = end.and_then(|end| name[end..].chars().next());
        let named = name.starts_with(|c: char| c.is_ascii_alphabetic());
        (named && matches!(after, Some('>' | ' ' | '/') | None)) || rest.starts_with("!--")
    });
    let definition = line.starts_with('[')
        && line
            .find("]:")
            .is_some_and(|at| at > 1 && !line[1..at].contains(']'));
    html || definition
}

/// Whether a line is the start of a block even right below other words.
fn starts_block(line: &str, in_list: bool) -> bool {
    let line = line.trim_start();
    fence(line).is_some()
        || heading(line).is_some()
        || is_divider(line)
        || line.starts_with('>')
        || is_raw(line)
        || media::is(line.trim_end())
        || match item(line) {
            // A year at the start of a line is no list.
            Some((marker, Kind::Number)) => in_list || marker < 5,
            other => other.is_some(),
        }
}

/// How long the table is that a text starts with. In a list it is indented.
fn table(text: &str) -> Option<usize> {
    let first = first_line(text);
    let rule = first_line(text.get(first.len() + 1..)?).trim();
    if !rule.contains('|') || !rule.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
        return None;
    }
    let columns = rule.split('|').filter(|column| !column.trim().is_empty());
    if item(rule).is_some() && columns.count() < 2 {
        return None; // the next item of a list, about a bar
    }
    let indent = first.len() - first.trim_start_matches([' ', '\t']).len();
    let mut plain = String::new();
    for line in text.split('\n').take_while(|line| !line.trim().is_empty()) {
        let spaces = line.len() - line.trim_start_matches([' ', '\t']).len();
        plain.extend([&line[spaces.min(indent)..], "\n"]);
    }
    let rows = plain[..table::length(&plain)?].split('\n').count();
    Some(
        text.split('\n')
            .take(rows)
            .map(|line| line.len() + 1)
            .sum::<usize>()
            - 1,
    )
}

/// The first block of a text: its length, its kind and the length of its marker.
fn take(text: &str) -> (usize, Kind, usize) {
    let first = first_line(text).trim_end_matches('\r');
    let line = first.trim_start_matches([' ', '\t']);
    let lines = |keep: &mut dyn FnMut(&str) -> bool| {
        let mut len = first_line(text).len();
        while let Some(rest) = text[len..].strip_prefix('\n') {
            let next = first_line(rest);
            if !keep(next) {
                break;
            }
            len += 1 + next.len();
        }
        len
    };
    let one = first_line(text).len();
    if fence(line).is_some() {
        let mut open = true;
        let len = lines(&mut |next| std::mem::replace(&mut open, !closes(next, line)));
        return (len, Kind::Code, 0);
    }
    if let Some(len) = table(text) {
        return (len, Kind::Table, 0);
    }
    if is_divider(line) {
        return (one, Kind::Divider, 0);
    }
    if let Some(level) = heading(line) {
        let marker = (usize::from(level) + 1).min(line.len());
        return (one, Kind::Heading(level), marker);
    }
    if is_raw(line) {
        return (lines(&mut |next| !next.trim().is_empty()), Kind::Raw, 0);
    }
    if media::is(line.trim_end()) {
        return (one, Kind::Media, 0);
    }
    if let Some(rest) = line.strip_prefix('>') {
        let len = lines(&mut |next| next.trim_start().starts_with('>'));
        return (len, Kind::Quote, 1 + usize::from(rest.starts_with(' ')));
    }
    let (marker, kind) = item(line).unwrap_or((0, Kind::Text));
    let mut at = one;
    let mut underline = None;
    let len = lines(&mut |next| {
        if underline.is_some() || next.trim().is_empty() {
            return false;
        }
        if kind == Kind::Text && is_underline(next) {
            underline = Some(if next.trim().starts_with('=') { 1 } else { 2 });
            return true;
        }
        let rest = &text[at + 1..];
        at += 1 + next.len();
        !starts_block(next, kind.is_list()) && table(rest).is_none()
    });
    match underline {
        Some(level) => (len, Kind::Heading(level), 0),
        None => (len, kind, marker),
    }
}

/// Words that would start a block of another kind.
fn escape(line: &str, below: bool, marker: &str) -> String {
    let signs = line
        .chars()
        .all(|c| matches!(c, '-' | ':' | '|' | ' ' | '='))
        && !line.is_empty();
    if fence(line).is_some() || (is_divider(line) && !line.starts_with('-')) {
        let sign = line.chars().next().unwrap_or_default();
        let len = match fence(line) {
            Some(fence) => fence.len(),
            None => line.len(),
        };
        let escaped = line[..len].replace(sign, &format!("\\{sign}"));
        return escaped + &line[len..];
    }
    if let Some((_, Kind::Number)) = item(line) {
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    let first = !marker.is_empty() && !below;
    let task = first && matches!(line.get(..3), Some("[ ]" | "[x]" | "[X]"));
    let divides = first && is_divider(&format!("{marker} {line}"));
    let starts = heading(line).is_some()
        || item(line).is_some()
        || is_divider(line)
        || line.starts_with('>')
        || is_raw(line);
    match starts || task || divides || (below && signs) {
        true => format!("\\{line}"),
        false => line.to_string(),
    }
}
