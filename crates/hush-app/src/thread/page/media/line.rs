use hush_core::ids::AttachmentId;
use hush_protocol::page::{MEDIA_SCHEME, MediaLine, MediaTarget};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Stored(AttachmentId),
    Elsewhere(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub words: String,
    pub target: Target,
    picture: bool,
    tail: String,
}

impl Line {
    pub fn read(text: &str) -> Option<Self> {
        let line = MediaLine::read(text)?;
        Some(Self {
            words: plain(line.words),
            target: match line.target {
                MediaTarget::Stored(id) => Target::Stored(id),
                MediaTarget::Elsewhere(address) => Target::Elsewhere(address.into()),
            },
            picture: line.picture,
            tail: line.tail.into(),
        })
    }

    pub fn stored(words: &str, id: AttachmentId, picture: bool) -> Self {
        Self {
            words: words.into(),
            target: Target::Stored(id),
            picture,
            tail: format!("]({MEDIA_SCHEME}{id})"),
        }
    }

    pub fn write(&self) -> String {
        let bang = if self.picture { "!" } else { "" };
        format!("{bang}[{}{}", escaped(&self.words), self.tail)
    }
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
