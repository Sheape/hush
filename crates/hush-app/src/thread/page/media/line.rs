//! The Markdown of a file on the page: a picture, or a link to something stored with it.

use hush_core::ids::AttachmentId;

pub const SCHEME: &str = "hush-media:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Kept by the thread's own machine.
    Stored(AttachmentId),
    /// Anything else, such as a web address. It is named and never loaded.
    Elsewhere(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub words: String,
    pub target: Target,
    /// Whether it starts with `!`.
    picture: bool,
    /// From the closing bracket on, kept as it was written.
    tail: String,
}

impl Line {
    pub fn read(text: &str) -> Option<Self> {
        let text = text.trim();
        let picture = text.starts_with('!');
        let rest = text.strip_prefix('!').unwrap_or(text).strip_prefix('[')?;
        let close = closing(rest)?;
        let (words, tail) = rest.split_at(close);
        let inside = tail.strip_prefix("](")?.strip_suffix(')')?;
        let address = address(inside)?;
        let target = match address.strip_prefix(SCHEME) {
            Some(id) => match id.parse() {
                Ok(id) => Target::Stored(id),
                Err(_) => Target::Elsewhere(address.into()),
            },
            None if picture => Target::Elsewhere(address.into()),
            None => return None,
        };
        (!text.contains('\n')).then(|| Self {
            words: plain(words),
            target,
            picture,
            tail: tail.into(),
        })
    }

    /// A file just added. One that is only offered is a link, the others are shown.
    pub fn stored(words: &str, id: AttachmentId, picture: bool) -> Self {
        Self {
            words: words.into(),
            target: Target::Stored(id),
            picture,
            tail: format!("]({SCHEME}{id})"),
        }
    }

    pub fn write(&self) -> String {
        let bang = if self.picture { "!" } else { "" };
        format!("{bang}[{}{}", escaped(&self.words), self.tail)
    }
}

/// Where the bracket that is already open closes.
fn closing(text: &str) -> Option<usize> {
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

/// The address between the parentheses. There may be a title after it, and nothing else:
/// `a) and (b` is two links with words between them.
fn address(inside: &str) -> Option<&str> {
    let inside = inside.trim();
    let (address, title) = match inside.strip_prefix('<') {
        Some(rest) => rest.split_once('>')?,
        None => inside.split_at(inside.find(char::is_whitespace).unwrap_or(inside.len())),
    };
    let mut depth = 0;
    for c in address.chars() {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        if depth < 0 {
            return None;
        }
    }
    let title = title.trim();
    let quoted = ['"', '\''].iter().any(|quote| {
        let words = title
            .strip_prefix(*quote)
            .and_then(|t| t.strip_suffix(*quote));
        words.is_some_and(|words| !words.contains(*quote))
    });
    (!address.is_empty() && depth == 0 && (title.is_empty() || quoted)).then_some(address)
}

fn plain(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    let mut chars = words.chars().peekable();
    while let Some(c) = chars.next() {
        match c == '\\' && chars.peek().is_some_and(char::is_ascii_punctuation) {
            true => out.extend(chars.next()),
            false => out.push(c),
        }
    }
    out
}

fn escaped(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    for c in words.chars() {
        match c {
            '\\' | '[' | ']' | '`' | '<' => out.extend(['\\', c]),
            '\n' | '\r' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}
