//! Where everything on the map stands. Only numbers, in pixels of the usual text size.

use hush_core::ids::MachineId;

/// A card is always this tall, so that a new line of activity moves nothing.
pub const CARD: f32 = 146.;
pub const YOU: (f32, f32) = (96., 78.);
/// The narrowest and the widest card.
const WIDTH: (f32, f32) = (188., 268.);
/// Below this, a list with lines beside it is easier to read.
const NARROW: f32 = 560.;
/// Between cards one below the other, and between columns.
const GAP: (f32, f32) = (16., 42.);
const FIRST: f32 = YOU.0 + 32.;
/// Around the cards of a zone, and above them for its name.
const INSET: f32 = 14.;
const CAPTION: f32 = 42.;
/// Room for the animal on the edge of a zone.
const ANIMAL: f32 = 28.;
const INDENT: f32 = 26.;

#[derive(Debug, Clone, Copy)]
pub struct Node {
    /// Who handed it the work. Always earlier in the list; `None` is the user.
    pub parent: Option<usize>,
    pub machine: MachineId,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn middle(&self) -> f32 {
        self.y + self.h / 2.
    }
}

#[derive(Debug, Default)]
pub struct Plan {
    pub you: Rect,
    /// One for each node.
    pub cards: Vec<Rect>,
    /// What runs on one machine for the agents of the first column.
    pub zones: Vec<(MachineId, Rect)>,
    pub width: f32,
    pub height: f32,
    /// One below the other.
    pub list: bool,
}

/// `nodes` as a tree from left to right, each followed by what is below it.
pub fn plan(nodes: &[Node], width: f32) -> Plan {
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    let mut depths: Vec<usize> = Vec::with_capacity(nodes.len());
    for (at, node) in nodes.iter().enumerate() {
        depths.push(node.parent.map_or(0, |parent| depths[parent] + 1));
        if let Some(parent) = node.parent {
            children[parent].push(at);
        }
    }
    if width < NARROW {
        return list(&depths, width);
    }
    let columns = depths.iter().max().map_or(1, |deepest| deepest + 1);
    let across = columns.min(3) as f32;
    let room = width - FIRST - GAP.1 * (across - 1.) - INSET - 4.;
    let mut tree = Tree {
        nodes,
        children,
        depths,
        card: (room / across).floor().clamp(WIDTH.0, WIDTH.1),
        y: ANIMAL,
        cards: vec![Rect::default(); nodes.len()],
        zones: Vec::new(),
    };
    let roots: Vec<usize> = (0..nodes.len())
        .filter(|at| nodes[*at].parent.is_none())
        .collect();
    for root in &roots {
        tree.place(*root);
    }
    let Tree {
        cards,
        mut zones,
        y,
        ..
    } = tree;
    let mut right = cards.iter().map(Rect::right).fold(YOU.0, f32::max);
    if !zones.is_empty() {
        right += INSET;
    }
    for (_, zone) in &mut zones {
        zone.w = right - zone.x;
    }
    let middle = match (roots.first(), roots.last()) {
        (Some(first), Some(last)) => (cards[*first].middle() + cards[*last].middle()) / 2.,
        _ => ANIMAL + YOU.1 / 2.,
    };
    Plan {
        you: Rect {
            x: 0.,
            y: middle - YOU.1 / 2.,
            w: YOU.0,
            h: YOU.1,
        },
        cards,
        zones,
        width: right,
        height: y.max(middle + YOU.1 / 2.),
        list: false,
    }
}

struct Tree<'a> {
    nodes: &'a [Node],
    children: Vec<Vec<usize>>,
    depths: Vec<usize>,
    card: f32,
    /// Where the next card can stand.
    y: f32,
    cards: Vec<Rect>,
    zones: Vec<(MachineId, Rect)>,
}

