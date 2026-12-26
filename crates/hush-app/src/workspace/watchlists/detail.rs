//! One watch: what it found, how it goes on, who keeps it, and what can be done with it.

use super::{
    Watchlists, is_busy, key, state, watched,
    words::{self, State},
};
use crate::{
    fleet::{Fleet, FleetExt as _, Of},
    nav::{self, Route},
    theme::ActiveHush as _,
    ui::{
        AgentAvatar, Answers as _, AvatarSize, Chip, ForFingers as _, Markdown, fmt, hairline,
        status,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::Agent,
    ids::ThreadId,
    time::Timestamp,
    watch::{Outcome, Reading, Watch, WatchKind},
};
use hush_protocol::Request;
use jiff::tz::TimeZone;

/// Readings a watch keeps: `Watch::record` drops older ones.
const KEPT: usize = 10;

impl Watchlists {
    pub(super) fn detail(&self, id: ThreadId, cx: &Context<Self>) -> Option<AnyElement> {
        let fleet = cx.fleet();
        let thread = fleet.thread(id)?;
        let watch = watched(&thread)?;
        let state = state(&thread, watch, &fleet);
        let agent = fleet.agent(thread.lead);
        let busy = is_busy(id, &fleet);
        let project = fleet.project(thread.project);
        let place = match project {
            Some(project) => format!("{} · {}", thread.title, project.name),
            None => thread.title.clone(),
        };
        let quiet = cx.theme().muted_foreground;
        let name = watch.spec.name.clone();
        let title = h_flex()
            .w_full()
            .items_start()
            .gap_4()
            .child(super::Picture::of(watch).draw(px(58.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("watch-title")
                            .test_support()
                            .role(Role::Heading)
                            .aria_label(name.clone())
                            .text_xl()
                            .font_semibold()
                            .child(name),
                    )
                    .child(div().text_color(quiet).child(place)),
            );
        let page = v_flex()
            .id(("watch-detail", key(id)))
            .test_support()
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(720.))
                    .p_5()
                    .gap_5()
                    .child(title)
                    .child(self.actions(id, watch, thread.online, busy, cx))
                    .children(self.notice(id, watch, state, cx))
                    .child(facts(watch, thread.online, busy, cx))
                    .children(agent.map(|agent| self.keeper(id, &agent, &fleet, cx)))
                    .child(self.history(watch, cx)),
            );
        Some(page.into_any_element())
    }

    fn actions(
        &self,
        id: ThreadId,
        watch: &Watch,
        online: bool,
        busy: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let paused = watch.paused;
        let button = |id: &'static str, icon, label: &'static str| {
            Button::new(id)
                .for_fingers(cx)
                .outline()
                .icon(icon)
                .label(label)
                .disabled(!online)
        };
        let (icon, label) = match paused {
            true => (IconName::Play, "Resume"),
            false => (IconName::Pause, "Pause"),
        };
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(
                button("check-watch", IconName::RefreshCw, "Check now")
                    .disabled(!online || busy)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        ask(id, Request::CheckWatch { thread: id }, cx)
                    })),
            )
            .child(
                button("pause-watch", icon, label)
                    .disabled(!online || busy && paused)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let request = Request::PauseWatch {
                            thread: id,
                            paused: !paused,
                        };
                        ask(id, request, cx)
                    })),
            )
            .child(
                button("edit-watch", IconName::Pencil, "Edit").on_click(
                    cx.listener(move |this, _, window, cx| this.write(Some(id), window, cx)),
                ),
            )
            .child(
                button("remove-watch", IconName::Trash, "Remove")
                    .on_click(cx.listener(move |_, _, window, cx| remove(id, window, cx))),
            )
    }

    /// What the user has to know before anything else, and what to do about it.
    fn notice(
        &self,
        id: ThreadId,
        watch: &Watch,
        state: State,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (title, text) = match state {
            State::Blocked => (
                "Blocked",
                format!(
                    "{}\n\nIt is paused until you resume it.",
                    watch.history.first()?.summary
                ),
            ),
            State::Asks => (
                "Its agent needs an answer",
                "Open the conversation to answer. No check runs until then.".into(),
            ),
            State::Away => (
                "Not connected",
                "This is what was last known. It can be changed when its machine is back.".into(),
            ),
            _ => return None,
        };
        let color = match state {
            State::Away => cx.hush().idle,
            _ => state.color(cx),
        };
        Some(
            h_flex()
                .id("watch-notice")
                .test_support()
                .role(Role::Status)
                .aria_label(format!("{title}. {text}"))
                .w_full()
                .flex_wrap()
                .gap_3()
                .p_4()
                .rounded(px(13.))
                .border_1()
                .border_color(color)
                .bg(color.opacity(0.12))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(200.))
                        .gap_1()
                        .child(div().font_semibold().child(title))
                        .child(Markdown::new(("watch-notice-text", key(id)), text)),
                )
                .when(state != State::Away, |this| {
                    this.child(
                        Button::new("answer-watch")
                            .for_fingers(cx)
                            .primary()
                            .label("Open conversation")
                            .on_click(move |_, _, cx| nav::go(Route::Thread(id), cx)),
                    )
                }),
        )
    }

    fn keeper(
        &self,
        id: ThreadId,
        agent: &Of<Agent>,
        fleet: &Fleet,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let quiet = cx.theme().muted_foreground;
        let (tone, word) = status::agent(agent.status);
        let machine = fleet.machine_of(agent.daemon);
        let harness = agent.spec.harness.label();
        let runs = match machine {
            Some(machine) => format!("{harness} on {}", machine.name),
            None => harness.into(),
        };
        v_flex()
            .gap_2()
            .child(heading("Who looks", cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .p_3()
                    .rounded(px(13.))
                    .bg(cx.hush().card)
                    .child(
                        AgentAvatar::new(agent)
                            .size(AvatarSize::Large)
                            .on(cx.hush().card),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(180.))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_semibold()
                                            .child(agent.persona.name.clone()),
                                    )
                                    .child(Chip::new(word).color(tone.color(cx))),
                            )
                            .child(div().text_xs().text_color(quiet).child(runs)),
                    )
                    .child(
                        Button::new("open-conversation")
                            .for_fingers(cx)
                            .outline()
                            .icon(IconName::MessageSquare)
                            .label("Conversation")
                            .on_click(move |_, _, cx| nav::go(Route::Thread(id), cx)),
                    ),
            )
            .child(cost(agent, cx))
    }

    fn history(&self, watch: &Watch, cx: &Context<Self>) -> impl IntoElement + use<> {
        let only_news = self.only_news;
        let (now, zone) = (Timestamp::now(), TimeZone::system());
        let shown: Vec<&Reading> = watch
            .history
            .iter()
            .filter(|reading| !only_news || reading.outcome != Outcome::Quiet)
            .collect();
        let nothing = match (watch.history.is_empty(), shown.is_empty()) {
            (true, _) => Some("Nothing yet."),
            (_, true) => Some("Only quiet checks lately."),
            _ => None,
        };
        let faint = cx.hush().faint;
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .child(heading("History", cx))
                    .when(!watch.history.is_empty(), |this| {
                        this.child(
                            Button::new("only-news")
                                .for_fingers(cx)
                                .ghost()
                                .small()
                                .label(match only_news {
                                    true => "Show quiet checks too",
                                    false => "Only what mattered",
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.only_news = !this.only_news;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("watch-history")
                    .role(Role::List)
                    .aria_label("History")
                    .children(
                        shown.into_iter().map(|reading| {
                            line(reading, words::gone_by(reading.at, now, &zone), cx)
                        }),
                    ),
            )
            .children(nothing.map(|words| div().py_1().text_color(faint).child(words)))
            .when(watch.history.len() >= KEPT, |this| {
                this.child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(faint)
                        .child("Older checks are in the conversation."),
                )
            })
    }
}

fn line(reading: &Reading, at: String, cx: &App) -> impl IntoElement + use<> {
    let quiet = cx.theme().muted_foreground;
    let color = match reading.outcome {
        Outcome::Quiet => quiet,
        Outcome::Changed | Outcome::Report => cx.hush().working,
        Outcome::Blocked => cx.hush().failed,
    };
    let word = words::outcome(reading.outcome);
    let text = words::one_line(&reading.summary);
    h_flex()
        .id(("reading", reading.at.0 as u64))
        .test_support()
        .role(Role::ListItem)
        .aria_label(format!("{at}. {word}. {text}"))
        .w_full()
        .flex_wrap()
        .items_start()
        .py(px(5.))
        .gap_x_3()
        .child(
            div()
                .flex_none()
                .w(rems(6.5))
                .text_color(cx.hush().faint)
                .child(at),
        )
        .child(
            div()
                .flex_none()
                .w(rems(6.))
                .text_color(color)
                .when(reading.outcome != Outcome::Quiet, |this| {
                    this.font_semibold()
                })
                .child(word),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(180.))
                .line_clamp(3)
                .when(reading.outcome == Outcome::Quiet, |this| {
                    this.text_color(quiet)
                })
                .child(text),
        )
}

fn facts(watch: &Watch, online: bool, busy: bool, cx: &App) -> impl IntoElement + use<> {
    let quiet = cx.theme().muted_foreground;
    let spec = &watch.spec;
    let (news, about) = match spec.kind {
        WatchKind::Change => ("Last news", "Tell me when"),
        WatchKind::Report => ("Last report", "About"),
    };
    let ago = |at| words::gone_by(at, Timestamp::now(), &TimeZone::system());
    let next = match () {
        _ if watch.paused => "Paused".into(),
        _ if !online => "Not known while its machine is away".into(),
        _ if watch.next <= Timestamp::now() => match busy {
            true => "Checking now".into(),
            false => "Any moment now".into(),
        },
        _ => words::to_come(watch.next),
    };
    let found = words::news(watch).map_or("None yet", |reading| &reading.summary);
    let last = watch
        .history
        .first()
        .map_or("Not checked yet".into(), |last| {
            let word = words::outcome(last.outcome).to_lowercase();
            format!("{}, {word}", ago(last.at))
        });
    let row = |label: &'static str, value: AnyElement| {
        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_none()
                    .w(rems(6.5))
                    .text_color(quiet)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(value))
    };
    let words = |text: String| div().child(text).into_any_element();
    v_flex()
        .w_full()
        .gap_3()
        .child(row(
            news,
            div()
                .id("watch-news")
                .test_support()
                .text_base()
                .font_semibold()
                .child(found.to_owned())
                .into_any_element(),
        ))
        .child(hairline(cx))
        .child(row(about, words(spec.instruction.clone())))
        .child(row(
            "Looks",
            words(format!(
                "Every {}, {}",
                words::every(spec.every_minutes),
                words::rate(spec.every_minutes)
            )),
        ))
        .child(row("Last look", words(last)))
        .child(row(
            "Next",
            div()
                .id("watch-next")
                .test_support()
                .child(next)
                .into_any_element(),
        ))
}

