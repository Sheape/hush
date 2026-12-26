//! One manifest of harnesses, skills, servers and tools for every machine: what it says
//! on the right, what that would change on the left. See "Config" in
//! `docs/design/app.md`.

mod ask;
mod change_display;
mod manifest;
pub mod matrix;
pub mod model;
mod overview;
pub mod review;
pub mod share;

use crate::{
    bind,
    command_palette::{self, Command},
    fleet::{self, DaemonId, FleetExt as _, Topic},
    nav::{self, Route},
    probe,
    shell::cached,
    theme::ActiveHush as _,
    ui::{Elapsed, Empty, Mascot, MascotKind, Mood, fmt, hairline},
};
use gpui_kit::{
    assets::IconName,
    base::ElementExt as _,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        resizable::{ResizableState, h_resizable, resizable_panel},
        tab::{Tab, TabBar},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{fleet::MachineLink, ids::MachineId};
use manifest::ManifestPane;
use model::{Config, Saved};
use overview::{Find, Overview};
use std::time::{Duration, Instant};

actions!(config, [CheckMachines, ApplyChanges, SaveManifest]);

/// A valid manifest to start from. `MACHINE` stands for a machine's name.
pub const EXAMPLE: &str = include_str!("example.toml");

/// From this width on, the overview and the manifest fit side by side.
const WIDE: Pixels = px(880.);

pub(crate) fn init(cx: &mut App) {
    let context = Some("Config");
    bind("secondary-s", SaveManifest, context, cx);
    bind("secondary-enter", ApplyChanges, context, cx);
    bind("secondary-r", CheckMachines, context, cx);
    overview::init(cx);
    command_palette::register(cx, |cx| {
        let mut commands = vec![
            Command::new("Check machines", IconName::RefreshCw, |_, cx| {
                nav::go(Route::Config, cx);
                let config = model::get(cx);
                config.update(cx, |config, cx| config.look(cx));
            })
            .detail("See what the manifest would change")
            .keywords(["config", "sync", "plan", "drift"]),
        ];
        // Not as actions: the focus may be in the sidebar.
        if nav::current(cx) == Route::Config {
            commands.push(
                Command::new("Apply changes", IconName::Check, ask::ask)
                    .keywords(["config", "sync"]),
            );
            commands.push(
                Command::new("Save manifest", IconName::Save, |_, cx| {
                    let config = model::get(cx);
                    config.update(cx, |config, cx| config.save(cx));
                })
                .keywords(["config", "fleet.toml"]),
            );
        }
        commands
    });
}

pub struct ConfigView {
    config: Entity<Config>,
    overview: Entity<Overview>,
    manifest: Entity<ManifestPane>,
    panes: Entity<ResizableState>,
    focus: FocusHandle,
    /// Which of the two is shown while there is room for one.
    tab: usize,
    width: Pixels,
    /// Whether it was on screen yet: at the start, something else may be instead.
    seen: bool,
    age_tick: Option<(Instant, Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

impl ConfigView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = model::get(cx);
        let overview = cx.new(|cx| Overview::new(config.clone(), cx));
        let manifest = cx.new(|cx| ManifestPane::new(config.clone(), window, cx));
        let _subscriptions = vec![
            cx.observe(&config, |_, _, cx| cx.notify()),
            fleet::repaint_on([Topic::Status, Topic::Machines], cx),
            cx.subscribe_in(&overview, window, |this, _, what: &Find, window, cx| {
                this.tab = 1;
                this.manifest
                    .update(cx, |manifest, cx| manifest.find(what, window, cx));
                cx.notify();
            }),
            // Someone may have saved another version while nobody looked here.
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                if nav::current(cx) == Route::Config {
                    this.config.update(cx, |config, cx| config.load(cx));
                    this.take_focus(window, cx);
                } else {
                    this.age_tick = None;
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && nav::current(cx) == Route::Config {
                    this.config.update(cx, |config, cx| config.load(cx));
                }
            }),
        ];
        Self {
            config,
            overview,
            manifest,
            panes: cx.new(|_| ResizableState::default()),
            focus: cx.focus_handle(),
            tab: 0,
            width: window.viewport_size().width,
            seen: false,
            age_tick: None,
            _subscriptions,
        }
    }

    /// So that the page's keys work from the start. The shell takes the focus first.
    fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| this.focus.focus(window, cx));
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.config.update(cx, |config, cx| config.look(cx));
    }

    fn start_from_example(&mut self, cx: &mut Context<Self>) {
        let home = self.config.read(cx).home();
        let name = cx.fleet().machine_of(home).map(|m| m.name.clone());
        let example = EXAMPLE.replace("MACHINE", &name.unwrap_or_else(|| "laptop".into()));
        self.tab = 1;
        self.config
            .update(cx, |config, cx| config.write(example, cx));
        cx.notify();
    }

    // The parts of the page.

    /// Which daemon keeps the manifest.
    fn keeper(&self, cx: &App) -> AnyElement {
        let home = self.config.read(cx).home();
        let daemons: Vec<(DaemonId, String)> = daemon_names(cx);
        let name = daemons.iter().find(|(id, _)| *id == home);
        let name = name.map_or("Not connected".into(), |(_, name)| name.clone());
        let fleet = cx.fleet();
        let mascot = match fleet.machine_of(home) {
            Some(machine) => Mascot::of_machine(&machine),
            None => Mascot::new(MascotKind::HermitCrab, Mood::Asleep),
        };
        let mascot = mascot.size(px(18.));
        let label = h_flex().gap(px(6.)).text_color(cx.theme().muted_foreground);
        let kept_on = match self.width >= WIDE {
            true => "Manifest for all machines, kept on",
            false => "Kept on",
        };
        if daemons.len() < 2 {
            return label
                .child(kept_on)
                .child(mascot)
                .child(div().min_w_0().truncate().child(name))
                .into_any_element();
        }
        let config = self.config.clone();
        let busy = config.read(cx).applying.is_some();
        label
            .child(kept_on)
            .child(
                Button::new("config-home")
                    .ghost()
                    .small()
                    .dropdown_caret(true)
                    .disabled(busy)
                    .accessibility_label(format!(
                        "{name} keeps the manifest for all machines. Choose another"
                    ))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(mascot)
                            .child(div().max_w(px(160.)).truncate().child(name)),
                    )
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu.label("Machine that keeps the manifest");
                        daemons.iter().fold(menu, |menu, (id, name)| {
                            let (config, id) = (config.clone(), *id);
                            menu.item(
                                PopupMenuItem::new(name.clone())
                                    .checked(id == home)
                                    .on_click(move |_, _, cx| {
                                        config.update(cx, |config, cx| config.move_home(id, cx));
                                    }),
                            )
                        })
                    }),
            )
            .into_any_element()
    }

    /// What is going on, in the middle of the bar.
    fn state(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let config = self.config.read(cx);
        let line = h_flex()
            .min_w_0()
            .gap_1()
            .truncate()
            .text_xs()
            .text_color(cx.hush().faint);
        if config.applying.is_some() || config.looking || config.review.is_none() {
            self.age_tick = None;
        }
        if let Some(applying) = &config.applying {
            let all = fmt::plural(applying.total, "change");
            return Some(
                line.child(format!("Applying {all} for"))
                    .child(Elapsed::new("applying-for", applying.since))
                    .into_any_element(),
            );
        }
        if config.looking {
            return Some(line.child("Checking machines").into_any_element());
        }
        let at = config.looked_at.filter(|_| config.review.is_some())?;
        let now = cx.background_executor().now();
        let age = now.duration_since(at);
        let unit = match age.as_secs() / 60 {
            0..60 => 60,
            60..1_440 => 3_600,
            1_440..20_160 => 86_400,
            _ => 604_800,
        };
        let next = at + Duration::from_secs((age.as_secs() / unit + 1) * unit);
        if self.age_tick.as_ref().is_none_or(|(due, _)| *due != next) {
            let timer = cx.background_executor().timer(next - now);
            let tick = cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    this.age_tick = None;
                    cx.notify();
                });
            });
            self.age_tick = Some((next, tick));
        }
        let age = fmt::ago(age);
        let label = div()
            .id("checked")
            .test_support()
            .aria_label(age.clone())
            .flex_none()
            .child(age);
        Some(line.child("Checked").child(label).into_any_element())
    }

    fn bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let config = self.config.read(cx);
        let applying = config.applying.is_some();
        let total = config.review.as_ref().map_or(0, |r| r.accept().total());
        let has_file = config.text().is_some();
        let can_apply = config.can_apply();
        let can_check = has_file && !config.looking && !applying;
        h_flex()
            .flex_none()
            .h(px(48.))
            .pl_4()
            .pr_3()
            .gap_3()
            .child(self.keeper(cx))
            .child(h_flex().flex_1().min_w_0().children(self.state(cx)))
            .when(has_file, |this| {
                this.child(
                    Button::new("check-machines")
                        .ghost()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("Check again")
                        .tooltip_with_action(
                            "Compare every machine with the manifest",
                            &CheckMachines,
                            Some("Config"),
                        )
                        .disabled(!can_check)
                        .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                )
                .child(
                    Button::new("apply-changes")
                        .primary()
                        .small()
                        .label(match (applying, total) {
                            (true, _) => "Applying".into(),
                            (_, 0) => "Apply".into(),
                            (_, n) => format!("Apply {}", fmt::plural(n, "change")),
                        })
                        .tooltip_with_action(
                            "Asks once more before anything changes",
                            &ApplyChanges,
                            Some("Config"),
                        )
                        .disabled(!can_apply)
                        .on_click(|_, window, cx| ask::ask(window, cx)),
                )
            })
    }

    /// The left side when there is no plan to show.
    fn without_plan(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let config = self.config.read(cx);
        let has_runs = !config.runs(&cx.fleet()).is_empty();
        if config.review.is_some() || !config.notices.is_empty() || has_runs {
            return None;
        }
        let again = |label: &'static str| Button::new("try-again").label(label);
        let empty = if let Some(why) = config.look_failed.clone().filter(|_| !config.looking) {
            Empty::problem("The machines could not be checked")
                .detail(why)
                .action(again("Try again").on_click(cx.listener(|this, _, _, cx| this.check(cx))))
        } else if config.text().is_some() {
            Empty::new("Checking your machines")
                .mascot(MascotKind::Penguin, Mood::Working)
                .detail("hush compares each of them with the manifest. Nothing is changed.")
        } else {
            Empty::new("Not saved yet")
                .mascot(MascotKind::Penguin, Mood::Idle)
                .detail("Save the manifest to see what it would change. Saving does not change any machine.")
        };
        Some(empty.into_any_element())
    }

    /// Instead of both sides: no manifest to show yet.
    fn without_manifest(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let config = self.config.read(cx);
        let empty = match &config.saved {
            Saved::Loading => Empty::new("Reading the manifest")
                .mascot(MascotKind::Penguin, Mood::Working)
                .into_any_element(),
            Saved::Failed(failure) => Empty::problem("The manifest could not be read")
                .detail(failure.message.clone())
                .action(
                    Button::new("read-again")
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.config.update(cx, |config, cx| config.load(cx));
                        })),
                )
                .into_any_element(),
            Saved::Known(None) if config.importing => Empty::new("Looking at the machine")
                .mascot(MascotKind::Penguin, Mood::Working)
                .detail("hush reads its harnesses, skills and MCP servers. Nothing is changed.")
                .into_any_element(),
            Saved::Known(None) if config.draft.is_empty() => self.first_steps(cx),
            Saved::Known(_) => return None,
        };
        Some(empty)
    }

    fn first_steps(&self, cx: &mut Context<Self>) -> AnyElement {
        let home = self.config.read(cx).home();
        let machines: Vec<(MachineId, SharedString)> = cx
            .fleet()
            .machines()
            .iter()
            // Another daemon's machine is that daemon's to import.
            .filter(|m| m.daemon == home && !matches!(m.link, MachineLink::Daemon { .. }))
            .map(|m| (m.id, m.name.clone().into()))
            .collect();
        let muted = cx.theme().muted_foreground;
        let import = |at: usize, (id, name): &(MachineId, SharedString)| {
            let id = *id;
            Button::new(SharedString::from(format!("import-{at}")))
                .label(format!("Import from {name}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.config.update(cx, |config, cx| config.import(id, cx));
                }))
        };
        let mut buttons = machines.iter().enumerate().map(|(at, m)| import(at, m));
        let first = buttons.next().map(|button| button.primary());
        let more: Vec<Button> = buttons.map(|button| button.ghost().small()).collect();
        let example = Button::new("start-example")
            .label("Start from an example")
            .on_click(cx.listener(|this, _, _, cx| this.start_from_example(cx)));
        v_flex()
            .id("config-first-steps")
            .test_support()
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(Mascot::new(MascotKind::Penguin, Mood::Idle).size(px(88.)))
            .child(
                div()
                    .mt_4()
                    .text_base()
                    .font_semibold()
                    .child("One setup for all your machines"),
            )
            .child(
                div()
                    .mt_1()
                    .max_w(px(420.))
                    .text_center()
                    .text_color(muted)
                    .child(
                        "Write down once which harnesses, skills, MCP servers and tools you want. \
                         hush shows what each machine lacks, and changes it only when you say so.",
                    ),
            )
            .child(h_flex().mt_4().gap_2().children(first).child(example))
            .child(
                h_flex()
                    .mt_2()
                    .gap_1()
                    .flex_wrap()
                    .justify_center()
                    .children(more),
            )
            .into_any_element()
    }

    fn body(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(empty) = self.without_manifest(cx) {
            return empty;
        }
        let overview = match self.without_plan(cx) {
            Some(empty) => empty,
            None => cached(self.overview.clone(), window),
        };
        let manifest = cached(self.manifest.clone(), window);
        if self.width >= WIDE {
            return h_resizable("config-panes")
                .with_state(&self.panes)
                .child(resizable_panel().child(overview))
                .child(
                    resizable_panel()
                        .size(px(400.))
                        .size_range(px(300.)..px(760.))
                        .fixed()
                        .child(manifest),
                )
                .into_any_element();
        }
        let tabs = ["Overview", "Manifest"].map(|label| Tab::new().label(label));
        v_flex()
            .size_full()
            .child(
                TabBar::new("config-tabs")
                    .underline()
                    .px_3()
                    .selected_index(self.tab)
                    .on_click(cx.listener(|this, tab: &usize, _, cx| {
                        this.tab = *tab;
                        cx.notify();
                    }))
                    .children(tabs),
            )
            .child(div().flex_1().min_h_0().child(match self.tab {
                0 => overview,
                _ => manifest,
            }))
            .into_any_element()
    }
}

