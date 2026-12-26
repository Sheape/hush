//! Cells copied from a spreadsheet, or from another table on a page.

use super::{super::inline::Rich, grid};

/// `None` if it is only words, for one cell.
pub fn cells(text: &str) -> Option<Vec<Vec<String>>> {
    let table = text.trim();
    if grid::length(table) == Some(table.len()) {
        return Some(grid::Grid::read(table)?.shown());
    }
    let text = text.replace("\r\n", "\n");
    let rows = rows(text.strip_suffix('\n').unwrap_or(&text));
    let several = rows.len() > 1 || rows.iter().any(|row| row.len() > 1);
    let plain = |words: String| Rich::plain(words.trim()).write();
    several.then(|| {
        let rows = rows.into_iter();
        rows.map(|row| row.into_iter().map(plain).collect())
            .collect()
    })
}

fn rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![Vec::new()];
    let mut rest = text;
    loop {
        let (words, taken) = quoted(rest).unwrap_or_else(|| {
            let end = rest.find(['\t', '\n']).unwrap_or(rest.len());
            (rest[..end].to_string(), end)
        });
        rows.last_mut().expect("a row").push(words);
        rest = &rest[taken..];
        match rest.chars().next() {
            Some('\n') => rows.push(Vec::new()),
            Some(_) => {}
            None => return rows,
        }
        rest = &rest[1..];
    }
}

/// Spreadsheets put quotes around a cell with a line break or a tab in it, and double the
/// quotes that are inside.
fn quoted(text: &str) -> Option<(String, usize)> {
    let inner = text.strip_prefix('"')?;
    let mut words = String::new();
    let mut at = 0;
    loop {
        let next = at + inner[at..].find('"')?;
        words.push_str(&inner[at..next]);
        at = next + 1;
        if !inner[at..].starts_with('"') {
            break;
        }
        words.push('"');
        at += 1;
    }
    let ends = inner[at..].is_empty() || inner[at..].starts_with(['\t', '\n']);
    (ends && words.contains(['\t', '\n', '"'])).then_some((words, at + 1))
}
