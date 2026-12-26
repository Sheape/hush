//! What came in while the user was elsewhere: questions first, then what happened.

use super::{InboxItem, InboxKind, ReadThrough, inbox_items, mark_read};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    nav::{self, Route, Spot},
    shell::chrome,
    theme::ActiveHush as _,
    ui::{AgentAvatar, Empty, ForFingers as _, MascotKind, Mood, margin},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        scroll::ScrollableElement as _,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{request::RequestBody, time::Timestamp};
use jiff::{ToSpan as _, ZonedDateTime, civil::Date, tz::TimeZone};

const WIDTH: Pixels = px(812.);
/// Rows at first, and more with every press.
const SHOWN: usize = 60;

pub(crate) struct Inbox {
    shown: usize,
    /// It is on screen.
    open: bool,
    _subscriptions: [Subscription; 3],
}

impl Inbox {
    pub(crate) fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let topics = [
            Topic::Projects,
            Topic::Threads,
            Topic::Agents,
            Topic::Requests,
            Topic::Jobs,
            Topic::Status,
        ];
        Self {
            shown: SHOWN,
            open: nav::current(cx) == Route::Inbox,
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                cx.observe_global::<ReadThrough>(|_, cx| cx.notify()),
                // What is new stays marked until the user has turned away from it.
                cx.observe(&nav::navigator(cx), |this, _, cx| {
                    let open = nav::current(cx) == Route::Inbox;
                    if this.open && !open {
                        mark_read(cx);
                    }
                    this.open = open;
                }),
            ],
        }
    }

    fn row(item: &InboxItem, time: String, cx: &App) -> impl IntoElement + use<> {
        let (icon, color, action) = look(item.kind, cx);
        let fleet = cx.fleet();
        let agent = fleet.agent(item.agent);
        let thread = fleet.thread(item.thread);
        let place = thread
            .and_then(|thread| fleet.project(thread.project))
            .filter(|project| project.workspace.is_none())
            .map(|project| project.name.clone());
        let name = agent.map(|agent| agent.persona.name.clone());
        let from: Vec<String> = name.into_iter().chain(place).collect();
        let detail = asked(item, cx).unwrap_or_else(|| item.detail.clone());
        let online = thread.is_some_and(|thread| thread.online);
        let face = match agent {
            Some(agent) => AgentAvatar::new(&agent)
                .on(cx.hush().card)
                .into_any_element(),
            None => div().size(px(28.)).into_any_element(),
        };
        let id = (item.agent.as_uuid().as_u128() as u64)
            ^ (item.at.0 as u64).rotate_left(20)
            ^ item.kind as u64;
        let (thread, agent) = (item.thread, item.agent);
        let muted = cx.theme().muted_foreground;
        let edge = cx.theme().primary.opacity(0.5);
        let label = format!("{action}: {}. {detail}", item.title);
        chrome::pressable(("inbox", id), label, cx)
            .w_full()
            .min_w_0()
            .items_start()
            .p(px(14.))
            .gap(px(12.))
            .rounded(px(18.))
            .bg(cx.hush().card)
            .border_1()
            .border_color(cx.hush().rim)
            .hover(move |this| this.border_color(edge))
            .child(face)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Icon::new(icon).size(px(15.)).flex_none().text_color(color))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold()
                                    .child(item.title.clone()),
                            )
                            .when(item.unread, |this| {
                                this.child(
                                    div()
                                        .id(("unread", id))
                                        .test_support()
                                        .flex_none()
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(cx.theme().primary),
                                )
                            }),
                    )
                    .child(div().line_clamp(3).child(detail))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(match online {
                                true => from.join(", "),
                                false => format!("{}, out of reach", from.join(", ")),
                            }),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .gap_1()
                    .text_xs()
                    .child(div().text_color(cx.hush().faint).child(time))
                    .child(
                        h_flex()
                            .gap(px(3.))
                            .font_medium()
                            .text_color(cx.theme().primary)
                            .child(action)
                            .child(Icon::new(IconName::ArrowRight).size(px(13.))),
                    ),
            )
            .on_click(move |_, _, cx| nav::go_to(thread, Spot::Agent(agent), cx))
    }
}

/// What the agent wants to do or know, in its own words.
fn asked(item: &InboxItem, cx: &App) -> Option<String> {
    if item.kind != InboxKind::Request {
        return None;
    }
    let fleet = cx.fleet();
    let mut requests = fleet.thread_requests(item.thread);
    let request = requests.find(|r| r.agent == item.agent && r.at == item.at)?;
    match &request.body {
        RequestBody::Approval { title, .. } => Some(format!("Wants your OK: {title}")),
        RequestBody::Question { questions } => questions.first().map(|q| q.text.clone()),
    }
}

