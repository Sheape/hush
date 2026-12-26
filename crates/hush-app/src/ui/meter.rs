use gpui_kit::{
    base::motion::{Transition, transition},
    component::ActiveTheme as _,
    prelude::*,
    *,
};
use std::time::Duration;

/// A bar: the filled part is what is left, the hatched rest is used up. It eases to a
/// new value.
#[derive(IntoElement)]
pub struct Meter {
    id: ElementId,
    label: SharedString,
    filled: f32,
    tick: Option<f32>,
    color: Hsla,
    height: Pixels,
}

impl Meter {
    /// `filled` is 0 to 100. The label is for screen readers.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, filled: f32) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            filled: filled.clamp(0., 100.),
            tick: None,
            color: Hsla::default(),
            height: px(8.),
        }
    }
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = color;
        self
    }
    /// A mark to compare the fill with, 0 to 100, such as the time left.
    pub fn tick(mut self, at: Option<f32>) -> Self {
        self.tick = at.map(|at| at.clamp(0., 100.));
        self
    }
    /// 8 px unless told otherwise.
    pub fn height(mut self, height: impl Into<Pixels>) -> Self {
        self.height = height.into();
        self
    }
}

impl RenderOnce for Meter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let filled = transition(
            (self.id.clone(), "fill"),
            self.filled,
            Transition::new(Duration::from_millis(400)),
            window,
            cx,
        );
        let (color, muted, mark) = {
            let theme = cx.theme();
            let color = if self.color == Hsla::default() {
                theme.primary
            } else {
                self.color
            };
            (color, theme.muted, theme.foreground)
        };
        let scale = window.scale_factor(); // the hatching counts device pixels
        let tick = self.tick;
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label(self.label)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .aria_numeric_value(self.filled as f64)
            .relative()
            .w_full()
            .h(self.height)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let radius = bounds.size.height / 2.;
                        let hatch = pattern_slash(color.opacity(0.45), 1.5 * scale, 2.5 * scale);
                        window.paint_quad(fill(bounds, muted).corner_radii(radius));
                        window.paint_quad(fill(bounds, hatch).corner_radii(radius));
                        if filled > 0. {
                            // Never narrower than round, or the corners turn inside out.
                            let width = (bounds.size.width * (filled / 100.))
                                .max(bounds.size.height)
                                .min(bounds.size.width);
                            let left = Bounds::new(bounds.origin, size(width, bounds.size.height));
                            window.paint_quad(fill(left, muted).corner_radii(radius));
                            window.paint_quad(fill(left, color).corner_radii(radius));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(tick.map(|at| {
                div()
                    .absolute()
                    .top(px(-2.))
                    .bottom(px(-2.))
                    .left(relative(at / 100.))
                    .ml(px(-1.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(mark)
            }))
    }
}
