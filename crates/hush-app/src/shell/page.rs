//! What the main pane can hold.

#[cfg(not(target_os = "android"))]
use crate::config::ConfigView;
use crate::{
    composer::Composer,
    fleet_view::FleetView,
    nav::Route,
    new_thread::NewThreadView,
    settings::SettingsView,
    thread::{Focused, SidePanel, ThreadView},
    usage::UsageView,
    workspace::{Assistant, Experiments, Inbox, Watchlists},
};
use gpui_kit::*;

/// Threads kept as they were left: scroll position, selection and draft.
const THREADS_KEPT: usize = 8;

#[derive(Clone)]
pub struct Page {
    pub route: Route,
    pub main: AnyView,
    pub side: Option<AnyView>,
    /// Of a thread.
    pub focused: Option<Entity<Focused>>,
}

impl Page {
    pub fn new(route: Route, window: &mut Window, cx: &mut App) -> Self {
        let main = match route {
            Route::Assistant => cx.new(|cx| Assistant::new(window, cx)).into(),
            Route::Inbox => cx.new(|cx| Inbox::new(window, cx)).into(),
            Route::Watchlists => cx.new(|cx| Watchlists::new(window, cx)).into(),
            Route::Experiments => cx.new(|cx| Experiments::new(window, cx)).into(),
            Route::Thread(thread) => {
                let focused = cx.new(|cx| Focused::new(thread, cx));
                let composer = cx.new(|cx| Composer::new(thread, focused.clone(), window, cx));
                let side = cx.new(|cx| SidePanel::new(thread, focused.clone(), window, cx));
                let main =
                    cx.new(|cx| ThreadView::new(thread, focused.clone(), composer, window, cx));
                return Self {
                    route,
                    main: main.into(),
                    side: Some(side.into()),
                    focused: Some(focused),
                };
            }
            // The window always shows the list beside this.
            Route::NewThread | Route::Threads => {
                cx.new(|cx| NewThreadView::new(None, window, cx)).into()
            }
            Route::NewThreadIn(project) => cx
                .new(|cx| NewThreadView::new(Some(project), window, cx))
                .into(),
            Route::Fleet => cx.new(|cx| FleetView::new(window, cx)).into(),
            Route::Usage => cx.new(|cx| UsageView::new(window, cx)).into(),
            #[cfg(target_os = "android")]
            Route::Config => unreachable!("a phone has no Config page"),
            #[cfg(not(target_os = "android"))]
            Route::Config => cx.new(|cx| ConfigView::new(window, cx)).into(),
            Route::Settings => cx.new(|cx| SettingsView::new(window, cx)).into(),
        };
        Self {
            route,
            main,
            side: None,
            focused: None,
        }
    }

    pub fn show_spot(&self, cx: &mut App) -> bool {
        let (Route::Thread(thread), Some(focused)) = (self.route, &self.focused) else {
            return false;
        };
        focused.update(cx, |focused, cx| focused.show_spot(thread, cx))
    }

    fn is_thread(&self) -> bool {
        self.focused.is_some()
    }
}

/// Pages to come back to as they were, the most recent last.
#[derive(Default)]
pub struct Kept(Vec<Page>);

impl Kept {
    pub fn take(&mut self, route: Route) -> Option<Page> {
        let at = self.0.iter().position(|page| page.route == route)?;
        Some(self.0.remove(at))
    }

    pub fn put(&mut self, page: Page, cx: &App) {
        if page.route == Route::Fleet {
            return;
        }
        if matches!(page.route, Route::NewThreadIn(_))
            && let Ok(form) = page.main.clone().downcast::<NewThreadView>()
            && form.read(cx).can_discard(cx)
        {
            return;
        }
        self.0.push(page);
        let threads = self.0.iter().filter(|page| page.is_thread()).count();
        let mut excess = threads.saturating_sub(THREADS_KEPT);
        if excess != 0 {
            self.0.retain(|page| {
                if excess == 0 || !page.is_thread() {
                    return true;
                }
                if let Ok(view) = page.main.clone().downcast::<ThreadView>()
                    && view.read(cx).has_pending_files(cx)
                {
                    return true;
                }
                excess -= 1;
                false
            });
        }
    }
}
