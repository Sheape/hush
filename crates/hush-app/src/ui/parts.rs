use crate::theme::ActiveHush as _;
use gpui_kit::{
    component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex},
    prelude::*,
    *,
};

/// A small quiet label: a mode, a branch, a link. Click handlers, tooltips and an id
/// come from wrapping it in a `div().id(..)`.
#[derive(IntoElement)]
pub struct Chip {
    label: SharedString,
    icon: Option<Icon>,
    color: Option<Hsla>,
}

impl Chip {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            color: None,
        }
    }
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }
    /// Only for a status; see `ui::status::Tone`.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = self.color.unwrap_or(cx.theme().muted_foreground);
        let fill = self.color.map_or(cx.theme().muted, |c| c.opacity(0.14));
        h_flex()
            .flex_none()
            .max_w(px(220.))
            .h(px(20.))
            .px(px(6.))
            .gap_1()
            .rounded(px(5.))
            .bg(fill)
            .text_xs()
            .text_color(text)
            .children(self.icon.map(|icon| icon.with_size(px(12.))))
            .child(div().min_w_0().truncate().child(self.label))
    }
}

/// Names a group of things: quiet, sentence case, with room for a count or a button
/// at its right end.
#[derive(IntoElement)]
pub struct SectionHeader {
    title: SharedString,
    trailing: Vec<AnyElement>,
}

impl SectionHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            trailing: Vec::new(),
        }
    }
}

impl ParentElement for SectionHeader {
    /// Children go to the right end.
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.trailing.extend(elements);
    }
}

impl RenderOnce for SectionHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .w_full()
            .h(px(24.))
            .justify_between()
            .text_xs()
            .font_medium()
            .text_color(cx.hush().faint)
            .child(self.title)
            .child(h_flex().gap_1().children(self.trailing))
    }
}

/// A line between things on the same surface.
pub fn hairline(cx: &App) -> Div {
    div().flex_none().w_full().h(px(1.)).bg(cx.hush().hairline)
}
