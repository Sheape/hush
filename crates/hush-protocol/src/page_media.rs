use hush_core::ids::AttachmentId;
use serde::{Deserialize, Serialize};

pub const CHUNK_BYTES: usize = 512 * 1024;
pub const MAX_ATTACHMENT_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_THREAD_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_ATTACHMENTS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: AttachmentId,
    pub name: String,
    pub kind: MediaKind,
    pub len: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    Html,
    File,
}

impl Attachment {
    pub fn start(name: String, len: u64) -> Result<Self, crate::Failure> {
        use crate::{ErrorCode, Failure};
        if len == 0 || len > MAX_ATTACHMENT_BYTES {
            return Err(Failure::new(
                ErrorCode::Invalid,
                "Choose a nonempty file up to 256 MiB.",
            ));
        }
        if name.trim().is_empty()
            || name.len() > 255
            || matches!(name.as_str(), "." | "..")
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
        {
            return Err(Failure::new(
                ErrorCode::Invalid,
                "Use a file name without a path.",
            ));
        }
        Ok(Self {
            id: AttachmentId::new(),
            name,
            len,
            kind: MediaKind::File,
        })
    }
}

impl MediaKind {
    pub fn detect(name: &str, header: &[u8]) -> Self {
        let Some((_, suffix)) = name.rsplit_once('.') else {
            return Self::File;
        };
        let starts = |pattern: &[u8]| header.starts_with(pattern);
        let riff = |kind: &[u8]| starts(b"RIFF") && header.get(8..12) == Some(kind);
        let brand = header
            .get(8..12)
            .filter(|_| header.get(4..8) == Some(b"ftyp"));
        match suffix.to_ascii_lowercase().as_str() {
            "png" if starts(b"\x89PNG\r\n\x1a\n") => Self::Image,
            "jpg" | "jpeg" if starts(b"\xff\xd8\xff") => Self::Image,
            "gif" if starts(b"GIF87a") || starts(b"GIF89a") => Self::Image,
            "webp" if riff(b"WEBP") => Self::Image,
            "mp4" | "m4v" | "mov"
                if matches!(
                    brand,
                    Some(b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1" | b"M4V " | b"qt  ")
                ) =>
            {
                Self::Video
            }
            "webm" if starts(b"\x1a\x45\xdf\xa3") && header.windows(4).any(|w| w == b"webm") => {
                Self::Video
            }
            "wav" if riff(b"WAVE") => Self::Audio,
            "mp3" if starts(b"ID3") || matches!(header, [0xff, b, ..] if b & 0xe6 == 0xe2) => {
                Self::Audio
            }
            "m4a" if matches!(brand, Some(b"M4A " | b"isom" | b"mp42")) => Self::Audio,
            "flac" if starts(b"fLaC") => Self::Audio,
            "ogg" | "opus"
                if starts(b"OggS")
                    && (header.windows(8).any(|w| w == b"OpusHead")
                        || header.windows(6).any(|w| w == b"vorbis")) =>
            {
                Self::Audio
            }
            "html" | "htm" => {
                let header = header
                    .strip_prefix(b"\xef\xbb\xbf")
                    .unwrap_or(header)
                    .trim_ascii_start();
                if [b"<!doctype html".as_slice(), b"<html"].iter().any(|p| {
                    header
                        .get(..p.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(p))
                        && header
                            .get(p.len())
                            .is_some_and(|c| *c == b'>' || c.is_ascii_whitespace())
                }) {
                    Self::Html
                } else {
                    Self::File
                }
            }
            _ => Self::File,
        }
    }
}

pub const MEDIA_SCHEME: &str = "hush-media:";

pub fn attachment_target(tail: &str) -> Option<(AttachmentId, &str)> {
    let inside = tail.strip_prefix("](")?.trim_start();
    let angled = inside.strip_prefix('<');
    let value = angled.unwrap_or(inside).strip_prefix(MEDIA_SCHEME)?;
    let end = value.find(|c: char| c.is_whitespace() || matches!(c, '>' | ')' | ']'))?;
    let (id, rest) = value.split_at(end);
    let id = id.parse().ok()?;
    let rest = if angled.is_some() {
        rest.strip_prefix('>')?
    } else {
        rest
    };
    let mut end = rest.trim_start();
    if let Some(quote @ ('"' | '\'')) = end.chars().next() {
        end = end[1..].split_once(quote)?.1.trim_start();
    }
    Some((id, end.strip_prefix(')')?))
}

pub enum MediaTarget<'a> {
    Stored(AttachmentId),
    Elsewhere(&'a str),
}

pub struct MediaLine<'a> {
    pub words: &'a str,
    pub target: MediaTarget<'a>,
    pub picture: bool,
    pub tail: &'a str,
}

impl<'a> MediaLine<'a> {
    pub fn read(text: &'a str) -> Option<Self> {
        let text = text.trim();
        let picture = text.starts_with('!');
        let rest = text.strip_prefix('!').unwrap_or(text).strip_prefix('[')?;
        let close = closing(rest)?;
        let (words, tail) = rest.split_at(close);
        let target = if let Some((id, "")) = attachment_target(tail) {
            MediaTarget::Stored(id)
        } else {
            let inside = tail.strip_prefix("](")?.strip_suffix(')')?;
            let address = address(inside)?;
            if !picture && !address.starts_with(MEDIA_SCHEME) {
                return None;
            }
            MediaTarget::Elsewhere(address)
        };
        (!text.contains('\n')).then_some(Self {
            words,
            target,
            picture,
            tail,
        })
    }
}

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

fn line_ids(line: &str) -> impl Iterator<Item = AttachmentId> + '_ {
    let mut chars = line.chars();
    let mut depth = 0;
    let mut ticks = 0;
    std::iter::from_fn(move || {
        loop {
            let tail = chars.as_str();
            match chars.next()? {
                '`' if depth == 0 => {
                    let rest = tail.trim_start_matches('`');
                    let width = tail.len() - rest.len();
                    if ticks == 0 {
                        ticks = width;
                    } else if ticks == width {
                        ticks = 0;
                    }
                    chars = rest.chars();
                }
                _ if ticks != 0 => {}
                '\\' => _ = chars.next(),
                '[' => depth += 1,
                ']' if depth > 0 => {
                    depth -= 1;
                    if depth == 0
                        && let Some((id, rest)) = attachment_target(tail)
                    {
                        chars = rest.chars();
                        return Some(id);
                    }
                }
                _ => {}
            }
        }
    })
}

pub fn attachment_ids(mut markdown: &str) -> impl Iterator<Item = AttachmentId> + '_ {
    if !markdown.contains(MEDIA_SCHEME) {
        markdown = "";
    }
    std::iter::from_fn(move || {
        while !markdown.is_empty() {
            let (len, kind, _) = crate::page::markdown::take(markdown);
            let (text, rest) = markdown.split_at(len);
            markdown = rest.strip_prefix('\n').unwrap_or(rest);
            if !kind.is_verbatim() && text.contains(MEDIA_SCHEME) {
                return Some(text);
            }
        }
        None
    })
    .flat_map(str::lines)
    .flat_map(line_ids)
}
