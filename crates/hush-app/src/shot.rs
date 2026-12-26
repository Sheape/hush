use crate::{Assets, demo, prefs::Prefs, theme};
use futures_util::FutureExt as _;
use gpui_kit::{test::TestWindowExt as _, *};
use std::{path::Path, sync::Arc, time::Duration};

pub struct Stage {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
}

impl Stage {
    pub fn open<V: Render>(
        size: Size<Pixels>,
        appearance: theme::Appearance,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Self {
        Self::open_after(|_| {}, size, appearance, build)
    }

    pub fn open_after<V: Render>(
        before: impl FnOnce(&mut App),
        size: Size<Pixels>,
        appearance: theme::Appearance,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(Assets),
            platform::current_headless_renderer,
        );
        let opened = cx.update(|cx| {
            before(cx);
            crate::init(Prefs::default(), cx);
            demo::install(cx);
            theme::set(appearance, cx);
            cx.set_reduce_motion(true);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(Point::default(), size))),
                ..Default::default()
            };
            open_window(options, cx, build)
        });
        cx.run_until_parked();
        let window = opened
            .now_or_never()
            .expect("window opened")
            .expect("window opened")
            .0;
        let mut stage = Self { cx, window };
        stage.settle();
        stage
    }

    pub fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| f(window, cx))
            .expect("window is open");
        self.settle();
        result
    }

    pub fn read<R>(&mut self, f: impl FnOnce(&App) -> R) -> R {
        self.cx.update(|cx| f(cx))
    }

    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.frame();
        }
    }

    pub fn frame(&mut self) {
        self.cx.run_until_parked();
        let _ = self
            .cx
            .update_window(self.window, |_, window, cx| window.render_frame(cx));
    }

    pub fn run(&mut self, by: Duration) {
        self.cx
            .update_window(self.window, |_, window, _| {
                gpui_kit::base::test_support::begin_frame(window);
            })
            .expect("window is open");
        self.cx.advance_clock(by);
        self.cx.run_until_parked();
    }

    pub fn next_frame(&mut self, by: Duration) {
        let _ = self
            .cx
            .update_window(self.window, |_, window, cx| window.simulate_next_frame(cx));
        self.run(by);
    }

    pub fn advance(&mut self, by: Duration) {
        self.cx.advance_clock(by);
        self.settle();
    }

    pub fn save(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.cx.capture_screenshot(self.window)?.save(path)?;
        Ok(())
    }
}
