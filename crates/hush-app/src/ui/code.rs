use super::{copy_button, fmt, is_touch};
use crate::theme::ActiveHush as _;
use gpui_kit::{
    component::{ActiveTheme as _, Size},
    prelude::*,
    *,
};

/// Lines shown of a long output. The end is what matters.
const SHOWN: usize = 200;

/// Text as a program printed it: a command, its output, a file. Shows the end of long
/// text; the copy button takes all of it. For highlighted code use a fenced block in
/// [`super::Markdown`].
#[derive(IntoElement)]
pub struct CodeBlock {
    id: ElementId,
    text: SharedString,
    max_height: Pixels,
}

impl CodeBlock {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            max_height: px(280.),
        }
    }
    pub fn max_height(mut self, height: impl Into<Pixels>) -> Self {
        self.max_height = height.into();
        self
    }
}

impl RenderOnce for CodeBlock {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = self.text.trim_end();
        let start = text
            .rmatch_indices('\n')
            .nth(SHOWN - 1)
            .map_or(0, |(at, _)| at + 1);
        let hidden = text[..start].matches('\n').count();
        let shown = without_escapes(&text[start..]);
        let group = SharedString::from(format!("code-{}", self.id));
        div()
            .relative()
            .group(group.clone())
            .w_full()
            .rounded(cx.theme().radius)
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .id(self.id)
                    .max_h(self.max_height)
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(cx.theme().mono_font_size)
                    .line_height(relative(1.5))
                    .when(hidden > 0, |this| {
                        let lines = fmt::plural(hidden, "earlier line");
                        this.child(div().text_color(cx.hush().faint).child(lines))
                    })
                    .child(shown),
            )
            .child(
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    // Nothing hovers over a touch screen.
                    .when(!is_touch(cx), |this| {
                        this.invisible().group_hover(group, |this| this.visible())
                    })
                    .child(copy_button("copy", Size::XSmall, cx).value(self.text)),
            )
    }
}

/// Drops terminal colours and cursor movements, and what a progress bar overwrote.
pub(crate) fn without_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut line = 0;
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']') => while chars.next().is_some_and(|c| c != '\u{7}' && c != '\\') {},
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.truncate(line),
            '\n' => {
                out.push(c);
                line = out.len();
            }
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}
