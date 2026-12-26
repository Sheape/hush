//! What agents were asked about the page, beside the passages it is about.

use super::{
    Held, ThreadPage,
    passage::{self, Answer, Question},
    word_diff::{self, Words},
};
use crate::{
    fleet::FleetExt as _,
    nav::{self, Spot},
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize, ForFingers as _, copy_button},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, Size, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::ids::ItemId;
use std::{ops::Range, rc::Rc};

pub(super) type Id = (ItemId, usize);

/// Longer ones scroll in their card.
const TALLEST: Pixels = px(220.);

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Note {
    question: Question,
    name: SharedString,
    seed: u64,
    /// Where the passage is now, if it still is there.
    pub range: Option<Range<usize>>,
    /// What the suggestion changes.
    change: Option<Rc<Words>>,
}

impl Note {
    pub fn color(&self, cx: &App) -> Hsla {
        let accents = cx.hush().accents;
        accents[(self.seed % accents.len() as u64) as usize]
    }

    pub fn suggests(&self) -> bool {
        matches!(self.question.answer, Answer::Suggests { .. })
    }
}

impl ThreadPage {
    /// Bring the notes in line with the messages and the text.
    pub(super) fn take_notes(&mut self, cx: &mut Context<Self>) {
        if self.refresh_notes(cx) {
            self.mark(cx);
            cx.notify();
        }
    }

    pub(super) fn refresh_notes(&mut self, cx: &App) -> bool {
        if !self.is_ready() {
            return false;
        }
        let text = self.text(cx);
        let latest = self.theirs.as_ref().unwrap_or(&self.page);
        let dismissed = cx.try_global::<Held>().map(|held| &held.dismissed);
        let fleet = cx.fleet();
        let items = fleet.transcript(self.thread).map_or(&[][..], |t| &t.items);
        let works = |agent| {
            let agent = fleet.agent(agent);
            agent.is_some_and(|agent| agent.online && agent.status.is_active())
        };
        let mut notes = Vec::new();
        for question in passage::questions(items, works) {
            if dismissed.is_some_and(|gone| gone.contains(&question.id)) {
                continue;
            }
            let range = question.passage.find(&text);
            let change = match &question.answer {
                Answer::Suggests { text: new, at } => {
                    let taken = latest.history.iter().any(|revision| {
                        revision.agent == Some(question.agent) && revision.updated_at >= *at
                    });
                    if range.is_none() && taken {
                        continue;
                    }
                    let known = self.notes.iter().find(|n| n.question == question);
                    let known = known.and_then(|note| note.change.clone());
                    Some(known.unwrap_or_else(|| {
                        Rc::new(word_diff::compare(&question.passage.text, new))
                    }))
                }
                // Nothing came of it, and the passage moved on.
                Answer::Said(_) | Answer::None if range.is_none() => continue,
                _ => None,
            };
            let agent = fleet.agent(question.agent);
            notes.push(Note {
                name: agent.map_or("An agent".into(), |a| a.persona.name.clone().into()),
                seed: agent.map_or(0, |a| a.persona.avatar_seed),
                range,
                change,
                question,
            });
        }
        drop(fleet);
        notes.sort_by_key(|note| note.range.as_ref().map(|range| range.start));
        if notes == self.notes {
            return false;
        }
        if notes.is_empty() && crate::ui::is_touch(cx) {
            self.notes_open = false;
        }
        self.notes = notes;
        true
    }

    fn dismiss(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        cx.default_global::<Held>().dismissed.insert(id);
        self.take_notes(cx);
        if !crate::ui::is_touch(cx) {
            self.take_focus(window, cx);
        }
    }

    /// Put the agent's words in, unless the passage is no longer the one it read.
    fn accept(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.take_notes(cx);
        if self.theirs.is_some() {
            return;
        }
        let Some(note) = self.notes.iter().find(|note| note.question.id == id) else {
            return;
        };
        let Answer::Suggests { text: new, .. } = note.question.answer.clone() else {
            return;
        };
        let agent = note.question.agent;
        let Some(range) = note.question.passage.find(&self.text(cx)) else {
            return;
        };
        self.save(window, cx);
        let place = range.start..range.start + new.len();
        cx.default_global::<Held>().dismissed.insert(id);
        self.replace(range, &new, window, cx);
        self.queue(self.text(cx), Some(agent));
        self.save_next(window, cx);
        self.reveal(place, window, cx);
    }

