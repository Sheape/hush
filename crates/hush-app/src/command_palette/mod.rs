//! The command palette (cmd-k). Every action in the app should be in it.
//!
//! A feature registers a source in its `init`. Sources are asked each time the
//! palette opens, so they can offer what exists right now, such as threads to go to.

pub mod rank;

use crate::{bind, theme::ActiveHush as _};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        command::{Command as Palette, CommandGroup, CommandItem, CommandState},
        h_flex,
        kbd::Kbd,
    },
    prelude::*,
    *,
};
use rank::{Fit, Text};
use std::{cell::Cell, ops::Range, rc::Rc};

actions!(hush, [OpenPalette]);

/// One line of the palette.
#[derive(Clone)]
pub struct Command {
    title: SharedString,
    detail: Option<SharedString>,
    icon: IconName,
    group: &'static str,
    keywords: Vec<SharedString>,
    weight: f32,
    only_found: bool,
    run: Run,
}

type Call = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
enum Run {
    Action(Rc<dyn Action>),
    Call(Call),
}

impl Command {
    /// Dispatches `action` to whatever had the focus. Shows its shortcut.
    pub fn action(title: impl Into<SharedString>, icon: IconName, action: impl Action) -> Self {
        Self::with(title, icon, Run::Action(Rc::new(action)))
    }

    pub fn new(
        title: impl Into<SharedString>,
        icon: IconName,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::with(title, icon, Run::Call(Rc::new(run)))
    }

    fn with(title: impl Into<SharedString>, icon: IconName, run: Run) -> Self {
        Self {
            title: title.into(),
            detail: None,
            icon,
            group: "Commands",
            keywords: Vec::new(),
            weight: 0.,
            only_found: false,
            run,
        }
    }

    /// Quiet text after the title, such as a thread's project. Searched too.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }
    /// The heading it is listed under; "Commands" unless told otherwise.
    pub fn group(mut self, group: &'static str) -> Self {
        self.group = group;
        self
    }
    /// Other words to find it by.
    pub fn keywords<S: Into<SharedString>>(mut self, words: impl IntoIterator<Item = S>) -> Self {
        self.keywords.extend(words.into_iter().map(Into::into));
        self
    }
    /// Put it before others that fit what was typed as well as it does, up to 10 for
    /// what was used lately or is urgent, or behind them, down to -20.
    pub fn weight(mut self, weight: f32) -> Self {
        self.weight = weight.clamp(-20., 10.);
        self
    }
    /// Leave it out until something is typed, as there may be thousands like it.
    pub fn only_found(mut self) -> Self {
        self.only_found = true;
        self
    }
}

type Source = Rc<dyn Fn(&App) -> Vec<Command>>;

#[derive(Default)]
struct Sources(Vec<Source>);
impl Global for Sources {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Sources::default());
    bind("secondary-k", OpenPalette, None, cx);
}

pub fn register(cx: &mut App, source: impl Fn(&App) -> Vec<Command> + 'static) {
    cx.global_mut::<Sources>().0.push(Rc::new(source));
}

/// The most lines shown for what was typed. The rest fits worse than all of these.
const SHOWN: usize = 50;
/// These headings come first, in this order.
const FIRST: [&str; 3] = [NEEDS_YOU, RECENT, "Commands"];
pub const NEEDS_YOU: &str = "Needs you";
pub const RECENT: &str = "Recent threads";

/// A command with its text made ready to be searched.
struct Entry {
    command: Command,
    title: Text,
    beside: Vec<Text>,
}

impl Entry {
    fn new(command: Command) -> Self {
        let beside = command.detail.iter().chain(&command.keywords);
        Self {
            title: Text::new(&command.title),
            beside: beside.map(|text| Text::new(text)).collect(),
            command,
        }
    }
}

/// A line that is shown: which entry, and what of its title to show strong.
type Line = (usize, Vec<Range<usize>>);

