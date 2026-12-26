//! Limits, cost and tokens. See "Usage" in `docs/design/app.md`.
//!
//! [`days`] and [`ledger`] do the sums and know nothing of the screen. [`limits`] is
//! one tab, [`spending`] the other two. What the user chose is in [`choice`].

mod accounts;
mod card;
mod chart;
mod choice;
pub mod days;
pub mod ledger;
mod limits;
mod money;
mod names;
mod spending;
mod summary;
mod table;

pub(crate) use money::{cost, summary as in_words};
pub(crate) use summary::{Kind, explanation, kinds};

use crate::{
    bind,
    command_palette::{self, Command},
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs::Prefs,
    probe,
    shell::cached,
    ui::{Empty, ForFingers as _, is_touch, margin, menu_item},
};
use choice::{Choice, Tab};
use days::Period;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        tab::{Tab as TabItem, TabBar},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{harness::HarnessKind, ids::MachineId};
use limits::LimitsTab;
use spending::SpendingTab;
use std::sync::LazyLock;

actions!(
    usage,
    [
        ShowLimits,
        ShowCost,
        ShowTokens,
        ShowWeek,
        ShowMonth,
        ShowQuarter,
        PreviousDay,
        NextDay,
        FirstDay,
        LastDay,
        AllDays,
        Refresh
    ]
);

const CONTEXT: Option<&str> = Some("Usage");
const TABS_ON_ONE_LINE: Rems = rems(15.5);

pub(crate) fn init(cx: &mut App) {
    fn show(tab: Tab, cx: &mut App) {
        Choice::edit(cx, |choice| choice.tab = tab);
        nav::go(Route::Usage, cx);
    }
    fn period(period: Period, cx: &mut App) {
        Choice::edit(cx, |choice| choice.period = period);
    }
    cx.on_action(|_: &ShowLimits, cx| show(Tab::Limits, cx));
    cx.on_action(|_: &ShowCost, cx| show(Tab::Cost, cx));
    cx.on_action(|_: &ShowTokens, cx| show(Tab::Tokens, cx));
    cx.on_action(|_: &ShowWeek, cx| period(Period::Week, cx));
    cx.on_action(|_: &ShowMonth, cx| period(Period::Month, cx));
    cx.on_action(|_: &ShowQuarter, cx| period(Period::Quarter, cx));
    bind("l", ShowLimits, CONTEXT, cx);
    bind("c", ShowCost, CONTEXT, cx);
    bind("t", ShowTokens, CONTEXT, cx);
    bind("1", ShowWeek, CONTEXT, cx);
    bind("2", ShowMonth, CONTEXT, cx);
    bind("3", ShowQuarter, CONTEXT, cx);
    bind("left", PreviousDay, CONTEXT, cx);
    bind("right", NextDay, CONTEXT, cx);
    bind("home", FirstDay, CONTEXT, cx);
    bind("end", LastDay, CONTEXT, cx);
    bind("escape", AllDays, CONTEXT, cx);
    bind("r", Refresh, CONTEXT, cx);
    command_palette::register(cx, |cx| {
        let mut commands = vec![
            Command::action("Usage: limits", IconName::Gauge, ShowLimits)
                .keywords(["plan", "reset", "quota"]),
            Command::action("Usage: cost", IconName::ChartColumn, ShowCost)
                .keywords(["money", "spending", "dollars"]),
            Command::action("Usage: tokens", IconName::ChartColumn, ShowTokens),
        ];
        if nav::current(cx) == Route::Usage {
            commands.push(Command::action(
                "Refresh usage",
                IconName::RefreshCw,
                Refresh,
            ));
        }
        commands
    });
}

pub struct UsageView {
    choice: Choice,
    limits: Entity<LimitsTab>,
    spending: Entity<SpendingTab>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 4],
}

