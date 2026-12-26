//! How much of each plan is left, how fast it goes, and when it comes back.

use super::{
    accounts::{self, Account, Missing},
    card::card,
    choice::Choice,
};
use crate::{
    fleet::{self, Fleet, FleetExt as _, Topic},
    prefs::Prefs,
    probe,
    theme::ActiveHush as _,
    toast,
    ui::{
        Chip, Empty, HarnessGlyph, MascotKind, Mood, SectionHeader, fmt, hairline, is_touch, margin,
    },
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, ElementExt as _, Icon, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::{harness::HarnessKind, ids::MachineId, time::Timestamp};
use hush_protocol::Request;
use jiff::tz::TimeZone;
use std::{collections::HashSet, time::Duration};

/// The least width of a window's card.
const CARD: f32 = 288.;

pub struct LimitsTab {
    choice: Choice,
    active: bool,
    /// Cards beside each other, from the width of the last frame.
    columns: u16,
    asking: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
    /// Time goes on between readings.
    _minute: Task<()>,
}

impl LimitsTab {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let topics = [Topic::Limits, Topic::Machines, Topic::Status];
        Self {
            choice: Choice::load(cx),
            active: false,
            columns: 2,
            asking: None,
            _subscriptions: [
                fleet::repaint_on(topics, cx),
                cx.observe_global::<Prefs>(|this, cx| {
                    let choice = Choice::load(cx);
                    if this.choice != choice {
                        this.choice = choice;
                        cx.notify();
                    }
                }),
            ],
            _minute: cx.spawn(async move |this, cx| {
                loop {
                    let into = Timestamp::now().0.rem_euclid(60_000) as u64;
                    let wait = Duration::from_millis(60_000 - into);
                    cx.background_executor().timer(wait).await;
                    let told = this.update(cx, |this, cx| {
                        if this.active {
                            cx.notify();
                        }
                    });
                    if told.is_err() {
                        break;
                    }
                }
            }),
        }
    }

    /// Whether it is on screen.
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active && !self.active {
            cx.notify();
        }
        self.active = active;
    }

    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    /// Have every daemon ask its harnesses now.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_asking() {
            return;
        }
        let daemons = super::reachable(cx);
        let answers: Vec<_> = daemons
            .into_iter()
            .map(|daemon| cx.call(daemon, Request::RefreshLimits))
            .collect();
        self.asking = Some(cx.spawn(async move |this, cx| {
            let mut failed = HashSet::new();
            for answer in answers {
                if let Err(failure) = answer.await {
                    failed.insert(failure.message);
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                cx.notify();
                for message in failed {
                    toast::failed(message, cx);
                }
            });
        }));
        cx.notify();
    }

    fn account(
        &self,
        at: usize,
        account: &Account,
        fleet: &Fleet,
        now: Timestamp,
        cx: &App,
    ) -> impl IntoElement {
        let zone = TimeZone::system();
        let reading = &account.reading;
        let machines = names(&account.machines, fleet);
        let old = accounts::is_old(reading, now);
        let error = reading.error.as_ref().map(|error| {
            let kept = if reading.windows.is_empty() {
                ""
            } else {
                " This is the last reading that worked."
            };
            note(format!("{error}{kept}"), cx)
        });
        let offline = (!reading.online).then(|| {
            note(
                format!("{machines} is not connected. This is what was last known."),
                cx,
            )
        });
        let age = match fmt::ago(now.since(reading.fetched_at)).as_str() {
            "now" => "Read just now".to_string(),
            ago => format!("Read {ago} ago"),
        };
        let extras = account.plan.into_iter();
        let extras = extras.chain(account.credits.iter().map(String::as_str));
        let spoken = extras.fold(
            format!("{} on {machines}. {age}", reading.harness.label()),
            |spoken, extra| format!("{spoken}. {extra}"),
        );
        v_flex()
            .id(("account", at))
            .test_support()
            .role(Role::Group)
            .aria_label(spoken)
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .when(is_touch(cx), |this| this.flex_wrap())
                    .child(badge(reading.harness, cx))
                    .child(
                        div()
                            .flex_none()
                            .font_semibold()
                            .child(reading.harness.label()),
                    )
                    .children(account.plan.map(|plan| Chip::new(plan.to_string())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("on {machines}")),
                    )
                    .children(account.credits.iter().map(|c| Chip::new(c.clone())))
                    .when(
                        !reading.windows.is_empty() || reading.error.is_none(),
                        |this| {
                            this.child(
                                h_flex()
                                    .flex_none()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(if old {
                                        cx.hush().waiting
                                    } else {
                                        cx.hush().faint
                                    })
                                    .child(age),
                            )
                        },
                    ),
            )
            .children(error)
            .children(offline)
            .when(!reading.windows.is_empty(), |this| {
                this.child(
                    div().grid().grid_cols(self.columns).gap_3().children(
                        reading
                            .windows
                            .iter()
                            .enumerate()
                            .map(|(i, window)| card((at, i), window, old, now, &zone, cx)),
                    ),
                )
            })
            .when(
                reading.windows.is_empty() && reading.error.is_none(),
                |this| {
                    this.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("This account has no limits that run out and reset."),
                    )
                },
            )
    }

    fn missing(&self, missing: &[Missing], fleet: &Fleet, cx: &App) -> impl IntoElement {
        v_flex()
            .w_full()
            .child(SectionHeader::new("Nothing to show for"))
            .children(missing.iter().enumerate().map(|(at, m)| {
                v_flex().child(hairline(cx)).child(
                    h_flex()
                        .id(("missing", at))
                        .test_support()
                        .role(Role::Row)
                        .aria_label(format!("{}: {}", m.harness.label(), m.words))
                        .py_2()
                        .gap_2()
                        .items_start()
                        .child(
                            h_flex()
                                .flex_none()
                                .w(px(132.))
                                .gap_2()
                                .child(HarnessGlyph::new(m.harness))
                                .child(m.harness.label()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(!m.trouble, |this| {
                                    this.text_color(cx.theme().muted_foreground)
                                })
                                .child(m.words.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .max_w(relative(0.3))
                                .truncate()
                                .text_xs()
                                .text_color(cx.hush().faint)
                                .child(names(&m.machines, fleet)),
                        ),
                )
            }))
    }
}

/// "juniper", "juniper and basalt", "juniper and 2 more".
fn names(machines: &[MachineId], fleet: &Fleet) -> String {
    let name = |id: &MachineId| {
        let machine = fleet.machine(*id);
        machine.map_or("an unknown machine".into(), |m| m.name.clone())
    };
    match machines {
        [] => String::new(),
        [one] => name(one),
        [one, other] => format!("{} and {}", name(one), name(other)),
        [one, rest @ ..] => format!("{} and {} more", name(one), rest.len()),
    }
}

pub fn badge(harness: HarnessKind, cx: &App) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(cx.theme().radius)
        .bg(cx.theme().muted)
        .child(HarnessGlyph::new(harness).color(cx.theme().foreground))
}