struct PaletteView {
    state: Entity<CommandState>,
    entries: Vec<Entry>,
    query: String,
    /// Under their headings.
    shown: Rc<Vec<(&'static str, Vec<Line>)>>,
}

impl PaletteView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sources = cx.global::<Sources>().0.clone();
        let commands = sources.iter().flat_map(|source| source(cx));
        let entries = commands.map(Entry::new).collect();
        let mut this = Self {
            state: cx.new(|cx| CommandState::new(window, cx)),
            entries,
            query: String::new(),
            shown: Rc::default(),
        };
        this.look_for("");
        this
    }

    fn look_for(&mut self, query: &str) {
        self.query = query.trim().to_string();
        let words = rank::words(query);
        self.shown = Rc::new(match words.is_empty() {
            true => self.in_groups(),
            false => vec![("", self.best(&words))],
        });
    }

    /// Everything worth offering before anything is typed.
    fn in_groups(&self) -> Vec<(&'static str, Vec<Line>)> {
        let mut groups: Vec<(&'static str, Vec<Line>)> =
            FIRST.iter().map(|name| (*name, Vec::new())).collect();
        for (at, entry) in self.entries.iter().enumerate() {
            if entry.command.only_found {
                continue;
            }
            let line = (at, Vec::new());
            match groups.iter_mut().find(|(g, _)| *g == entry.command.group) {
                Some((_, lines)) => lines.push(line),
                None => groups.push((entry.command.group, vec![line])),
            }
        }
        groups.retain(|(_, lines)| !lines.is_empty());
        groups
    }

    fn best(&self, words: &[Vec<char>]) -> Vec<Line> {
        let mut fits: Vec<(usize, Fit)> = Vec::new();
        for (at, entry) in self.entries.iter().enumerate() {
            if let Some(mut fit) = rank::fit(words, &entry.title, &entry.beside) {
                fit.points += entry.command.weight;
                fits.push((at, fit));
            }
        }
        fits.sort_by(|a, b| b.1.points.total_cmp(&a.1.points)); // stable
        fits.truncate(SHOWN);
        fits.into_iter().map(|(at, fit)| (at, fit.marks)).collect()
    }

    fn confirm(&self, section: usize, row: usize, window: &mut Window, cx: &mut App) {
        let line = self.shown.get(section).and_then(|(_, l)| l.get(row));
        let run = line.map(|(at, _)| self.entries[*at].command.run.clone());
        let query = self.query.clone();
        window.close_dialog(cx); // gives the focus back, so actions arrive
        window.defer(cx, move |window, cx| match run {
            Some(Run::Action(action)) => window.dispatch_action(action.boxed_clone(), cx),
            Some(Run::Call(run)) => run(window, cx),
            // The line after the last one.
            None => window.dispatch_action(Box::new(SearchMessages { text: query }), cx),
        });
    }
}

/// Look for `text` in what agents and people wrote.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = hush, no_json)]
pub struct SearchMessages {
    pub text: String,
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let view = cx.entity();
        let mut palette = Palette::new(&self.state)
            .placeholder("Search threads, projects, agents and commands")
            .bordered(false)
            .rounded(cx.theme().radius_lg) // its background is square otherwise
            .max_h(px(400.))
            .filterable(false) // we rank better
            .on_query(move |query, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.look_for(query);
                    cx.notify();
                });
            })
            .on_confirm(move |ix, window, cx| {
                view.update(cx, |this, cx| this.confirm(ix.section, ix.row, window, cx));
            });
        for (name, lines) in self.shown.iter() {
            let mut group = CommandGroup::new();
            if !name.is_empty() {
                group = group.label(*name);
            }
            let rows = lines
                .iter()
                .map(|(at, marks)| row(&self.entries[*at].command, marks, window));
            group = group.items(rows);
            if !self.query.is_empty() {
                group = group.item(search_messages(&self.query));
            }
            palette = palette.group(group);
        }
        palette
    }
}

pub(crate) fn open(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|cx| PaletteView::new(window, cx));
    let unfocused = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if unfocused.replace(false) {
            let state = view.read(cx).state.clone();
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        dialog
            .p_0()
            .w(px(580.))
            .margin_top(px(88.))
            .close_button(false)
            .child(view.clone())
    });
}

fn row(command: &Command, marks: &[Range<usize>], window: &Window) -> CommandItem {
    let kbd = match &command.run {
        Run::Action(action) => {
            Kbd::global_binding_for_action(action.as_ref(), window).map(|kbd| kbd.appearance(false))
        }
        Run::Call(_) => None,
    };
    let (title, detail, icon) = (command.title.clone(), command.detail.clone(), command.icon);
    let marks = rank::as_bytes(&title, marks);
    let urgent = command.group == NEEDS_YOU;
    CommandItem::new()
        .label(command.title.clone())
        .child(move |_, cx| {
            let strong = HighlightStyle {
                color: Some(cx.theme().primary),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..HighlightStyle::default()
            };
            let marks = marks.iter().map(|mark| (mark.clone(), strong));
            let marks: Vec<_> = marks.collect();
            h_flex()
                .w_full()
                .gap_2()
                .text_sm()
                .child(Icon::new(icon).small().text_color(match urgent {
                    true => cx.hush().waiting,
                    false => cx.theme().muted_foreground,
                }))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(StyledText::new(title.clone()).with_highlights(marks)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(80.))
                        .truncate()
                        .text_color(cx.hush().faint)
                        .children(detail.clone()),
                )
                .children(kbd.clone())
        })
}

/// Always there, so that a search never ends in nothing.
fn search_messages(query: &str) -> CommandItem {
    let words = SharedString::from(format!("Search messages for “{query}”"));
    CommandItem::new().label(words.clone()).child(move |_, cx| {
        h_flex()
            .w_full()
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::Search).small())
            .child(div().min_w_0().truncate().child(words.clone()))
    })
}
