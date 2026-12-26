//! The code that lets a new device in, for a camera and for typing.

use crate::{
    fleet::{DaemonId, FleetExt as _},
    theme::ActiveHush as _,
    ui::{ForFingers as _, copy_button, fmt},
};
use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, Size, StyledExt as _, button::Button, h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_protocol::{Failure, Request, Response};
use qrcode::QrCode;
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

const SIDE: Pixels = px(168.);

enum State {
    Asking,
    Ready(Code),
    RunOut,
    Failed(SharedString),
}

struct Code {
    code: SharedString,
    url: SharedString,
    /// Rows of dark and light squares.
    picture: Option<Rc<Vec<Vec<bool>>>>,
    until: Instant,
}

pub struct Pairing {
    pub daemon: DaemonId,
    state: State,
    /// Asks for the code, then counts down.
    _work: Task<()>,
}

impl Pairing {
    pub fn new(daemon: DaemonId, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            daemon,
            state: State::Asking,
            _work: Task::ready(()),
        };
        this.ask(cx);
        this
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.state = State::Asking;
        let answer = cx.call(self.daemon, Request::CreatePairingCode);
        self._work = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            if this
                .update(cx, |this, cx| this.arrived(answer, cx))
                .is_err()
            {
                return;
            }
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let counting = this.update(cx, |this, cx| {
                    let now = cx.background_executor().now();
                    let left = matches!(&this.state, State::Ready(code) if code.until > now);
                    if !left && matches!(this.state, State::Ready(_)) {
                        this.state = State::RunOut;
                    }
                    cx.notify();
                    left
                });
                if !counting.unwrap_or(false) {
                    return;
                }
            }
        });
        cx.notify();
    }

    fn arrived(&mut self, answer: Result<Response, Failure>, cx: &mut Context<Self>) {
        self.state = match answer {
            Ok(Response::PairingCode {
                code,
                url,
                expires_in_secs,
            }) => State::Ready(Code {
                code: code.into(),
                picture: picture(&url).map(Rc::new),
                url: url.into(),
                until: cx.background_executor().now() + Duration::from_secs(expires_in_secs.into()),
            }),
            Ok(_) => return,
            Err(failure) => State::Failed(failure.message.into()),
        };
        cx.notify();
    }
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quiet = cx.theme().muted_foreground;
        let again = |label: &'static str, cx: &mut Context<Self>| {
            Button::new("new-code")
                .for_fingers(cx)
                .small()
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| this.ask(cx)))
        };
        let (picture, words) = match &self.state {
            State::Asking => (None, div().text_color(quiet).child("Asking for a code")),
            State::RunOut => (
                None,
                v_flex()
                    .gap_2()
                    .items_start()
                    .child("This code has run out.")
                    .child(again("New code", cx)),
            ),
            State::Failed(why) => (
                None,
                v_flex()
                    .gap_2()
                    .items_start()
                    .child(why.clone())
                    .child(again("Try again", cx)),
            ),
            State::Ready(code) => {
                let left = code
                    .until
                    .saturating_duration_since(cx.background_executor().now());
                let words = v_flex()
                    .gap_3()
                    .child(
                        "Scan this with hush on the new device, or choose Add a machine there and \
                         type the code.",
                    )
                    .child(
                        h_flex()
                            .id("pairing-code")
                            .test_support()
                            .gap_2()
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xl()
                                    .font_semibold()
                                    .child(code.code.clone()),
                            )
                            .child(
                                copy_button("copy-code", Size::Medium, cx)
                                    .value(code.code.clone())
                                    .tooltip("Copy the code"),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .text_color(quiet)
                            .child("Link with the code in it")
                            .child(
                                copy_button("copy-link", Size::Medium, cx)
                                    .value(code.url.clone())
                                    .tooltip("Copy the link"),
                            ),
                    )
                    .child(div().text_color(quiet).child(format!(
                        "Works once, for {} more. Whoever has it can run commands on this machine.",
                        fmt::duration(left)
                    )));
                (code.picture.clone(), words)
            }
        };
        h_flex()
            .p_4()
            .pr(px(48.))
            .gap_5()
            .items_start()
            .min_h(SIDE + px(32.))
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.hush().hairline)
            .bg(cx.theme().sidebar)
            .child(match picture {
                Some(picture) => qr(picture).into_any_element(),
                None => div()
                    .flex_none()
                    .size(SIDE)
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .into_any_element(),
            })
            .child(words.flex_1().min_w_0())
    }
}

/// Cameras want dark on light, whatever the theme.
fn qr(picture: Rc<Vec<Vec<bool>>>) -> impl IntoElement {
    let paint = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Four squares of margin all around are part of a code.
            let square = bounds.size.width / (picture.len() + 8) as f32;
            let place = |n: usize| square * (n + 4) as f32;
            for (y, row) in picture.iter().enumerate() {
                let mut x = 0;
                // One rectangle per run, or hairlines show between the squares.
                for run in row.chunk_by(|a, b| a == b) {
                    if run[0] {
                        let at = bounds.origin + point(place(x), place(y));
                        let size = size(square * run.len() as f32, square + px(0.25));
                        window.paint_quad(fill(Bounds::new(at, size), black()));
                    }
                    x += run.len();
                }
            }
        },
    );
    div()
        .id("pairing-qr")
        .test_support()
        .role(Role::Image)
        .aria_label("Pairing code as a picture for a camera")
        .flex_none()
        .size(SIDE)
        .rounded(px(8.))
        .bg(white())
        .child(paint.size_full())
}

fn picture(url: &str) -> Option<Vec<Vec<bool>>> {
    let code = QrCode::new(url).ok()?;
    let dark = |color: &qrcode::Color| *color == qrcode::Color::Dark;
    let squares: Vec<bool> = code.to_colors().iter().map(dark).collect();
    Some(squares.chunks(code.width()).map(<[bool]>::to_vec).collect())
}
