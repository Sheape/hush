//! What agents of a thread wait for the user to decide, docked above the composer.
//!
//! The one waiting longest is open, right above the composer. The others are lines on top
//! of it, so whatever arrives pushes nothing that is already there.

use super::card::{Answered, Card};
use crate::{
    fleet::{FleetExt as _, Of, Topic},
    theme::ActiveHush as _,
    thread::Focused,
    ui::{AgentAvatar, AvatarSize, ForFingers as _, fmt},
};
use gpui_kit::{
    component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::{
    ids::{RequestId, ThreadId},
    request::{Request, RequestBody},
};
use std::collections::BTreeMap;

/// Lines shown besides the open request, in a small window and in others.
const LINES: [usize; 2] = [1, 3];
pub(super) const SMALL: Pixels = px(640.);

/// The last request was answered from the keyboard, which has nowhere to go now.
pub struct Cleared;

pub struct Requests {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// Oldest first. A card keeps what was filled in while another one is open.
    cards: Vec<(RequestId, Entity<Card>)>,
    open: Option<RequestId>,
    scroll: ScrollHandle,
    /// Something above or in the open request changed, so bring it back into view.
    room: Pixels,
    reveal: bool,
    _answers: BTreeMap<RequestId, [Subscription; 2]>,
    _changes: Subscription,
    _target: Subscription,
}

impl EventEmitter<Cleared> for Requests {}

impl Requests {
    pub fn new(
        thread: ThreadId,
        focused: Entity<Focused>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            thread,
            _target: cx.observe_in(&focused, window, |this, _, window, cx| {
                this.visit(window, cx);
            }),
            focused,
            cards: Vec::new(),
            open: None,
            scroll: ScrollHandle::new(),
            room: Pixels::MAX,
            reveal: false,
            _answers: BTreeMap::new(),
            _changes: cx.subscribe_in(&cx.daemons(), window, |this, _, changed, window, cx| {
                if changed.changes.touches(Topic::Requests) {
                    this.sync(window, cx);
                }
            }),
        };
        this.sync(window, cx);
        this
    }

    fn visit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.focused.read(cx).pending_request
            && self.cards.iter().any(|(card, _)| *card == id)
        {
            self.focused
                .update(cx, |focus, _| focus.pending_request = None);
            self.show(Some(id), false, window, cx);
            cx.notify();
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut waiting: Vec<Request> = {
            let fleet = cx.fleet();
            fleet
                .thread_requests(self.thread)
                .map(|r| r.it.clone())
                .collect()
        };
        waiting.sort_by_key(|r| (r.at, r.id));
        if waiting
            .iter()
            .map(|r| r.id)
            .eq(self.cards.iter().map(|(id, _)| *id))
        {
            return;
        }
        let mut known: BTreeMap<_, _> = std::mem::take(&mut self.cards).into_iter().collect();
        let had_focus = self
            .open
            .and_then(|id| known.get(&id))
            .is_some_and(|card| card.read(cx).has_focus(window, cx));
        for request in waiting {
            let id = request.id;
            let room = self.room;
            let card = known.remove(&id).unwrap_or_else(|| {
                let card = cx.new(|cx| Card::new(request, room, window, cx));
                let answered = cx.subscribe(&card, |_, _, Answered, cx| cx.notify());
                let changed = cx.observe(&card, |_, _, cx| cx.notify());
                self._answers.insert(id, [answered, changed]);
                card
            });
            self.cards.push((id, card));
        }
        for id in known.keys() {
            self._answers.remove(id);
        }
        self.visit(window, cx);
        if self.card().is_none() {
            let next = self.cards.first().map(|(id, _)| *id);
            self.show(next, had_focus, window, cx);
        }
        self.reveal = true;
        cx.notify();
    }

    fn card(&self) -> Option<&Entity<Card>> {
        let open = self.open?;
        self.cards
            .iter()
            .find(|(id, _)| *id == open)
            .map(|(_, card)| card)
    }

    fn show(
        &mut self,
        id: Option<RequestId>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open = id;
        self.reveal = true;
        match self.card().cloned() {
            Some(card) => card.update(cx, |card, cx| {
                card.appeared(cx);
                if focus {
                    card.focus(window, cx);
                }
            }),
            None if focus => cx.emit(Cleared),
            None => {}
        }
        cx.notify();
    }

    /// Hand the keyboard to the open request, if there is one.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(card) = self.card().cloned() {
            card.update(cx, |card, cx| card.focus(window, cx));
        }
    }

    /// The open request may be as tall as `room`.
    pub fn fit(&mut self, room: Pixels, cx: &mut Context<Self>) {
        if self.room == room {
            return;
        }
        self.room = room;
        self.reveal = true;
        cx.notify();
        for (_, card) in &self.cards {
            card.update(cx, |card, cx| card.fit(room, cx));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    fn line(
        &self,
        request: &Of<Request>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let id = request.id;
        let (name, face) = {
            let fleet = cx.fleet();
            let agent = fleet.agent(request.agent)?;
            let face = AgentAvatar::new(&agent).size(AvatarSize::Small);
            (agent.persona.name.clone(), face)
        };
        let what = match &request.body {
            RequestBody::Approval { title, .. } => title.clone(),
            RequestBody::Question { questions } => questions
                .first()
                .map(|q| q.text.clone())
                .unwrap_or_default(),
        };
        let (hover, ring) = (cx.hush().raise, cx.theme().ring);
        Some(
            h_flex()
                .id(ElementId::Uuid(id.as_uuid()))
                .test_support()
                .role(Role::Button)
                .aria_label(format!("{name} waits too: {what}"))
                .tab_index(0)
                .h(px(28.))
                .for_fingers(cx)
                .px_3()
                .gap_2()
                .rounded(px(14.))
                .bg(cx.hush().card)
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .hover(|this| this.bg(hover))
                .focus_visible(|this| this.border_color(ring))
                .child(face)
                .child(div().flex_none().font_medium().child(name))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(what.replace('\n', " ")),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.hush().waiting)
                        .child("Waiting"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show(Some(id), true, window, cx);
                })),
        )
    }
}