impl Focusable for ConfigView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ConfigView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("config", cx);
        let measure = cx.entity().downgrade();
        v_flex()
            .key_context("Config")
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &CheckMachines, _, cx| this.check(cx)))
            .on_action(|_: &ApplyChanges, window, cx| ask::ask(window, cx))
            .on_action(cx.listener(|this, _: &SaveManifest, _, cx| {
                this.config.update(cx, |config, cx| config.save(cx));
            }))
            .on_prepaint(move |bounds, window, cx| {
                let width = bounds.size.width;
                let known = measure.upgrade().map(|this| {
                    let this = this.read(cx);
                    this.seen && this.width == width
                });
                if known == Some(false) {
                    let measure = measure.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = measure.update(cx, |this, cx| {
                            this.width = width;
                            if !std::mem::replace(&mut this.seen, true) {
                                this.take_focus(window, cx);
                            }
                            cx.notify();
                        });
                    });
                }
            })
            .child(self.bar(cx))
            .child(hairline(cx))
            .child(div().flex_1().min_h_0().child(self.body(window, cx)))
    }
}

fn name_of(machine: MachineId, cx: &App) -> String {
    if let Some(known) = cx.fleet().machine(machine) {
        return known.name.clone();
    }
    // Not connected since the app started: all there is, is where to find it.
    let daemons = cx.daemons();
    let mut paired = daemons
        .read(cx)
        .list()
        .iter()
        .filter_map(|d| d.paired.as_ref());
    let paired = paired.find(|paired| paired.machine == machine);
    paired.map_or("A machine that is gone".into(), |p| p.address.clone())
}

fn daemon_name(daemon: DaemonId, cx: &App) -> String {
    let mut names = daemon_names(cx).into_iter();
    let name = names.find(|(id, _)| *id == daemon);
    name.map_or("a machine that is gone".into(), |(_, name)| name)
}

fn daemon_names(cx: &App) -> Vec<(DaemonId, String)> {
    let fleet = cx.fleet();
    let daemons = cx.daemons();
    let list = daemons.read(cx).list().iter();
    list.map(|daemon| {
        let machine = fleet.machine_of(daemon.id).map(|m| m.name.clone());
        let address = daemon.paired.as_ref().map(|p| p.address.clone());
        (
            daemon.id,
            machine.or(address).unwrap_or("This machine".into()),
        )
    })
    .collect()
}