impl Tree<'_> {
    fn place(&mut self, at: usize) {
        let top = self.y;
        let children = std::mem::take(&mut self.children[at]);
        if self.depths[at] == 0 {
            self.place_by_machine(&children);
        } else {
            children.iter().for_each(|child| self.place(*child));
        }
        let placed = || children.iter().map(|child| self.cards[*child].middle());
        let (first, last) = (placed().reduce(f32::min), placed().reduce(f32::max));
        let y = match first.zip(last) {
            Some((first, last)) => ((first + last) / 2. - CARD / 2.).max(top),
            None => top,
        };
        self.cards[at] = Rect {
            x: self.x(self.depths[at]),
            y,
            w: self.card,
            h: CARD,
        };
        self.y = self.y.max(y + CARD + GAP.0);
    }

    fn place_by_machine(&mut self, children: &[usize]) {
        let mut machines: Vec<MachineId> = Vec::new();
        for child in children {
            let machine = self.nodes[*child].machine;
            if !machines.contains(&machine) {
                machines.push(machine);
            }
        }
        for machine in machines {
            let y = self.y;
            self.y += CAPTION;
            for child in children {
                if self.nodes[*child].machine == machine {
                    self.place(*child);
                }
            }
            let zone = Rect {
                x: self.x(1) - INSET,
                y,
                w: 0.,
                h: self.y - GAP.0 + INSET - y,
            };
            self.zones.push((machine, zone));
            self.y = zone.bottom() + ANIMAL + GAP.0;
        }
    }

    fn x(&self, depth: usize) -> f32 {
        FIRST + depth as f32 * (self.card + GAP.1)
    }
}

fn list(depths: &[usize], width: f32) -> Plan {
    let you = Rect {
        x: 0.,
        y: 8.,
        w: width,
        h: 56.,
    };
    let mut y = you.bottom() + GAP.0;
    let cards = depths.iter().map(|depth| {
        // Deeper than three is rare, and words need the room.
        let x = INDENT * (depth.min(&3) + 1) as f32;
        let card = Rect {
            x,
            y,
            w: (width - x).max(0.),
            h: CARD,
        };
        y = card.bottom() + GAP.0;
        card
    });
    Plan {
        you,
        cards: cards.collect(),
        zones: Vec::new(),
        width,
        height: y,
        list: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};
    use uuid::Uuid;

    /// Any family, in the order the map lists it: each agent before those it started.
    fn nodes() -> impl Strategy<Value = Vec<Node>> {
        vec((any::<prop::sample::Index>(), 0u128..3, 0u8..6), 0..40).prop_map(|parts| {
            let mut nodes: Vec<Node> = Vec::new();
            for (parent, machine, kind) in parts {
                let parent = (kind > 0 && !nodes.is_empty()).then(|| parent.index(nodes.len()));
                nodes.push(Node {
                    parent,
                    machine: Uuid::from_u128(machine + 1).into(),
                });
            }
            nodes
        })
    }

    fn overlap(a: &Rect, b: &Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    proptest! {
        #[test]
        fn nothing_lies_on_anything_else(nodes in nodes(), width in 280f32..2400.) {
            let plan = plan(&nodes, width);
            let mut all = plan.cards.clone();
            all.push(plan.you);
            for (at, card) in all.iter().enumerate() {
                prop_assert!(card.x >= 0. && card.y >= 0.);
                prop_assert!(card.right() <= plan.width && card.bottom() <= plan.height);
                for other in &all[..at] {
                    prop_assert!(!overlap(card, other), "{card:?} {other:?}");
                }
            }
            for (at, (_, zone)) in plan.zones.iter().enumerate() {
                for (_, other) in &plan.zones[..at] {
                    prop_assert!(!overlap(zone, other), "{zone:?} {other:?}");
                }
            }
        }

        #[test]
        fn work_goes_from_left_to_right_or_down(nodes in nodes(), width in 280f32..2400.) {
            let plan = plan(&nodes, width);
            for (node, card) in nodes.iter().zip(&plan.cards) {
                let from = node.parent.map_or(plan.you, |parent| plan.cards[parent]);
                if plan.list {
                    prop_assert!(card.y >= from.bottom() && card.x >= from.x);
                } else {
                    prop_assert!(card.x >= from.right());
                }
            }
        }

        #[test]
        fn a_zone_holds_what_runs_on_its_machine(nodes in nodes(), width in 560f32..2400.) {
            let plan = plan(&nodes, width);
            for (node, card) in nodes.iter().zip(&plan.cards) {
                let Some(parent) = node.parent else { continue };
                if nodes[parent].parent.is_none() {
                    let mut own = plan.zones.iter().filter(|(_, zone)| overlap(zone, card));
                    let (machine, zone) = own.next().expect("it is in a zone");
                    prop_assert_eq!(*machine, node.machine);
                    prop_assert!(own.next().is_none());
                    prop_assert!(zone.y <= card.y && card.bottom() <= zone.bottom());
                }
            }
        }
    }
}