impl Render for Requests {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(card) = self.card().cloned() else {
            return div().into_any_element();
        };
        let others = self.cards.iter().map(|(id, _)| *id);
        let others: Vec<RequestId> = others.filter(|id| Some(*id) != self.open).collect();
        let most = LINES[usize::from(window.viewport_size().height >= SMALL)];
        let hidden = others.len().saturating_sub(most);
        let mut lines = Vec::new();
        for id in others.iter().take(most).rev() {
            let request = {
                let fleet = cx.fleet();
                let found = fleet.requests().find(|r| r.id == *id);
                found.map(|r| (r.daemon, r.online, r.it.clone()))
            };
            if let Some((daemon, online, it)) = request {
                let request = Of {
                    daemon,
                    online,
                    it: &it,
                };
                lines.extend(self.line(&request, cx));
            }
        }
        if std::mem::take(&mut self.reveal) {
            self.scroll
                .scroll_to_item(lines.len() + usize::from(hidden > 0));
        }
        // Or the words behind would show between the requests and the field.
        let shade = BoxShadow::new(px(0.), px(8.), cx.theme().background)
            .blur_radius(px(12.))
            .spread_radius(px(6.));
        let moves = |scroll: &ScrollHandle| scroll.max_offset().y > px(1.);
        let scrolls = moves(&self.scroll);
        let (this, scroll) = (cx.weak_entity(), self.scroll.clone());
        let look = canvas(
            move |_, _, cx| {
                if moves(&scroll) != scrolls {
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            },
            |_, (), _, _| {},
        );
        // In a small window the requests scroll, and the message below stays in reach.
        v_flex()
            .id("requests")
            .w_full()
            .min_h_0()
            .rounded(px(20.))
            .shadow(vec![shade])
            // They float over the transcript, which must not hear their clicks.
            // A wheel moves the transcript, unless something here can move: a row below that
            // scrolls sideways would take it first.
            .map(|this| match scrolls || card.read(cx).scrolls() {
                true => this.occlude(),
                false => this.block_mouse_except_scroll(),
            })
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap_1()
            .when(hidden > 0, |this| {
                this.child(
                    div()
                        .px_3()
                        .rounded(px(14.))
                        .bg(cx.hush().card)
                        .text_xs()
                        .text_color(cx.hush().faint)
                        .child(format!("{} more after these", fmt::count(hidden as u64))),
                )
            })
            .children(lines)
            .child(div().flex_none().child(card.clone()))
            .child(look.absolute().size_0())
            .test_support()
            .into_any_element()
    }
}
