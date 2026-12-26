use super::rich_text::RichText;
use gpui_kit::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
}

pub enum PartEvent {
    Edited,
    Leave(Way),
    Below,
    Remove,
    Field(WeakEntity<RichText>),
}

pub trait Part: Render + Focusable + EventEmitter<PartEvent> + Sized {
    fn markdown(&self, cx: &App) -> String;
    fn set_markdown(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>);
    fn enter(&mut self, from: Way, window: &mut Window, cx: &mut Context<Self>);
    fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>);
}
