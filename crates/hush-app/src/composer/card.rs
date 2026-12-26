//! One request: who asks, exactly what for, and the ways to answer.

use super::{
    AnswerRequest,
    question::{Form, FormEvent},
    requests::SMALL,
    verbatim::{Verbatim, spelled_out},
};
use crate::{
    bind,
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    ui::{AgentAvatar, Ago, DiffView, ForFingers as _, is_only_diff, is_touch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        kbd::Kbd,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    ids::RequestId,
    request::{Answer, Request, RequestBody},
};
use std::time::{Duration, Instant};

actions!(request, [Allow, AlwaysAllow, Deny, DenyWithReason]);

/// A card that has just taken another's place ignores answers for this long: they were
/// meant for what was there before.
const SETTLING: Duration = Duration::from_millis(500);
const CONTEXT: &str = "Request";

pub(super) fn init(cx: &mut App) {
    bind("y", Allow, Some(CONTEXT), cx);
    bind("a", AlwaysAllow, Some(CONTEXT), cx);
    bind("n", Deny, Some(CONTEXT), cx);
    bind("r", DenyWithReason, Some(CONTEXT), cx);
}

/// The card changed how it looks to the list around it.
pub struct Answered;

pub struct Card {
    request: Request,
    body: Body,
    focus: FocusHandle,
    appeared: Instant,
    /// An answer is on its way.
    sending: bool,
    problem: Option<SharedString>,
    /// How tall it may be.
    room: Pixels,
    details: ScrollHandle,
    scrolls: bool,
    /// Not all of the details fit, which the card says.
    more: bool,
    _subscriptions: Vec<Subscription>,
}

enum Body {
    Approval {
        subject: Option<Verbatim>,
        /// Prose, or a diff.
        detail: Option<Detail>,
        /// The harness passed on only the beginning of what it wants to do.
        cut_off: bool,
        /// What "Always allow" covers, if it is on offer.
        always: Option<SharedString>,
        reason: Entity<InputState>,
        giving_reason: bool,
    },
    Question(Entity<Form>),
}

enum Detail {
    Words(SharedString),
    Text(Verbatim),
    Diff(SharedString),
}

impl EventEmitter<Answered> for Card {}

impl Card {
    pub fn new(
        request: Request,
        room: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut _subscriptions = Vec::new();
        let body = match &request.body {
            RequestBody::Approval {
                title,
                detail,
                always,
            } => {
                let reason = cx.new(|cx| {
                    InputState::new(window, cx).placeholder("What should they do instead?")
                });
                _subscriptions.push(cx.subscribe_in(&reason, window, |this, _, event, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.deny(cx);
                    }
                }));
                let (subject, detail, cut_off) = what(title, detail.as_deref());
                Body::Approval {
                    subject,
                    detail,
                    cut_off,
                    always: always.as_deref().map(|text| spelled_out(text).into()),
                    reason,
                    giving_reason: false,
                }
            }
            RequestBody::Question { questions } => {
                let form = cx.new(|cx| Form::new(questions.clone(), window, cx));
                _subscriptions.push(cx.subscribe(&form, |this, _, event, cx| match event {
                    FormEvent::Submit => this.submit(cx),
                    FormEvent::Changed => cx.notify(),
                }));
                Body::Question(form)
            }
        };
        Self {
            request,
            body,
            focus: cx.focus_handle(),
            appeared: cx.background_executor().now(),
            sending: false,
            problem: None,
            room,
            details: ScrollHandle::new(),
            scrolls: false,
            more: false,
            _subscriptions,
        }
    }

    /// It took the place of another card, perhaps under the pointer.
    pub fn appeared(&mut self, cx: &mut Context<Self>) {
        self.appeared = cx.background_executor().now();
        cx.notify();
    }

    pub fn fit(&mut self, room: Pixels, cx: &mut Context<Self>) {
        if self.room != room {
            self.room = room;
            cx.notify();
        }
    }

    /// Whether a wheel over it has something to move.
    pub fn scrolls(&self) -> bool {
        self.scrolls
    }

    fn can_scroll(&self) -> bool {
        let inside = match &self.body {
            Body::Approval {
                subject, detail, ..
            } => {
                subject.as_ref().is_some_and(Verbatim::scrolls)
                    || match detail {
                        Some(Detail::Text(text)) => text.scrolls(),
                        Some(Detail::Diff(_)) => true,
                        Some(Detail::Words(_)) | None => false,
                    }
            }
            Body::Question(_) => true,
        };
        inside || self.details.max_offset().y > px(1.)
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Approval { .. } => self.focus.focus(window, cx),
            Body::Question(form) => {
                let taken = form.update(cx, |form, cx| form.focus(window, cx));
                if !taken {
                    self.focus.focus(window, cx);
                }
            }
        }
    }

    /// Whether the keys y, a and n mean an answer rather than text.
    fn hears_keys(&self, window: &Window, cx: &App) -> bool {
        match &self.body {
            Body::Approval { reason, .. } => !reason.read(cx).focus_handle(cx).is_focused(window),
            Body::Question(_) => false,
        }
    }

    fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let settled = cx.background_executor().now() - self.appeared >= SETTLING;
        if self.sending || !settled {
            return;
        }
        let id = self.request.id;
        let Some(daemon) = home(id, cx) else { return };
        let sent = cx.call(
            daemon,
            hush_protocol::Request::Answer {
                request: id,
                answer,
            },
        );
        self.sending = true;
        self.problem = None;
        // Detached: leaving the thread must not take the answer back.
        cx.spawn(async move |this, cx| {
            if let Err(failure) = sent.await {
                let _ = this.update(cx, |this, cx| {
                    this.sending = false;
                    this.problem = Some(failure.message.into());
                    cx.notify();
                });
            }
        })
        .detach();
        cx.emit(Answered);
        cx.notify();
    }

    fn allow(&mut self, always: bool, cx: &mut Context<Self>) {
        match self.body {
            Body::Approval { always: None, .. } if always => {}
            Body::Approval { .. } => self.answer(Answer::Allow { always }, cx),
            Body::Question(_) => {}
        }
    }

    fn deny(&mut self, cx: &mut Context<Self>) {
        let Body::Approval { reason, .. } = &self.body else {
            return;
        };
        let reason = Some(reason.read(cx).value().trim().to_string());
        let reason = reason.filter(|reason| !reason.is_empty());
        self.answer(Answer::Deny { reason }, cx);
    }

    fn give_reason(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Approval {
            reason,
            giving_reason,
            ..
        } = &mut self.body
        else {
            return;
        };
        *giving_reason = on;
        if on {
            reason.update(cx, |input, cx| input.focus(window, cx));
        } else {
            reason.update(cx, |input, cx| input.set_value("", window, cx));
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Body::Question(form) = &self.body else {
            return;
        };
        if let Some(answers) = form.read(cx).answers(cx) {
            self.answer(Answer::Answers { answers }, cx);
        }
    }

    fn header(&self, cx: &App) -> Div {
        let asks = match &self.body {
            Body::Approval { .. } => "needs your OK",
            Body::Question(_) => "has a question",
        };
        let quiet = cx.theme().muted_foreground;
        let surface = surface(cx);
        let fleet = cx.fleet();
        let agent = fleet.agent(self.request.agent);
        let alone = fleet.thread_agents(self.request.thread).count() == 1;
        let place = agent.map(|a| {
            let machine = fleet.machine(a.machine).map(|m| m.name.clone());
            let folder = a.cwd.rsplit('/').next().unwrap_or(&a.cwd).to_string();
            let machine = machine.map(|m| format!(" on {m}")).unwrap_or_default();
            match alone {
                true => format!("In {folder}{machine}"),
                false => format!("{}, in {folder}{machine}", a.role),
            }
        });
        // Very large text needs the width for who asks what.
        let timed = cx.theme().font_size < px(24.);
        h_flex()
            .when(!timed, |header| {
                header.items_start().line_height(relative(1.15))
            })
            .gap(px(12.))
            .children(agent.map(|a| AgentAvatar::new(&a).on(surface)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_x_1()
                            .child(
                                div().min_w_0().truncate().font_semibold().child(
                                    agent.map_or("An agent".into(), |a| a.persona.name.clone()),
                                ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .when(!timed, |ask| ask.text_xs())
                                    .child(asks),
                            ),
                    )
                    .children(
                        place
                            .map(|place| div().text_xs().truncate().text_color(quiet).child(place)),
                    ),
            )
            .when(timed, |header| {
                let ago = Ago::new("asked", self.request.at);
                let quiet = cx.hush().faint;
                header.child(div().flex_none().text_xs().text_color(quiet).child(ago))
            })
    }

    /// `keys` says whether the letters answer now.
    fn buttons(&self, keys: bool, cx: &mut Context<Self>) -> Div {
        let off = self.sending;
        let row = h_flex().flex_1().min_w_0().flex_wrap().gap(px(8.));
        let touch = is_touch(cx);
        let answer = |id, label, key| {
            if touch {
                Button::new(id)
                    .small()
                    .h_auto()
                    .px(px(8.))
                    .py(px(4.))
                    .max_w_full()
                    .accessibility_label(label)
                    .child(div().min_w_0().whitespace_normal().child(label))
            } else {
                keyed(id, label, key, keys)
            }
        };
        match &self.body {
            Body::Approval {
                reason,
                giving_reason: true,
                ..
            } => row
                .child(
                    div().flex_1().min_w(px(160.)).child(
                        Input::new(reason)
                            .small()
                            .for_fingers(cx)
                            .aria_label("Why not"),
                    ),
                )
                .child(
                    Button::new("deny")
                        .small()
                        .for_fingers(cx)
                        .outline()
                        .label("Deny")
                        .disabled(off)
                        .on_click(cx.listener(|this, _, _, cx| this.deny(cx))),
                )
                .child(
                    Button::new("no-reason")
                        .small()
                        .for_fingers(cx)
                        .ghost()
                        .label("Back")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.give_reason(false, window, cx)),
                        ),
                ),
            Body::Approval { always, .. } => row
                .child(
                    answer("allow", "Allow", "y")
                        .for_fingers(cx)
                        .primary()
                        .disabled(off)
                        .on_click(cx.listener(|this, _, _, cx| this.allow(false, cx))),
                )
                .when_some(always.clone(), |this, covers| {
                    this.child(
                        answer("always-allow", "Always allow", "a")
                            .for_fingers(cx)
                            .outline()
                            .accessibility_label(format!("Always allow: {covers}"))
                            .disabled(off)
                            .on_click(cx.listener(|this, _, _, cx| this.allow(true, cx))),
                    )
                })
                .child(
                    answer("deny", "Deny", "n")
                        .for_fingers(cx)
                        .outline()
                        .disabled(off)
                        .on_click(cx.listener(|this, _, _, cx| this.deny(cx))),
                )
                .child(
                    answer("deny-with-reason", "Deny and say why", "r")
                        .for_fingers(cx)
                        .ghost()
                        .disabled(off)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.give_reason(true, window, cx)),
                        ),
                ),
            Body::Question(form) => {
                let ready = form.read(cx).answers(cx).is_some();
                row.child(
                    Button::new("send-answer")
                        .small()
                        .for_fingers(cx)
                        .primary()
                        .label("Send answer")
                        .disabled(off || !ready)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
                .child(
                    Button::new("dismiss")
                        .small()
                        .for_fingers(cx)
                        .ghost()
                        .label("Skip")
                        .tooltip("Let the agent go on without an answer")
                        .disabled(off)
                        .on_click(cx.listener(|this, _, _, cx| this.answer(Answer::Dismiss, cx))),
                )
            }
        }
    }
}