    pub(super) fn note(&self, note: &Note, cx: &mut Context<Self>) -> AnyElement {
        let question = &note.question;
        let id = question.id;
        let key = SharedString::from(format!("{}-{}", id.0, id.1));
        let (quiet, waiting) = (cx.theme().muted_foreground, cx.hush().waiting);
        let color = note.color(cx);
        let place = match &note.range {
            Some(range) => {
                let range = range.clone();
                let line = self.text(cx)[..range.start].matches('\n').count() + 1;
                Button::new("show")
                    .xsmall()
                    .for_fingers(cx)
                    .ghost()
                    .label(format!("Line {line}"))
                    .tooltip("Show it on the page")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reveal(range.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let words = |text: SharedString| div().text_color(quiet).child(text);
        let framed = |id: &'static str, text: AnyElement| {
            div()
                .id(id)
                .test_support()
                .max_h(TALLEST)
                .overflow_y_scroll()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(10.))
                .bg(cx.hush().wash)
                .line_height(relative(1.5))
                .child(text)
        };
        let body: AnyElement = match (&question.answer, &note.change) {
            (Answer::Suggests { .. }, Some(change)) if note.range.is_some() => {
                framed("change", word_diff::draw(change, cx).into_any_element()).into_any_element()
            }
            (Answer::Suggests { text, .. }, _) => v_flex()
                .gap_2()
                .child(div().text_color(waiting).child(format!(
                    "This passage changed after {} read it, so nothing was replaced.",
                    note.name
                )))
                .child(framed("change", text.clone().into_any_element()))
                .into_any_element(),
            (Answer::Waiting, _) => words("Working on it".into()).into_any_element(),
            (Answer::Said(_), _) => {
                words("Answered in the chat and suggests no other words.".into()).into_any_element()
            }
            (Answer::None, _) => words("Stopped without an answer.".into()).into_any_element(),
        };
        let dismiss = Button::new("dismiss")
            .small()
            .for_fingers(cx)
            .ghost()
            .label("Dismiss")
            .on_click(cx.listener(move |this, _, window, cx| this.dismiss(id, window, cx)));
        let actions = h_flex().gap_1().flex_wrap();
        let actions = match &question.answer {
            Answer::Waiting => None,
            Answer::Suggests { text, .. } => Some(match note.range.is_some() {
                true => actions
                    .child(
                        Button::new("use")
                            .small()
                            .for_fingers(cx)
                            .primary()
                            .label("Use this")
                            .disabled(self.theirs.is_some())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.accept(id, window, cx);
                            })),
                    )
                    .child(dismiss),
                false => actions
                    .child(copy_button("copy", Size::Small, cx).value(text.clone()))
                    .child(dismiss),
            }),
            Answer::Said(item) => {
                let (thread, item) = (self.thread, *item);
                Some(
                    actions
                        .child(
                            Button::new("chat")
                                .small()
                                .for_fingers(cx)
                                .ghost()
                                .icon(IconName::MessageSquare)
                                .label("Show the answer")
                                .on_click(move |_, _, cx| nav::go_to(thread, Spot::Item(item), cx)),
                        )
                        .child(dismiss),
                )
            }
            Answer::None => Some(actions.child(dismiss)),
        };
        v_flex()
            .id((ElementId::from("note"), key))
            .test_support()
            .role(Role::Group)
            .aria_label(format!("{} on {}", note.name, question.passage.place()))
            .w_full()
            .gap_2()
            .p_3()
            .rounded(px(14.))
            .bg(cx.hush().card)
            .border_l_2()
            .border_color(color)
            .text_sm()
            .child(
                h_flex()
                    .gap_2()
                    .child(AgentAvatar::from_seed(note.seed).size(AvatarSize::Small))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(note.name.clone()),
                    )
                    .child(place),
            )
            .when(!question.asked.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(quiet)
                        .line_clamp(3)
                        .child(format!("You asked: {}", question.asked)),
                )
            })
            .child(body)
            .children(actions)
            .into_any_element()
    }
}
