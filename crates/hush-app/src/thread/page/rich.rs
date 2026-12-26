//! A field for formatted words. The user sees bold words and links and never the signs that
//! Markdown has for them.

use super::inline::{self, Mark, Rich};
use crate::{theme::ActiveHush as _, ui::open_link};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, Size,
        input::{
            Backspace, Copy, Cut, Enter, IndentInline, InputEvent, MoveDown, MoveLeft, MoveRight,
            MoveUp, OutdentInline, Paste, TextDecoration, Textarea, TextareaState,
        },
    },
    prelude::*,
    *,
};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Start,
    End,
}

/// A key the field has no use for where the caret is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Up,
    Down,
    Left,
    Right,
    Backspace,
    Tab,
    BackTab,
}

pub enum RichEvent {
    Edited,
    Focus,
    Key(Key),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Text,
    Heading(u8),
    /// A to-do that is done.
    Done,
    Quote,
    /// As it is written, with nothing to format.
    Code,
    Cell,
}

pub const LINE_HEIGHT: f32 = 1.62;

/// In rems, as is the text.
pub fn heading_size(level: u8) -> f32 {
    match level {
        1 => 2.06,
        2 => 1.41,
        3 => 1.16,
        _ => 1.,
    }
}

impl Look {
    pub fn size(self) -> f32 {
        match self {
            Self::Heading(level) => heading_size(level),
            Self::Code => 0.83,
            Self::Cell => 0.9,
            _ => 1.,
        }
    }

    /// Of a line, in parts of the text's size.
    pub fn leading(self) -> f32 {
        match self {
            Self::Heading(1 | 2) => 1.25,
            Self::Heading(_) => 1.4,
            Self::Cell => 1.5,
            _ => LINE_HEIGHT,
        }
    }
}

/// Marks our own copies, with their Markdown behind it.
const COPIED: &str = "hush-page:";