/// Where a request is answered now. A daemon paired twice may have gone offline once.
fn home(id: RequestId, cx: &App) -> Option<crate::fleet::DaemonId> {
    let fleet = cx.fleet();
    fleet.requests().find(|r| r.id == id).map(|r| r.daemon)
}

fn surface(cx: &App) -> Hsla {
    cx.hush().card.blend(cx.hush().waiting.opacity(0.06))
}

/// A button with its key beside the label while the key works. Its place stays empty
/// otherwise: a button must not move when the press that reaches it brings the focus.
fn keyed(id: &'static str, label: &'static str, key: &'static str, works: bool) -> Button {
    let both = h_flex().gap(px(6.)).child(label).child(
        div()
            .id(key)
            .opacity(0.6)
            .text_xs()
            .child(Kbd::label(key).appearance(false))
            .map(|this| match works {
                true => this.test_support().into_any_element(),
                false => this.into_any_element(),
            }),
    );
    let button = Button::new(id)
        .small()
        .max_w_full()
        .accessibility_label(label);
    if works {
        return button.child(both);
    }
    let alone = h_flex().absolute().inset_0().justify_center();
    let alone = alone.child(div().min_w_0().truncate().child(label));
    let both = both.invisible().min_w_0().overflow_hidden();
    button.child(div().relative().min_w_0().child(both).child(alone))
}

