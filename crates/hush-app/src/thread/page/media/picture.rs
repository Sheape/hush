//! Pictures in memory. A photo of 5 MB is 200 MB once it is decoded, and an agent may write
//! anything, so both sizes are checked first, one is decoded at a time, and what is kept is
//! no larger than it is drawn.

use super::Media;
use gpui_kit::*;
use std::{io::Read as _, path::Path, sync::Arc};

/// Twice as wide as the page, for a dense screen.
const WIDEST: f64 = 1504.;
const TALLEST: f64 = 2256.;
/// 4 bytes each while it is decoded.
const MOST_PIXELS: u64 = 50_000_000;
/// All frames of an animation, which stay in memory.
const MOST_MOVING: u64 = 64 << 20;
const LONGEST_MOVING_SIDE: u32 = 8192;
const MOST_BYTES: u64 = 64 << 20;
const TOO_LARGE: &str = "This picture is too large to show here. Open it instead.";
/// Of all pictures that were drawn. Those out of view go first.
const KEPT: usize = 160 << 20;

/// Decoding takes far more than what is kept, so it happens one after the other.
static DECODING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    /// As it is stored, turned the right way up.
    pub size: Size<f32>,
    /// It would move, but does not here.
    pub still: bool,
}

impl Picture {
    pub fn bytes(&self) -> usize {
        let frames = 0..self.image.frame_count();
        frames
            .filter_map(|at| self.image.as_bytes(at))
            .map(<[u8]>::len)
            .sum()
    }
}

/// For the background. The error is for the user.
pub async fn read(path: Arc<Path>, svg: SvgRenderer) -> Result<Picture, SharedString> {
    let _alone = DECODING.lock().await;
    let failed =
        |e: std::io::Error| SharedString::from(format!("Could not read the picture: {e}."));
    let file = std::fs::File::open(&path).map_err(failed)?;
    let len = file.metadata().map_err(failed)?.len();
    if len > MOST_BYTES {
        return Err(TOO_LARGE.into());
    }
    let mut bytes = Vec::with_capacity(len as usize + 1);
    file.take(MOST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    decode(bytes, svg)
}

pub fn decode(mut bytes: Vec<u8>, svg: SvgRenderer) -> Result<Picture, SharedString> {
    if bytes.len() as u64 > MOST_BYTES {
        return Err(TOO_LARGE.into());
    }
    let Some(measured) = measure(&bytes) else {
        return Err("This kind of picture cannot be shown here. Open it instead.".into());
    };
    let pixels = u64::from(measured.width) * u64::from(measured.height);
    if pixels == 0 || pixels > MOST_PIXELS {
        return Err(TOO_LARGE.into());
    }
    let moving = measured.frames > 1;
    let still = moving
        && (measured.width.max(measured.height) > LONGEST_MOVING_SIDE
            || pixels.saturating_mul(4 * measured.frames) > MOST_MOVING);
    if still {
        let Some(first) = measured.first_frame else {
            return Err("This animation is too large to show here. Open it instead.".into());
        };
        bytes.truncate(first);
        bytes.push(GIF_END);
    }
    let broken = |_| SharedString::from("This picture is damaged and cannot be shown.");
    let image = Image::from_bytes(measured.format, bytes)
        .to_image_data(svg.clone())
        .map_err(broken)?;
    let size = image.size(0).map(|side| side.0 as f32);
    let image = match image.frame_count() {
        1 => match smaller(&image) {
            // The kit makes pictures only from files, and this is the plainest one.
            Some(pam) => {
                drop(image);
                let small = Image::from_bytes(ImageFormat::Pnm, pam);
                small.to_image_data(svg).map_err(broken)?
            }
            None => image,
        },
        _ => image,
    };
    Ok(Picture { image, size, still })
}

pub struct Measured {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    /// Where the first frame of a GIF ends.
    first_frame: Option<usize>,
}

const GIF_END: u8 = 0x3b;

/// What a file says about itself, without decoding it. Names are not asked.
pub fn measure(bytes: &[u8]) -> Option<Measured> {
    let found = |format, width, height| Measured {
        format,
        width,
        height,
        frames: 1,
        first_frame: None,
    };
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(found(
            ImageFormat::Png,
            big(bytes, 16, 4)?,
            big(bytes, 20, 4)?,
        )),
        [0xff, 0xd8, 0xff, ..] => {
            let (width, height) = jpeg(bytes)?;
            Some(found(ImageFormat::Jpeg, width, height))
        }
        [b'G', b'I', b'F', b'8', ..] => {
            let (frames, first_frame) = gif(bytes).unwrap_or((1, None));
            Some(Measured {
                frames,
                first_frame,
                ..found(ImageFormat::Gif, little(bytes, 6, 2)?, little(bytes, 8, 2)?)
            })
        }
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
        ] => {
            let (width, height, frames) = webp(bytes)?;
            Some(Measured {
                frames,
                ..found(ImageFormat::Webp, width, height)
            })
        }
        _ => None,
    }
}

fn big(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + len)?;
    Some(bytes.iter().fold(0, |n, byte| n << 8 | u32::from(*byte)))
}

fn little(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + len)?;
    Some(
        bytes
            .iter()
            .rev()
            .fold(0, |n, byte| n << 8 | u32::from(*byte)),
    )
}

fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        match *bytes.get(at + 1)? {
            0xff => at += 1,
            0x01 | 0xd0..=0xd8 => at += 2,
            0xc4 | 0xc8 | 0xcc | 0x00..=0xbf | 0xd9.. => {
                at += 2 + (big(bytes, at + 2, 2)? as usize).max(2);
            }
            _ => return Some((big(bytes, at + 7, 2)?, big(bytes, at + 5, 2)?)),
        }
    }
}

