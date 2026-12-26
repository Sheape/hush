use hush_core::{harness::HarnessKind, ids::MachineId};
use hush_protocol::sync::{MachinePlan, Subject};
use std::collections::BTreeMap;

pub const SUBJECTS: [Subject; 5] = [
    Subject::Harness,
    Subject::Skill,
    Subject::McpServer,
    Subject::Tool,
    Subject::Instructions,
];

pub type Installed = BTreeMap<MachineId, BTreeMap<HarnessKind, String>>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Matrix {
    pub machines: Vec<MachineId>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub subject: Subject,
    pub harness: Option<HarnessKind>,
    pub name: String,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Unknown,
    Absent,
    Agrees,
    Differs(Vec<usize>),
}

impl Row {
    pub fn differs(&self) -> bool {
        self.cells.iter().any(|c| matches!(c, Cell::Differs(_)))
    }
}

type Key = (usize, Option<HarnessKind>, String);

fn key(subject: Subject, harness: Option<HarnessKind>, name: &str) -> Key {
    let place = SUBJECTS.iter().position(|s| *s == subject);
    let harness = harness.filter(|_| subject == Subject::Harness);
    let name = harness.map_or(name.to_owned(), |kind| kind.label().into());
    (place.expect("all are listed"), harness, name)
}

impl Matrix {
    pub fn new<'a>(
        plans: impl Iterator<Item = &'a MachinePlan> + Clone,
        installed: &Installed,
    ) -> Self {
        let mut rows: BTreeMap<Key, Vec<Cell>> = BTreeMap::new();
        let blank = |part: &MachinePlan| match part.error {
            Some(_) => Cell::Unknown,
            None => Cell::Absent,
        };
        let blank: Vec<Cell> = plans.clone().map(blank).collect();
        for (column, part) in plans.clone().enumerate() {
            for kind in installed
                .get(&part.machine)
                .into_iter()
                .flat_map(|i| i.keys())
            {
                let row = key(Subject::Harness, Some(*kind), "");
                rows.entry(row).or_insert_with(|| blank.clone());
            }
            for item in &part.settled {
                let row = key(item.subject, item.harness, &item.name);
                rows.entry(row).or_insert_with(|| blank.clone())[column] = Cell::Agrees;
            }
            for (at, change) in part.changes.iter().enumerate() {
                let row = key(change.subject, change.harness, &change.name);
                let cell = &mut rows.entry(row).or_insert_with(|| blank.clone())[column];
                match cell {
                    Cell::Differs(changes) => changes.push(at),
                    _ => *cell = Cell::Differs(vec![at]),
                }
            }
        }
        Self {
            machines: plans.map(|part| part.machine).collect(),
            rows: rows
                .into_iter()
                .map(|((place, harness, name), cells)| Row {
                    subject: SUBJECTS[place],
                    harness,
                    name,
                    cells,
                })
                .collect(),
        }
    }
}