/// The key that brings the focus to the card, where the letters work.
fn way_here(focused: bool, window: &Window, cx: &App) -> Option<AnyElement> {
    if is_touch(cx) {
        return None;
    }
    let key = Kbd::global_binding_for_action(&AnswerRequest, window)?;
    let hint = h_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(key.appearance(false))
        .child("to answer");
    Some(if focused {
        hint.invisible().into_any_element()
    } else {
        hint.id("way-here").test_support().into_any_element()
    })
}

/// Splits an approval into what must be read letter by letter and what explains it.
fn what(title: &str, detail: Option<&str>) -> (Option<Verbatim>, Option<Detail>, bool) {
    let subject = || Some(Verbatim::new(title));
    let start = title.strip_suffix('…').map(flat);
    let Some(detail) = detail.filter(|d| !d.trim().is_empty()) else {
        return (subject(), None, start.is_some());
    };
    let shows = |line: &str| spelled_out(line) == line.replace('\t', "    ");
    if is_only_diff(detail) && detail.lines().all(shows) {
        return (
            subject(),
            Some(Detail::Diff(detail.to_string().into())),
            start.is_some(),
        );
    }
    // Harnesses that shorten a command in the title give all of it in the detail.
    if start
        .as_ref()
        .is_some_and(|start| flat(detail).contains(start.as_str()))
    {
        return (None, Some(Detail::Text(Verbatim::new(detail))), false);
    }
    let words =
        !detail.trim().contains('\n') && detail.len() < 300 && spelled_out(detail) == detail;
    let detail = if words {
        Detail::Words(detail.trim().to_string().into())
    } else {
        Detail::Text(Verbatim::new(detail))
    };
    (subject(), Some(detail), start.is_some())
}

