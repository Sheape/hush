use gpui_kit::component::notification::Notification;
use gpui_kit::*;

#[derive(Default)]
pub struct Toasts {
    waiting: Vec<Notification>,
}

struct GlobalToasts(Entity<Toasts>);
impl Global for GlobalToasts {}

pub(crate) fn init(cx: &mut App) {
    let toasts = cx.new(|_| Toasts::default());
    cx.set_global(GlobalToasts(toasts));
}

pub fn toasts(cx: &App) -> Entity<Toasts> {
    cx.global::<GlobalToasts>().0.clone()
}

impl Toasts {
    pub fn take(&mut self) -> Vec<Notification> {
        std::mem::take(&mut self.waiting)
    }
}

pub fn show(notification: Notification, cx: &mut App) {
    toasts(cx).update(cx, |toasts, cx| {
        toasts.waiting.push(notification);
        cx.notify();
    });
}

pub fn done(message: impl Into<SharedString>, cx: &mut App) {
    show(Notification::success(message).autohide(true), cx);
}

pub fn failed(message: impl Into<SharedString>, cx: &mut App) {
    show(Notification::error(message).autohide(false), cx);
}
