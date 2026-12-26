#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

pub fn length(text: &str) -> Option<usize> {
    indented_length(text, 0)
}

pub(super) fn indented_length(text: &str, indent: usize) -> Option<usize> {
    let dedent = |line: &str| {
        let spaces = line.len() - line.trim_start_matches([' ', '\t']).len();
        spaces.min(indent)
    };
    let mut lines = text.split_inclusive('\n');
    let (head, rule) = (lines.next()?, lines.next()?);
    let columns = rule_of(bare(&rule[dedent(rule)..]))?.len();
    let header = bare(&head[dedent(head)..]);
    if ends_table(header) || split(header).len() != columns {
        return None;
    }
    let mut end = head.len();
    let mut length = end + bare(rule).len();
    end += rule.len();
    for line in lines.take_while(|line| !ends_table(bare(&line[dedent(line)..]))) {
        length = end + bare(line).len();
        end += line.len();
    }
    Some(length)
}

fn bare(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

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

pub fn split(line: &str) -> Vec<&str> {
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

pub fn rule_of(line: &str) -> Option<Vec<Align>> {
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