fn look(kind: InboxKind, cx: &App) -> (IconName, Hsla, &'static str) {
    let hush = cx.hush();
    match kind {
        InboxKind::Request => (IconName::MessageSquareDot, hush.waiting, "Answer"),
        InboxKind::Blocked => (IconName::TriangleAlert, hush.waiting, "Unblock"),
        InboxKind::Failed => (IconName::CircleX, hush.failed, "See why"),
        InboxKind::Change => (IconName::Droplet, hush.done, "Open"),
        InboxKind::Report => (IconName::FileText, hush.done, "Read"),
        InboxKind::Completed => (IconName::CircleCheck, hush.done, "Look at it"),
    }
}

fn moment(at: Timestamp, zone: &TimeZone) -> ZonedDateTime {
    let at = jiff::Timestamp::from_millisecond(at.0).unwrap_or_default();
    at.to_zoned_datetime(zone.clone())
}

fn day(date: Date, today: Date) -> String {
    if date >= today {
        "Today".into()
    } else if date == today.saturating_sub(1.day()) {
        "Yesterday".into()
    } else {
        date.strftime("%A %-d %B").to_string()
    }
}

impl Render for Inbox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = inbox_items(cx);
        let zone = TimeZone::system();
        let today = moment(Timestamp::now(), &zone).date();
        let (asks, rest): (Vec<_>, Vec<_>) = items
            .into_iter()
            .partition(|item| item.kind == InboxKind::Request);
        let news = rest.iter().any(|item| item.unread);
        let empty = asks.is_empty() && rest.is_empty();
        let more = rest.len().saturating_sub(self.shown);

        let mut parts: Vec<(String, Vec<AnyElement>)> = Vec::new();
        let waiting: Vec<_> = asks
            .iter()
            .map(|item| {
                let at = moment(item.at, &zone);
                let format = if at.date() == today {
                    "%-H:%M"
                } else {
                    "%-d %b"
                };
                Self::row(item, at.strftime(format).to_string(), cx).into_any_element()
            })
            .collect();
        if !waiting.is_empty() {
            parts.push(("Waiting for you".into(), waiting));
        }
        for item in rest.iter().take(self.shown) {
            let at = moment(item.at, &zone);
            let title = day(at.date(), today);
            let row = Self::row(item, at.strftime("%-H:%M").to_string(), cx).into_any_element();
            match parts.last_mut() {
                Some((last, rows)) if *last == title => rows.push(row),
                _ => parts.push((title, vec![row])),
            }
        }

        let head = h_flex()
            .w_full()
            .min_h(px(44.))
            .gap_3()
            .child(div().flex_1().text_xl().font_semibold().child("Inbox"))
            .when(news, |this| {
                this.child(
                    Button::new("mark-read")
                        .ghost()
                        .small()
                        .for_fingers(cx)
                        .icon(IconName::Check)
                        .label("Mark all as read")
                        .on_click(|_, _, cx| mark_read(cx)),
                )
            });
        if empty {
            return Empty::new("Nothing needs you")
                .mascot(MascotKind::HermitCrab, Mood::Asleep)
                .detail(
                    "Questions, finished experiments and what your watches find are listed here. \
                     Checks that found nothing stay with their watch.",
                )
                .into_any_element();
        }
        let faint = cx.hush().faint;
        let parts = parts.into_iter().map(|(title, rows)| {
            v_flex()
                .gap_2()
                .child(
                    div()
                        .px_1()
                        .text_xs()
                        .font_medium()
                        .text_color(faint)
                        .child(title),
                )
                .children(rows)
        });
        v_flex()
            .id("inbox-page")
            .size_full()
            .items_center()
            .child(
                v_flex()
                    .id("inbox")
                    .test_support()
                    .flex_none()
                    .w_full()
                    .max_w(WIDTH)
                    .px(margin(cx))
                    .pt_2()
                    .pb_6()
                    .gap_5()
                    .child(head)
                    .children(parts)
                    .when(more > 0, |this| {
                        this.child(
                            h_flex().justify_center().child(
                                Button::new("show-older")
                                    .outline()
                                    .small()
                                    .for_fingers(cx)
                                    .label(format!("Show older ({more})"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shown += SHOWN;
                                        cx.notify();
                                    })),
                            ),
                        )
                    }),
            )
            .overflow_y_scrollbar()
            .into_any_element()
    }
}
