use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

/// The kit's icons and hush's harness glyphs.
pub struct Assets;

macro_rules! glyphs {
    ($($name:literal),+) => {
        &[$((
            concat!("glyphs/", $name, ".svg"),
            include_bytes!(concat!("../assets/glyphs/", $name, ".svg")).as_slice(),
        )),+]
    };
}

const GLYPHS: &[(&str, &[u8])] = glyphs![
    "claude_code",
    "codex",
    "antigravity",
    "freehand",
    "open_code",
    "pi",
    "deep_seek"
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match GLYPHS.iter().find(|(name, _)| *name == path) {
            Some((_, svg)) => Ok(Some(Cow::Borrowed(svg))),
            None => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}
