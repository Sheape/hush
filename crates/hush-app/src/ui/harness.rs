use gpui_kit::{component::ActiveTheme as _, prelude::*, *};
use hush_core::harness::HarnessKind;

/// hush's own mark for a harness, not a vendor's logo. Show the harness's name on
/// hover, or beside it.
///
/// Two nested Cs, an open codex, a ball that floats, a pen stroke, open brackets, a
/// circle and its diameter, and water getting deeper.
#[derive(IntoElement)]
pub struct HarnessGlyph {
    kind: HarnessKind,
    size: Pixels,
    color: Option<Hsla>,
}

impl HarnessGlyph {
    /// 16 px, in the text colour of quiet things.
    pub fn new(kind: HarnessKind) -> Self {
        Self {
            kind,
            size: px(16.),
            color: None,
        }
    }
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = size.into();
        self
    }
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for HarnessGlyph {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        svg()
            .flex_none()
            .size(self.size)
            .path(format!("glyphs/{}.svg", self.kind.slug()))
            .text_color(self.color.unwrap_or(cx.theme().muted_foreground))
    }
}