/// All that an approval allows, for showing it outside the app, and whether that really
/// is all of it.
pub fn everything_allowed(title: &str, detail: Option<&str>) -> (String, bool) {
    let (subject, _, cut_off) = what(title, detail);
    let title = subject.map(|_| title);
    let parts = title.into_iter().chain(detail.map(str::trim_end));
    let lines = parts.flat_map(|part| part.split('\n')).map(spelled_out);
    // hush's own notes follow a title that was cut before them.
    let whole = !cut_off && !title.is_some_and(|title| title.contains("… ("));
    (lines.collect::<Vec<_>>().join("\n"), whole)
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The answers must stay on screen however much there is to read.
        let height = window.viewport_size().height;
        let room = (height * 0.3).min(height - px(464.)).max(px(56.));
        let body = match &self.body {
            Body::Approval {
                subject,
                detail,
                cut_off,
                ..
            } => v_flex()
                .gap_2()
                .children(subject.as_ref().map(|text| text.render(room, window, cx)))
                .children(detail.as_ref().map(|detail| {
                    match detail {
                        Detail::Words(words) => div()
                            .text_color(cx.theme().muted_foreground)
                            .child(words.clone())
                            .into_any_element(),
                        Detail::Text(text) => text.render(room, window, cx).into_any_element(),
                        Detail::Diff(patch) => DiffView::new("patch", patch.clone())
                            .max_height(room)
                            .into_any_element(),
                    }
                }))
                .when(*cut_off, |this| {
                    let color = cx.hush().waiting;
                    this.child(
                        h_flex()
                            .id("cut-off")
                            .test_support()
                            .gap(px(6.))
                            .text_xs()
                            .text_color(color)
                            .child(Icon::new(IconName::TriangleAlert).xsmall())
                            .child("The harness passed on only the beginning of this."),
                    )
                })
                .into_any_element(),
            Body::Question(form) => {
                form.update(cx, |form, _| form.room = room * 1.4);
                form.clone().into_any_element()
            }
        };
        let covers = match &self.body {
            Body::Approval { always, .. } => always.clone(),
            Body::Question(_) => None,
        };
        let covers = covers.map(|covers| {
            let label = "Always allow";
            let text = SharedString::from(format!("{label}: {covers}"));
            let bright = HighlightStyle {
                color: Some(cx.theme().foreground),
                ..HighlightStyle::default()
            };
            let strong = HighlightStyle {
                font_weight: Some(FontWeight::MEDIUM),
                ..bright
            };
            let code = quoted(&text);
            let mono = cx.theme().mono_font_family.clone();
            let marks = code.iter().map(|part| (part.clone(), bright));
            let words = StyledText::new(text.clone())
                .with_highlights(std::iter::once((0..label.len(), strong)).chain(marks))
                .with_font_family_overrides(code.iter().map(|part| (part.clone(), mono.clone())));
            div()
                .id("always-covers")
                .test_support()
                .role(Role::Note)
                .aria_label(text)
                .flex_none()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(words)
        });
        let (edge, ring) = (cx.hush().waiting.opacity(0.35), cx.theme().ring);
        // Whether it all fits is known once it has been laid out. The line that says so
        // takes room itself, so it leaves later than it came.
        let cut = |details: &ScrollHandle, more: bool| {
            details.max_offset().y > px(if more { 20. } else { 1. })
        };
        self.more = cut(&self.details, self.more);
        let this = cx.weak_entity();
        let look = canvas(
            move |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    let scrolls = this.can_scroll();
                    if cut(&this.details, this.more) != this.more || scrolls != this.scrolls {
                        this.scrolls = scrolls;
                        cx.notify();
                    }
                });
            },
            |_, (), _, _| {},
        );
        let focused = self.focus.contains_focused(window, cx);
        let keys = focused && !is_touch(cx) && self.hears_keys(window, cx);
        let header = self.header(cx).flex_none();
        let answers = h_flex()
            .flex_none()
            .gap_3()
            .child(self.buttons(keys, cx))
            .children(way_here(focused, window, cx));
        let covers = covers.map(IntoElement::into_any_element);
        let foot = covers.into_iter().chain([answers.into_any_element()]);
        // What an answer covers, and the answers, stay in sight. With large text on a small
        // phone they would leave no room for what is asked, so there all of it scrolls.
        let whole = is_touch(cx) && self.room < window.rem_size() * 24.;
        let tight = whole && self.room < window.rem_size() * 6.;
        let (head, details, foot) = match whole {
            true => {
                let all = v_flex()
                    .gap(px(12.))
                    .child(header)
                    .child(body)
                    .children(foot);
                (None, all.into_any_element(), Vec::new())
            }
            false => (Some(header), body, foot.collect()),
        };
        v_flex()
            .id("request")
            .test_support()
            .role(Role::Group)
            .aria_label("A request waits for your answer")
            .track_focus(&self.focus.clone().tab_stop(true))
            .when(self.hears_keys(window, cx), |this| {
                this.key_context(CONTEXT)
                    .on_action(cx.listener(|this, _: &Allow, _, cx| this.allow(false, cx)))
                    .on_action(cx.listener(|this, _: &AlwaysAllow, _, cx| this.allow(true, cx)))
                    .on_action(cx.listener(|this, _: &Deny, _, cx| this.deny(cx)))
                    .on_action(cx.listener(|this, _: &DenyWithReason, window, cx| {
                        this.give_reason(true, window, cx)
                    }))
            })
            .w_full()
            .max_h(self.room)
            .px(px(12.))
            .py(px(if tight { 8. } else { 12. }))
            .gap(px(if height < SMALL { 8. } else { 12. }))
            .rounded(px(20.))
            .border_1()
            .border_color(if focused { ring } else { edge })
            .bg(surface(cx))
            .children(head)
            .child(
                div()
                    .id("request-details")
                    .test_support()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.details)
                    .child(details),
            )
            .when(tight, |this| this.vertical_scrollbar(&self.details))
            .child(look.absolute().size_0())
            .when(self.more && !tight, |this| {
                this.child(
                    div()
                        .id("more-details")
                        .test_support()
                        .when(whole, |hint| hint.line_height(relative(1.2)))
                        .flex_none()
                        .text_xs()
                        .text_color(cx.hush().waiting)
                        .child(match whole {
                            true => "Scroll for more",
                            false => "There is more. Scroll to read all of it.",
                        }),
                )
            })
            .children(self.problem.clone().map(|why| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.hush().failed)
                    .child(why)
            }))
            .children(foot)
    }
}

/// Where `code` stands in a sentence, with its marks: they stay, so that this can only
/// change how something looks and never what is read.
fn quoted(text: &str) -> Vec<std::ops::Range<usize>> {
    let marks: Vec<usize> = text.match_indices('`').map(|(at, _)| at).collect();
    let (pairs, _) = marks.as_chunks();
    pairs.iter().map(|&[from, to]| from..to + 1).collect()
}
