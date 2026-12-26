//! Fingers need more room than a pointer, and have no keyboard at hand. A phone says so
//! once, before `hush_app::init`, and the shared views follow.

use gpui_kit::{
    component::{
        Disableable as _, Sizable as _, Size,
        button::{Button, ButtonVariant, ButtonVariants as _},
        clipboard::Clipboard,
        dialog::{AlertDialog, DialogAction, DialogClose, DialogFooter},
        menu::PopupMenuItem,
        switch::Switch,
    },
    prelude::*,
    *,
};
use std::rc::Rc;

/// The least a finger hits for sure.
pub const FINGER: Pixels = px(44.);

/// What a touch screen's system does its own way.
#[derive(Clone)]
pub struct Touch {
    pub open_url: Rc<dyn Fn(&str)>,
    /// How much larger the user wants text in every app. Asked once, at the start.
    pub text_scale: f32,
    /// What the settings say of notifications, which the system has settings for itself.
    pub notifications: Rc<dyn Fn(&App) -> AnyElement>,
}

impl Global for Touch {}

pub fn is_touch(cx: &App) -> bool {
    cx.has_global::<Touch>()
}

pub fn keyboard_visible(window: &Window) -> bool {
    window.insets().effective().bottom > px(120.)
}

/// What a page leaves free at its sides.
pub fn margin(cx: &App) -> Rems {
    match is_touch(cx) {
        true => rems(0.875),
        false => rems(1.5),
    }
}

pub trait ForFingers: Styled + Sized {
    /// Large enough for a finger where there is no pointer. Comes after the size.
    fn for_fingers(self, cx: &App) -> Self {
        match is_touch(cx) {
            true => self.min_h(FINGER).min_w(FINGER),
            false => self,
        }
    }
}

impl<E: Styled> ForFingers for E {}

/// A switch with room around it for a finger. The kit's own reacts only where it is drawn.
pub fn switch(
    switch: Switch,
    on: bool,
    works: bool,
    change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let change = Rc::new(change);
    let pressed = change.clone();
    let switch = switch
        .checked(on)
        .disabled(!works)
        .on_change(move |on, window, cx| {
            cx.stop_propagation(); // or the room around it would switch it back
            pressed(on, window, cx);
        });
    if !is_touch(cx) {
        return switch.into_any_element();
    }
    div()
        .id("reach")
        .flex()
        .items_center()
        .for_fingers(cx)
        .when(works, |this| {
            this.on_click(move |_, window, cx| change(&!on, window, cx))
        })
        .child(switch)
        .into_any_element()
}

/// A row of a menu, high enough for a finger.
pub fn menu_item(label: impl Into<SharedString>, cx: &App) -> PopupMenuItem {
    let label = label.into();
    if !is_touch(cx) {
        return PopupMenuItem::new(label);
    }
    let words = label.clone();
    PopupMenuItem::element(move |_, _| {
        let row = div().h(FINGER).flex().items_center();
        row.child(words.clone())
    })
    .accessibility_label(label)
}

pub trait Answers: Sized {
    /// Ask before `yes` is done. The kit's own buttons are too low for a finger.
    fn answers(self, no: &'static str, yes: &'static str, look: ButtonVariant, cx: &App) -> Self;
}

impl Answers for AlertDialog {
    fn answers(self, no: &'static str, yes: &'static str, look: ButtonVariant, cx: &App) -> Self {
        let alert = self.confirm().cancel_text(no).ok_text(yes).ok_variant(look);
        if !is_touch(cx) {
            return alert;
        }
        let no = DialogClose::new().trigger(|button| button.label(no).w_full().for_fingers(cx));
        let yes = Button::new("ok").with_variant(look).label(yes);
        let yes = DialogAction::new().child(yes.w_full().for_fingers(cx));
        alert.footer(DialogFooter::new().child(no).child(yes))
    }
}

/// A button that copies.
pub fn copy_button(id: impl Into<ElementId>, size: Size, cx: &App) -> Clipboard {
    Clipboard::new(id).with_size(match is_touch(cx) {
        true => FINGER.into(),
        false => size,
    })
}
