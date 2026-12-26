//! Labels that keep themselves current. Each is its own small view, so only it and
//! the views around it render when its text changes.

use crate::ui::fmt;
use gpui_kit::{prelude::*, *};
use hush_core::time::Timestamp;
#[cfg(all(test, feature = "shots"))]
use std::prelude::v1::test;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

struct Clock {
    wall: Timestamp,
    start: Instant,
    minutes: RefCell<Option<WeakEntity<Pulse>>>,
    seconds: RefCell<Option<WeakEntity<Pulse>>>,
}

impl Global for Clock {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Clock {
        wall: Timestamp::now(),
        start: cx.background_executor().now(),
        minutes: RefCell::default(),
        seconds: RefCell::default(),
    });
}

pub(crate) fn now(cx: &App) -> Timestamp {
    let clock = cx.global::<Clock>();
    clock
        .wall
        .plus(cx.background_executor().now() - clock.start)
}

struct Pulse {
    _task: Task<()>,
}

pub(crate) struct Tick {
    _pulse: Entity<Pulse>,
    _subscription: Subscription,
}

#[derive(Clone, Copy)]
enum Every {
    Second,
    Minute,
}

impl Every {
    fn shared(self, cx: &App) -> &RefCell<Option<WeakEntity<Pulse>>> {
        let clock = cx.global::<Clock>();
        match self {
            Self::Second => &clock.seconds,
            Self::Minute => &clock.minutes,
        }
    }

    fn pulse(self, cx: &mut App) -> Entity<Pulse> {
        if let Some(pulse) = self
            .shared(cx)
            .borrow()
            .as_ref()
            .and_then(WeakEntity::upgrade)
        {
            return pulse;
        }
        let start = cx.global::<Clock>().start;
        let seconds = match self {
            Self::Second => 1,
            Self::Minute => 60,
        };
        let pulse = cx.new(|cx| Pulse {
            _task: cx.spawn(async move |this, cx| {
                loop {
                    let executor = cx.background_executor();
                    let elapsed = executor.now() - start;
                    let next = Duration::from_secs((elapsed.as_secs() / seconds + 1) * seconds);
                    executor.timer(next - elapsed).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
        });
        *self.shared(cx).borrow_mut() = Some(pulse.downgrade());
        pulse
    }

    fn observe<T: 'static>(self, cx: &mut Context<T>, changed: fn(&T, &App) -> bool) -> Tick {
        let pulse = self.pulse(cx);
        Tick {
            _subscription: cx.observe(&pulse, move |this, _, cx| {
                if changed(this, cx) {
                    cx.notify();
                }
            }),
            _pulse: pulse,
        }
    }
}

pub(crate) fn every_minute<T: 'static>(cx: &mut Context<T>) -> Tick {
    Every::Minute.observe(cx, |_, _| true)
}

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
        Ticking::label(self.id, self.at, Every::Minute, window, cx)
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
        Ticking::label(self.id, self.since, Every::Second, window, cx)
    }
}

struct Ticking {
    from: Timestamp,
    words: fn(Duration) -> String,
    shown: String,
    _tick: Tick,
}

impl Ticking {
    fn text(&self, cx: &App) -> String {
        (self.words)(now(cx).since(self.from))
    }

    fn new(from: Timestamp, every: Every, cx: &mut Context<Self>) -> Self {
        Self {
            from,
            words: match every {
                Every::Second => fmt::duration,
                Every::Minute => fmt::ago,
            },
            shown: String::new(),
            _tick: every.observe(cx, |label, cx| label.text(cx) != label.shown),
        }
    }

    fn label(
        id: ElementId,
        from: Timestamp,
        every: Every,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let label = window.use_keyed_state(id, cx, |_, cx| Self::new(from, every, cx));
        label.update(cx, |label, _| label.from = from);
        label
    }
}

impl Render for Ticking {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shown = self.text(cx);
        div().flex_none().child(self.shown.clone())
    }
}

#[cfg(all(test, feature = "shots"))]
#[gpui_kit::test]
fn labels_follow_the_executor_clock(cx: &mut TestAppContext) {
    cx.update(init);
    let from = cx.update(|cx| now(cx));
    let elapsed = cx.add_window(|_, cx| Ticking::new(from, Every::Second, cx));
    let ago = cx.add_window(|_, cx| Ticking::new(from, Every::Minute, cx));
    let check = |millis, duration, age, cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_millis(millis));
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(elapsed.read(cx).unwrap().shown, duration);
            assert_eq!(ago.read(cx).unwrap().shown, age);
        });
    };
    check(999, "0s", "now", cx);
    check(1, "1s", "now", cx);
    check(58_999, "59s", "now", cx);
    check(1, "1m 00s", "1m", cx);
    check(60_000, "2m 00s", "2m", cx);
}
