//! What one can do with a message: copy it, react to it, and reply beside the
//! conversation.

use super::{
    Transcript,
    draw::{Paint, copy, text_of},
};
use crate::{
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize, ForFingers as _, is_touch},
};
use gpui_kit::{
    assets::IconName,
    base::ObservedElement,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, PopupMenuItem},
        popover::Popover,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    ids::{AgentId, ItemId},
    transcript::{Item, ItemBody, Reaction},
};
use hush_protocol::Request;

/// Faces beside the number of replies.
const FACES: usize = 3;

/// The side conversation below a message.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Replies {
    pub count: u32,
    /// Agents who said something, the first ones first.
    pub by: Vec<AgentId>,
}

impl Replies {
    pub fn add(&mut self, item: &Item) {
        if item.finished_message().is_none() {
            return;
        }
        self.count += 1;
        let agent = matches!(item.body, ItemBody::Text { .. }).then_some(item.agent);
        if let Some(agent) = agent.filter(|agent| !self.by.contains(agent)) {
            self.by.push(agent);
        }
    }
}

impl Transcript {
    fn react(&self, item: ItemId, reaction: Reaction, cx: &mut Context<Self>) {
        let (daemon, active) = {
            let fleet = cx.fleet();
            let items = fleet.transcript(self.thread).map(|t| &t.items[..]);
            let known = items.and_then(|items| super::find(items, item));
            let thread = fleet.thread(self.thread);
            let Some((thread, item)) = thread.zip(known) else {
                return;
            };
            (thread.daemon, !item.reactions.contains(&reaction))
        };
        let thread = self.thread;
        cx.send(
            daemon,
            Request::React {
                thread,
                item,
                reaction,
                active,
            },
        );
    }
}