/// Something is wrong, and what to know about it.
pub fn note(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let text = text.into();
    h_flex()
        .id(ElementId::Name(text.clone()))
        .test_support()
        .role(Role::Note)
        .aria_label(text.clone())
        .w_full()
        .gap_2()
        .items_start()
        .text_color(cx.theme().muted_foreground)
        .child(
            Icon::new(IconName::CircleAlert)
                .flex_none()
                .size(px(14.))
                .mt(px(3.))
                .text_color(cx.hush().waiting),
        )
        .child(div().flex_1().min_w_0().child(text))
}

impl Render for LimitsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("limits", cx);
        let now = Timestamp::now();
        let this = cx.entity().downgrade();
        let fleet = cx.fleet();
        let wanted = self.choice.filter();
        let readings = fleet.all_limits();
        let mut accounts: Vec<_> = readings
            .iter()
            .map(|readings| Account::new(readings))
            .filter(|a| wanted.machine.is_none_or(|m| a.machines.contains(&m)))
            .filter(|a| wanted.harness.is_none_or(|h| h == a.reading.harness))
            .collect();
        // Of one harness, those with something to show come first.
        accounts.sort_by_key(|a| (a.reading.harness, a.reading.windows.is_empty())); // stable
        let mut missing = accounts::missing(&fleet);
        missing.retain(|m| {
            wanted.machine.is_none_or(|id| m.machines.contains(&id))
                && wanted.harness.is_none_or(|h| h == m.harness)
        });
        if accounts.is_empty() && missing.is_empty() {
            let filtered = wanted != Default::default();
            return if filtered {
                super::nothing_matches(cx).into_any_element()
            } else {
                Empty::new("No plan limits yet")
                    .mascot(MascotKind::HermitCrab, Mood::Asleep)
                    .detail("Install a harness and sign in to it. Its limits then appear here.")
                    .into_any_element()
            };
        }
        v_flex()
            .id("limits")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(1200.))
                    .px(margin(cx))
                    .pt_2()
                    .pb_8()
                    .gap_6()
                    .on_prepaint(move |bounds, _, cx| {
                        let columns = (f32::from(bounds.size.width) / (CARD + 28.)) as u16;
                        let _ = this.update(cx, |this, cx| {
                            if this.columns != columns.clamp(1, 3) {
                                this.columns = columns.clamp(1, 3);
                                cx.notify();
                            }
                        });
                    })
                    .children(
                        accounts
                            .iter()
                            .enumerate()
                            .map(|(at, account)| self.account(at, account, &fleet, now, cx)),
                    )
                    .when(!missing.is_empty(), |this| {
                        this.child(self.missing(&missing, &fleet, cx))
                    }),
            )
            .into_any_element()
    }
}
