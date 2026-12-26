//! A table as GitHub's Markdown has it. A line nobody changed is written as it was read.

/// Where the words of a column stand. `None` is as the reader likes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    /// As it was read. Empty if it has to be written again.
    source: String,
    /// As Markdown, without what only a table needs. Those past the last column are not
    /// shown, but kept.
    cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    rule: String,
    align: Vec<Align>,
    /// The first is the header.
    lines: Vec<Line>,
    ending: &'static str,
}

/// How long the table is that `text` starts with, without the line break after it.
pub fn length(text: &str) -> Option<usize> {
    let mut lines = text.split_inclusive('\n');
    let (head, rule) = (lines.next()?, lines.next()?);
    let columns = rule_of(bare(rule))?.len();
    if ends_table(bare(head)) || split(bare(head)).len() != columns {
        return None;
    }
    let mut end = head.len();
    let mut length = end + bare(rule).len();
    end += rule.len();
    for line in lines.take_while(|line| !ends_table(bare(line))) {
        length = end + bare(line).len();
        end += line.len();
    }
    Some(length)
}

fn bare(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// Whether a line is empty or starts something else.
fn ends_table(line: &str) -> bool {
    let words = line.trim_start_matches(' ');
    if words.trim().is_empty() || line.len() - words.len() > 3 || words.starts_with('\t') {
        return true;
    }
    let after = |marks: &[char]| words.trim_start_matches(marks);
    let spaced = |rest: &str| rest.is_empty() || rest.starts_with([' ', '\t']);
    let hashes = words.len() - after(&['#']).len();
    let digits = words.len() - words.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let break_of = |mark: char| {
        words.matches(mark).count() > 2
            && words.chars().all(|c| c == mark || c.is_ascii_whitespace())
    };
    words.starts_with('>')
        || words.starts_with("```")
        || words.starts_with("~~~")
        || (words.starts_with('<')
            && words[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c)))
        || ((1..=6).contains(&hashes) && spaced(&words[hashes..]))
        || (words.starts_with(['-', '*', '+']) && spaced(&words[1..]))
        || ((1..=9).contains(&digits)
            && words[digits..].starts_with(['.', ')'])
            && spaced(&words[digits + 1..]))
        || ['-', '*', '_'].into_iter().any(break_of)
}

