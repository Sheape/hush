//! What belongs to this app and its machines rather than to a thread. See "Settings" in
//! `docs/design/app.md`.

mod about;
mod devices;
mod harnesses;
mod look;
mod machines;
mod pairing;

use crate::{
    command_palette::{self, Command},
    nav::{self, Route},
    probe,
    ui::{ForFingers as _, Touch, is_touch, margin},
};
use devices::Devices;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::Button,
        h_flex,
        scroll::ScrollableElement as _,
        tab::{Tab, TabBar},
        v_flex,
    },
    prelude::*,
    *,
};
use harnesses::Harnesses;
use machines::Machines;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Machines,
    Harnesses,
    Appearance,
    Notifications,
    About,
}

const SECTIONS: [(Section, &str); 5] = [
    (Section::Machines, "Machines"),
    (Section::Harnesses, "Harnesses"),
    (Section::Appearance, "Appearance"),
    (Section::Notifications, "Notifications"),
    (Section::About, "About"),
];

/// What a command asked the page to show.
#[derive(Default)]
struct Asked {
    section: Option<Section>,
    pair: bool,
}
impl Global for Asked {}

fn show(section: Section, pair: bool, cx: &mut App) {
    cx.set_global(Asked {
        section: Some(section),
        pair,
    });
    nav::go(Route::Settings, cx);
}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Asked::default());
    command_palette::register(cx, |_| {
        let open = |title: &'static str, icon, section, pair| {
            Command::new(title, icon, move |_, cx| show(section, pair, cx))
        };
        vec![
            open(
                "Pair a phone or computer",
                IconName::QrCode,
                Section::Machines,
                true,
            )
            .detail("Let it connect to this machine")
            .keywords(["device", "qr", "code", "settings"]),
            open(
                "Harness sign-in and versions",
                IconName::Terminal,
                Section::Harnesses,
                false,
            )
            .keywords(["login", "terms", "settings"]),
            open("Appearance", IconName::Palette, Section::Appearance, false)
                .detail("Dark or light, text size, motion")
                .keywords(["theme", "font", "settings"]),
            open(
                "Notification settings",
                IconName::Bell,
                Section::Notifications,
                false,
            ),
        ]
    });
}

pub struct SettingsView {
    section: Section,
    machines: Entity<Machines>,
    devices: Entity<Devices>,
    harnesses: Entity<Harnesses>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl SettingsView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            section: Section::Machines,
            machines: cx.new(Machines::new),
            devices: cx.new(Devices::new),
            harnesses: cx.new(Harnesses::new),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _subscriptions: [
                cx.observe_global::<Asked>(Self::obey),
                cx.observe(&nav::navigator(cx), |this, _, cx| {
                    let here = nav::current(cx) == Route::Settings;
                    this.devices.update(cx, |devices, cx| match here {
                        true => devices.load(cx),
                        // A code nobody looks at is not needed.
                        false => devices.stop_pairing(cx),
                    });
                }),
            ],
        };
        this.obey(cx);
        this
    }

    fn obey(&mut self, cx: &mut Context<Self>) {
        let asked = cx.global::<Asked>();
        let (Some(section), pair) = (asked.section, asked.pair) else {
            return;
        };
        cx.set_global(Asked::default());
        self.open(section, cx);
        if pair {
            let home = crate::fleet::DaemonId::LOCAL;
            self.devices
                .update(cx, |devices, cx| devices.pair(home, cx));
        }
    }

    fn open(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.scroll.set_offset(Point::default());
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("settings", cx);
        let at = SECTIONS.iter().position(|(s, _)| *s == self.section);
        let content = match self.section {
            Section::Machines => v_flex()
                .gap_8()
                .child(self.machines.clone())
                .child(self.devices.clone())
                .into_any_element(),
            Section::Harnesses => self.harnesses.clone().into_any_element(),
            Section::Appearance => look::appearance(cx).into_any_element(),
            Section::Notifications => match cx.try_global::<Touch>() {
                Some(touch) => (touch.notifications.clone())(cx),
                None => look::notifications(cx).into_any_element(),
            },
            Section::About => about::about(cx).into_any_element(),
        };
        v_flex()
            .key_context("Settings")
            .track_focus(&self.focus)
            .size_full()
            .child(
                TabBar::new("settings-tabs")
                    .underline()
                    .px_3()
                    .selected_index(at.unwrap_or_default())
                    .on_click(cx.listener(|this, at: &usize, _, cx| {
                        this.open(SECTIONS[*at].0, cx);
                    }))
                    .children(SECTIONS.map(|(_, label)| Tab::new().label(label).for_fingers(cx))),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("settings")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(760.))
                                    .px(margin(cx))
                                    .py_6()
                                    .child(content),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

/// One setting: what it is, what it means, and its control at the right, or below on a
/// phone.
pub fn setting(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let row = match is_touch(cx) {
        true => v_flex().gap_2().items_start(),
        false => h_flex().gap_6().flex_wrap().justify_between(),
    };
    row.py_3()
        .border_b_1()
        .border_color(crate::theme::ActiveHush::hush(cx).hairline)
        .child(
            v_flex()
                .when(!is_touch(cx), |text| text.flex_1().min_w(px(220.)))
                .child(div().font_medium().child(title.into()))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail.into()),
                ),
        )
        .child(div().flex_none().max_w_full().child(control))
}

fn heading_button(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    cx: &App,
) -> Button {
    let button = Button::new(id).for_fingers(cx).icon(icon);
    if !is_touch(cx) {
        return button.label(label);
    }
    button
        .max_w_full()
        .h_auto()
        .py_1()
        .accessibility_label(label)
        .child(div().min_w_0().whitespace_normal().child(label))
}

/// The name of a part of the page, with what can be done there at its right.
fn heading(title: impl Into<SharedString>, action: Option<AnyElement>) -> Div {
    h_flex()
        .min_h(px(32.))
        .flex_wrap()
        .gap_3()
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_base()
                .font_semibold()
                .child(title.into()),
        )
        .children(action)
}