/// What the agent may do, and what every check uses. Also shown before a watch starts.
pub(super) fn cost(agent: &Agent, cx: &App) -> impl IntoElement + use<> {
    let permission = agent.spec.permission;
    let holds = match &agent.context {
        Some(context) => format!(
            " This conversation holds {} tokens now, which each check goes through again.",
            fmt::tokens(context.used)
        ),
        None => String::new(),
    };
    let line = |label: String, text: String| {
        div()
            .w_full()
            .child(div().font_medium().child(label))
            .child(div().text_color(cx.theme().muted_foreground).child(text))
    };
    v_flex()
        .w_full()
        .gap_2()
        .child(line(
            format!(
                "Permission: {}",
                status::permission(permission).to_lowercase()
            ),
            words::permission(permission).into(),
        ))
        .child(line(
            "Uses tokens".into(),
            format!(
                "Every check is a turn with your {} account, also when it finds nothing.{holds}",
                agent.spec.harness.label()
            ),
        ))
}

pub(super) fn heading(text: &'static str, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(text)
        .role(Role::Heading)
        .aria_label(text)
        .font_semibold()
        .text_color(cx.theme().foreground)
        .child(text)
}

fn ask(thread: ThreadId, request: Request, cx: &mut App) {
    let daemon = cx.fleet().thread(thread).map(|thread| thread.daemon);
    if let Some(daemon) = daemon {
        cx.send(daemon, request);
    }
}

fn remove(id: ThreadId, window: &mut Window, cx: &mut App) {
    let name = cx
        .fleet()
        .thread(id)
        .and_then(|thread| Some(watched(&thread)?.spec.name.clone()));
    let Some(name) = name else { return };
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .title(format!("Remove “{name}”?"))
            .description(
                "It stops for good and its history here is deleted. The conversation stays as it \
                 is.",
            )
            .answers("Cancel", "Remove watch", ButtonVariant::Danger, cx)
            .on_ok(move |_, _, cx| {
                let request = Request::SetWatch {
                    thread: id,
                    spec: None,
                };
                ask(id, request, cx);
                true
            })
    });
}
