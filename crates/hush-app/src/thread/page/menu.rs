//! The list of what a line can become, opened with `/`, and of what can be done with
//! blocks. Both are searched by writing.

use super::{
    ThreadPage,
    block_editor::To,
    document::{BlockId, Kind},
    embedded_block::Way,
    inline::Rich,
};
use crate::{
    shell::chrome::{Glass as _, row},
    theme::ActiveHush as _,
    ui::is_touch,
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_protocol::page::MediaKind;

pub enum For {
    /// A block with `/` at `start`. Without the sign, all of its words are searched for.
    Line {
        id: BlockId,
        start: usize,
        plain: bool,
    },
    Blocks,
    Insert(BlockId),
}

pub struct Menu {
    what: For,
    query: String,
    at: usize,
    scroll: ScrollHandle,
    /// Where it was opened, in the window.
    place: Point<Pixels>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Does {
    Turn(Kind),
    Files(Option<MediaKind>),
    Duplicate,
    Copy,
    Ask,
    Move(Way),
    Delete,
}

struct Entry {
    icon: IconName,
    label: &'static str,
    /// How to write it without the menu.
    hint: &'static str,
    /// Other words it is found by.
    words: &'static str,
    does: Does,
}

const fn entry(
    icon: IconName,
    label: &'static str,
    hint: &'static str,
    words: &'static str,
    does: Does,
) -> Entry {
    Entry {
        icon,
        label,
        hint,
        words,
        does,
    }
}

const TURNS: usize = 9;

static LINES: [Entry; 16] = [
    entry(
        IconName::Pilcrow,
        "Text",
        "",
        "paragraph plain",
        Does::Turn(Kind::Text),
    ),
    entry(
        IconName::Heading1,
        "Heading 1",
        "#",
        "h1 title",
        Does::Turn(Kind::Heading(1)),
    ),
    entry(
        IconName::Heading2,
        "Heading 2",
        "##",
        "h2 subheading",
        Does::Turn(Kind::Heading(2)),
    ),
    entry(
        IconName::Heading3,
        "Heading 3",
        "###",
        "h3 subheading",
        Does::Turn(Kind::Heading(3)),
    ),
    entry(
        IconName::List,
        "Bulleted list",
        "-",
        "ul points unordered",
        Does::Turn(Kind::Bullet),
    ),
    entry(
        IconName::ListOrdered,
        "Numbered list",
        "1.",
        "ol ordered",
        Does::Turn(Kind::Number),
    ),
    entry(
        IconName::ListChecks,
        "To-do list",
        "[]",
        "checklist task checkbox",
        Does::Turn(Kind::Task(false)),
    ),
    entry(
        IconName::TextQuote,
        "Quote",
        ">",
        "citation callout",
        Does::Turn(Kind::Quote),
    ),
    entry(
        IconName::CodeXml,
        "Code",
        "```",
        "snippet fence",
        Does::Turn(Kind::Code),
    ),
    entry(
        IconName::Table,
        "Table",
        "",
        "grid rows columns",
        Does::Turn(Kind::Table),
    ),
    entry(
        IconName::Minus,
        "Divider",
        "---",
        "line rule separator",
        Does::Turn(Kind::Divider),
    ),
    entry(
        IconName::Image,
        "Picture",
        "",
        "image photo screenshot media",
        Does::Files(Some(MediaKind::Image)),
    ),
    entry(
        IconName::Film,
        "Video",
        "",
        "movie media",
        Does::Files(Some(MediaKind::Video)),
    ),
    entry(
        IconName::Music,
        "Sound",
        "",
        "audio media",
        Does::Files(Some(MediaKind::Audio)),
    ),
    entry(
        IconName::Globe,
        "Web page",
        "",
        "html embed media",
        Does::Files(Some(MediaKind::Html)),
    ),
    entry(
        IconName::Paperclip,
        "File",
        "",
        "attachment upload pdf",
        Does::Files(None),
    ),
];

static BLOCKS: [Entry; 6] = [
    entry(
        IconName::MessageSquare,
        "Ask an agent about it",
        "",
        "quote chat",
        Does::Ask,
    ),
    entry(
        IconName::Copy,
        "Duplicate",
        "",
        "copy again",
        Does::Duplicate,
    ),
    entry(
        IconName::FileText,
        "Copy as Markdown",
        "",
        "clipboard",
        Does::Copy,
    ),
    entry(IconName::ArrowUp, "Move up", "", "", Does::Move(Way::Up)),
    entry(
        IconName::ArrowDown,
        "Move down",
        "",
        "",
        Does::Move(Way::Down),
    ),
    entry(IconName::Trash, "Delete", "", "remove", Does::Delete),
];

impl Menu {
    fn entries(&self) -> Vec<&'static Entry> {
        let query = self.query.trim().to_lowercase();
        let all: Vec<&Entry> = match self.what {
            For::Line { .. } => LINES.iter().collect(),
            For::Insert(_) => LINES[TURNS..].iter().chain(&LINES[..TURNS]).collect(),
            For::Blocks => BLOCKS.iter().chain(&LINES[..TURNS]).collect(),
        };
        let fits = |entry: &&Entry| {
            let mut words = entry.label.split(' ').chain(entry.words.split(' '));
            let label = entry.label.to_lowercase();
            query.is_empty()
                || label.contains(&query)
                || words.any(|word| word.to_lowercase().starts_with(&query))
        };
        all.into_iter().filter(fits).collect()
    }
}

impl ThreadPage {
    pub(super) fn open_menu(
        &mut self,
        id: BlockId,
        start: usize,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        let what = For::Line { id, start, plain };
        self.show_menu(what, Point::default(), cx);
    }

    pub(super) fn open_block_menu(&mut self, place: Point<Pixels>, cx: &mut Context<Self>) {
        self.show_menu(For::Blocks, place, cx);
    }

    fn show_menu(&mut self, what: For, place: Point<Pixels>, cx: &mut Context<Self>) {
        self.dismiss_link(cx);
        self.menu = Some(Menu {
            what,
            query: String::new(),
            at: 0,
            scroll: ScrollHandle::new(),
            place,
        });
        cx.notify();
    }

    /// Follow what is written after the sign, and close once that is something else.
    pub(super) fn search(&mut self, cx: &mut Context<Self>) {
        let Some(Menu {
            what: For::Line { id, start, plain },
            ..
        }) = self.menu
        else {
            return;
        };
        let field = self.field().filter(|_| self.active == Some(id));
        let query = field.and_then(|field| {
            let field = field.read(cx);
            let text = &field.rich().text;
            let start = match plain {
                true => start,
                false => start + text.get(start..)?.starts_with('/').then_some(1)?,
            };
            Some(text.get(start..field.caret(cx))?.to_string())
        });
        let Some(menu) = &mut self.menu else {
            return;
        };
        let Some(query) = query else {
            self.menu = None;
            return;
        };
        if menu.query != query {
            menu.query = query;
            menu.at = 0;
            menu.scroll.scroll_to_item(0);
        }
        // `and/or` and paths are no search.
        if menu.entries().is_empty() && (plain || menu.query.contains(' ') || menu.query.len() > 12)
        {
            self.menu = None;
        }
    }

    /// Returns whether the key was for the menu.
    pub(super) fn menu_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_composing(cx) {
            return false;
        }
        let Some(menu) = &mut self.menu else {
            return false;
        };
        let count = menu.entries().len();
        match key {
            "escape" => {
                self.menu = None;
            }
            _ if count == 0 => return false,
            "up" | "down" => {
                let step = if key == "up" { count - 1 } else { 1 };
                menu.at = (menu.at + step) % count;
                menu.scroll.scroll_to_item(menu.at);
            }
            "enter" | "tab" => self.pick(None, window, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Letters for the menu of blocks, which has no field.
    pub(super) fn menu_letters(&mut self, letters: Option<&str>, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        match letters {
            Some(letters) => menu.query.push_str(letters),
            None => {
                menu.query.pop();
            }
        }
        menu.at = 0;
        cx.notify();
    }

    fn pick(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        let Some(does) = menu
            .entries()
            .get(at.unwrap_or(menu.at))
            .map(|entry| entry.does)
        else {
            return;
        };
        cx.notify();
        let (id, start) = match menu.what {
            For::Blocks => return self.pick_for_blocks(does, window, cx),
            For::Line { id, start, .. } => (id, start),
            For::Insert(id) => {
                let Some(ix) = self.block_index(id).filter(|_| self.is_writing(cx)) else {
                    return;
                };
                let ix = self.empty_below(ix, window, cx);
                (self.id(ix), 0)
            }
        };
        let (Some(ix), Some(field)) = (self.block_index(id), self.field()) else {
            return;
        };
        let rest = {
            let field = field.read(cx);
            let (rich, caret) = (field.rich(), field.caret(cx));
            let mut rest: Rich = rich.part(0..start.min(caret));
            rest.push(rich.part(caret..rich.text.len()));
            rest
        };
        match does {
            Does::Turn(kind) => self.put_block(ix, kind, rest, window, cx),
            Does::Files(kind) => self.put_files(ix, kind, rest, window, cx),
            _ => {}
        }
    }

    fn pick_for_blocks(&mut self, does: Does, window: &mut Window, cx: &mut Context<Self>) {
        match does {
            Does::Turn(kind) => self.turn(kind, window, cx),
            Does::Duplicate => self.duplicate(window, cx),
            Does::Copy => {
                self.copy_blocks(cx);
                window.focus(&self.hand, cx);
            }
            Does::Ask => self.ask(window, cx),
            Does::Move(way) => self.nudge(way, window, cx),
            Does::Delete => {
                if let Some(range) = self.chosen_range() {
                    self.remove(range, window, cx);
                }
            }
            Does::Files(_) => {}
        }
    }

    pub(super) fn menu(&self, room: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let entries = menu.entries();
        let touch = is_touch(cx);
        let (place, blocks) = match menu.what {
            For::Insert(_) => (Point::default(), false),
            For::Line { .. } if touch => (Point::default(), false),
            For::Blocks => (menu.place, true),
            For::Line { start, .. } => {
                let field = self.field()?;
                let start = field.read(cx).bounds(&(start..start), cx)?;
                (start.bottom_left() + point(px(0.), px(6.)), false)
            }
        };
        let quiet = cx.theme().muted_foreground;
        let height = if touch { crate::ui::FINGER } else { px(32.) };
        let available = (self.area.size.height - room - px(12.)).max(height);
        let rows = entries.iter().enumerate().map(|(at, entry)| {
            let icon = Icon::new(entry.icon).size(px(16.)).text_color(quiet);
            let heading = (blocks && matches!(entry.does, Does::Turn(Kind::Text))).then(|| {
                div()
                    .px(px(10.))
                    .pt_2()
                    .pb_1()
                    .text_xs()
                    .text_color(quiet)
                    .child("Turn into")
            });
            v_flex().flex_none().children(heading).child(
                div().h(height).child(
                    row(("menu-item", at), icon, entry.label, at == menu.at, cx)
                        .when(!entry.hint.is_empty() && !blocks, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.hush().faint)
                                    .child(entry.hint),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick(Some(at), window, cx);
                        })),
                ),
            )
        });
        let rows: Vec<_> = rows.collect();
        let empty = rows.is_empty();
        let search = (blocks && !menu.query.is_empty()).then(|| {
            h_flex()
                .px(px(10.))
                .pb_1()
                .text_sm()
                .font_medium()
                .child(menu.query.clone())
        });
        let card = v_flex()
            .id("page-menu")
            .test_support()
            .role(Role::Menu)
            .aria_label(if blocks {
                "What to do with it"
            } else {
                "Add to the page"
            })
            .occlude()
            .w(px(264.))
            .when(touch, |menu| {
                menu.absolute()
                    .top_0()
                    .left(px(6.))
                    .w((self.area.size.width - px(12.)).clamp(px(0.), px(340.)))
            })
            .p(px(6.))
            .glass_float(cx)
            .rounded(px(18.))
            .text_sm()
            .children(search)
            .child(
                v_flex()
                    .id("page-menu-rows")
                    .max_h(if touch {
                        available.min(px(396.))
                    } else {
                        px(330.)
                    })
                    .overflow_y_scroll()
                    .track_scroll(&menu.scroll)
                    .children(rows)
                    .when(empty, |this| {
                        this.child(
                            div()
                                .p_2()
                                .text_color(quiet)
                                .child("Nothing is called that."),
                        )
                    }),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        if touch {
            return Some(card.into_any_element());
        }
        let place = anchored()
            .position(place)
            .snap_to_window_with_margin(px(8.))
            .child(card);
        Some(deferred(place).with_priority(1).into_any_element())
    }

    /// An empty line below this block, with the menu open for it.
    pub(super) fn add_below(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_writing(cx) {
            return;
        }
        if is_touch(cx) {
            return self.show_menu(For::Insert(self.id(ix)), Point::default(), cx);
        }
        let ix = self.empty_below(ix, window, cx);
        self.open_menu(self.id(ix), 0, true, cx);
    }

    fn empty_below(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let empty = self.kind(ix) == Kind::Text && self.doc.blocks()[ix].source().is_empty();
        let ix = match empty {
            true => ix,
            false => {
                self.write_below(ix, window, cx);
                ix + 1
            }
        };
        self.go(ix, To::Start, window, cx);
        ix
    }
}
