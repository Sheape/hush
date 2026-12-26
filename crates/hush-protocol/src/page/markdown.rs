use super::MediaLine;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Text,
    Heading(u8),
    Bullet,
    Number,
    Task(bool),
    Quote,
    Code,
    Raw,
    Divider,
    Table,
    Media,
}

impl Kind {
    pub fn is_list(self) -> bool {
        matches!(self, Self::Bullet | Self::Number | Self::Task(_))
    }

    pub fn has_words(self) -> bool {
        !matches!(self, Self::Divider | Self::Table | Self::Media)
    }

    pub fn is_rich(self) -> bool {
        self.has_words() && !self.is_verbatim()
    }

    pub fn is_verbatim(self) -> bool {
        matches!(self, Self::Code | Self::Raw)
    }
}

pub fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or_default()
}

pub fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let letter = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = line.len() - line.trim_start_matches(letter).len();
    let fits = len >= 3 && !(letter == '`' && line[len..].contains('`'));
    fits.then_some(&line[..len])
}

pub fn closes(line: &str, source: &str) -> bool {
    fence(first_line(source)).is_some_and(|open| closes_fence(line, open))
}

fn closes_fence(line: &str, open: &str) -> bool {
    let line = line.trim();
    line.starts_with(open) && line.trim_start_matches(&open[..1]).is_empty()
}

pub(super) fn closing_bracket(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => _ = chars.next(),
            '[' => depth += 1,
            ']' if depth == 0 => return Some(at),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

pub fn is_raw(line: &str) -> bool {
    let html = line.strip_prefix('<').is_some_and(|rest| {
        let name = rest.trim_start_matches(['/', '!']);
        let end = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        let after = end.and_then(|end| name[end..].chars().next());
        let named = name.starts_with(|c: char| c.is_ascii_alphabetic());
        (named && matches!(after, Some('>' | ' ' | '/') | None)) || rest.starts_with("!--")
    });
    let definition = line.strip_prefix('[').is_some_and(|label| {
        closing_bracket(label).is_some_and(|end| end > 0 && label[end..].starts_with("]:"))
    });
    html || definition
}

fn table_block(text: &str) -> Option<usize> {
    let first = first_line(text);
    let rule = first_line(text.get(first.len() + 1..)?).trim();
    if !rule.contains('|') || !rule.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
        return None;
    }
    let columns = rule.split('|').filter(|column| !column.trim().is_empty());
    if item(rule).is_some() && columns.count() < 2 {
        return None;
    }
    let indent = first.len() - first.trim_start_matches([' ', '\t']).len();
    let len = super::table::indented_length(text, indent)?;
    Some(len + usize::from(text[len..].starts_with('\r')))
}

pub fn is_divider(line: &str) -> bool {
    let line = line.trim();
    let sign = line.chars().next().filter(|c| matches!(c, '-' | '*' | '_'));
    sign.is_some_and(|sign| {
        line.chars().all(|c| c == sign || c == ' ') && line.matches(sign).count() >= 3
    })
}

pub fn is_underline(line: &str) -> bool {
    let line = line.trim();
    let all = |sign| line.len() > 1 && line.chars().all(|c| c == sign);
    all('=') || all('-')
}

pub fn heading(line: &str) -> Option<u8> {
    let level = line.len() - line.trim_start_matches('#').len();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' '))).then_some(level as u8)
}

pub fn item(line: &str) -> Option<(usize, Kind)> {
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

pub fn starts_block(line: &str, in_list: bool) -> bool {
    let line = line.trim_start();
    fence(line).is_some()
        || heading(line).is_some()
        || is_divider(line)
        || line.starts_with('>')
        || is_raw(line)
        || MediaLine::read(line).is_some()
        || match item(line) {
            Some((marker, Kind::Number)) => in_list || marker < 5,
            other => other.is_some(),
        }
}

pub fn take(text: &str) -> (usize, Kind, usize) {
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
    if line.trim().is_empty() {
        return (one, Kind::Text, 0);
    }
    if let Some(open) = fence(line) {
        let mut reading = true;
        let len = lines(&mut |next| std::mem::replace(&mut reading, !closes_fence(next, open)));
        return (len, Kind::Code, 0);
    }
    if let Some(len) = table_block(text) {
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
    if MediaLine::read(line).is_some() {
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
        !starts_block(next, kind.is_list()) && table_block(rest).is_none()
    });
    match underline {
        Some(level) => (len, Kind::Heading(level), 0),
        None => (len, kind, marker),
    }
}
