//! The window: title bar, sidebar, the current route, and a thread's side panel.
//! It decides what is on screen; what is inside each pane is its feature's business.

mod first_run;
mod limits;
pub mod notify;
pub mod page;
mod title_bar;

use crate::{
    bind,
    fleet::{self, FleetExt as _, Topic},
    nav::{self, Route},
    new_thread,
    palette::{self, Command, OpenPalette, SearchMessages},
    prefs, probe,
    sidebar::{
        self, AddProject, ArchiveThread, DeleteThread, FocusSidebar, NextThread, NextWaiting,
        PreviousThread, RenameThread, SearchThreads, Sidebar,
    },
    theme, toast,
};
use first_run::{FirstRun, Missing};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        resizable::{ResizablePanelEvent, ResizableState, h_resizable, resizable_panel},
        v_flex,
    },
    prelude::*,
    *,
};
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
        FocusPage,
        CloseDrawer,
        Quit
    ]
);

/// The least that is left for the page beside a side panel. In a smaller window the
/// panel lies over the page instead, for as long as it is wanted.
const PAGE_MIN: f32 = 460.;

pub(crate) fn init(cx: &mut App) {
    bind("secondary-b", ToggleSidebar, None, cx);
    bind("secondary-alt-b", ToggleSidePanel, None, cx);
    bind("secondary-shift-l", ToggleTheme, None, cx);
    bind("secondary-q", Quit, None, cx);
    bind("escape", CloseDrawer, Some("Drawer"), cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &ToggleTheme, cx| theme::toggle(cx));
    palette::register(cx, |_| {
        vec![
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
        bar.traffic_light_position = Some(point(px(11.), px(11.)));
    }
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1320.), px(860.)), cx)),
        window_min_size: Some(size(px(820.), px(520.))),
        ..options
    }
}

/// Stored under the preference `layout`.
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
            sidebar: 264.,
            side_panel: 300.,
            show_sidebar: true,
            show_side_panel: true,
        }
    }
}

pub struct Shell {
    layout: Layout,
    panes: Entity<ResizableState>,
    title_bar: Entity<TitleBarView>,
    sidebar: Entity<Sidebar>,
    current: Page,
    kept: Kept,
    first_run: Entity<FirstRun>,
    /// What stands in for the page, if something is.
    missing: Option<Missing>,
    /// The side panel lies over the page. Only ever in a small window.
    drawer_open: bool,
    drawer: FocusHandle,
    focus: FocusHandle,
    notifier: Option<Entity<notify::Notifier>>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panes = cx.new(|_| ResizableState::default());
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
            cx.subscribe(&panes, |this, _, _: &ResizablePanelEvent, cx| {
                this.remember_sizes(cx);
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
        Self {
            layout: prefs::get("layout", cx),
            panes,
            title_bar: cx.new(|cx| TitleBarView::new(sidebar.clone(), cx)),
            sidebar,
            current,
            kept: Kept::default(),
            first_run,
            missing,
            drawer_open: false,
            drawer: cx.focus_handle(),
            focus,
            notifier: None,
            _subscriptions,
        }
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
        if self.current.route != route {
            let page = match self.kept.take(route) {
                Some(page) => page,
                None => Page::new(route, window, cx),
            };
            self.kept.put(std::mem::replace(&mut self.current, page));
            self.drawer_open = false;
            self.focus.focus(window, cx);
            self.look_for_missing(cx);
            cx.notify();
        }
        self.current.show_spot(cx);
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

    /// Whether the window is too small for the side panel to stand beside the page.
    fn is_small(&self, window: &Window) -> bool {
        let sidebar = match self.layout.show_sidebar {
            true => self.layout.sidebar,
            false => 0.,
        };
        let page = window.viewport_size().width - px(sidebar + self.layout.side_panel);
        page < px(PAGE_MIN)
    }

    fn has_side(&self) -> bool {
        self.current.side.is_some() && self.missing.is_none()
    }

    fn remember_sizes(&mut self, cx: &mut Context<Self>) {
        // A pane that is not shown is 0 wide.
        let sizes: Vec<f32> = self
            .panes
            .read(cx)
            .sizes()
            .iter()
            .map(|w| (*w).into())
            .collect();
        let shown = |at: usize| sizes.get(at).copied().filter(|width| *width > 0.);
        if let Some(width) = shown(0) {
            self.layout.sidebar = width;
        }
        if let Some(width) = shown(2) {
            self.layout.side_panel = width;
        }
        prefs::set("layout", &self.layout, cx);
    }

    fn show_sidebar(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.layout.show_sidebar != show {
            self.layout.show_sidebar = show;
            prefs::set("layout", &self.layout, cx);
            cx.notify();
        }
    }

    fn toggle_side_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_side() {
            return;
        }
        if self.is_small(window) {
            self.drawer_open = !self.drawer_open;
            match self.drawer_open {
                true => self.drawer.focus(window, cx),
                false => self.focus.focus(window, cx),
            }
        } else {
            self.layout.show_side_panel = !self.layout.show_side_panel;
            prefs::set("layout", &self.layout, cx);
        }
        cx.notify();
    }

    fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawer_open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn in_sidebar(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Sidebar, &mut Context<Sidebar>),
    ) {
        self.show_sidebar(true, cx);
        self.sidebar.update(cx, act);
    }

