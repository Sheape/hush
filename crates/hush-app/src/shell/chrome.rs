//! What the window's controls are made of: glass, tabs, rows and small buttons.

use crate::{theme::ActiveHush as _, ui::ForFingers as _};
use gpui_kit::{
    assets::IconName,
    base::ObservedElement,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
    },
    prelude::*,
    *,
};

/// What the parts below return: add children, a tooltip and `on_click` as to any element.
pub type Control = ObservedElement<Stateful<Div>>;

/// GPUI cannot blur what is behind an element, so glass is a tint with light on its
/// edges, and what floats over text is nearly opaque.
pub trait Glass: Styled + Sized {
    /// A panel beside the page.
    fn glass_pane(self, cx: &App) -> Self {
        self.rounded(px(20.))
            .bg(shine(cx.theme().sidebar.opacity(0.69), cx))
            .shadow(edges(cx))
    }

    /// A control in the open, such as a capsule of tabs.
    fn glass_bar(self, cx: &App) -> Self {
        self.rounded_full()
            .bg(shine(cx.hush().card.opacity(0.73), cx))
            .shadow(edges(cx))
    }

    /// What lies over text: the composer, a drawer.
    fn glass_float(self, cx: &App) -> Self {
        let dark = if cx.theme().is_dark() { 0.4 } else { 0.14 };
        let shade = BoxShadow::new(px(0.), px(14.), black().opacity(dark)).blur_radius(px(22.));
        self.rounded(px(29.))
            .bg(shine(cx.hush().card.opacity(0.97), cx))
            .shadow([vec![shade], edges(cx)].concat())
    }
}

impl<E: Styled> Glass for E {}

fn shine(tint: Hsla, cx: &App) -> Background {
    let light = match cx.theme().is_dark() {
        true => 0.09,
        false => 0.5,
    };
    linear_gradient(
        161.,
        linear_color_stop(tint.blend(white().opacity(light)), 0.),
        linear_color_stop(tint, 0.45),
    )
}

fn rim(color: Hsla) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), color)
        .spread_radius(px(1.))
        .inset()
}

/// Lit from above and a little from the left.
fn edges(cx: &App) -> Vec<BoxShadow> {
    let light = cx.hush().gleam;
    let left = BoxShadow::new(px(1.), px(0.), light.opacity(light.a * 0.4)).inset();
    vec![rim(cx.hush().rim), left, gleam(cx)]
}

fn gleam(cx: &App) -> BoxShadow {
    BoxShadow::new(px(0.), px(1.), cx.hush().gleam).inset()
}

/// Two soft lights on the page, for the glass to stand in front of. They are shadows,
/// because a gradient here can only be straight.
pub fn backdrop(cx: &App) -> Div {
    let light = |color: Hsla, blur: f32| {
        let glow = BoxShadow::new(px(0.), px(0.), color).blur_radius(px(blur));
        div().absolute().rounded_full().shadow(vec![glow])
    };
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .child(
            light(cx.theme().primary.opacity(0.12), 115.)
                .w(relative(0.46))
                .h(relative(0.55))
                .left(relative(-0.23))
                .top(relative(-0.275)),
        )
        .child(
            light(cx.hush().second.opacity(0.10), 100.)
                .w(relative(0.56))
                .h(relative(0.41))
                .left(relative(0.55))
                .bottom(relative(-0.205)),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// For where one is in the app.
    Tint,
    /// For how one looks at a page.
    Solid,
}

/// One of several in a `glass_bar`. Without its words, a tooltip says them.
pub fn tab(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    words: bool,
    selected: bool,
    look: Look,
    cx: &App,
) -> Control {
    let label = label.into();
    let theme = cx.theme();
    pressable(id, label.clone(), cx)
        .aria_selected(selected)
        .h(px(34.))
        .pl(px(9.))
        .pr(px(if words { 13. } else { 9. }))
        .gap(px(7.))
        .rounded_full()
        .font_medium()
        .whitespace_nowrap()
        .map(|this| match (selected, look) {
            (true, Look::Solid) => this.bg(theme.primary).text_color(theme.primary_foreground),
            (true, Look::Tint) => tinted(this, cx),
            (false, _) => {
                let wash = cx.hush().wash;
                this.text_color(theme.muted_foreground)
                    .hover(move |this| this.bg(wash))
            }
        })
        .child(icon)
        .map(|this| match words {
            true => this.child(label),
            false => this.tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)),
        })
}

fn tinted<E: Styled>(this: E, cx: &App) -> E {
    let primary = cx.theme().primary;
    this.bg(primary.opacity(0.14))
        .text_color(primary)
        .shadow(vec![gleam(cx)])
}

/// A row of a list in a `glass_pane`.
pub fn row(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Control {
    let label = label.into();
    let wash = cx.hush().wash;
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_selected(selected)
        .w_full()
        .h_full()
        .px(px(10.))
        .gap(px(9.))
        .rounded(px(12.))
        .cursor_pointer()
        .map(|this| match selected {
            true => tinted(this, cx),
            false => this.hover(move |this| this.bg(wash)),
        })
        .child(icon)
        .child(
            div()
                .id("title")
                .test_support()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(label),
        )
}

/// Names a part of a panel. Children follow the name, or stand at the right with `ml_auto`.
pub fn section(label: impl Into<SharedString>) -> Div {
    h_flex()
        .w_full()
        .h(px(34.))
        .gap_1()
        .font_semibold()
        .child(div().min_w_0().truncate().child(label.into()))
}

/// How many wait, as a pill.
pub fn count(n: usize, color: Hsla, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .justify_center()
        .min_w(px(19.))
        .h(px(19.))
        .px(px(5.))
        .rounded_full()
        .bg(color)
        .text_color(cx.theme().primary_foreground)
        .text_xs()
        .font_semibold()
        .child(n.to_string())
}

/// Something quiet to press, with nothing around it until the pointer is there.
pub fn pressable(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Control {
    let ring = BoxShadow::new(px(0.), px(0.), cx.theme().ring)
        .spread_radius(px(2.))
        .inset();
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .focus_visible(move |this| this.shadow(vec![ring]))
        .flex_none()
        .cursor_pointer()
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    tooltip: &'static str,
    action: impl Action + Clone,
    cx: &App,
) -> Button {
    let shown = action.clone();
    Button::new(id)
        .ghost()
        .small()
        .size(px(32.))
        .for_fingers(cx)
        .icon(Icon::new(icon).size(px(17.)))
        .accessibility_label(tooltip)
        .tooltip_with_action(tooltip, &shown, Some("Shell"))
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(action.clone()), cx))
}