impl Paint<'_> {
    /// A prompt or an answer with what one can do with it.
    pub(super) fn message(&self, item: &Item, body: Div) -> AnyElement {
        let group = SharedString::from(format!("message-{}", item.id));
        let finished = item.finished_message().is_some();
        let replies = self.this.replies.get(&item.id);
        let noted = !item.reactions.is_empty() || replies.is_some();
        let (view, id) = (self.view.downgrade(), item.id);
        let read = move |cx: &App| text_of(&view, id, cx).unwrap_or_default();
        let reactions = item.reactions.clone();
        let (can_reply, view) = (self.can_reply(item), self.view.downgrade());
        let touch = is_touch(self.cx);
        v_flex()
            .relative()
            .items_start()
            .max_w_full()
            .min_w_0()
            .group(group.clone())
            .child(body)
            .when(
                self.this.found.as_ref().is_some_and(|f| f.item == item.id),
                |this| {
                    let view = self.view.clone();
                    let measure = canvas(
                        move |bounds, _, cx| view.update(cx, |this, cx| this.fit(bounds, cx)),
                        |_, (), _, _| {},
                    );
                    this.child(measure.absolute().inset_0())
                },
            )
            .when(touch || noted, |this| {
                this.child(
                    h_flex()
                        .flex_wrap()
                        .mt(px(5.))
                        .gap(px(7.))
                        .children(item.reactions.iter().map(|r| self.reaction(item, *r)))
                        .children(replies.map(|replies| self.replies(item, replies)))
                        .when(finished, |this| this.child(self.picker(item, true)))
                        .when(can_reply, |this| this.child(self.reply_pill(item)))
                        .when(touch, |this| this.child(self.copy(item))),
                )
            })
            // Nothing hovers over a touch screen, so there it stands below.
            .when(!touch, |this| {
                this.child(
                    h_flex()
                        .absolute()
                        .top(px(-15.))
                        .right(px(0.))
                        .p(px(2.))
                        .gap(px(1.))
                        .rounded_full()
                        .bg(self.cx.theme().popover)
                        .shadow(vec![
                            BoxShadow::new(px(0.), px(0.), self.cx.hush().rim)
                                .spread_radius(px(1.))
                                .inset(),
                        ])
                        .opacity(0.)
                        .group_hover(group, |this| this.opacity(1.))
                        .when(!noted && finished, |this| {
                            this.child(self.picker(item, false))
                        })
                        .when(!noted && can_reply, |this| this.child(self.reply(item)))
                        .child(self.copy(item)),
                )
            })
            .id(self.id("message", item))
            .test_support()
            .context_menu(move |popup, _, _| {
                let read = read.clone();
                let popup = popup.item(
                    PopupMenuItem::new("Copy message")
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| copy(read(cx), cx)),
                );
                if !finished {
                    return popup;
                }
                let talk = view.clone();
                let popup = popup.when(can_reply, |popup| {
                    popup.item(
                        PopupMenuItem::new("Reply")
                            .icon(IconName::Reply)
                            .on_click(move |_, _, cx| open(&talk, id, cx)),
                    )
                });
                Reaction::ALL
                    .into_iter()
                    .fold(popup.separator(), |popup, reaction| {
                        let view = view.clone();
                        let words = format!("{}  {}", reaction.emoji(), reaction.label());
                        popup.item(
                            PopupMenuItem::new(words)
                                .checked(reactions.contains(&reaction))
                                .on_click(move |_, _, cx| react(&view, id, reaction, cx)),
                        )
                    })
            })
            .into_any_element()
    }

    /// Replies stay one level deep, and need the panel beside the conversation.
    fn can_reply(&self, item: &Item) -> bool {
        self.this.head.is_none()
            && !is_touch(self.cx)
            && item.reply_to.is_none()
            && item.finished_message().is_some()
    }

    /// It cannot be seen while the pointer is elsewhere, so the keys pass it by. They have
    /// `PickMessage`, and the menu of a message.
    fn button(&self, part: &'static str, item: &Item, icon: IconName, label: &str) -> Button {
        Button::new(self.id(part, item))
            .ghost()
            .xsmall()
            .size(px(26.))
            .for_fingers(self.cx)
            .rounded(px(13.))
            .icon(Icon::new(icon).size(px(15.)))
            .accessibility_label(label.to_string())
            .tooltip(label.to_string())
            .tab_stop(false)
    }

    fn copy(&self, item: &Item) -> Button {
        let (view, id) = (self.view.downgrade(), item.id);
        self.button("copy", item, IconName::Copy, "Copy message")
            .on_click(move |_, _, cx| copy(text_of(&view, id, cx).unwrap_or_default(), cx))
    }

    fn reply(&self, item: &Item) -> Button {
        let (view, id) = (self.view.downgrade(), item.id);
        self.button(
            "reply",
            item,
            IconName::Reply,
            "Reply beside the conversation",
        )
        .on_click(move |_, _, cx| open(&view, id, cx))
    }

    /// The same where it always stands, below a message that has reactions or replies.
    fn reply_pill(&self, item: &Item) -> AnyElement {
        let (view, id) = (self.view.downgrade(), item.id);
        let (wash, ring) = (self.cx.hush().wash, self.cx.theme().ring);
        self.pill("reply", item)
            .aria_label("Reply beside the conversation")
            .bg(transparent_black())
            .text_color(self.cx.theme().muted_foreground)
            .hover(move |this| this.bg(wash))
            .focus_visible(move |this| this.border_color(ring))
            .child(Icon::new(IconName::Reply).size(px(15.)))
            .child(div().text_size(rems(0.8125)).child("Reply"))
            .on_click(move |_, _, cx| open(&view, id, cx))
            .into_any_element()
    }

    fn picker(&self, item: &Item, stands: bool) -> Popover {
        let (view, id) = (self.view.downgrade(), item.id);
        let given = item.reactions.clone();
        let face = IconName::FaceSlightlySmilingPlus;
        Popover::new(self.id("react", item))
            .anchor(Anchor::TopRight)
            .trigger(
                self.button("add-reaction", item, face, "React")
                    .tab_stop(stands),
            )
            .content(move |_, _, cx| {
                h_flex()
                    .gap(px(2.))
                    .children(Reaction::ALL.into_iter().enumerate().map(|(at, reaction)| {
                        let view = view.clone();
                        Button::new(("reaction", at))
                            .ghost()
                            .small()
                            .size(px(34.))
                            .for_fingers(cx)
                            .rounded(px(17.))
                            .selected(given.contains(&reaction))
                            .accessibility_label(reaction.label())
                            .tooltip(reaction.label())
                            .child(div().text_size(px(18.)).child(reaction.emoji()))
                            .on_click(cx.listener(move |popover, _, window, cx| {
                                react(&view, id, reaction, cx);
                                popover.dismiss(window, cx);
                            }))
                    }))
            })
    }

    /// One that was given. A click takes it back.
    fn reaction(&self, item: &Item, reaction: Reaction) -> AnyElement {
        let (view, id) = (self.view.downgrade(), item.id);
        let (hush, ring) = (self.cx.hush(), self.cx.theme().ring);
        let hovered = hush.raise_hover;
        self.pill(("reaction", reaction as usize), item)
            .aria_label(format!("{}. Take it back", reaction.label()))
            .hover(move |this| this.bg(hovered))
            .focus_visible(move |this| this.border_color(ring))
            .child(div().text_size(rems(0.9375)).child(reaction.emoji()))
            .on_click(move |_, _, cx| react(&view, id, reaction, cx))
            .into_any_element()
    }

    fn replies(&self, item: &Item, replies: &Replies) -> AnyElement {
        let (view, id) = (self.view.downgrade(), item.id);
        let (hush, ring) = (self.cx.hush(), self.cx.theme().ring);
        let hovered = hush.raise_hover;
        let words = match replies.count {
            1 => "1 reply".to_string(),
            n => format!("{n} replies"),
        };
        let open_now = self.this.focused.read(self.cx).talk == Some(id);
        let faces = replies.by.iter().take(FACES);
        let faces = faces.filter_map(|agent| self.fleet.agent(*agent));
        self.pill("replies", item)
            .aria_label(format!("Show {words}"))
            .aria_selected(open_now)
            .hover(move |this| this.bg(hovered))
            .focus_visible(move |this| this.border_color(ring))
            .when(open_now, |this| this.bg(hush.raise_hover))
            .children(faces.map(|agent| {
                AgentAvatar::from_seed(agent.persona.avatar_seed).size(AvatarSize::Small)
            }))
            .child(div().font_medium().text_size(rems(0.8125)).child(words))
            .on_click(move |_, _, cx| open(&view, id, cx))
            .into_any_element()
    }

    fn pill(&self, part: impl Into<ElementId>, item: &Item) -> ObservedElement<Stateful<Div>> {
        h_flex()
            .id((part.into(), item.id.to_string()))
            .test_support()
            .role(Role::Button)
            .tab_index(0)
            .h(px(27.))
            .for_fingers(self.cx)
            .px(px(9.))
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .border_color(transparent_black())
            .bg(self.cx.hush().raise)
            .cursor_pointer()
    }
}

fn react(view: &WeakEntity<Transcript>, item: ItemId, reaction: Reaction, cx: &mut App) {
    if let Some(view) = view.upgrade() {
        view.update(cx, |this, cx| this.react(item, reaction, cx));
    }
}

fn open(view: &WeakEntity<Transcript>, head: ItemId, cx: &mut App) {
    if let Some(view) = view.upgrade() {
        let focused = view.read(cx).focused.clone();
        focused.update(cx, |focused, cx| focused.talk_about(Some(head), cx));
    }
}