    /// What the sidebar can do from anywhere in the window.
    fn sidebar_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &SearchThreads, window, cx| {
            this.in_sidebar(cx, |sidebar, cx| sidebar.focus_search(window, cx));
        }))
        .on_action(cx.listener(|this, SearchMessages { text }, window, cx| {
            this.in_sidebar(cx, |sidebar, cx| sidebar.look_up(text, window, cx));
        }))
        .on_action(cx.listener(|this, _: &FocusSidebar, window, cx| {
            this.in_sidebar(cx, |sidebar, cx| sidebar.focus_list(window, cx));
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
        let small = self.is_small(window);
        let side = self.current.side.clone().filter(|_| self.has_side());
        let beside = side
            .clone()
            .filter(|_| self.layout.show_side_panel && !small);
        let over = side.filter(|_| self.drawer_open && small);
        let theme = cx.theme();
        let root = v_flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .on_action(|_: &OpenPalette, window, cx| palette::open(window, cx))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.show_sidebar(!this.layout.show_sidebar, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSidePanel, window, cx| {
                this.toggle_side_panel(window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPage, window, cx| {
                this.focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseDrawer, window, cx| {
                this.close_drawer(window, cx);
            }))
            .size_full()
            .text_sm()
            .bg(theme.background)
            .text_color(theme.foreground);
        let drawer = over.map(|side| {
            div()
                .absolute()
                .inset_0()
                // The page below is out of reach until the panel is closed.
                .child(
                    div()
                        .id("drawer-back")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(theme.overlay)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_drawer(window, cx);
                        })),
                )
                .child(
                    div()
                        .id("drawer")
                        .test_support()
                        .key_context("Drawer")
                        .track_focus(&self.drawer)
                        .occlude()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(px(self.layout.side_panel))
                        .bg(theme.background)
                        .border_l_1()
                        .border_color(theme.border)
                        .shadow_lg()
                        .child(cached(side, window)),
                )
        });
        let panes = h_resizable("panes")
            .with_state(&self.panes)
            .child(
                resizable_panel()
                    .visible(self.layout.show_sidebar)
                    .size(px(self.layout.sidebar))
                    .size_range(px(200.)..px(420.))
                    .fixed()
                    .child(cached(self.sidebar.clone(), window)),
            )
            .child(resizable_panel().child(main))
            .child(
                resizable_panel()
                    .visible(beside.is_some())
                    .size(px(self.layout.side_panel))
                    .size_range(px(240.)..px(480.))
                    .fixed()
                    .children(beside.map(|side| cached(side, window))),
            );
        Self::sidebar_actions(root, cx)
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
