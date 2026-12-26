//! The grid as one element: hundreds of cells cost layout as much as one box.

use super::{CoreGrid, Holder, layout::Layout, load};
use crate::fleet_view::charts;
use crate::theme::ActiveHush as _;
use gpui_kit::{component::ActiveTheme as _, *};
use hush_core::{fleet::CoreClass, ids::LeaseId};
use load::Whose;
use std::{rc::Rc, sync::Arc};

pub(super) struct GridElement {
    pub grid: Entity<CoreGrid>,
    pub faces: Vec<(LeaseId, Option<Arc<RenderImage>>)>,
    /// How far the levels are on their way to the newest reading, 0 to 1.
    pub progress: f32,
}

impl Element for GridElement {
    type RequestLayoutState = ();
    type PrepaintState = (Rc<Layout>, Hitbox);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let grid = self.grid.clone();
        let style = Style {
            size: size(relative(1.).into(), Length::Auto),
            ..Style::default()
        };
        let id = window.request_measured_layout(style, move |known, space, _, cx| {
            let width = known.width.unwrap_or(match space.width {
                AvailableSpace::Definite(width) => width,
                _ => px(640.),
            });
            let layout = grid.update(cx, |grid, _| grid.layout_for(width));
            size(width, layout.size.height)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let width = bounds.size.width;
        let layout = self.grid.update(cx, |grid, _| grid.layout_for(width));
        // Only as wide as the cells: a click beside them means nothing.
        let cells = Bounds::new(bounds.origin, layout.size);
        (layout, window.insert_hitbox(cells, HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        (layout, hitbox): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_labels(layout, bounds.origin, window, cx);
        self.paint_cells(layout, bounds.origin, window, cx);
        self.listen(bounds.origin, hitbox, window);
    }
}

impl GridElement {
    fn paint_labels(
        &self,
        layout: &Layout,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let style = window.text_style();
        let color = cx.hush().faint;
        for group in &layout.groups {
            let name = match group.class {
                CoreClass::Performance => "performance",
                CoreClass::Efficiency => "efficiency",
                CoreClass::LowPower => "low power",
                CoreClass::Uniform if group.count == 1 => "core",
                CoreClass::Uniform => "cores",
            };
            let text = SharedString::from(format!("{} {name}", group.count));
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(text, px(11.), &[run], None);
            let _ = line.paint(
                origin + group.at,
                px(14.),
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }

    fn paint_cells(
        &self,
        layout: &Layout,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let grid = self.grid.read(cx);
        let (theme, hush) = (cx.theme(), cx.hush());
        let measured = grid.is_measured();
        let empty = charts::empty(cx).opacity(if measured { 1. } else { 0.5 });
        let selected = grid.selected();
        let focused = grid.focus.is_focused(window) && window.last_input_was_keyboard();
        for (place, cell) in layout.cells.iter().enumerate() {
            let area = Bounds::new(origin + cell.bounds.origin, cell.bounds.size);
            let radius = px(5.).min(area.size.width / 4.);
            let outer = |joined: bool| if joined { px(1.) } else { radius };
            let corners = Corners {
                top_left: outer(cell.joined.0),
                bottom_left: outer(cell.joined.0),
                top_right: outer(cell.joined.1),
                bottom_right: outer(cell.joined.1),
            };
            window.paint_quad(fill(area, empty).corner_radii(corners));

            // From the bottom up, one part on the other.
            let (now, before) = (grid.now.get(cell.core), grid.before.get(cell.core));
            let level = |whose| {
                let (from, to) = (load::part(before, whose), load::part(now, whose));
                from + (to - from) * self.progress
            };
            let gone = before.into_iter().flatten();
            let gone = gone.filter(|(whose, _)| {
                self.progress < 1. && !now.is_some_and(|n| n.iter().any(|(w, _)| w == whose))
            });
            let owners = now.into_iter().flatten().chain(gone);
            let mut filled = 0.;
            for (whose, _) in owners {
                let share = level(*whose).min(100. - filled);
                let height = area.size.height * (share / 100.);
                if height < px(0.5) {
                    continue;
                }
                let below = area.size.height * (filled / 100.);
                filled += share;
                let mut part = Bounds::new(
                    point(area.left(), area.bottom() - below - height),
                    size(area.size.width, height),
                );
                if below == px(0.) && height < radius {
                    // Lower than the rounding: as wide as the cell is at that height.
                    let (r, up) = (f32::from(radius), f32::from(radius - height));
                    let inset = px(r - (r * r - up * up).sqrt());
                    if !cell.joined.0 {
                        part.origin.x += inset;
                        part.size.width -= inset;
                    }
                    if !cell.joined.1 {
                        part.size.width -= inset;
                    }
                }
                // Round only where it touches the rounded ends of the cell.
                let corners = Corners {
                    bottom_left: if below > px(0.) {
                        px(0.)
                    } else {
                        corners.bottom_left
                    },
                    bottom_right: if below > px(0.) {
                        px(0.)
                    } else {
                        corners.bottom_right
                    },
                    top_left: (corners.top_left - (part.top() - area.top())).max(px(0.)),
                    top_right: (corners.top_right - (part.top() - area.top())).max(px(0.)),
                };
                match whose {
                    Whose::Agent(agent) => {
                        super::Mark::of(*agent, cx).paint(part, corners, window);
                    }
                    Whose::Others => {
                        window.paint_quad(fill(part, hush.load[0]).corner_radii(corners));
                    }
                    Whose::Unknown => {
                        window.paint_quad(fill(part, hush.load[1]).corner_radii(corners));
                    }
                }
            }

            if let Some(holder) = grid.holders.get(cell.core).and_then(Option::as_ref) {
                self.paint_holder(holder, area, corners, window, cx);
            }
            let outline = if selected.contains(&place) {
                window.paint_quad(fill(area, theme.primary.opacity(0.3)).corner_radii(corners));
                Some(theme.primary)
            } else if focused && place == grid.cursor {
                Some(theme.ring)
            } else if grid.hovered == Some(place) && !grid.dragging {
                Some(theme.foreground)
            } else {
                None
            };
            if let Some(color) = outline {
                // Around the cell, so that it does not cover the claim's own border.
                let around = area.dilate(px(1.5));
                window.paint_quad(quad(
                    around,
                    radius + px(1.5),
                    transparent_black(),
                    px(1.5),
                    color,
                    BorderStyle::Solid,
                ));
            }
        }
    }

    /// The border and face of the agent that claimed a core.
    fn paint_holder(
        &self,
        holder: &Holder,
        area: Bounds<Pixels>,
        corners: Corners<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        window.paint_quad(quad(
            area,
            corners,
            transparent_black(),
            px(1.5),
            holder.mark.color,
            BorderStyle::Solid,
        ));
        let side = (area.size.width - px(8.)).min(px(20.));
        let face = self.faces.iter().find(|(lease, _)| *lease == holder.lease);
        let Some((_, Some(face))) = face else { return };
        let at = point(
            area.left() + (area.size.width - side) / 2.,
            area.top() + (area.size.height - side) * 0.4,
        );
        let spot = Bounds::new(at, size(side, side));
        // Cut out of the level behind it.
        let rim = spot.dilate(px(1.5));
        window.paint_quad(fill(rim, cx.theme().sidebar).corner_radii(rim.size.width / 2.));
        let _ = window.paint_image(spot, spot, Corners::all(side / 2.), face.clone(), 0, false);
    }

    fn listen(&self, origin: Point<Pixels>, hitbox: &Hitbox, window: &mut Window) {
        window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        let (grid, over) = (self.grid.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let at = event.position - origin;
            let inside = over.is_hovered(window);
            grid.update(cx, |grid, cx| {
                if grid.dragging {
                    match grid.layout.nearest(at) {
                        // The button was let go outside the window.
                        _ if event.pressed_button.is_none() => grid.shut(cx),
                        Some(place) => grid.drag(place, cx),
                        None => {}
                    }
                } else {
                    let place = grid.layout.hit(at).filter(|_| inside);
                    grid.hover(place, cx);
                }
            });
        });
        let (grid, over) = (self.grid.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            let left = event.button == MouseButton::Left;
            if phase != DispatchPhase::Bubble || !left || !over.is_hovered(window) {
                return;
            }
            grid.update(cx, |grid, cx| {
                if let Some(place) = grid.layout.hit(event.position - origin) {
                    grid.press(place, window, cx);
                    // Pressing on something focuses it, and the grid did that itself.
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        });
        let grid = self.grid.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                grid.update(cx, |grid, cx| {
                    if grid.dragging {
                        grid.release(window, cx);
                    }
                });
            }
        });
    }
}
