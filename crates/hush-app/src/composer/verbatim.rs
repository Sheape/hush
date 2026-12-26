//! Text an agent wants approved, exactly as it is: wrapped instead of cut off, and with
//! the characters that could hide something written out.

use crate::theme::ActiveHush as _;
use crate::ui::fmt;
use gpui_kit::{
    component::{ActiveTheme as _, scroll::ScrollableElement as _, v_flex},
    prelude::*,
    *,
};

/// Rows beyond this are only laid out when they are looked at.
const PLAIN: usize = 60;
/// A longer line is broken into several rows.
const ROW: usize = 2_000;

pub struct Verbatim {
    rows: Vec<SharedString>,
    lines: usize,
    list: ListState,
    scroll: ScrollHandle,
}

impl Verbatim {
    pub fn new(text: &str) -> Self {
        let text = text.trim_end();
        let mut rows = Vec::new();
        for line in text.split('\n') {
            let line: Vec<char> = spelled_out(line).chars().collect();
            if line.is_empty() {
                rows.push(SharedString::default());
            }
            rows.extend(
                line.chunks(ROW)
                    .map(|row| row.iter().collect::<String>().into()),
            );
        }
        Self {
            lines: text.split('\n').count(),
            list: ListState::new(rows.len(), ListAlignment::Top, px(200.)),
            scroll: ScrollHandle::new(),
            rows,
        }
    }

    /// Whether there is more of it than shows at once. Known once it has been laid out.
    pub fn scrolls(&self) -> bool {
        self.scroll.max_offset().y > px(1.) || self.rows.len() > PLAIN
    }

    pub fn render(
        &self,
        max_height: Pixels,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let rows = self.rows.clone();
        let more = self.scrolls();
        let body = v_flex()
            .id("verbatim")
            .test_support()
            .w_full()
            .px_3()
            .py_2()
            .font_family(theme.mono_font_family.clone())
            .text_size(theme.mono_font_size)
            .line_height(relative(1.5));
        let body = if rows.len() > PLAIN {
            let row = move |ix: usize, _: &mut Window, _: &mut App| {
                div().w_full().child(filled(&rows[ix])).into_any_element()
            };
            body.h(max_height)
                .child(list(self.list.clone(), row).size_full())
                .vertical_scrollbar(&self.list)
                .into_any_element()
        } else {
            if self.scroll.bounds().size.height == px(0.) {
                // Whether it all fits is known once it has been laid out.
                window.request_animation_frame();
            }
            div()
                .relative()
                .child(
                    body.max_h(max_height)
                        .track_scroll(&self.scroll)
                        .overflow_y_scroll()
                        .children(rows.iter().map(|row| div().flex_none().child(filled(row)))),
                )
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };
        v_flex()
            .w_full()
            .rounded(theme.radius)
            .bg(theme.sidebar)
            .overflow_hidden()
            .child(body)
            .when(more, |this| {
                let lines = fmt::plural(self.lines, "line");
                this.child(
                    div()
                        .px_3()
                        .py(px(3.))
                        .border_t_1()
                        .border_color(cx.hush().hairline)
                        .text_xs()
                        .text_color(cx.hush().waiting)
                        .child(format!("{lines}. Scroll to read all of it.")),
                )
            })
    }
}

/// An empty row would have no height.
fn filled(row: &SharedString) -> SharedString {
    if row.is_empty() {
        " ".into()
    } else {
        row.clone()
    }
}

/// Control characters, and those that reorder or hide text, as escapes.
pub fn spelled_out(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\t' => out.push_str("    "),
            '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{ad}'
            | '\u{e0000}'..='\u{e007f}' => out.extend(c.escape_unicode()),
            c if c.is_control() => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}
