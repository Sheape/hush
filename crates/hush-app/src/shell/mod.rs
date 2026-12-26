//! The window: title bar, rail, the current route, and a thread's side panel.
//! It decides what is on screen; what is inside each pane is its feature's business.

pub mod chrome;
mod first_run;
mod limits;
pub mod notify;
pub mod page;
mod title_bar;

use crate::{
    bind,
    command_palette::{self, Command, OpenPalette, SearchMessages},
    fleet::{self, FleetExt as _, Topic},
    nav::{self, Route, Scope},
    new_thread, prefs, probe,
    sidebar::{
        self, AddProject, ArchiveThread, DeleteThread, FocusSidebar, NextThread, NextWaiting,
        PreviousThread, RenameThread, SearchThreads, Sidebar,
    },
    theme, toast,
};
use chrome::Glass as _;
use first_run::{FirstRun, Missing};
use gpui_kit::{
    assets::IconName,
    base::{ResizeHandleRenderer, ResizeHandleState, h_resizable},
    component::{
        ActiveTheme as _, WindowExt as _,
        resizable::{ResizablePanelEvent, ResizableState, resizable_panel},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::ids::ItemId;
use page::{Kept, Page};
use serde::{Deserialize, Serialize};
use std::rc::Rc;
use title_bar::TitleBarView;

actions!(
    hush,
    [
        ToggleSidebar,
        ToggleSidePanel,
        ToggleTheme,
        ShowProjects,
        FocusPage,
        CloseDrawer,
        Quit
    ]
);

/// The least that is left for the page beside a side panel. In a smaller window the
/// panel lies over the page instead, for as long as it is wanted.
const PAGE_MIN: f32 = 520.;
/// In a narrower window the rail lies over the page instead.
const RAIL_MIN: Pixels = px(1100.);
/// Around the panels. Their widths in the layout have it at the outer side, and half of
/// it at the inner one.
const GAP: Pixels = px(10.);

pub(crate) fn init(cx: &mut App) {
    bind("secondary-b", ToggleSidebar, None, cx);
    bind("secondary-alt-b", ToggleSidePanel, None, cx);
    bind("secondary-shift-p", ShowProjects, None, cx);
    bind("secondary-shift-l", ToggleTheme, None, cx);
    bind("secondary-q", Quit, None, cx);
    bind("escape", CloseDrawer, Some("Drawer"), cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &ToggleTheme, cx| theme::toggle(cx));
    command_palette::register(cx, |_| {
        vec![
            Command::action("Projects", IconName::Folder, ShowProjects).keywords(["threads"]),
            Command::action("Toggle sidebar", IconName::PanelLeft, ToggleSidebar),
            Command::action("Toggle side panel", IconName::PanelRight, ToggleSidePanel),
            Command::action(
                "Switch between dark and light",
                IconName::SunMoon,
                ToggleTheme,
            )
            .keywords(["theme", "appearance"]),
            Command::action("Quit hush", IconName::LogOut, Quit),
        ]
    });
}

pub fn window_options(cx: &App) -> WindowOptions {
    let mut options = gpui_kit::component::TitleBar::window_options();
    if let Some(bar) = &mut options.titlebar {
        // Centred in our title bar, which is taller than the component's own.
        bar.traffic_light_position = Some(point(px(20.), px(25.)));
    }
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1320.), px(860.)), cx)),
        window_min_size: Some(size(px(720.), px(520.))),
        ..options
    }
}

/// Stored under the preference `workspace`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Layout {
    sidebar: f32,
    side_panel: f32,
    show_sidebar: bool,
    show_side_panel: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar: 227.,
            side_panel: 327.,
            show_sidebar: true,
            show_side_panel: true,
        }
    }
}

/// A panel that lies over the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drawer {
    Rail,
    Side,
}

/// How the width is divided while the same panels are shown.
struct Panes {
    shown: (bool, bool),
    state: Entity<ResizableState>,
    _resized: Subscription,
}

