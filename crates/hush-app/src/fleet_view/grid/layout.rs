//! Where each core of a machine is drawn, and which cores a gesture means. No drawing
//! and no state, so that any machine at any width can be checked by a test.

use gpui_kit::{Bounds, Pixels, Point, Size, point, px, size};
use hush_core::fleet::{Core, CoreClass};
use std::collections::BTreeMap;

/// Space for the name of a group above its cells.
const LABEL: f32 = 18.;
const BETWEEN_GROUPS: f32 = 20.;
const BETWEEN_LINES: f32 = 10.;
/// Hyperthreads of one core all but touch.
const BETWEEN_THREADS: f32 = 1.;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Layout {
    /// In reading order: performance cores first, the threads of one core together.
    pub cells: Vec<Cell>,
    pub groups: Vec<Group>,
    pub size: Size<Pixels>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// Position in `MachineInfo::cores`.
    pub core: usize,
    pub bounds: Bounds<Pixels>,
    /// Another thread of the same core sits at its left, at its right.
    pub joined: (bool, bool),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub class: CoreClass,
    pub count: usize,
    pub at: Point<Pixels>,
}

/// Fewer cores are drawn larger. This does not depend on the width, so that cells keep
/// their size while the window is resized.
fn cell_size(cores: usize) -> (f32, f32, f32) {
    match cores {
        0..=40 => (32., 40., 4.),
        41..=96 => (24., 30., 3.),
        _ => (18., 22., 3.),
    }
}

/// Classes from fast to slow, each core in one piece, rows no wider than `width`.
pub fn layout(cores: &[Core], width: Pixels) -> Layout {
    let mut threads: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
    for (at, core) in cores.iter().enumerate() {
        threads.entry(core.physical).or_default().push(at);
    }
    let mut classes: BTreeMap<u8, Vec<Vec<usize>>> = BTreeMap::new();
    for mut core in threads.into_values() {
        core.sort_by_key(|at| cores[*at].index);
        let rank = rank(cores[core[0]].class);
        classes.entry(rank).or_default().push(core);
    }

    let width = f32::from(width);
    let (mut cell, height, gap) = cell_size(cores.len());
    // In a sliver of a window, narrower cells rather than cells out of sight.
    let most = classes.values().flatten().map(Vec::len).max().unwrap_or(1) as f32;
    cell = cell
        .min((width - (most - 1.) * BETWEEN_THREADS) / most)
        .max(1.);
    let core_width = |threads: usize| {
        let threads = threads as f32;
        threads * cell + (threads - 1.) * BETWEEN_THREADS
    };

    let mut out = Layout::default();
    let (mut x, mut top, mut bottom, mut right) = (0_f32, 0_f32, 0_f32, 0_f32);
    let mut one_row = true;
    for members in classes.into_values() {
        let wanted = members
            .iter()
            .map(|m| core_width(m.len()) + gap)
            .sum::<f32>()
            - gap;
        // Beside a group of several rows there is room only next to its last one.
        if x > 0. && one_row && x + BETWEEN_GROUPS + wanted <= width {
            x += BETWEEN_GROUPS;
        } else if x > 0. {
            x = 0.;
            top = bottom + BETWEEN_LINES;
        }
        out.groups.push(Group {
            class: cores[members[0][0]].class,
            count: members.iter().map(Vec::len).sum(),
            at: point(px(x), px(top)),
        });
        let mut y = top + LABEL;
        let mut start_of_row = true;
        for member in &members {
            if !start_of_row && x + gap + core_width(member.len()) > width {
                x = 0.;
                y += height + gap;
            } else if !start_of_row {
                x += gap;
            }
            start_of_row = false;
            for (i, core) in member.iter().enumerate() {
                if i > 0 {
                    x += BETWEEN_THREADS;
                }
                out.cells.push(Cell {
                    core: *core,
                    bounds: Bounds::new(point(px(x), px(y)), size(px(cell), px(height))),
                    joined: (i > 0, i + 1 < member.len()),
                });
                x += cell;
            }
            right = right.max(x);
        }
        one_row = y == top + LABEL;
        bottom = bottom.max(y + height);
    }
    out.size = size(px(right), px(bottom));
    out
}

fn rank(class: CoreClass) -> u8 {
    match class {
        CoreClass::Performance => 0,
        CoreClass::Efficiency => 1,
        CoreClass::LowPower => 2,
        CoreClass::Uniform => 3,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

impl Layout {
    /// The cell under a point, or beside it across no more than a gap.
    pub fn hit(&self, at: Point<Pixels>) -> Option<usize> {
        let place = self.nearest(at)?;
        let near = self.cells[place].bounds.dilate(px(2.));
        near.contains(&at).then_some(place)
    }

    /// The closest cell, for a drag that has left the grid.
    pub fn nearest(&self, at: Point<Pixels>) -> Option<usize> {
        let away = |cell: &Cell| {
            let (from, to) = (cell.bounds.origin, cell.bounds.bottom_right());
            let x = f32::from((from.x - at.x).max(at.x - to.x).max(px(0.)));
            let y = f32::from((from.y - at.y).max(at.y - to.y).max(px(0.)));
            x * x + y * y
        };
        let cells = self.cells.iter().enumerate();
        cells
            .min_by(|(_, a), (_, b)| away(a).total_cmp(&away(b)))
            .map(|(place, _)| place)
    }

    /// Where an arrow key leads from a cell. At an edge it stays.
    pub fn step(&self, from: usize, step: Step) -> usize {
        let Some(cell) = self.cells.get(from) else {
            return 0;
        };
        let y = cell.bounds.origin.y;
        let rows = self.cells.iter().map(|c| c.bounds.origin.y);
        let row = match step {
            Step::Left => return from.saturating_sub(1),
            Step::Right => return (from + 1).min(self.cells.len() - 1),
            Step::Up => rows.filter(|r| *r < y).max(),
            Step::Down => rows.filter(|r| *r > y).min(),
        };
        let Some(row) = row else { return from };
        let x = cell.bounds.center().x;
        let on_row = self.cells.iter().enumerate();
        on_row
            .filter(|(_, c)| c.bounds.origin.y == row)
            .min_by_key(|(_, c)| (c.bounds.center().x - x).abs())
            .map_or(from, |(place, _)| place)
    }

    /// The places meant by dragging from one cell to another: all between them in
    /// reading order, with every core whole, but without those somebody holds.
    pub fn select(&self, from: usize, to: usize, free: impl Fn(usize) -> bool) -> Vec<usize> {
        if self.cells.is_empty() {
            return Vec::new();
        }
        let last = self.cells.len() - 1;
        let (mut first, mut end) = (from.min(to).min(last), from.max(to).min(last));
        while self.cells[first].joined.0 {
            first -= 1;
        }
        while self.cells[end].joined.1 {
            end += 1;
        }
        (first..=end)
            .filter(|place| free(self.cells[*place].core))
            .collect()
    }
}