fn table(flags: u8) -> usize {
    match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    }
}

/// How many frames, and where the first one ends.
fn gif(bytes: &[u8]) -> Option<(u64, Option<usize>)> {
    let (mut frames, mut first) = (0, None);
    let mut at = 13 + table(*bytes.get(10)?);
    // One that is cut short still has the frames before that.
    while let Some(block) = bytes.get(at) {
        at += match block {
            0x21 => 2,
            0x2c => match bytes.get(at + 9) {
                Some(flags) => 11 + table(*flags),
                None => break,
            },
            _ => break,
        };
        while let Some(len) = bytes.get(at) {
            at += 1 + usize::from(*len);
            if *len == 0 {
                break;
            }
        }
        if *block == 0x2c {
            frames += 1;
            first.get_or_insert(at.min(bytes.len()));
        }
    }
    Some((frames, first))
}

fn webp(bytes: &[u8]) -> Option<(u32, u32, u64)> {
    match bytes.get(12..16)? {
        b"VP8 " => Some((
            little(bytes, 26, 2)? & 0x3fff,
            little(bytes, 28, 2)? & 0x3fff,
            1,
        )),
        b"VP8L" => {
            let sides = little(bytes, 21, 4)?;
            Some(((sides & 0x3fff) + 1, (sides >> 14 & 0x3fff) + 1, 1))
        }
        b"VP8X" => {
            let mut frames = 0;
            let mut at = 12;
            while let (Some(name), Some(len)) = (bytes.get(at..at + 4), little(bytes, at + 4, 4)) {
                frames += u64::from(name == b"ANMF");
                at += 8 + len as usize + len as usize % 2;
            }
            Some((
                little(bytes, 24, 3)? + 1,
                little(bytes, 27, 3)? + 1,
                frames.max(1),
            ))
        }
        _ => None,
    }
}

/// The picture as a PAM file no larger than it is drawn, or `None` if it is small already.
fn smaller(image: &RenderImage) -> Option<Vec<u8>> {
    let from = image.size(0).map(|side| side.0 as usize);
    let (width, height) = (from.width as f64, from.height as f64);
    let by = (width / WIDEST).max(height / TALLEST);
    if by <= 1. {
        return None;
    }
    let to = size(
        (width / by).round().max(1.) as usize,
        (height / by).round().max(1.) as usize,
    );
    let header = format!(
        "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
        to.width, to.height
    );
    let mut out = header.into_bytes();
    out.reserve_exact(to.width * to.height * 4);
    shrink(image.as_bytes(0)?, from, to, &mut out);
    Some(out)
}

/// Every new pixel is the mean of all it covers, so that text in a screenshot stays legible.
/// Takes BGRA, as the kit has it, and gives RGBA, as files do.
fn shrink(pixels: &[u8], from: Size<usize>, to: Size<usize>, out: &mut Vec<u8>) {
    /// Which old pixels a new one covers, and how much of each.
    fn shares(old: usize, new: usize, at: usize) -> impl Iterator<Item = (usize, f32)> + Clone {
        let step = old as f64 / new as f64;
        let (start, end) = (at as f64 * step, ((at + 1) as f64 * step).min(old as f64));
        (start as usize..(end.ceil() as usize).min(old)).map(move |pixel| {
            let covered = end.min(pixel as f64 + 1.) - start.max(pixel as f64);
            (pixel, covered as f32)
        })
    }
    let columns: Vec<_> = (0..to.width)
        .map(|x| shares(from.width, to.width, x))
        .collect();
    let covers = (from.width * from.height) as f32 / (to.width * to.height) as f32;
    let mut row = vec![[0f32; 4]; to.width];
    for y in 0..to.height {
        row.fill([0.; 4]);
        for (old, down) in shares(from.height, to.height, y) {
            let line = &pixels[old * from.width * 4..][..from.width * 4];
            for (sum, columns) in row.iter_mut().zip(&columns) {
                for (x, across) in columns.clone() {
                    let pixel = &line[x * 4..][..4];
                    // What cannot be seen has no say in the colour.
                    let share = down * across * f32::from(pixel[3]);
                    for colour in 0..3 {
                        sum[colour] += share * f32::from(pixel[colour]);
                    }
                    sum[3] += share;
                }
            }
        }
        for [blue, green, red, alpha] in &row {
            let of = alpha.max(f32::MIN_POSITIVE);
            let colour = |sum: &f32| (sum / of).round().clamp(0., 255.) as u8;
            let alpha = (alpha / covers).round().clamp(0., 255.) as u8;
            out.extend([colour(red), colour(green), colour(blue), alpha]);
        }
    }
}

/// Every picture in memory, the one drawn longest ago first.
#[derive(Default)]
struct Kept(Vec<(WeakEntity<Media>, usize)>);
impl Global for Kept {}

/// `media` has a new picture. Others that are out of view give theirs up if it is too much.
pub fn keep(media: &Entity<Media>, bytes: usize, cx: &mut App) {
    let kept = &mut cx.default_global::<Kept>().0;
    let this = media.downgrade();
    kept.retain(|(other, _)| *other != this && other.upgrade().is_some());
    kept.push((this, bytes));
    let mut total: usize = kept.iter().map(|(_, bytes)| bytes).sum();
    if total <= KEPT {
        return;
    }
    let mut gone = Vec::new();
    for (other, bytes) in kept.clone() {
        if total <= KEPT {
            break;
        }
        let out_of_view = other.update(cx, |other, cx| other.forget_picture(cx));
        if out_of_view.unwrap_or(true) {
            total -= bytes;
            gone.push(other);
        }
    }
    let kept = &mut cx.default_global::<Kept>().0;
    kept.retain(|(other, _)| !gone.contains(other));
}
