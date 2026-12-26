//! Choosing a message with the keys, to copy it.

use super::{Transcript, draw, find, rows::What};
use crate::{bind, fleet::FleetExt as _};
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, live_region::LiveRegion},
    prelude::*,
    *,
};
use hush_core::{ids::ItemId, transcript::ItemBody};

actions!(pick_message, [Earlier, Later, Copy, Leave]);

pub const CONTEXT: &str = "PickMessage";

pub fn init(cx: &mut App) {
    bind("up", Earlier, Some(CONTEXT), cx);
    bind("down", Later, Some(CONTEXT), cx);
    bind("enter", Copy, Some(CONTEXT), cx);
    bind("secondary-c", Copy, Some(CONTEXT), cx);
    bind("escape", Leave, Some(CONTEXT), cx);
}

pub struct Picked {
    pub item: ItemId,
    focus: FocusHandle,
    /// What had the focus before.
    back: Option<FocusHandle>,
    /// The end was followed, and is again afterwards.
    followed: bool,
    _blur: Subscription,
}

impl Transcript {
    /// Mark the latest message, or the first on screen of a reader further up, and let
    /// the keys move the mark.
    pub fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scroller = self.scroller.read(cx);
        let (up, top) = (scroller.is_scrolled_up(), scroller.logical_scroll_top());
        let mut below = top.item_ix..self.rows.len();
        let mut all = (0..self.rows.len()).rev();
        let at = match up {
            true => below.find(|at| self.is_message(*at, cx)),
            false => None,
        };
        let Some(at) = at.or_else(|| all.find(|at| self.is_message(*at, cx))) else {
            return crate::toast::failed("There is no message to copy yet.", cx);
        };
        let focus = cx.focus_handle();
        let back = match self.picked.take() {
            Some(picked) => picked.back,
            None => window.focused(cx),
        };
        focus.focus(window, cx);
        self.picked = Some(Picked {
            item: self.rows[at].key.item,
            back,
            followed: !up,
            _blur: cx.on_blur(&focus, window, |this, _, cx| {
                this.picked = None;
                cx.notify();
            }),
            focus,
        });
        cx.notify();
    }

    fn is_message(&self, at: usize, cx: &App) -> bool {
        let row = &self.rows[at];
        let fleet = cx.fleet();
        let items = fleet.transcript(self.thread).map(|t| &t.items[..]);
        let item = items.and_then(|items| find(items, row.key.item));
        let text = item.is_some_and(|item| {
            matches!(item.body, ItemBody::Text { .. } | ItemBody::Prompt { .. })
        });
        text && matches!(row.what, What::Item)
    }

    fn step(&mut self, later: bool, cx: &mut Context<Self>) {
        let Some(picked) = &self.picked else { return };
        let now = self.rows.partition_point(|row| row.key.item < picked.item);
        let next = if later {
            (now + 1..self.rows.len()).find(|at| self.is_message(*at, cx))
        } else {
            (0..now).rev().find(|at| self.is_message(*at, cx))
        };
        let Some(next) = next else { return };
        if let Some(picked) = &mut self.picked {
            picked.item = self.rows[next].key.item;
        }
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_item(next, cx));
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = self.picked.take() else {
            return;
        };
        match picked.back {
            Some(back) => back.focus(window, cx),
            None => window.blur(cx),
        }
        if picked.followed {
            self.jump_to_latest(cx);
        }
        cx.notify();
    }

    fn copy_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.picked.as_ref().and_then(|p| self.text_of(p.item, cx));
        self.leave(window, cx);
        if let Some(text) = text {
            draw::copy(text, cx);
        }
    }

    /// While a message is being picked: takes the keys and says which there are.
    pub(super) fn picking(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picked = self.picked.as_ref()?;
        let text = self.text_of(picked.item, cx).unwrap_or_default();
        let spoken: String = text.chars().take(200).collect();
        let keys = "Arrow keys choose a message, Enter copies it, Esc goes back";
        Some(
            h_flex()
                .id("pick-message")
                .test_support()
                .key_context(CONTEXT)
                .track_focus(&picked.focus)
                .on_action(cx.listener(|this, _: &Earlier, _, cx| this.step(false, cx)))
                .on_action(cx.listener(|this, _: &Later, _, cx| this.step(true, cx)))
                .on_action(cx.listener(|this, _: &Copy, window, cx| this.copy_picked(window, cx)))
                .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
                .absolute()
                .top_2()
                .left_0()
                .right_0()
                .justify_center()
                .child(
                    div()
                        .px_3()
                        .py(px(3.))
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().ring)
                        .shadow_md()
                        .bg(cx.theme().popover)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(keys),
                )
                .child(
                    LiveRegion::new("picked", spoken)
                        .absolute()
                        .size_0()
                        .overflow_hidden(),
                )
                .into_any_element(),
        )
    }
}