impl UsageView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limits = cx.new(LimitsTab::new);
        let spending = cx.new(SpendingTab::new);
        let mut this = Self {
            choice: Choice::load(cx),
            focus: cx.focus_handle(),
            _subscriptions: [
                cx.observe_global_in::<Prefs>(window, |this, _, cx| {
                    let choice = Choice::load(cx);
                    if this.choice != choice {
                        this.choice = choice;
                        this.tell_tabs(cx);
                        cx.notify();
                    }
                }),
                cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                    this.tell_tabs(cx);
                    this.take_focus(window, cx);
                }),
                // Whether they are asking right now.
                cx.observe(&limits, |_, _, cx| cx.notify()),
                cx.observe(&spending, |_, _, cx| cx.notify()),
            ],
            limits,
            spending,
        };
        this.tell_tabs(cx);
        this.take_focus(window, cx);
        this
    }

    /// The page's keys work as soon as it opens. The shell takes the focus on every
    /// change of page, so this waits until it has.
    fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if nav::current(cx) == Route::Usage {
            cx.defer_in(window, |this, window, cx| this.focus.focus(window, cx));
        }
    }

    /// Only the tab on screen keeps itself up to date.
    fn tell_tabs(&mut self, cx: &mut Context<Self>) {
        let here = nav::current(cx) == Route::Usage;
        let limits = self.choice.tab == Tab::Limits;
        self.limits
            .update(cx, |tab, cx| tab.set_active(here && limits, cx));
        self.spending
            .update(cx, |tab, cx| tab.set_active(here && !limits, cx));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.choice.tab {
            Tab::Limits => self.limits.update(cx, |tab, cx| tab.refresh(cx)),
            _ => self.spending.update(cx, |tab, cx| tab.refresh(cx)),
        }
    }

    fn days(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut SpendingTab, &mut Context<SpendingTab>),
    ) {
        if self.choice.tab == Tab::Limits {
            cx.propagate();
        } else {
            self.spending.update(cx, act);
        }
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let limits = self.choice.tab == Tab::Limits;
        let asking = match limits {
            true => self.limits.read(cx).is_asking(),
            false => self.spending.read(cx).is_asking(),
        };
        let room = window.viewport_size().width.min(px(1200.))
            - margin(cx).to_pixels(window.rem_size()) * 2.;
        h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .max_w(px(1200.))
            .px(margin(cx))
            .pt_5()
            .pb_3()
            .gap_2()
            .when(is_touch(cx), |row| row.py(px(8.)).gap(px(8.)))
            .child(self.tabs(window, cx))
            .child(
                // One piece, so that a narrow page puts all of it on a line of its own.
                h_flex()
                    .max_w_full()
                    .flex_wrap()
                    .justify_end()
                    .ml_auto()
                    .gap_2()
                    .child(self.machine_menu(room, cx))
                    .child(self.harness_menu(room, cx))
                    .when(!limits, |this| this.child(self.period_menu(room, cx)))
                    .child(
                        Button::new("usage-refresh")
                            .ghost()
                            .small()
                            .for_fingers(cx)
                            .icon(IconName::RefreshCw)
                            .loading(asking)
                            .tooltip_with_action(
                                if limits {
                                    "Ask for new limits"
                                } else {
                                    "Add up again"
                                },
                                &Refresh,
                                CONTEXT,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
    }

    fn tabs(&self, window: &Window, cx: &App) -> AnyElement {
        let chosen = self.choice.tab;
        let choose = |tab: Tab, cx: &mut App| Choice::edit(cx, |choice| choice.tab = tab);
        let tabs = Tab::ALL.map(|tab| TabItem::new().label(tab.label()).for_fingers(cx));
        let needed = TABS_ON_ONE_LINE.to_pixels(window.rem_size());
        if !is_touch(cx) || window.viewport_size().width >= needed {
            let selected = Tab::ALL.iter().position(|tab| *tab == chosen);
            return TabBar::new("usage-tabs")
                .segmented()
                .selected_index(selected.unwrap_or_default())
                .children(tabs)
                .on_click(move |at, _, cx| choose(Tab::ALL[*at], cx))
                .into_any_element();
        }
        let tabs = Tab::ALL.into_iter().zip(tabs).map(|(tab, item)| {
            div().id(tab.label()).child(
                item.segmented()
                    .selected(tab == chosen)
                    .on_click(move |_, _, cx| choose(tab, cx)),
            )
        });
        h_flex()
            .id("usage-tabs")
            .role(Role::TabList)
            .max_w_full()
            .flex_wrap()
            .gap_1()
            .rounded(cx.theme().radius)
            .bg(cx.theme().tokens.tab_bar_segmented)
            .children(tabs)
            .into_any_element()
    }

    fn machine_menu(&self, room: Pixels, cx: &App) -> impl IntoElement + use<> {
        let fleet = cx.fleet();
        let machines = fleet.machines();
        let machines = machines.iter().map(|m| (m.id, m.name.clone()));
        let machines: Vec<(MachineId, String)> = machines.collect();
        let chosen = self.choice.machine;
        let label = chosen.map(|id| {
            let known = machines.iter().find(|(machine, _)| *machine == id);
            known.map_or("Unknown machine".into(), |(_, name)| name.clone())
        });
        menu(
            "usage-machine",
            label,
            "All machines",
            room,
            cx,
            move |cx| {
                let one = |(id, name): &(MachineId, String)| {
                    let id = *id;
                    item(
                        name.clone(),
                        chosen == Some(id),
                        move |c| c.machine = Some(id),
                        cx,
                    )
                };
                let all = item("All machines", chosen.is_none(), |c| c.machine = None, cx);
                [all].into_iter().chain(machines.iter().map(one)).collect()
            },
        )
    }

    fn harness_menu(&self, room: Pixels, cx: &App) -> impl IntoElement + use<> {
        let mut harnesses: Vec<HarnessKind> = self.spending.read(cx).harnesses().collect();
        for machine in cx.fleet().machines() {
            let installed = machine.harnesses.iter().filter(|h| h.path.is_some());
            harnesses.extend(installed.map(|h| h.kind));
        }
        harnesses.extend(self.choice.harness);
        harnesses.sort();
        harnesses.dedup();
        let chosen = self.choice.harness;
        let label = chosen.map(|h| h.label().to_string());
        menu(
            "usage-provider",
            label,
            "All providers",
            room,
            cx,
            move |cx| {
                let one = |h: &HarnessKind| {
                    let h = *h;
                    item(
                        h.label(),
                        chosen == Some(h),
                        move |c| c.harness = Some(h),
                        cx,
                    )
                };
                let all = item("All providers", chosen.is_none(), |c| c.harness = None, cx);
                [all].into_iter().chain(harnesses.iter().map(one)).collect()
            },
        )
    }

    fn period_menu(&self, room: Pixels, cx: &App) -> impl IntoElement + use<> {
        let chosen = self.choice.period;
        menu("usage-period", None, chosen.label(), room, cx, move |cx| {
            let one = |p: Period| item(p.label(), chosen == p, move |c| c.period = p, cx);
            Period::ALL.map(one).into()
        })
    }
}

/// A quiet button with a menu; tinted while it narrows what is shown.
fn menu(
    id: &'static str,
    chosen: Option<String>,
    otherwise: &'static str,
    room: Pixels,
    cx: &App,
    items: impl Fn(&App) -> Vec<PopupMenuItem> + 'static,
) -> AnyElement {
    let narrowed = chosen.is_some();
    let label = SharedString::from(chosen.unwrap_or(otherwise.into()));
    Button::new(id)
        .for_fingers(cx)
        .small()
        .outline()
        .selected(narrowed)
        .map(|button| match is_touch(cx) {
            true => button
                .max_w(room)
                .h_auto()
                .py_1()
                .accessibility_label(label.clone())
                .child(div().min_w_0().whitespace_normal().child(label)),
            false => button.label(label),
        })
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, cx| items(cx).into_iter().fold(menu, |menu, i| menu.item(i)))
        .into_any_element()
}

fn item(
    label: impl Into<SharedString>,
    chosen: bool,
    change: impl Fn(&mut Choice) + 'static,
    cx: &App,
) -> PopupMenuItem {
    menu_item(label, cx)
        .checked(chosen)
        .on_click(move |_, _, cx| Choice::edit(cx, &change))
}

/// The filters leave nothing over.
fn nothing_matches(cx: &App) -> Empty {
    Empty::new("Nothing here with these filters").action(
        Button::new("usage-clear")
            .for_fingers(cx)
            .label("Clear filters")
            .on_click(|_, _, cx| {
                Choice::edit(cx, |choice| {
                    choice.machine = None;
                    choice.harness = None;
                })
            }),
    )
}

/// Connected daemons, every machine once.
fn reachable(cx: &App) -> Vec<DaemonId> {
    let daemons = spending::distinct(cx, true).into_iter();
    daemons.map(|(daemon, _)| daemon).collect()
}

/// The names of machines that were paired but cannot be asked.
fn unreachable(cx: &App) -> Vec<String> {
    let daemons = spending::distinct(cx, false).into_iter();
    daemons
        .map(|(_, name)| name.unwrap_or("A paired machine".into()))
        .collect()
}

/// Digits of equal width, so numbers line up and do not wobble when they change.
fn tabular() -> FontFeatures {
    static TABULAR: LazyLock<FontFeatures> =
        LazyLock::new(|| serde_json::from_str(r#"{"tnum": 1}"#).expect("a font feature"));
    TABULAR.clone()
}

impl Render for UsageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("usage", cx);
        let tab: AnyView = match self.choice.tab {
            Tab::Limits => self.limits.clone().into(),
            _ => self.spending.clone().into(),
        };
        v_flex()
            .key_context("Usage")
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(
                cx.listener(|this, _: &PreviousDay, _, cx| {
                    this.days(cx, |tab, cx| tab.step(-1, cx))
                }),
            )
            .on_action(
                cx.listener(|this, _: &NextDay, _, cx| this.days(cx, |tab, cx| tab.step(1, cx))),
            )
            .on_action(cx.listener(|this, _: &FirstDay, _, cx| {
                this.days(cx, |tab, cx| tab.pick(tab.days().first().copied(), cx))
            }))
            .on_action(cx.listener(|this, _: &LastDay, _, cx| {
                this.days(cx, |tab, cx| tab.pick(tab.days().last().copied(), cx))
            }))
            .on_action(
                cx.listener(|this, _: &AllDays, _, cx| this.days(cx, |tab, cx| tab.pick(None, cx))),
            )
            .child(self.header(window, cx).map(|header| {
                if is_touch(cx) {
                    div()
                        .id("usage-header")
                        .test_support()
                        .flex_none()
                        .max_h(relative(0.55))
                        .overflow_y_scroll()
                        .child(header)
                        .into_any_element()
                } else {
                    header.into_any_element()
                }
            }))
            .child(div().flex_1().min_h_0().child(cached(tab, window)))
    }
}