/// The cells of a line as they are written.
fn split(line: &str) -> Vec<&str> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let mut cells = Vec::new();
    let (mut from, mut escaped) = (0, false);
    for (at, letter) in line.char_indices() {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '|' => {
                cells.push(line[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    if from < line.len() || cells.is_empty() {
        cells.push(line[from..].trim());
    }
    cells
}

/// The words of a line, with empty cells where it is too short.
fn read_cells(line: &str, columns: usize) -> Vec<String> {
    let mut cells: Vec<_> = split(line).into_iter().map(unescape).collect();
    cells.resize(cells.len().max(columns), String::new());
    cells
}

fn rule_of(line: &str) -> Option<Vec<Align>> {
    if !line.contains('|') || line.starts_with("    ") {
        return None;
    }
    let align = |cell: &str| {
        let dashes = cell.trim_matches(':');
        let colons = (cell.starts_with(':'), cell.ends_with(':'));
        let sides = usize::from(colons.0) + usize::from(colons.1);
        let plain = !dashes.is_empty() && dashes.bytes().all(|b| b == b'-');
        (plain && dashes.len() + sides == cell.len()).then_some(match colons {
            (false, false) => Align::None,
            (true, false) => Align::Left,
            (true, true) => Align::Center,
            (false, true) => Align::Right,
        })
    };
    split(line).into_iter().map(align).collect()
}

const BREAKS: [&str; 3] = ["<br>", "<br/>", "<br />"];

/// A cell without what only a table needs: a bar is escaped in it, in code as well, and a
/// line break is a tag.
fn unescape(cell: &str) -> String {
    let mut words = String::with_capacity(cell.len());
    let mut rest = cell;
    while let Some(letter) = rest.chars().next() {
        let tag = BREAKS.into_iter().find(|tag| {
            let start = rest.get(..tag.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(tag))
        });
        let taken = match (letter, tag) {
            ('<', Some(tag)) => {
                words.push('\n');
                tag.len()
            }
            ('\\', _) if rest[1..].starts_with('|') => {
                words.push('|');
                2
            }
            ('\\', _) => {
                let taken = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                words.push_str(&rest[..taken]);
                taken
            }
            ('`', _) => {
                let taken = code(rest);
                words.push_str(&rest[..taken].replace("\\|", "|"));
                taken
            }
            _ => {
                words.push(letter);
                letter.len_utf8()
            }
        };
        rest = &rest[taken..];
    }
    words
}

/// How long the code is that `text` starts with, or only its ticks if it does not end.
fn code(text: &str) -> usize {
    let run = |text: &str| text.len() - text.trim_start_matches('`').len();
    let ticks = run(text);
    let mut at = ticks;
    while let Some(next) = text[at..].find('`') {
        let found = run(&text[at + next..]);
        at += next + found;
        if found == ticks {
            return at;
        }
    }
    ticks
}

fn escape(words: &str) -> String {
    let mut cell = String::with_capacity(words.len());
    let mut escaped = false;
    for letter in words.trim().chars() {
        match letter {
            '\n' => cell.push_str("<br>"),
            '\r' => {}
            '|' if !escaped => cell.push_str("\\|"),
            _ => cell.push(letter),
        }
        escaped = letter == '\\' && !escaped;
    }
    cell
}

fn written<'a>(cells: impl Iterator<Item = &'a str>) -> String {
    cells.fold("|".into(), |line, cell| line + " " + cell + " |")
}

impl Grid {
    pub fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let (head, rule) = (lines.next()?, lines.next()?);
        let align = rule_of(rule)?;
        let line = |source: &str| Line {
            source: source.into(),
            cells: read_cells(source, align.len()),
        };
        Some(Self {
            rule: rule.into(),
            lines: std::iter::once(head).chain(lines).map(line).collect(),
            align,
            ending: if text.contains("\r\n") { "\r\n" } else { "\n" },
        })
    }

    pub fn blank(columns: usize, rows: usize) -> Self {
        let empty = Line {
            source: String::new(),
            cells: vec![String::new(); columns],
        };
        Self {
            rule: String::new(),
            align: vec![Align::None; columns],
            lines: vec![empty; rows],
            ending: "\n",
        }
    }

    pub fn write(&self) -> String {
        let line = |line: &Line| {
            if !line.source.is_empty() && read_cells(&line.source, self.columns()) == line.cells {
                return line.source.clone();
            }
            let cells: Vec<_> = line.cells.iter().map(|cell| escape(cell)).collect();
            written(cells.iter().map(String::as_str))
        };
        let rule = match rule_of(&self.rule).as_ref() == Some(&self.align) {
            true => self.rule.clone(),
            false => written(self.align.iter().map(|align| match align {
                Align::None => "---",
                Align::Left => ":---",
                Align::Center => ":---:",
                Align::Right => "---:",
            })),
        };
        let mut lines: Vec<_> = self.lines.iter().map(line).collect();
        lines.insert(1, rule);
        lines.join(self.ending)
    }

    pub fn columns(&self) -> usize {
        self.align.len()
    }
    /// With the header.
    pub fn rows(&self) -> usize {
        self.lines.len()
    }
    pub fn cell(&self, row: usize, column: usize) -> &str {
        &self.lines[row].cells[column]
    }
    pub fn set(&mut self, row: usize, column: usize, words: String) {
        self.lines[row].cells[column] = words;
    }
    pub fn align(&self, column: usize) -> Align {
        self.align[column]
    }
    pub fn set_align(&mut self, column: usize, align: Align) {
        self.align[column] = align;
    }
    /// Every cell in sight, the header first.
    pub fn shown(&self) -> Vec<Vec<String>> {
        let lines = self.lines.iter();
        lines
            .map(|line| line.cells[..self.columns()].to_vec())
            .collect()
    }
    pub fn is_empty(&self, row: usize) -> bool {
        self.lines[row]
            .cells
            .iter()
            .all(|cell| cell.trim().is_empty())
    }

    pub fn insert_row(&mut self, at: usize) {
        let columns = self.columns();
        let mut row = Self::blank(columns, 1).lines;
        self.lines.insert(at, row.remove(0));
    }
    pub fn remove_row(&mut self, at: usize) {
        self.lines.remove(at);
    }
    pub fn insert_column(&mut self, at: usize) {
        self.align.insert(at, Align::None);
        for line in &mut self.lines {
            line.source.clear();
            line.cells.insert(at, String::new());
        }
    }
    pub fn remove_column(&mut self, at: usize) {
        self.align.remove(at);
        for line in &mut self.lines {
            line.source.clear();
            line.cells.remove(at);
        }
    }

    /// Put what was copied elsewhere over the cells from here on, with room made for it.
    pub fn put(&mut self, row: usize, column: usize, copied: Vec<Vec<String>>) {
        let width = copied.iter().map(Vec::len).max().unwrap_or(0);
        while self.columns() < column + width {
            self.insert_column(self.columns());
        }
        while self.rows() < row + copied.len() {
            self.insert_row(self.rows());
        }
        for (down, cells) in copied.into_iter().enumerate() {
            for (right, words) in cells.into_iter().enumerate() {
                self.set(row + down, column + right, words);
            }
        }
    }
}
