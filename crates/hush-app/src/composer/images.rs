//! Pictures for a message: read and encoded in the background, shown as thumbnails.

use crate::ui::fmt;
use base64::Engine as _;
use gpui_kit::*;
use hush_protocol::ImageUpload;
use std::{path::PathBuf, sync::Arc};

/// All pictures of one message. A frame to the daemon holds 32 MB, and base64 adds a
/// third.
pub const LIMIT: usize = 20 << 20;

#[derive(Debug, Clone)]
pub struct Picture {
    pub image: Arc<Image>,
    pub upload: Arc<ImageUpload>,
}

impl Picture {
    pub fn size(&self) -> usize {
        self.image.bytes.len()
    }
}

/// Daemons take these four.
fn mime(format: ImageFormat) -> Option<&'static str> {
    Some(match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::Webp => "image/webp",
        _ => return None,
    })
}

/// By the first bytes: names lie, and a phone's photo may have none.
fn format(bytes: &[u8]) -> Option<ImageFormat> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, 0xff, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ImageFormat::Webp,
        _ => return None,
    })
}

/// Blocks. The error is for the user.
pub fn encode(image: Image) -> Result<Picture, String> {
    let mime = mime(image.format).ok_or("Only PNG, JPEG, GIF and WebP pictures can be sent.")?;
    check_size(image.bytes.len() as u64)?;
    let base64 = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
    Ok(Picture {
        image: Arc::new(image),
        upload: Arc::new(ImageUpload {
            mime: mime.into(),
            base64,
        }),
    })
}

/// Blocks.
pub fn read(path: PathBuf) -> Result<Picture, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let failed = |e: std::io::Error| format!("Could not read {name}: {e}");
    let file = std::fs::metadata(&path).map_err(failed)?;
    if !file.is_file() {
        return Err(format!("{name} is not a picture."));
    }
    check_size(file.len())?;
    let bytes = std::fs::read(&path).map_err(failed)?;
    let format =
        format(&bytes).ok_or_else(|| format!("{name} is not a PNG, JPEG, GIF or WebP picture."))?;
    encode(Image::from_bytes(format, bytes))
}

fn check_size(bytes: u64) -> Result<(), String> {
    if bytes > LIMIT as u64 {
        return Err(too_large());
    }
    Ok(())
}

pub fn too_large() -> String {
    format!(
        "A message holds {} of pictures at most.",
        fmt::bytes(LIMIT as u64)
    )
}
