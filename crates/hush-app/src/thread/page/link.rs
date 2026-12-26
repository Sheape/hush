//! Where the user writes what words link to.

use super::{
    ThreadPage,
    inline::Mark,
    rich_text::{RichText, address_of},
};
use crate::{
    shell::chrome::Glass as _,
    ui::{ForFingers as _, open_link},
};
use gpui_kit::{
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Escape, Input, InputEvent, InputState},
    },
    prelude::*,
    *,
};
use std::ops::Range;

pub struct Link {
    field: Entity<RichText>,
    words: Range<usize>,
    address: Entity<InputState>,
    known: bool,
    _events: Subscription,
}

impl Link {
    pub fn is_for(&self, field: &Entity<RichText>) -> bool {
        self.field == *field
    }

    pub fn words(&self) -> Range<usize> {
        self.words.clone()
    }
}

impl ThreadPage {
    /// For what is selected, or the link the caret is in. Returns whether there is one.
    pub(super) fn open_link_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.field().filter(|_| self.is_writing(cx)) else {
            return false;
        };
        let known = field.read(cx).link(cx);
        let (words, address) = match &known {
            Some((words, address)) => (words.clone(), address_of(address).to_string()),
            None => (field.read(cx).selection(cx), String::new()),
        };
        if words.is_empty() || field.read(cx).look() == super::rich_text::Look::Code {
            return false;
        }
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste a web address")
                .default_value(address)
        });
        let _events = cx.subscribe_in(&address, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.set_link(true, window, cx);
            }
        });
        address.update(cx, |address, cx| address.focus(window, cx));
        self.menu = None;
        self.link = Some(Link {
            field,
            words,
            address,
            known: known.is_some(),
            _events,
        });
        self.mark(cx);
        cx.notify();
        true
    }

    pub(super) fn dismiss_link(&mut self, cx: &mut Context<Self>) -> Option<Link> {
        let link = self.link.take()?;
        self.mark(cx);
        Some(link)
    }

    fn set_link(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = self.dismiss_link(cx) else {
            return;
        };
        let address = whole(&link.address.read(cx).value());
        link.field.update(cx, |field, cx| {
            // Someone may have changed the words meanwhile.
            if link.words.end <= field.rich().text.len() {
                let on = on && !address.is_empty();
                field.set_mark(link.words.clone(), Mark::Link(address), on, window, cx);
                field.select(link.words.end..link.words.end, cx);
            }
            field.focus(window, cx);
        });
        cx.notify();
    }

    fn close_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::ui::is_touch(cx) {
            self.touch_back(window, cx);
            return;
        }
        if let Some(link) = self.dismiss_link(cx) {
            link.field.update(cx, |field, cx| field.focus(window, cx));
            cx.notify();
        }
    }

    pub(super) fn link_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let link = self.link.as_ref()?;
        let touch = crate::ui::is_touch(cx);
        let button = |id: &'static str, icon, label: &'static str| {
            Button::new(id)
                .ghost()
                .small()
                .for_fingers(cx)
                .icon(icon)
                .accessibility_label(label)
                .tooltip(label)
        };
        let address = link.address.clone();
        let card = h_flex()
            .id("link-card")
            .test_support()
            .role(Role::Group)
            .aria_label("Link")
            .occlude()
            .w(px(360.))
            .when(touch, |card| card.absolute().top_0().left_0().w_full())
            .p(px(6.))
            .gap_1()
            .glass_float(cx)
            .rounded(px(18.))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.close_link(window, cx);
            }))
            .child(
                Input::new(&link.address)
                    .appearance(false)
                    .for_fingers(cx)
                    .aria_label("Web address"),
            )
            .child(
                Button::new("link-apply")
                    .primary()
                    .small()
                    .for_fingers(cx)
                    .label("Link")
                    .on_click(cx.listener(|this, _, window, cx| this.set_link(true, window, cx))),
            )
            .when(link.known, |this| {
                this.child(
                    button("link-open", IconName::ExternalLink, "Open it")
                        .on_click(move |_, _, cx| open_link(&whole(&address.read(cx).value()), cx)),
                )
                .child(
                    button("link-remove", IconName::Unlink, "Remove the link").on_click(
                        cx.listener(|this, _, window, cx| this.set_link(false, window, cx)),
                    ),
                )
            })
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.link = None;
                this.mark(cx);
                cx.notify();
            }));
        if touch {
            return Some(card.into_any_element());
        }
        let at = link.words.start..link.words.start;
        let place = link.field.read(cx).bounds(&at, cx)?;
        let place = anchored()
            .position(place.bottom_left() + point(px(0.), px(6.)))
            .snap_to_window_with_margin(px(8.))
            .child(card);
        Some(deferred(place).with_priority(1).into_any_element())
    }
}

/// An address as it goes into Markdown.
fn whole(address: &str) -> String {
    let address = address.trim();
    let mut whole = String::new();
    let kinds = ["#", "/", "mailto:", "hush-media:"];
    if !address.is_empty()
        && !address.contains("://")
        && !kinds.iter().any(|kind| address.starts_with(kind))
    {
        whole.push_str("https://");
    }
    for letter in address.chars() {
        match letter {
            ' ' => whole.push_str("%20"),
            '(' => whole.push_str("%28"),
            ')' => whole.push_str("%29"),
            '\\' => whole.push_str("%5C"),
            letter if letter.is_control() => {}
            letter => whole.push(letter),
        }
    }
    whole
}
