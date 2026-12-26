//! A shell for every watch: shut while all is quiet, open with a pearl when there is news.

use crate::theme::ActiveHush as _;
use gpui_kit::{component::ActiveTheme as _, prelude::*, *};
use hush_core::watch::{Outcome, Watch, WatchKind};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Shut,
    Open,
    Flagged,
    Asleep,
}

#[derive(Debug, Clone, Copy)]
pub struct Picture {
    look: Look,
    kind: WatchKind,
}

const FAN: &str = "M12 20.5C5.5 19 1.5 13 2.8 8.8C4 6.3 5.3 7.3 6.2 5.4C7.4 3 9 4.6 12 2.8C15 4.6 \
                   16.6 3 17.8 5.4C18.7 7.3 20 6.3 21.2 8.8C22.5 13 18.5 19 12 20.5Z";
const FAN_RIBS: &str = "M12 19V8M10.3 18L7 9.5M13.7 18L17 9.5";
const LID: &str = "M12 10C6 9.5 2.2 6.5 2.9 3C3.9 1 5.3 1.7 6.2 .3C7.7 -1.5 9.9 -.5 12 -1.7C14.1 \
                   -.5 16.3 -1.5 17.8 .3C18.7 1.7 20.1 1 21.1 3C21.8 6.5 18 9.5 12 10Z";
const LID_RIBS: &str = "M12 8V1M9.5 8L6.5 2.5M14.5 8L17.5 2.5";
const CUP: &str = "M2.3 13C6 16.3 18 16.3 21.7 13C21 19 16.5 22.5 12 22.5C7.5 22.5 3 19 2.3 13Z";

impl Picture {
    pub fn of(watch: &Watch) -> Self {
        let last = watch.history.first().map(|reading| reading.outcome);
        let look = match last {
            Some(Outcome::Blocked) if watch.paused => Look::Flagged,
            _ if watch.paused => Look::Asleep,
            Some(Outcome::Changed | Outcome::Report) => Look::Open,
            _ => Look::Shut,
        };
        Self {
            look,
            kind: watch.spec.kind,
        }
    }

    pub fn draw(self, width: Pixels) -> Shell {
        Shell {
            picture: self,
            width,
        }
    }

    fn svg(self, width: f32, height: f32, cx: &App) -> String {
        let hush = cx.hush();
        let (ink, pearl) = match cx.theme().is_dark() {
            true => (cx.theme().background, hush.paper),
            false => (cx.theme().foreground, hush.card),
        };
        let shell = match (self.look, self.kind) {
            (Look::Open, _) => hush.accents[4],
            (_, WatchKind::Change) => hush.accents[5],
            (_, WatchKind::Report) => hush.accents[2],
        };
        let [ink, shell, raise, quiet, bad, pearl] =
            [ink, shell, hush.raise, hush.idle, hush.failed, pearl].map(hex);
        let path = |d: &str, fill: &str, stroke: &str, more: &str| {
            format!(r#"<path d="{d}" fill="{fill}" stroke="{stroke}" {more}/>"#)
        };
        let fan = || path(FAN, &shell, &ink, "") + &path(FAN_RIBS, "none", &ink, "");
        let drawing = match self.look {
            Look::Shut => fan(),
            Look::Open => {
                path(LID, &shell, &ink, "")
                    + &path(LID_RIBS, "none", &ink, "")
                    + &format!(
                        r#"<circle cx="12" cy="12.5" r="3.6" fill="{pearl}" stroke="{ink}"/>"#
                    )
                    + &path(CUP, &shell, &ink, "")
            }
            Look::Flagged => {
                fan()
                    + &format!(r#"<circle cx="20" cy="3" r="5.5" fill="{bad}" stroke="{ink}"/>"#)
                    + &path("M20 .2V3.6M20 6V6.1", "none", &ink, r#"stroke-width="2""#)
            }
            Look::Asleep => {
                path(FAN, &raise, &quiet, r#"stroke-dasharray="2 1.8""#)
                    + &path(FAN_RIBS, "none", &quiet, "")
                    + &path("M17 -3H22L17 3H22", "none", &quiet, "")
            }
        };
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="-2 -5 28 30"><g stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round">{drawing}</g></svg>"#
        )
    }
}

fn hex(color: Hsla) -> String {
    format!("#{:06x}", u32::from(Rgba::from(color)) >> 8)
}

enum Drawing {}

impl Asset for Drawing {
    type Source = String;
    type Output = Option<Arc<RenderImage>>;

    fn load(svg: String, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move { renderer.render_single_frame(svg.as_bytes(), 1.0).ok() }
    }
}

#[derive(IntoElement)]
pub struct Shell {
    picture: Picture,
    width: Pixels,
}

impl RenderOnce for Shell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (width, height) = (self.width, self.width * (30. / 28.));
        let svg = self.picture.svg(width.into(), height.into(), cx);
        let drawn = window.use_asset::<Drawing>(&svg, cx).flatten();
        div()
            .flex_none()
            .w(width)
            .h(height)
            .children(drawn.map(|drawn| img(drawn).size_full()))
    }
}