pub struct RichText {
    rich: Rich,
    look: Look,
    input: Entity<TextareaState>,
    label: SharedString,
    reading: bool,
    /// What the next letters will be, or not be.
    pending: Vec<(Mark, bool)>,
    /// Where the pending marks were chosen.
    caret: usize,
    /// What the last change put in, if the user wrote it. Empty if they deleted.
    typed: Option<String>,
    /// What was selected before the last change, and is now.
    selected: [Range<usize>; 2],
    /// Passages with a note, in the colour of who made it.
    notes: Vec<(Range<usize>, Hsla)>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<RichEvent> for RichText {}

impl Focusable for RichText {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl RichText {
    pub fn new(markdown: &str, look: Look, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rich = read(markdown, look);
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 100_000)
                .default_value(rich.text.clone())
        });
        let _subscriptions = [
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.changed(window, cx),
                InputEvent::Focus => cx.emit(RichEvent::Focus),
                _ => {}
            }),
            cx.observe(&input, |this, input, cx| {
                let input = input.read(cx);
                if input.cursor() != this.caret {
                    this.pending.clear();
                }
                if input.text().len() == this.rich.text.len() {
                    this.selected[1] = input.selected_range();
                }
                cx.notify(); // the selection
            }),
            cx.observe_global::<gpui_kit::component::Theme>(|this, cx| this.paint(cx)),
        ];
        let mut this = Self {
            rich,
            look,
            input,
            label: SharedString::default(),
            reading: false,
            pending: Vec::new(),
            caret: 0,
            typed: None,
            selected: [0..0, 0..0],
            notes: Vec::new(),
            _subscriptions,
        };
        this.paint(cx);
        this
    }

    pub fn markdown(&self, _: &App) -> String {
        match self.look {
            Look::Code => self.rich.text.clone(),
            _ => self.rich.write(),
        }
    }

    /// The caret stays where it is in the words. Nothing is emitted.
    pub fn set_markdown(&mut self, markdown: &str, window: &mut Window, cx: &mut Context<Self>) {
        let rich = read(markdown, self.look);
        if rich == self.rich {
            return;
        }
        let input = self.input.read(cx);
        let at = |offset| moved(offset, &self.rich.text, &rich.text);
        let selected = input.selected_range();
        self.put(
            rich.clone(),
            at(selected.start)..at(selected.end),
            window,
            cx,
        );
        self.typed = None;
    }

    pub fn rich(&self) -> &Rich {
        &self.rich
    }

    pub fn look(&self) -> Look {
        self.look
    }

    pub fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        self.look = look;
        self.paint(cx);
        cx.notify();
    }

    /// What it is for people who do not see it.
    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = label.into();
    }

    pub fn set_placeholder(
        &mut self,
        words: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            if input.presentation().placeholder().as_ref() != words {
                input.set_placeholder(words, window, cx);
            }
        });
    }

    pub fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        self.reading = reading;
        cx.notify();
    }

    pub fn set_notes(&mut self, notes: Vec<(Range<usize>, Hsla)>, cx: &mut Context<Self>) {
        if self.notes != notes {
            self.notes = notes;
            self.paint(cx);
        }
    }

    /// An input method has not finished its word yet.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    pub fn typed(&self) -> Option<&str> {
        self.typed.as_deref()
    }

    /// What was selected before the last change.
    pub fn before(&self) -> Range<usize> {
        self.selected[0].clone()
    }

    pub fn selection(&self, cx: &App) -> Range<usize> {
        self.input.read(cx).selected_range()
    }

    pub fn caret(&self, cx: &App) -> usize {
        self.input.read(cx).cursor()
    }

    pub fn select(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_selected_range(range, cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn focus_at(&mut self, end: End, window: &mut Window, cx: &mut Context<Self>) {
        let at = match end {
            End::Start => 0,
            End::End => self.rich.text.len(),
        };
        self.select(at..at, cx);
        self.focus(window, cx);
    }

    /// Where some words are in the window, once they were drawn.
    pub fn bounds(&self, range: &Range<usize>, cx: &App) -> Option<Bounds<Pixels>> {
        self.input.read(cx).range_to_bounds(range)
    }

    /// The caret goes to the first or last line, below or above `x`.
    pub fn focus_below(
        &mut self,
        x: Pixels,
        end: End,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_at(end, window, cx);
        let at = self.caret(cx);
        let Some(line) = self.bounds(&(at..at), cx) else {
            return;
        };
        let input = self.input.read(cx);
        let (at, _) = input.index_for_mouse_position(point(x, line.center().y));
        self.select(at..at, cx);
    }

    pub fn index_at(&self, position: Point<Pixels>, cx: &App) -> usize {
        self.input.read(cx).index_for_mouse_position(position).0
    }

    /// Whether all that is selected, or is written next, looks like this.
    pub fn has(&self, mark: &Mark, cx: &App) -> bool {
        let range = self.selection(cx);
        let pending = self.pending.iter().find(|(kind, _)| kind.is_like(mark));
        match pending {
            Some((_, on)) => *on,
            None => self.rich.has(&range, mark),
        }
    }

    pub fn toggle(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        if self.look == Look::Code || self.reading || self.is_composing(cx) {
            return;
        }
        let range = self.selection(cx);
        let on = !self.has(&mark, cx);
        if range.is_empty() {
            self.pending.retain(|(kind, _)| !kind.is_like(&mark));
            self.pending.push((mark, on));
            self.caret = range.start;
            return cx.notify();
        }
        self.set_mark(range, mark, on, window, cx);
    }

    pub fn set_mark(
        &mut self,
        range: Range<usize>,
        mark: Mark,
        on: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rich.set(range, mark, on);
        self.selected[0] = self.selected[1].clone();
        self.typed = None;
        self.paint(cx);
        cx.emit(RichEvent::Edited);
        cx.notify();
    }

    /// The link the caret is in.
    pub fn link(&self, cx: &App) -> Option<(Range<usize>, SharedString)> {
        let range = self.selection(cx);
        self.link_at(range.start)
            .filter(|(link, _)| range.end <= link.end)
    }

    fn link_at(&self, at: usize) -> Option<(Range<usize>, SharedString)> {
        self.rich.marks.iter().find_map(|(range, mark)| match mark {
            Mark::Link(address) if range.start <= at && at <= range.end => {
                Some((range.clone(), address.clone().into()))
            }
            _ => None,
        })
    }

    /// Put words in the place of what is selected.
    pub fn insert(&mut self, words: Rich, window: &mut Window, cx: &mut Context<Self>) {
        self.replace(self.selection(cx), words, window, cx);
    }

    pub fn replace(
        &mut self,
        range: Range<usize>,
        words: Rich,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut rich = self.rich.part(0..range.start);
        rich.push(words);
        let caret = rich.text.len();
        rich.push(self.rich.part(range.end..self.rich.text.len()));
        self.put(rich, caret..caret, window, cx);
        self.typed = None;
        cx.emit(RichEvent::Edited);
    }

    fn put(
        &mut self,
        rich: Rich,
        select: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rich = rich;
        self.selected = [self.selected[1].clone(), select.clone()];
        self.pending.clear();
        let text = self.rich.text.clone();
        self.input.update(cx, |input, cx| {
            if input.value() != text {
                input.set_value(text, window, cx);
            }
            input.set_selected_range(select, cx);
        });
        self.paint(cx);
        cx.notify();
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let (text, caret) = (input.value(), input.cursor());
        if text == self.rich.text {
            return;
        }
        let (old, new_end) = difference(&self.rich.text, &text, caret);
        let new = old.start..new_end;
        self.selected = [self.selected[1].clone(), caret..caret];
        self.typed = Some(text[new.clone()].to_string());
        self.rich.edited(text.to_string(), old, new_end);
        for (mark, on) in std::mem::take(&mut self.pending) {
            if !new.is_empty() {
                self.rich.mark(new.clone(), mark, on);
            }
        }
        self.caret = caret;
        self.paint(cx);
        cx.emit(RichEvent::Edited);
        cx.notify();
        if self.look != Look::Code
            && !new.is_empty()
            && let Some((range, words)) = formatted(&self.rich, caret)
        {
            let end = range.start + words.text.len();
            self.replace(range, words, window, cx);
            // What is written next is outside of it.
            let done = self.rich.marks.iter().filter(|(range, _)| range.end == end);
            self.pending = done.map(|(_, mark)| (mark.clone(), false)).collect();
            self.caret = end;
        }
    }

    fn paint(&mut self, cx: &mut Context<Self>) {
        let (faint, quiet, accent) = (
            cx.hush().faint,
            cx.theme().muted_foreground,
            cx.theme().primary,
        );
        let wash = cx.hush().wash;
        let line = |color| {
            Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            })
        };
        let length = self.rich.text.len();
        let whole = match self.look {
            Look::Quote => Some(HighlightStyle {
                color: Some(quiet),
                ..Default::default()
            }),
            Look::Done => Some(HighlightStyle {
                color: Some(faint),
                strikethrough: Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(faint),
                }),
                ..Default::default()
            }),
            Look::Heading(_) => Some(HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            }),
            _ => None,
        };
        let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        styles.extend(whole.map(|style| (0..length, style)));
        styles.extend(self.rich.marks.iter().map(|(range, mark)| {
            let mut style = HighlightStyle::default();
            match mark {
                Mark::Bold => style.font_weight = Some(FontWeight::BOLD),
                Mark::Italic => style.font_style = Some(FontStyle::Italic),
                Mark::Strike => {
                    style.strikethrough = Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    });
                }
                Mark::Code => {
                    style.color = Some(accent);
                    style.background_color = Some(wash);
                }
                Mark::Link(_) => {
                    style.color = Some(accent);
                    style.underline = line(accent.opacity(0.5));
                }
            }
            (range.clone(), style)
        }));
        styles.extend(self.notes.iter().map(|(range, color)| {
            let style = HighlightStyle {
                background_color: Some(color.opacity(0.24)),
                ..Default::default()
            };
            (range.start.min(length)..range.end.min(length), style)
        }));
        let mut edges: Vec<usize> = styles
            .iter()
            .flat_map(|(range, _)| [range.start, range.end])
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let decorations = edges.windows(2).filter_map(|edge| {
            let here = styles
                .iter()
                .filter(|(range, _)| range.start <= edge[0] && range.end >= edge[1]);
            let style = here
                .map(|(_, style)| *style)
                .reduce(HighlightStyle::highlight)?;
            Some(TextDecoration::new(edge[0]..edge[1], style))
        });
        let decorations = decorations.collect();
        self.input
            .update(cx, |input, cx| input.set_decorations(decorations, cx));
    }

    /// Give a key to whoever has the field, unless it does something in the field.
    fn key(&self, key: Key, leaves: bool, cx: &mut Context<Self>) {
        if leaves && !self.is_composing(cx) {
            cx.stop_propagation();
            cx.emit(RichEvent::Key(key));
        }
    }

    /// Whether the caret, or what is selected, is on the first or last line on screen.
    pub fn is_on_edge(&self, end: End, cx: &App) -> bool {
        let selected = self.selection(cx);
        let (at, edge) = match end {
            End::Start => (selected.start, 0),
            End::End => (selected.end, self.rich.text.len()),
        };
        let top = |at: usize| self.bounds(&(at..at), cx).map(|bounds| bounds.top());
        at == edge || top(at) == top(edge)
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let range = self.selection(cx);
        if range.is_empty() || self.look == Look::Code {
            return false;
        }
        let part = self.rich.part(range);
        if part.marks.is_empty() {
            return false;
        }
        let markdown = format!("{COPIED}{}", part.write());
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(part.text, markdown));
        cx.stop_propagation();
        true
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reading && self.copy(cx) {
            self.insert(Rich::default(), window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.look == Look::Code || self.reading {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let copied = item.metadata().and_then(|it| it.strip_prefix(COPIED));
        let copied = copied.map(inline::read);
        let Some(text) = item.text() else {
            return;
        };
        let selected = self.selection(cx);
        let words = match copied {
            Some(words) => words,
            None if is_address(&text) && !selected.is_empty() => {
                cx.stop_propagation();
                let mark = Mark::Link(text.trim().into());
                return self.set_mark(selected, mark, true, window, cx);
            }
            None if is_address(&text) => {
                let address = text.trim();
                let mut words = Rich::plain(address);
                words.set(0..address.len(), Mark::Link(address.into()), true);
                words
            }
            None => {
                let words = inline::read(&text);
                if words.marks.is_empty() {
                    return; // the field does it, with the letters as they are
                }
                words
            }
        };
        cx.stop_propagation();
        self.insert(words, window, cx);
    }

    fn click(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !(self.reading || event.modifiers.secondary(cx)) || !self.selection(cx).is_empty() {
            return;
        }
        let at = self.index_at(event.position, cx);
        if let Some((_, address)) = self.link_at(at) {
            open_link(address_of(&address), cx);
        }
    }
}

impl Render for RichText {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let code = look == Look::Code;
        let family = match code {
            true => cx.theme().mono_font_family.clone(),
            false => cx.theme().font_family.clone(),
        };
        let label = match self.label.is_empty() {
            true => "Text".into(),
            false => self.label.clone(),
        };
        let field = Textarea::new(&self.input)
            .appearance(false)
            .bordered(false)
            .with_size(Size::XSmall)
            .font_family(family)
            .text_size(rems(look.size()))
            .line_height(relative(look.leading()))
            .readonly(self.reading)
            .aria_label(label);
        div()
            .w_full()
            .capture_action(cx.listener(move |this, enter: &Enter, _, cx| {
                let leaves = match look {
                    Look::Code => enter.shift,
                    Look::Heading(_) => true,
                    _ => !enter.shift,
                };
                this.key(Key::Enter, leaves && !enter.secondary && !this.reading, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.key(Key::Up, this.is_on_edge(End::Start, cx), cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.key(Key::Down, this.is_on_edge(End::End, cx), cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveLeft, _, cx| {
                this.key(Key::Left, this.selection(cx) == (0..0), cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveRight, _, cx| {
                let end = this.rich.text.len();
                this.key(Key::Right, this.selection(cx) == (end..end), cx);
            }))
            .capture_action(cx.listener(|this, _: &Backspace, _, cx| {
                let leaves = this.selection(cx) == (0..0) && !this.reading;
                this.key(Key::Backspace, leaves, cx);
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.look == Look::Code && !this.reading {
                    cx.stop_propagation();
                    let input = this.input.clone();
                    return input.update(cx, |input, cx| input.replace("    ", window, cx));
                }
                this.key(Key::Tab, true, cx);
            }))
            .capture_action(cx.listener(|this, _: &OutdentInline, _, cx| {
                this.key(Key::BackTab, true, cx);
            }))
            .capture_action(cx.listener(|this, _: &Copy, _, cx| {
                this.copy(cx);
            }))
            .capture_action(cx.listener(Self::cut))
            .capture_action(cx.listener(Self::paste))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::click))
            .child(field)
    }
}

fn read(markdown: &str, look: Look) -> Rich {
    match look {
        Look::Code => Rich::plain(markdown),
        _ => inline::read(markdown),
    }
}

/// A link's address without the title after it.
pub fn address_of(link: &str) -> &str {
    let address = link.split(' ').next().unwrap_or_default();
    address.trim_start_matches('<').trim_end_matches('>')
}

pub fn is_address(text: &str) -> bool {
    let text = text.trim();
    let web = text.starts_with("https://") || text.starts_with("http://");
    web && text.len() > 10 && !text.contains(|c: char| c.is_whitespace() || "()<>\"".contains(c))
}

fn common(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    let same = a.zip(b).take_while(|(a, b)| a == b);
    same.map(|(letter, _)| letter.len_utf8()).sum()
}

/// What was replaced, and where the new words end. The caret says which of several equal
/// letters it was.
fn difference(old: &str, new: &str, caret: usize) -> (Range<usize>, usize) {
    let after = &new[caret.min(new.len())..];
    let mut tail = common(old.chars().rev(), after.chars().rev());
    let head = common(
        old[..old.len() - tail].chars(),
        new[..new.len() - tail].chars(),
    );
    let rest = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    tail += common(rest.0.chars().rev(), rest.1.chars().rev());
    (head..old.len() - tail, new.len() - tail)
}

/// Where a place in one text is in another.
pub fn moved(at: usize, old: &str, new: &str) -> usize {
    let head = common(old.chars(), new.chars());
    if at <= head {
        return at;
    }
    let tail = common(old[head..].chars().rev(), new[head..].chars().rev());
    match at >= old.len() - tail {
        true => at + new.len() - old.len(),
        false => new.len() - tail,
    }
}

/// Whether the letter before the caret ends some Markdown, such as `**bold**`. Returns
/// where it is and what it says.
fn formatted(rich: &Rich, caret: usize) -> Option<(Range<usize>, Rich)> {
    let before = &rich.text[..caret];
    let line = before.rfind('\n').map_or(0, |at| at + 1);
    let words = &before[line..];
    let opening: &[&str] = match words.chars().last()? {
        '*' => &["**", "*"],
        '_' => &["__", "_"],
        '~' => &["~~"],
        '`' => &["`"],
        ')' => &["["],
        _ => return None,
    };
    let inner = words.len() - 1;
    for sign in opening {
        let mut end = inner;
        while let Some(at) = words[..end].rfind(sign) {
            end = at;
            let previous = words[..at].chars().last();
            if previous.is_some_and(|c| c.is_alphanumeric() || sign.starts_with(c) || c == '\\') {
                continue;
            }
            let range = line + at..caret;
            let read = inline::read(&words[at..]);
            let whole = 0..read.text.len();
            let one = read.marks.iter().find(|(marked, _)| *marked == whole);
            let Some((_, mark)) = one.filter(|_| read.text.len() < range.len()) else {
                continue;
            };
            if rich.has(&range, &Mark::Code) {
                return None;
            }
            // The words keep the looks they had already.
            let start = match mark {
                Mark::Link(_) => 1,
                _ => sign.len(),
            };
            let start = range.start + start;
            let mut words = rich.part(start..start + read.text.len());
            if words.text != read.text {
                words = read.clone();
            }
            words.set(whole, mark.clone(), true);
            return Some((range, words));
        }
    }
    None
}
