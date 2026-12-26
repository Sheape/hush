//! How an agent is told from the others wherever its share of a machine is drawn: a
//! colour and a pattern, so that it does not take colour vision.

use crate::{prefs, theme::ActiveHush as _};
use gpui_kit::{component::ActiveTheme as _, prelude::*, *};
use hush_core::ids::AgentId;

/// Neighbours in this list look as different as eight pastels can.
const COLORS: [usize; 8] = [0, 3, 2, 4, 1, 7, 5, 6];
const PATTERNS: [Pattern; 5] = [
    Pattern::Plain,
    Pattern::Slashes,
    Pattern::Bars,
    Pattern::Checks,
    Pattern::Pillars,
];
/// Colours and patterns take turns at different lengths, so this many differ.
const MARKS: u8 = (COLORS.len() * PATTERNS.len()) as u8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pattern {
    Plain,
    Slashes,
    Bars,
    Checks,
    Pillars,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub color: Hsla,
    pattern: Pattern,
    ink: Hsla,
}

/// Which agent has which mark. Remembered, so that an agent looks the same tomorrow.
#[derive(Default)]
struct Marks(Vec<(AgentId, u8)>);
impl Global for Marks {}

const KEY: &str = "agent_marks";

/// Give every agent a mark that no other has. Marks of agents not `present` are taken
/// back only when all are in use.
pub fn assign(present: &[AgentId], cx: &mut App) {
    if !cx.has_global::<Marks>() {
        let known = prefs::get(KEY, cx);
        cx.set_global(Marks(known));
    }
    let marks = &mut cx.global_mut::<Marks>().0;
    let mut changed = false;
    for agent in present {
        if marks.iter().any(|(known, _)| known == agent) {
            continue;
        }
        let unused = |marks: &[(AgentId, u8)]| {
            (0..MARKS).find(|mark| !marks.iter().any(|(_, used)| used == mark))
        };
        let mark = unused(marks).or_else(|| {
            let gone = marks
                .iter()
                .position(|(known, _)| !present.contains(known))?;
            Some(marks.remove(gone).1)
        });
        // More than forty at once: some have to look alike.
        let mark = mark.unwrap_or((marks.len() % usize::from(MARKS)) as u8);
        marks.push((*agent, mark));
        changed = true;
    }
    if changed {
        let marks = marks.clone();
        prefs::set(KEY, &marks, cx);
    }
}

impl Mark {
    /// Agents without a mark yet are grey.
    pub fn of(agent: AgentId, cx: &App) -> Self {
        let marks = cx.try_global::<Marks>();
        let mark = marks.and_then(|m| m.0.iter().find(|(known, _)| *known == agent));
        let ink = cx.theme().sidebar.opacity(0.42);
        match mark {
            Some((_, mark)) => {
                let mark = usize::from(*mark);
                Self {
                    color: cx.hush().accents[COLORS[mark % COLORS.len()]],
                    pattern: PATTERNS[mark % PATTERNS.len()],
                    ink,
                }
            }
            None => Self {
                color: cx.hush().idle,
                pattern: Pattern::Plain,
                ink,
            },
        }
    }

    pub fn paint(&self, area: Bounds<Pixels>, corners: Corners<Pixels>, window: &mut Window) {
        window.paint_quad(fill(area, self.color).corner_radii(corners));
        let scale = window.scale_factor(); // brushes count device pixels
        let brush = match self.pattern {
            Pattern::Plain => return,
            Pattern::Slashes => pattern_slash(self.ink, 1.5 * scale, 3. * scale),
            Pattern::Checks => checkerboard(self.ink, 3. * scale),
            Pattern::Bars => return self.stripes(area, window, false),
            Pattern::Pillars => return self.stripes(area, window, true),
        };
        window.paint_quad(fill(area, brush).corner_radii(corners));
    }

    fn stripes(&self, area: Bounds<Pixels>, window: &mut Window, upright: bool) {
        const EVERY: f32 = 5.;
        const THICK: f32 = 1.5;
        let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
        let along = if upright { width } else { height };
        // Bars count from the bottom: a level that rises does not move them.
        let mut at = EVERY / 2.;
        while at + THICK < along {
            let stripe = if upright {
                Bounds::new(
                    area.origin + point(px(at), px(0.)),
                    size(px(THICK), area.size.height),
                )
            } else {
                Bounds::new(
                    area.origin + point(px(0.), px(height - at - THICK)),
                    size(area.size.width, px(THICK)),
                )
            };
            window.paint_quad(fill(stripe, self.ink));
            at += EVERY;
        }
    }

    /// A small sample of it, as a legend beside the agent's name.
    pub fn swatch(self) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |area, _, window, _| self.paint(area, Corners::all(px(3.)), window),
        )
        .flex_none()
        .w(px(10.))
        .h(px(18.))
    }
}