pub struct Shell {
    layout: Layout,
    panes: Option<Panes>,
    title_bar: Entity<TitleBarView>,
    sidebar: Entity<Sidebar>,
    current: Page,
    kept: Kept,
    first_run: Entity<FirstRun>,
    /// What stands in for the page, if something is.
    missing: Option<Missing>,
    over: Option<Drawer>,
    drawer: FocusHandle,
    /// Where the way back to the projects leads.
    last: Route,
    focus: FocusHandle,
    notifier: Option<Entity<notify::Notifier>>,
    /// What is talked about in the side panel.
    talk: Option<ItemId>,
    /// Whether a task is handed over there.
    handing: bool,
    _talk: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let missing = Missing::now(cx);
        let first_run = {
            let missing = missing.clone().unwrap_or(Missing::Starting);
            cx.new(|cx| FirstRun::new(missing, window, cx))
        };
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        let current = Page::new(nav::current(cx), window, cx);
        let _subscriptions = vec![
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                this.show(window, cx);
            }),
            cx.observe_in(&toast::toasts(cx), window, |_, toasts, window, cx| {
                for toast in toasts.update(cx, |toasts, _| toasts.take()) {
                    window.push_notification(toast, cx);
                }
            }),
            fleet::on_change(
                [Topic::Status, Topic::Projects, Topic::Machines],
                cx,
                |this, _, cx| this.look_for_missing(cx),
            ),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    cx.daemons().read(cx).wake();
                }
            }),
            // When what had the focus is gone, shortcuts must go on working.
            cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx)),
        ];
        let mut this = Self {
            layout: prefs::get("workspace", cx),
            panes: None,
            title_bar: cx.new(|cx| TitleBarView::new(sidebar.clone(), cx)),
            sidebar,
            current,
            kept: Kept::default(),
            first_run,
            missing,
            over: None,
            last: match nav::scope(cx) {
                Scope::Projects => nav::current(cx),
                Scope::Assistant => nav::home(cx),
            },
            drawer: cx.focus_handle(),
            focus,
            notifier: None,
            talk: None,
            handing: false,
            _talk: None,
            _subscriptions,
        };
        this.watch_talk(window, cx);
        this
    }

    /// Tell the user through `system` what happens while the window is not in front.
    pub fn notify_through(
        &mut self,
        system: Rc<dyn notify::System>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sidebar = self.sidebar.clone();
        self.notifier = Some(cx.new(|cx| notify::Notifier::new(system, sidebar, window, cx)));
    }

    /// Follow the navigator.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = nav::current(cx);
        if nav::scope(cx) == Scope::Projects {
            self.last = route;
        }
        if self.current.route != route {
            let page = match self.kept.take(route) {
                Some(page) => page,
                None => Page::new(route, window, cx),
            };
            self.kept
                .put(std::mem::replace(&mut self.current, page), cx);
            self.over = None;
            self.watch_talk(window, cx);
            self.focus.focus(window, cx);
            self.look_for_missing(cx);
            cx.notify();
        }
        if self.current.show_spot(cx) {
            self.talk = None;
            self.handing = false;
            if self.over.take().is_some() {
                self.focus.focus(window, cx);
                cx.notify();
            }
        }
    }

    /// Who starts to talk about something or hands over a task wants to see the panel where
    /// that happens, and who carries someone the page below it.
    fn watch_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.current.focused.clone();
        self.talk = focused.as_ref().and_then(|it| it.read(cx).talk);
        self.handing = focused
            .as_ref()
            .is_some_and(|it| it.read(cx).hand.is_some());
        self._talk = focused.map(|focused| {
            cx.observe_in(&focused, window, |this, focused, window, cx| {
                let focused = focused.read(cx);
                let (talk, handing) = (focused.talk, focused.hand.is_some());
                let carrying = focused.is_carrying();
                let opened = talk.is_some() && talk != this.talk || handing && !this.handing;
                let done = this.handing && !handing && talk.is_none();
                (this.talk, this.handing) = (talk, handing);
                if opened {
                    this.show_side_panel(window, cx);
                } else if (carrying || done) && this.over == Some(Drawer::Side) {
                    this.close_drawer(window, cx);
                }
            })
        });
    }

    fn look_for_missing(&mut self, cx: &mut Context<Self>) {
        let missing = Missing::now(cx);
        if self.missing != missing {
            if let Some(missing) = missing.clone() {
                self.first_run.update(cx, |this, cx| this.show(missing, cx));
            }
            self.missing = missing;
            cx.notify();
        }
    }

    /// Whether the rail stands beside the page.
    fn has_rail(&self, window: &Window, cx: &App) -> bool {
        self.layout.show_sidebar
            && nav::scope(cx) == Scope::Projects
            && window.viewport_size().width >= RAIL_MIN
    }

    /// Whether the window is too small for the side panel to stand beside the page.
    fn is_small(&self, window: &Window, cx: &App) -> bool {
        let rail = match self.has_rail(window, cx) {
            true => self.layout.sidebar,
            false => 0.,
        };
        let page = window.viewport_size().width - px(rail + self.layout.side_panel);
        page < px(PAGE_MIN)
    }

    fn has_side(&self) -> bool {
        self.current.side.is_some() && self.missing.is_none()
    }

    /// The kit squeezes a panel that it first draws after others. Starting over with the
    /// widths of the layout gives each its own.
    fn panes(&mut self, shown: (bool, bool), cx: &mut Context<Self>) -> Entity<ResizableState> {
        if let Some(panes) = self.panes.as_ref().filter(|panes| panes.shown == shown) {
            return panes.state.clone();
        }
        let state = cx.new(|_| ResizableState::default());
        self.panes = Some(Panes {
            shown,
            state: state.clone(),
            _resized: cx.subscribe(&state, |this, state, _: &ResizablePanelEvent, cx| {
                let sizes = state.read(cx).sizes().iter();
                let sizes = sizes.map(|width| (*width).into()).collect();
                this.remember_sizes(sizes, cx);
            }),
        });
        state
    }

    fn remember_sizes(&mut self, sizes: Vec<f32>, cx: &mut Context<Self>) {
        // A pane that is not shown is 0 wide.
        let shown = |at: usize| sizes.get(at).copied().filter(|width| *width > 0.);
        if let Some(width) = shown(0) {
            self.layout.sidebar = width;
        }
        if let Some(width) = shown(2) {
            self.layout.side_panel = width;
        }
        prefs::set("workspace", &self.layout, cx);
    }

    fn toggle_rail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_room =
            window.viewport_size().width >= RAIL_MIN && nav::scope(cx) == Scope::Projects;
        if has_room {
            self.layout.show_sidebar = !self.layout.show_sidebar;
            prefs::set("workspace", &self.layout, cx);
            self.over = None;
        } else if self.over == Some(Drawer::Rail) {
            return self.close_drawer(window, cx);
        } else {
            self.over = Some(Drawer::Rail);
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.focus_list(window, cx));
        }
        cx.notify();
    }

    fn toggle_side_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_side() {
            return;
        }
        if self.over == Some(Drawer::Side) {
            return self.close_drawer(window, cx);
        }
        if self.is_small(window, cx) || !self.layout.show_side_panel {
            return self.show_side_panel(window, cx);
        }
        self.layout.show_side_panel = false;
        self.end_talk(cx);
        prefs::set("workspace", &self.layout, cx);
        cx.notify();
    }

    fn show_side_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_small(window, cx) {
            self.over = Some(Drawer::Side);
            self.drawer.focus(window, cx);
        } else {
            self.layout.show_side_panel = true;
            prefs::set("workspace", &self.layout, cx);
        }
        cx.notify();
    }

    /// Without its panel, or the same words could not open it again.
    fn end_talk(&self, cx: &mut Context<Self>) {
        let focused = self.current.focused.as_ref();
        if let Some(focused) = focused.filter(|_| self.talk.is_some() || self.handing) {
            focused.update(cx, |focused, cx| {
                focused.talk_about(None, cx);
                focused.hand_off(None, cx);
            });
        }
    }

    fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.over.take() == Some(Drawer::Side) {
            self.end_talk(cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn in_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Sidebar, &mut Window, &mut Context<Sidebar>),
    ) {
        if !self.has_rail(window, cx) {
            self.over = Some(Drawer::Rail);
            cx.notify();
        }
        self.sidebar
            .update(cx, |sidebar, cx| act(sidebar, window, cx));
    }

    /// What the sidebar can do from anywhere in the window.
    fn sidebar_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &SearchThreads, window, cx| {
            this.in_sidebar(window, cx, Sidebar::focus_search);
        }))
        .on_action(cx.listener(|this, SearchMessages { text }, window, cx| {
            this.in_sidebar(window, cx, |sidebar, window, cx| {
                sidebar.look_up(text, window, cx)
            });
        }))
        .on_action(cx.listener(|this, _: &FocusSidebar, window, cx| {
            this.in_sidebar(window, cx, Sidebar::focus_list);
        }))
        .on_action(cx.listener(|this, _: &NextThread, _, cx| {
            this.sidebar
                .update(cx, |sidebar, cx| sidebar.go_along(1, cx));
        }))
        .on_action(cx.listener(|this, _: &PreviousThread, _, cx| {
            this.sidebar
                .update(cx, |sidebar, cx| sidebar.go_along(-1, cx));
        }))
        .on_action(cx.listener(|this, _: &NextWaiting, _, cx| {
            this.sidebar
                .update(cx, |sidebar, cx| sidebar.go_to_waiting(cx));
        }))
        .on_action(cx.listener(|this, _: &RenameThread, window, cx| {
            if let Some((id, title, _)) = this.sidebar.read(cx).subject(window, cx) {
                sidebar::rename_thread(id, title, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ArchiveThread, window, cx| {
            if let Some((id, _, archived)) = this.sidebar.read(cx).subject(window, cx) {
                sidebar::archive_thread(id, !archived, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &DeleteThread, window, cx| {
            if let Some((id, ..)) = this.sidebar.read(cx).subject(window, cx) {
                sidebar::delete_thread(id, window, cx);
            }
        }))
        .on_action(|_: &AddProject, window, cx| new_thread::add_project(window, cx))
    }
}

/// A cached view skips render, layout and paint until it is notified; without that, a
/// change in one pane would redraw all of them. Its box must have a definite size.
pub fn cached(view: impl Into<AnyView>, window: &Window) -> AnyElement {
    let view = view.into();
    if window.is_a11y_active() {
        view.into_any_element() // screen readers lose replayed nodes
    } else {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("shell", cx);
        let main = match self.missing {
            Some(_) => cached(self.first_run.clone(), window),
            // These cache their own parts. A cache around them would redraw them all
            // whenever one of them changes.
            None if matches!(self.current.route, Route::Thread(_) | Route::Config) => {
                self.current.main.clone().into_any_element()
            }
            None => cached(self.current.main.clone(), window),
        };
        let small = self.is_small(window, cx);
        let rail = self.has_rail(window, cx);
        let side = self.current.side.clone().filter(|_| self.has_side());
        let beside = side
            .clone()
            .filter(|_| self.layout.show_side_panel && !small);
        let over = match self.over {
            Some(Drawer::Rail) if !rail => Some((Drawer::Rail, self.sidebar.clone().into())),
            Some(Drawer::Side) if small => side.map(|side| (Drawer::Side, side)),
            _ => None,
        };
        let state = self.panes((rail, beside.is_some()), cx);
        let theme = cx.theme();
        let root = v_flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .on_action(|_: &OpenPalette, window, cx| command_palette::open(window, cx))
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_rail(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleSidePanel, window, cx| {
                this.toggle_side_panel(window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPage, window, cx| {
                this.close_drawer(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowProjects, _, cx| {
                nav::go(this.last, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseDrawer, window, cx| {
                this.close_drawer(window, cx);
            }))
            .relative()
            .size_full()
            .text_sm()
            .bg(theme.background)
            .text_color(theme.foreground);
        let drawer = over.map(|(which, view)| {
            let back = div()
                .id("drawer-back")
                .absolute()
                .inset_0()
                .occlude()
                .bg(theme.overlay)
                .on_click(cx.listener(|this, _, window, cx| this.close_drawer(window, cx)));
            let id = match which {
                Drawer::Rail => "rail-drawer",
                Drawer::Side => "drawer",
            };
            let panel = div()
                .id(id)
                .test_support()
                .key_context("Drawer")
                .track_focus(&self.drawer)
                .occlude()
                .absolute()
                .top_0()
                .bottom_0()
                .max_w_full()
                .px(GAP)
                .pb(GAP)
                .map(|this| match which {
                    Drawer::Rail => this.left_0().w(px(320.)),
                    Drawer::Side => this.right_0().w(px(self.layout.side_panel) + GAP),
                })
                .child(
                    div()
                        .size_full()
                        .overflow_hidden()
                        .glass_float(cx)
                        .rounded(px(20.))
                        .child(cached(view, window)),
                );
            // The page below is out of reach until the panel is closed.
            // Late, because the composer is painted late too.
            deferred(div().absolute().inset_0().child(back).child(panel)).with_priority(1)
        });
        let pane = |view: AnyElement| {
            div()
                .size_full()
                .overflow_hidden()
                .glass_pane(cx)
                .child(view)
        };
        let panes = h_resizable("panes")
            .with_handle_appearance(handle())
            .with_state(&state)
            .child(
                resizable_panel()
                    .visible(rail)
                    .size(px(self.layout.sidebar))
                    .size_range(px(200.)..px(420.))
                    .fixed()
                    .when(rail, |this| {
                        let rail = pane(cached(self.sidebar.clone(), window));
                        let around = div().size_full().pl(GAP).pr(GAP / 2.).pb(GAP);
                        this.child(around.child(rail))
                    }),
            )
            .child(resizable_panel().child(main))
            .child(
                resizable_panel()
                    .visible(beside.is_some())
                    .size(px(self.layout.side_panel))
                    .size_range(px(300.)..px(500.))
                    .fixed()
                    .children(beside.map(|side| {
                        let around = div().size_full().pl(GAP / 2.).pr(GAP).pb(GAP);
                        around.child(pane(cached(side, window)))
                    })),
            );
        Self::sidebar_actions(root, cx)
            .child(chrome::backdrop(cx))
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .h(title_bar::HEIGHT)
                    .child(cached(self.title_bar.clone(), window)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(panes)
                    .children(drawer),
            )
    }
}

/// The gap between two panels shows that it can be dragged once the pointer is there.
fn handle() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| {
        let shown = match handle.state() {
            ResizeHandleState::Idle => 0.,
            ResizeHandleState::Hovered => 0.5,
            ResizeHandleState::Pressed | ResizeHandleState::Dragging => 1.,
        };
        let line = div()
            .flex_none()
            .w(px(3.))
            .h(px(44.))
            .rounded_full()
            .bg(cx.theme().primary.opacity(shown));
        let middle = div()
            .flex()
            .h_full()
            .w(px(1.))
            .items_center()
            .justify_center();
        Some(middle.child(line).into_any_element())
    })
}
