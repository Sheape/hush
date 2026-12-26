//! What stands around the text: its tools, and what is beside it.

use super::{
    AskAboutPassage, Bold, CONTEXT, Checklist, ClosePanel, Code, Duplicate, Heading, Italic,
    LinkWords, List, MoveBlockDown, MoveBlockUp, Numbers, PlainText, ReadPage, SavePage,
    ShowHistory, SmallHeading, Stage, Strike, Subheading, ThreadPage, TouchMenu, document::Kind,
    embedded_block::Way, inline::Mark, word_diff,
};
use crate::{
    fleet::FleetExt as _,
    probe,
    shell::chrome::{Glass as _, count, row},
    theme::ActiveHush as _,
    ui::{Ago, Empty, FINGER, ForFingers as _, is_touch, keyboard_visible, menu_item},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, ElementExt as _, Icon, Selectable as _, Sizable as _,
        StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Redo, Undo},
        menu::DropdownMenu as _,
        v_flex,
    },
    prelude::*,
    *,
};

/// From here on there is room for the notes beside the text.
const WIDE: Pixels = px(820.);
const ASIDE: Pixels = px(282.);
const NAMED: Pixels = px(1080.);

type KindEntry = (Kind, IconName, &'static str, Option<Box<dyn Action>>);

/// What a block can be turned into, with its key.
fn kinds() -> [KindEntry; 9] {
    [
        (
            Kind::Text,
            IconName::Pilcrow,
            "Text",
            Some(Box::new(PlainText)),
        ),
        (
            Kind::Heading(1),
            IconName::Heading1,
            "Heading 1",
            Some(Box::new(Heading)),
        ),
        (
            Kind::Heading(2),
            IconName::Heading2,
            "Heading 2",
            Some(Box::new(Subheading)),
        ),
        (
            Kind::Heading(3),
            IconName::Heading3,
            "Heading 3",
            Some(Box::new(SmallHeading)),
        ),
        (
            Kind::Bullet,
            IconName::List,
            "Bulleted list",
            Some(Box::new(List)),
        ),
        (
            Kind::Number,
            IconName::ListOrdered,
            "Numbered list",
            Some(Box::new(Numbers)),
        ),
        (
            Kind::Task(false),
            IconName::ListChecks,
            "To-do list",
            Some(Box::new(Checklist)),
        ),
        (Kind::Quote, IconName::TextQuote, "Quote", None),
        (Kind::Code, IconName::CodeXml, "Code", None),
    ]
}

impl ThreadPage {
    fn is_wide(&self) -> bool {
        self.area.size.width >= WIDE
    }

    /// Beside the state and the formats, so that all of it stays on one line.
    pub(super) fn has_room_for_names(&self) -> bool {
        self.formatted || self.area.size.width >= NAMED
    }

    pub(super) fn who(&self, agent: Option<hush_core::ids::AgentId>, cx: &App) -> SharedString {
        match agent {
            None => "You".into(),
            Some(id) => {
                let fleet = cx.fleet();
                let agent = fleet.agent(id);
                agent.map_or("An agent".into(), |a| a.persona.name.clone().into())
            }
        }
    }

    fn formatting(&self, cx: &mut Context<Self>) -> AnyElement {
        let touch = is_touch(cx);
        let tool = |id: &'static str, icon, label: &'static str, action: Box<dyn Action>| {
            let shown = action.boxed_clone();
            Button::new(id)
                .ghost()
                .small()
                .w(px(31.))
                .h(px(29.))
                .rounded_full()
                .for_fingers(cx)
                .icon(Icon::new(icon).size(px(16.)))
                .accessibility_label(label)
                .tooltip_with_action(label, shown.as_ref(), Some(CONTEXT))
        };
        let field = self.field();
        let field = field.as_ref().map(|field| field.read(cx));
        let looks =
            |mark: &Mark| self.chosen.is_none() && field.is_some_and(|field| field.has(mark, cx));
        let format = |id, icon, label, action: Box<dyn Action>, mark: Mark| {
            tool(id, icon, label, action)
                .selected(looks(&mark))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.format(mark.clone(), window, cx);
                }))
        };
        let turn = |id, icon, label, action: Box<dyn Action>, kind: Kind| {
            let is = self.chosen.is_none() && self.here().is_some_and(|ix| self.kind(ix) == kind);
            tool(id, icon, label, action)
                .selected(is)
                .on_click(cx.listener(move |this, _, window, cx| this.turn(kind, window, cx)))
        };
        let (undo, redo) = self.can_undo();
        let step = |id, icon, label, action: Box<dyn Action>, back: bool| {
            tool(id, icon, label, action).on_click(cx.listener(move |this, _, window, cx| {
                this.write(window, cx);
                this.undo(back, window, cx);
            }))
        };
        let insert = Button::new("insert")
            .ghost()
            .small()
            .w(px(31.))
            .h(px(29.))
            .rounded_full()
            .for_fingers(cx)
            .icon(Icon::new(IconName::Plus).size(px(16.)))
            .accessibility_label("Add a table, a picture or something else")
            .tooltip("Add a table, a picture or something else, or press / on the page")
            .on_click(cx.listener(|this, _, window, cx| {
                let ix = this.here().unwrap_or(this.blocks() - 1);
                this.add_below(ix, window, cx);
            }));
        let undo = step("undo", IconName::Undo, "Undo", Box::new(Undo), true)
            .when(!undo, |this| this.text_color(cx.hush().faint));
        let redo = step("redo", IconName::Redo, "Redo", Box::new(Redo), false)
            .when(!redo, |this| this.text_color(cx.hush().faint));
        let checklist = turn(
            "checklist",
            IconName::ListChecks,
            "To-do list",
            Box::new(Checklist),
            Kind::Task(false),
        );
        let bold = format("bold", IconName::Bold, "Bold", Box::new(Bold), Mark::Bold);
        let italic = format(
            "italic",
            IconName::Italic,
            "Italic",
            Box::new(Italic),
            Mark::Italic,
        );
        let rest = [
            format(
                "strike",
                IconName::Strikethrough,
                "Strike through",
                Box::new(Strike),
                Mark::Strike,
            ),
            format("code", IconName::Code, "Code", Box::new(Code), Mark::Code),
            tool("link", IconName::Link, "Link", Box::new(LinkWords))
                .selected(looks(&Mark::Link(String::new())))
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.open_link_card(window, cx) {
                        this.write(window, cx);
                        crate::toast::failed("Select the words to link first.", cx);
                    }
                })),
            turn(
                "list",
                IconName::List,
                "Bulleted list",
                Box::new(List),
                Kind::Bullet,
            ),
        ];
        let bar = h_flex()
            .id("format")
            .test_support()
            .role(Role::Toolbar)
            .aria_label("Formatting")
            .p(px(3.))
            .gap(px(1.))
            .glass_bar(cx)
            .rounded(px(18.));
        if touch {
            return bar
                .w_full()
                .flex_none()
                .overflow_x_scroll()
                .child(undo)
                .child(insert)
                .child(self.kind_menu(cx))
                .child(bold)
                .child(italic)
                .child(checklist)
                .children(rest)
                .child(redo)
                .child(self.touch_actions(cx))
                .into_any_element();
        }
        bar.flex_wrap()
            .child(self.kind_menu(cx))
            .child(bold)
            .child(italic)
            .children(rest)
            .child(checklist)
            .child(insert)
            .child(undo)
            .child(redo)
            .into_any_element()
    }

    fn touch_actions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (icon, label) = match self.formatted {
            true => (IconName::Pencil, "Write"),
            false => (IconName::BookOpen, "Read"),
        };
        let waiting = self.notes.iter().filter(|note| note.suggests()).count();
        h_flex()
            .flex_none()
            .child(
                Button::new("read")
                    .ghost()
                    .small()
                    .for_fingers(cx)
                    .h(FINGER)
                    .px(px(8.))
                    .text_size((cx.theme().font_size * 0.875).min(px(20.)))
                    .icon(icon)
                    .label(label)
                    .on_click(cx.listener(|this, _, window, cx| this.turn_page(window, cx))),
            )
            .child(
                Button::new("page-more")
                    .ghost()
                    .small()
                    .for_fingers(cx)
                    .h(FINGER)
                    .px(px(6.))
                    .icon(IconName::Ellipsis)
                    .accessibility_label("More")
                    .tooltip("More")
                    .when(waiting > 0, |button| {
                        button.child(count(waiting, cx.hush().waiting, cx))
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        this.touch_menu = Some(TouchMenu::More);
                        cx.notify();
                    })),
            )
    }

    fn tools(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if is_touch(cx) {
            let editing = !self.formatted
                && self.hand.contains_focused(window, cx)
                && (keyboard_visible(window) || self.active.is_some());
            if editing {
                return v_flex()
                    .flex_none()
                    .w_full()
                    .child(self.formatting(cx))
                    .when(self.problem.is_some() || self.daemon(cx).is_none(), |bar| {
                        bar.child(h_flex().px_2().child(self.state(cx)))
                    })
                    .into_any_element();
            }
            return h_flex()
                .id("page-tools")
                .test_support()
                .flex_none()
                .w_full()
                .px(px(8.))
                .child(self.state(cx))
                .child(self.touch_actions(cx))
                .into_any_element();
        }
        let (state, sharing) = (self.state(cx), self.sharing(cx));
        let writing = (!self.formatted).then(|| self.formatting(cx));
        let notes = self.notes.len();
        let waiting = self.notes.iter().filter(|note| note.suggests()).count();
        let suggestions = (notes > 0 && (!self.is_wide() || self.history.is_some())).then(|| {
            Button::new("notes")
                .ghost()
                .small()
                .h(px(35.))
                .rounded_full()
                .for_fingers(cx)
                .selected(self.notes_open)
                .icon(IconName::MessageSquare)
                .accessibility_label("What agents were asked about the page")
                .tooltip("What agents were asked about the page")
                .when(waiting > 0, |this| {
                    this.child(count(waiting, cx.hush().waiting, cx))
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.history = None;
                    this.notes_open = !this.notes_open && !this.is_wide();
                    this.take_focus(window, cx);
                    cx.notify();
                }))
        });
        let named = self.has_room_for_names();
        let round = |id: &'static str, icon, label: &'static str, on: bool| {
            Button::new(id)
                .ghost()
                .small()
                .h(px(35.))
                .rounded_full()
                .for_fingers(cx)
                .selected(on)
                .icon(icon)
                .accessibility_label(label)
                .map(|this| match named {
                    true => this.px(px(11.)).label(label),
                    false => this.w(px(35.)).px_0(),
                })
        };
        h_flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .gap_x(px(14.))
            .gap_y(px(6.))
            .pl(px(20.))
            .pr(px(14.))
            .pt_1()
            .pb_2()
            .child(state)
            .children(writing)
            .child(
                h_flex()
                    .ml_auto()
                    .gap_1()
                    .children(suggestions)
                    .child(sharing)
                    .child(
                        round("read", IconName::BookOpen, "Read", self.formatted)
                            .tooltip_with_action(
                                match self.formatted {
                                    true => "Go back to writing",
                                    false => "Show it formatted",
                                },
                                &ReadPage,
                                Some(CONTEXT),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.turn_page(window, cx)),
                            ),
                    )
                    .child(
                        round(
                            "history",
                            IconName::Clock,
                            "History",
                            self.history.is_some(),
                        )
                        .tooltip_with_action("Who changed what", &ShowHistory, Some(CONTEXT))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_history(window, cx);
                        })),
                    ),
            )
            .into_any_element()
    }

    /// What the block with the caret is, and what else it could be.
    fn kind_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = self.here().map(|ix| self.kind(ix));
        let kind = kind.map(|kind| match kind {
            Kind::Task(_) => Kind::Task(false),
            kind => kind,
        });
        let now = kinds().into_iter().find(|(it, ..)| Some(*it) == kind);
        let button = Button::new("kind")
            .ghost()
            .small()
            .h(px(29.))
            .rounded_full()
            .for_fingers(cx)
            .disabled(kind.is_some_and(|kind| !kind.has_words()) && self.chosen.is_none())
            .accessibility_label("Turn into");
        if is_touch(cx) {
            let icon = now.map_or(IconName::Pilcrow, |(_, icon, ..)| icon);
            return button
                .icon(Icon::new(icon).size(px(17.)))
                .size(FINGER)
                .px_0()
                .tooltip("Turn into")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.touch_menu = Some(TouchMenu::Kind);
                    cx.notify();
                }))
                .into_any_element();
        }
        let label = match (now, kind) {
            (Some((_, _, label, _)), _) => label,
            (_, Some(Kind::Table)) => "Table",
            (_, Some(Kind::Media)) => "File",
            _ => "Text",
        };
        let page = cx.weak_entity();
        button
            .min_w(px(84.))
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, cx| {
                kinds()
                    .into_iter()
                    .fold(menu, |menu, (it, icon, label, key)| {
                        let page = page.clone();
                        let item = menu_item(label, cx).icon(icon).checked(Some(it) == kind);
                        let item = match key {
                            Some(key) => item.action(key),
                            None => item,
                        };
                        menu.item(item.on_click(move |_, window, cx| {
                            let _ = page.update(cx, |page, cx| {
                                if Some(it) != kind || page.chosen.is_some() {
                                    page.turn(it, window, cx);
                                }
                            });
                        }))
                    })
            })
            .into_any_element()
    }

    /// Which revision this is, and what became of the text since.
    fn state(&self, cx: &mut Context<Self>) -> AnyElement {
        let (quiet, failed) = (cx.theme().muted_foreground, cx.hush().failed);
        let revision = self.page.revision;
        let away = self.daemon(cx).is_none();
        let (words, color): (SharedString, _) = match &self.problem {
            _ if self.theirs.is_some() => ("Two versions".into(), cx.hush().waiting),
            _ if self.saving.is_some() => ("Saving".into(), quiet),
            Some(problem) => (problem.clone(), failed),
            None if away => (
                "Its machine is out of reach. Your text is kept here.".into(),
                cx.hush().waiting,
            ),
            None if self.unsaved => ("Not saved yet".into(), quiet),
            None if revision == 0 => ("Nothing here yet".into(), quiet),
            None => ("Saved".into(), quiet),
        };
        let save = self.unsaved && self.saving.is_none() && self.theirs.is_none() && !away;
        let label = match self.problem {
            Some(_) => "Try again",
            None => "Save",
        };
        let touch = is_touch(cx);
        let warning = touch && (self.problem.is_some() || away);
        h_flex()
            .flex_1()
            .map(|bar| match touch {
                true => bar.min_w_0().line_height(relative(1.2)),
                false => bar.min_w(px(180.)).flex_wrap().gap_x(px(12.)),
            })
            .text_sm()
            .text_color(quiet)
            .when(touch, |bar| {
                bar.text_size((cx.theme().font_size * 0.875).min(px(20.)))
            })
            .when(!touch && revision > 0, |this| {
                this.child(
                    div()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .child(format!("Revision {revision}")),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(self.who(self.page.agent, cx))
                        .child(Ago::new("saved", self.page.updated_at)),
                )
            })
            .child(
                div()
                    .id("page-state")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(words.clone())
                    .text_color(color)
                    .when(touch, |state| state.flex_1().min_w_0())
                    .when(touch && !warning, |state| state.truncate())
                    .when(warning, |state| state.max_h(px(88.)).overflow_y_scroll())
                    .child(words),
            )
            .when(save, |this| {
                this.child(
                    Button::new("save")
                        .xsmall()
                        .for_fingers(cx)
                        .map(|button| match touch {
                            true => button
                                .flex_none()
                                .accessibility_label(label)
                                .icon(match self.problem {
                                    Some(_) => IconName::RefreshCw,
                                    None => IconName::Save,
                                }),
                            false => button.label(label),
                        })
                        .tooltip_with_action("Save the page", &SavePage, Some(CONTEXT))
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                )
            })
            .into_any_element()
    }

    /// Someone else saved while the user wrote.
    fn conflict(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theirs = self.theirs.as_ref()?;
        let touch = is_touch(cx);
        let waiting = cx.hush().waiting;
        let who = match theirs.agent {
            Some(_) => self.who(theirs.agent, cx),
            None => "Another window".into(),
        };
        let button = |id: &'static str, label: &'static str| {
            Button::new(id).small().for_fingers(cx).label(label)
        };
        let difference = self.difference.as_ref().map(|places| {
            v_flex()
                .id("difference")
                .test_support()
                .max_h(px(240.))
                .overflow_y_scroll()
                .gap_2()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("From your text to the other version"),
                )
                .children(places.iter().map(|place| {
                    div()
                        .flex_none()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(10.))
                        .bg(cx.hush().wash)
                        .line_height(relative(1.5))
                        .child(word_diff::draw(place, cx))
                }))
        });
        Some(
            v_flex()
                .id("conflict")
                .test_support()
                .role(Role::Alert)
                .aria_label("Two versions of the page")
                .flex_none()
                .when(touch, |panel| {
                    panel.max_h(relative(0.45)).overflow_y_scroll()
                })
                .mx(px(14.))
                .mb_2()
                .p_3()
                .gap_2()
                .rounded(px(14.))
                .bg(waiting.opacity(0.12))
                .text_sm()
                .child(format!(
                    "{who} saved revision {} while you were writing. Choose which one goes on \
                     top. The other one stays in the history.",
                    theirs.revision
                ))
                .child(
                    h_flex()
                        .when(touch, |actions| actions.flex_none())
                        .gap_1()
                        .flex_wrap()
                        .child(
                            button(
                                "mine",
                                if touch {
                                    "Keep mine"
                                } else {
                                    "Save mine over it"
                                },
                            )
                            .primary()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.keep_mine(window, cx)),
                            ),
                        )
                        .child(
                            button(
                                "theirs",
                                if touch {
                                    "Use theirs"
                                } else {
                                    "Use the other version"
                                },
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.take_theirs(window, cx)),
                            ),
                        )
                        .child(
                            button(
                                "compare",
                                match self.difference {
                                    Some(_) if touch => "Hide diff",
                                    None if touch => "Compare",
                                    Some(_) => "Hide the difference",
                                    None => "Show the difference",
                                },
                            )
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| this.compare(cx))),
                        ),
                )
                .children(difference)
                .into_any_element(),
        )
    }

    /// Below the selection, or above it where the composer is in the way.
    fn ask_button(
        &self,
        room: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.formatted || self.theirs.is_some() || !self.focus.contains_focused(window, cx) {
            return None;
        }
        if is_touch(cx) && !self.hand.contains_focused(window, cx) {
            return None;
        }
        if self.menu.is_some() || self.link.is_some() || self.touch_menu.is_some() {
            return None;
        }
        self.selected(cx)?;
        let selected = match self.chosen_range() {
            Some(range) => {
                let row = |ix| self.list.bounds_for_item(self.row_of(self.id(ix))?);
                let last = row(range.end - 1)?;
                let first = row(range.start).unwrap_or(last);
                let mut both = first.union(&last);
                both.origin.x += px(80.);
                both
            }
            None => {
                let field = self.field()?;
                let field = field.read(cx);
                field.bounds(&field.selection(cx), cx)?
            }
        };
        let agent = {
            let fleet = cx.fleet();
            let lead = fleet.thread(self.thread)?.lead;
            self.focused.read(cx).recipient(lead)
        };
        let touch = is_touch(cx);
        let (height, width) = (if touch { FINGER } else { px(36.) }, px(240.));
        let below = selected.bottom() - self.area.top() + px(6.);
        let top = match below + height > self.area.size.height - room {
            true => selected.top() - self.area.top() - height - px(6.),
            false => below,
        };
        let left = selected.left().min(selected.right()) - self.area.left();
        let most = (self.area.size.width - width).max(px(8.));
        let label = format!("Ask {} about this", self.who(Some(agent), cx));
        Some(
            div()
                .absolute()
                .when(touch, |ask| ask.occlude())
                .top(top.max(px(0.)))
                .left(left.clamp(px(8.), most))
                .child(
                    Button::new("ask")
                        .primary()
                        .h(height)
                        .rounded_full()
                        .shadow_lg()
                        .icon(IconName::MessageSquare)
                        .map(|button| match touch {
                            true => button.label("Ask").accessibility_label(label),
                            false => button.label(label),
                        })
                        .tooltip_with_action(
                            "Put it above your message",
                            &AskAboutPassage,
                            Some(CONTEXT),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// The history or the notes, if they are to be seen.
    fn beside(&self, room: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let wide = self.is_wide();
        let touch = is_touch(cx);
        let history = self.history(cx);
        let title = match history {
            Some(_) => "History",
            None if touch => "Notes",
            None => "About the page",
        };
        let closes = history.is_some() || !wide;
        let list = match history {
            Some(history) => history,
            None if touch && self.notes_open && self.notes.is_empty() => div()
                .text_color(cx.theme().muted_foreground)
                .child("No notes yet.")
                .into_any_element(),
            None if self.notes.is_empty() || !(wide || self.notes_open) => return None,
            None => {
                let notes = self.notes.iter().map(|note| self.note(note, cx));
                let notes = notes.collect::<Vec<_>>();
                v_flex().gap_3().children(notes).into_any_element()
            }
        };
        let close = closes.then(|| {
            Button::new("close-panel")
                .ghost()
                .small()
                .for_fingers(cx)
                .ml_auto()
                .icon(IconName::Close)
                .accessibility_label("Close")
                .tooltip_with_action("Close", &ClosePanel, Some(CONTEXT))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_panel(&ClosePanel, window, cx);
                }))
        });
        let head = h_flex()
            .flex_none()
            .h(if touch { FINGER } else { px(36.) })
            .px_2()
            .font_semibold()
            .child(title)
            .children(close);
        let list = div()
            .id("beside")
            .test_support()
            .min_h_0()
            .overflow_y_scroll()
            .child(list);
        let panel = v_flex().text_sm();
        Some(match wide {
            true => panel
                .flex_none()
                .w(ASIDE)
                .h_full()
                .child(head)
                .child(list.flex_1().pb(room + px(12.)))
                .into_any_element(),
            false if touch => panel
                .absolute()
                .inset_0()
                .bottom(room)
                .occlude()
                .bg(cx.theme().background)
                .px(px(8.))
                .child(head)
                .child(list.flex_1())
                .into_any_element(),
            false => panel
                .absolute()
                .top_0()
                .right(px(12.))
                .max_h(self.area.size.height - room)
                .w((self.area.size.width - px(24.)).clamp(px(200.), px(340.)))
                .p_2()
                .occlude()
                .glass_float(cx)
                .rounded(px(20.))
                .child(head)
                .child(list)
                .into_any_element(),
        })
    }

    fn touch_popup(&self, room: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.touch_menu?;
        let item = |id: &'static str, icon, label: &'static str, selected| {
            row(id, Icon::new(icon).size(px(18.)), label, selected, cx)
                .flex_none()
                .text_size((cx.theme().font_size * 0.875).min(px(22.)))
                .line_height(FINGER)
                .h(FINGER)
        };
        let card = v_flex().p(px(6.)).glass_float(cx).rounded(px(18.));
        let content =
            match menu {
                TouchMenu::Sharing => self.sharing_card(cx).into_any_element(),
                TouchMenu::More => card
                    .child(
                        item(
                            "history",
                            IconName::Clock,
                            "History",
                            self.history.is_some(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.touch_menu = None;
                            this.toggle_history(window, cx);
                        })),
                    )
                    .when(!self.is_wide() || !self.notes.is_empty(), |card| {
                        card.child(
                            item("notes", IconName::MessageSquare, "Notes", self.notes_open)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.touch_menu = None;
                                    this.history = None;
                                    this.notes_open = !this.is_wide() && !this.notes_open;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        item("agents", IconName::Bot, "Agent editing", self.is_shared(cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.touch_menu = Some(TouchMenu::Sharing);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
                TouchMenu::Kind => {
                    let current = self.here().map(|ix| self.kind(ix));
                    card.children(kinds().into_iter().map(|(kind, icon, label, _)| {
                        item(label, icon, label, current == Some(kind)).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.touch_menu = None;
                                if current != Some(kind) || this.chosen.is_some() {
                                    this.turn(kind, window, cx);
                                }
                                cx.notify();
                            },
                        ))
                    }))
                    .into_any_element()
                }
            };
        Some(
            div()
                .id("page-popup")
                .test_support()
                .role(Role::Menu)
                .absolute()
                .top_0()
                .right(px(6.))
                .when(menu == TouchMenu::Kind, |panel| panel.left(px(6.)))
                .w((self.area.size.width - px(12.)).clamp(px(0.), px(340.)))
                .max_h((self.area.size.height - room).max(px(0.)))
                .overflow_y_scroll()
                .occlude()
                .child(content)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.touch_menu = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let room = self.composer.read(cx).room();
        let beside = self.beside(room, cx);
        let ask = self.ask_button(room, window, cx);
        let (aside, over) = match self.is_wide() {
            true => (beside, None),
            false => (None, beside),
        };
        let sheet = self.sheet(window, cx);
        let (menu, link) = (self.menu(room, cx), self.link_card(cx));
        let popup = self.touch_popup(room, cx);
        let measure = cx.weak_entity();
        let known = self.area;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_prepaint(move |area, window, cx| {
                if area == known {
                    return;
                }
                let measure = measure.clone();
                // What is notified while drawing is not drawn again.
                window.defer(cx, move |_, cx| {
                    let _ = measure.update(cx, |this, cx| {
                        this.area = area;
                        cx.notify();
                    });
                });
            })
            .child(
                h_flex()
                    .items_start()
                    .size_full()
                    .justify_center()
                    .gap(px(24.))
                    .when(aside.is_some(), |this| this.pr_3())
                    .child(div().flex_1().min_w_0().h_full().child(sheet))
                    .children(aside),
            )
            .children(ask)
            .children(over)
            .children(menu)
            .children(link)
            .children(popup)
            .into_any_element()
    }
}

impl Focusable for ThreadPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.formatted || !self.is_ready() {
            return self.focus.clone();
        }
        match self.field() {
            _ if self.chosen.is_some() => self.hand.clone(),
            Some(field) => field.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Render for ThreadPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("page", cx);
        let page = v_flex()
            .id("thread-page")
            .test_support()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full();
        match &self.stage {
            Stage::Ready => {}
            Stage::Failed(why) => {
                return page.child(
                    Empty::problem("The page could not be read")
                        .detail(why.clone())
                        .action(
                            Button::new("again")
                                .for_fingers(cx)
                                .label("Try again")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.stage = Stage::Loading;
                                    this.read(window, cx);
                                    cx.notify();
                                })),
                        ),
                );
            }
            Stage::Loading if self.daemon(cx).is_none() => {
                return page.child(
                    Empty::problem("Its machine is out of reach")
                        .detail("The page opens as soon as it is back."),
                );
            }
            Stage::Loading => return page.child(Empty::new("Opening the page")),
        }
        page.on_action(cx.listener(|this, _: &SavePage, window, cx| this.save(window, cx)))
            .on_action(cx.listener(|this, _: &AskAboutPassage, window, cx| this.ask(window, cx)))
            .on_action(cx.listener(|this, _: &PlainText, window, cx| {
                this.turn(Kind::Text, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Heading, window, cx| {
                this.turn(Kind::Heading(1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &Subheading, window, cx| {
                this.turn(Kind::Heading(2), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SmallHeading, window, cx| {
                this.turn(Kind::Heading(3), window, cx);
            }))
            .on_action(cx.listener(|this, _: &List, window, cx| {
                this.turn(Kind::Bullet, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Numbers, window, cx| {
                this.turn(Kind::Number, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Checklist, window, cx| {
                this.turn(Kind::Task(false), window, cx);
            }))
            .on_action(cx.listener(|this, _: &Bold, window, cx| {
                this.format(Mark::Bold, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Italic, window, cx| {
                this.format(Mark::Italic, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Strike, window, cx| {
                this.format(Mark::Strike, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Code, window, cx| {
                this.format(Mark::Code, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveBlockUp, window, cx| {
                this.nudge(Way::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveBlockDown, window, cx| {
                this.nudge(Way::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Duplicate, window, cx| this.duplicate(window, cx)))
            .on_action(cx.listener(|this, _: &LinkWords, window, cx| {
                // With nothing to link it is the key for the palette.
                if !this.open_link_card(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &ReadPage, window, cx| this.turn_page(window, cx)))
            .on_action(cx.listener(|this, _: &ShowHistory, window, cx| {
                this.toggle_history(window, cx);
            }))
            .on_action(cx.listener(Self::close_panel))
            .child(self.tools(window, cx))
            .children(self.conflict(cx))
            .child(self.body(window, cx))
    }
}
