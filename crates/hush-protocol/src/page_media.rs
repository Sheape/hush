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
    /// A matching suffix and header are both required. Never infer executable content.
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

pub fn attachment_ids(markdown: &str) -> impl Iterator<Item = AttachmentId> + '_ {
    markdown
        .match_indices("](hush-media:")
        .filter_map(|(i, token)| {
            let tail = &markdown[i + token.len()..];
            if tail.as_bytes().get(36) != Some(&b')') {
                return None;
            }
            tail.get(..36)?.parse().ok()
        })
}
