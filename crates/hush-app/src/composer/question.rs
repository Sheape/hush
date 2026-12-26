//! The questions of one request: options to pick, words to write, or both.

use crate::{theme::ActiveHush as _, ui::ForFingers as _};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _,
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        radio::Radio,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::request::Question;

pub enum FormEvent {
    Submit,
    Changed,
}

pub struct Form {
    questions: Vec<Asked>,
    /// How tall it may get before it scrolls.
    pub room: Pixels,
    _subscriptions: Vec<Subscription>,
}

struct Asked {
    question: Question,
    chosen: Vec<bool>,
    /// For free text. A secret never leaves it except as the answer.
    words: Option<Entity<InputState>>,
}

impl EventEmitter<FormEvent> for Form {}

impl Form {
    pub fn new(questions: Vec<Question>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut _subscriptions = Vec::new();
        let questions = questions.into_iter().enumerate().map(|(at, question)| {
            // A question nobody could answer would hold up the agent for good.
            let words = (question.free_text || question.options.is_empty()).then(|| {
                let hint = match (question.secret, question.options.is_empty()) {
                    (true, _) => "Not shown and not kept",
                    (_, true) => "Your answer",
                    _ => "Or in your own words",
                };
                let secret = question.secret;
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(secret));
                _subscriptions.push(cx.subscribe(&input, move |this: &mut Self, _, event, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => cx.emit(FormEvent::Submit),
                        InputEvent::Change => this.wrote(at, cx),
                        _ => {}
                    }
                }));
                input
            });
            Asked {
                chosen: vec![false; question.options.len()],
                question,
                words,
            }
        });
        Self {
            questions: questions.collect(),
            room: px(320.),
            _subscriptions,
        }
    }

    /// Put the cursor in the first field, if there is nothing to pick before it.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let first = self.questions.first();
        let words = first.filter(|a| a.question.options.is_empty());
        let Some(words) = words.and_then(|a| a.words.clone()) else {
            return false;
        };
        words.update(cx, |input, cx| input.focus(window, cx));
        true
    }

    /// Writing an answer to a question with one answer takes back the picked option.
    fn wrote(&mut self, at: usize, cx: &mut Context<Self>) {
        let asked = &mut self.questions[at];
        let empty = asked
            .words
            .as_ref()
            .is_none_or(|w| w.read(cx).value().is_empty());
        if !asked.question.multi && !empty {
            asked.chosen.fill(false);
        }
        self.changed(cx);
    }

    fn pick(&mut self, at: usize, option: usize, window: &mut Window, cx: &mut Context<Self>) {
        let asked = &mut self.questions[at];
        if asked.question.multi {
            asked.chosen[option] = !asked.chosen[option];
        } else {
            asked.chosen.fill(false);
            asked.chosen[option] = true;
            if let Some(words) = &asked.words {
                words.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(FormEvent::Changed);
        cx.notify();
    }

    /// `None` until every question has an answer.
    pub fn answers(&self, cx: &App) -> Option<Vec<(String, Vec<String>)>> {
        let answer = |asked: &Asked| {
            let options = asked.question.options.iter().zip(&asked.chosen);
            let chosen = options
                .filter(|(_, on)| **on)
                .map(|(option, _)| option.label.clone());
            let words = asked.words.as_ref().map(|w| w.read(cx).value());
            let words = words.map(|w| match asked.question.secret {
                true => w.to_string(), // spaces may belong to it
                false => w.trim().to_string(),
            });
            let all: Vec<String> = chosen.chain(words.filter(|w| !w.is_empty())).collect();
            (!all.is_empty()).then(|| (asked.question.key.clone(), all))
        };
        self.questions.iter().map(answer).collect()
    }

    fn question(&self, at: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let asked = &self.questions[at];
        let (question, quiet) = (&asked.question, cx.theme().muted_foreground);
        let options = question.options.iter().zip(&asked.chosen).enumerate();
        let options = options.map(|(option, (choice, on))| {
            let id = ElementId::from((SharedString::from(format!("option-{at}")), option));
            let detail = choice
                .detail
                .clone()
                .map(|detail| div().text_xs().text_color(quiet).child(detail));
            let label = SharedString::from(choice.label.clone());
            let pick =
                cx.listener(move |this, _: &bool, window, cx| this.pick(at, option, window, cx));
            if question.multi {
                Checkbox::new(id)
                    .small()
                    .for_fingers(cx)
                    .label(label)
                    .checked(*on)
                    .children(detail)
                    .on_change(pick)
                    .into_any_element()
            } else {
                Radio::new(id)
                    .small()
                    .for_fingers(cx)
                    .label(label)
                    .checked(*on)
                    .children(detail)
                    .on_change(pick)
                    .into_any_element()
            }
        });
        let words = asked.words.as_ref().map(|words| {
            let input = Input::new(words)
                .small()
                .for_fingers(cx)
                .aria_label(question.text.clone());
            let input = if question.secret {
                input.mask_toggle()
            } else {
                input
            };
            let id = SharedString::from(format!("answer-{at}"));
            div().id(id).test_support().max_w(px(480.)).child(input)
        });
        v_flex()
            .flex_none()
            .gap_2()
            .child(
                v_flex()
                    .children(
                        question.header.clone().map(|header| {
                            div().text_xs().text_color(cx.hush().faint).child(header)
                        }),
                    )
                    .child(div().font_medium().child(question.text.clone()))
                    .when(question.multi, |this| {
                        this.child(div().text_xs().text_color(quiet).child("Choose any number"))
                    }),
            )
            .children(options)
            .children(words)
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("questions")
            .max_h(self.room)
            .gap_4()
            .children((0..self.questions.len()).map(|at| self.question(at, cx)))
            .overflow_y_scrollbar()
    }
}
