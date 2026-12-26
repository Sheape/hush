//! What a block that edits itself, such as a table or a picture, has to do for the page.

use super::rich_text::RichText;
use gpui_kit::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
}

pub enum PartEvent {
    /// Its Markdown is another one.
    Edited,
    /// The caret goes on in the block above or below.
    Leave(Way),
    /// The user wants to go on writing in a new block below.
    Below,
    Remove,
    /// The field with the caret, for the toolbar.
    Field(WeakEntity<RichText>),
}

/// It is as wide as its parent, as high as it needs to be and does not scroll up and down.
/// The page has the undo, the selection of blocks and the handle to drag it.
pub trait Part: Render + Focusable + EventEmitter<PartEvent> + Sized {
    /// Without a line break at its end. What was not edited is as it was read.
    fn markdown(&self, cx: &App) -> String;
    /// The caret stays as well as it can, and nothing is emitted.
    fn set_markdown(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>);
    /// The caret comes in, on its way up or down.
    fn enter(&mut self, from: Way, window: &mut Window, cx: &mut Context<Self>);
    fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>);
}
