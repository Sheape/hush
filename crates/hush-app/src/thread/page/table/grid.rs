pub use hush_protocol::page::table::{Align, length};
use hush_protocol::page::table::{rule_of, split};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    source: String,
    cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    rule: String,
    align: Vec<Align>,
    lines: Vec<Line>,
    ending: &'static str,
}

fn read_cells(line: &str, columns: usize) -> Vec<String> {
    let mut cells: Vec<_> = split(line).into_iter().map(unescape).collect();
    cells.resize(cells.len().max(columns), String::new());
    cells
}

const BREAKS: [&str; 3] = ["<br>", "<br/>", "<br />"];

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
