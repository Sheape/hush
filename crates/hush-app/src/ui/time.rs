//! Labels that keep themselves current. Each is its own small view, so only it and
//! the views around it render when its text changes.

use crate::ui::fmt;
use gpui_kit::{prelude::*, *};
use hush_core::time::Timestamp;
use std::time::Duration;

/// How long ago something was, `5m`. All of them are looked at together, once a minute.
#[derive(IntoElement)]
pub struct Ago {
    id: ElementId,
    at: Timestamp,
}

impl Ago {
    pub fn new(id: impl Into<ElementId>, at: Timestamp) -> Self {
        Self { id: id.into(), at }
    }
}

impl RenderOnce for Ago {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        Ticking::label(
            self.id,
            self.at,
            Duration::from_secs(60),
            fmt::ago,
            window,
            cx,
        )
    }
}

/// How long something has been running, `2m 05s`, counting seconds. Show it only
/// for what is running now; for the rest use [`fmt::duration`].
#[derive(IntoElement)]
pub struct Elapsed {
    id: ElementId,
    since: Timestamp,
}

impl Elapsed {
    pub fn new(id: impl Into<ElementId>, since: Timestamp) -> Self {
        Self {
            id: id.into(),
            since,
        }
    }
}

impl RenderOnce for Elapsed {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let every = Duration::from_secs(1);
        Ticking::label(self.id, self.since, every, fmt::duration, window, cx)
    }
}

struct Ticking {
    from: Timestamp,
    words: fn(Duration) -> String,
    shown: String,
    _tick: Task<()>,
}

impl Ticking {
    fn text(&self) -> String {
        (self.words)(Timestamp::now().since(self.from))
    }

    fn label(
        id: ElementId,
        from: Timestamp,
        every: Duration,
        words: fn(Duration) -> String,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let label = window.use_keyed_state(id, cx, |_, cx| Self {
            from,
            words,
            shown: String::new(),
            _tick: cx.spawn(async move |this, cx| {
                loop {
                    // Aligned to the clock, so that many labels share one frame.
                    let every = every.as_millis() as i64;
                    let wait = every - Timestamp::now().0.rem_euclid(every);
                    let wait = Duration::from_millis(wait as u64);
                    cx.background_executor().timer(wait).await;
                    // A label renders the views around it too, so `3d` must not every minute.
                    let step = |label: &mut Self, cx: &mut Context<Self>| {
                        if label.text() != label.shown {
                            cx.notify();
                        }
                    };
                    if this.update(cx, step).is_err() {
                        break;
                    }
                }
            }),
        });
        label.update(cx, |label, _| label.from = from);
        label
    }
}

impl Render for Ticking {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.shown = self.text();
        div().flex_none().child(self.shown.clone())
    }
}
