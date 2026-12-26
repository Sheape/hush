use super::{Touch, copy_button};
use crate::toast;
use gpui_kit::{
    component::{
        Size,
        text::{TextView, TextViewState, TextViewStyle},
        tooltip::Tooltip,
    },
    prelude::*,
    *,
};
use hush_core::project::Link;

#[derive(IntoElement)]
pub struct Markdown {
    view: TextView,
    tinted: bool,
}

impl Markdown {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::from_view(TextView::markdown(id, text))
    }

    pub fn streaming(state: &Entity<TextViewState>) -> Self {
        Self::from_view(TextView::new(state).stream_fade(true))
    }

    pub fn tinted(mut self) -> Self {
        self.tinted = true;
        self
    }

    fn from_view(view: TextView) -> Self {
        let view = view
            .selectable(true)
            .image_source(|_| ImageSource::Custom(std::sync::Arc::new(|_, _| None)))
            .on_link_click(|url, _, _, cx| open_link(url, cx))
            .link_tooltip(|url, window, cx| Tooltip::new(url.clone()).build(window, cx))
            .code_block_actions(|block, _, cx| {
                copy_button("copy", Size::XSmall, cx).value(block.code())
            });
        Self {
            view,
            tinted: false,
        }
    }
}

impl RenderOnce for Markdown {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let small_headings = TextViewStyle::default().heading_font_size(|level, _| {
            px(if level == 1 {
                17.
            } else if level == 2 {
                15.
            } else {
                13.5
            })
        });
        let view = match self.tinted {
            true => self.view,
            false => self.view.style(small_headings),
        };
        div()
            .w_full()
            .min_w_0()
            .line_height(relative(1.55))
            .child(view)
    }
}

pub fn open_link(url: &str, cx: &mut App) {
    match Link::new(url, None) {
        Some(link) => match cx.try_global::<Touch>().cloned() {
            Some(touch) => (touch.open_url)(&link.url),
            None => cx.open_url(&link.url),
        },
        None => toast::failed(format!("Not a web address: {url}"), cx),
    }
}
