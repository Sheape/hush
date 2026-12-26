//! What all daemons spent, counted once, and the sums the page shows. Bars, table and
//! totals are made from the same entries, so they always agree.

use super::days;
use hush_core::{
    harness::HarnessKind,
    ids::{MachineId, ProjectId, ThreadId},
    usage::{Tokens, UsageTotal},
};
use hush_protocol::usage::{Group as By, Query, Row};
use jiff::{civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

/// Series a chart can tell apart; what is smaller is drawn as one.
pub const SERIES: usize = 7;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    #[default]
    Provider,
    Model,
    Project,
    Thread,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Provider, Self::Model, Self::Project, Self::Thread];

    pub fn label(self) -> &'static str {
        match self {
            Self::Provider => "Provider",
            Self::Model => "Model",
            Self::Project => "Project",
            Self::Thread => "Thread",
        }
    }
}

/// What a line of the table stands for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    Provider(HarnessKind),
    Model(HarnessKind, Option<Arc<str>>),
    /// `None` is all the deleted ones.
    Project(Option<ProjectId>),
    Thread(Option<ThreadId>),
}

/// What the bars and the order go by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Cost,
    Tokens,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Filter {
    pub machine: Option<MachineId>,
    pub harness: Option<HarnessKind>,
}

/// Usage by who pays for it. The three are never added up as money.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Sums {
    /// Billed per token.
    pub paid: UsageTotal,
    /// Covered by a plan: the dollars are what it would have cost.
    pub covered: UsageTotal,
    /// The harness did not say which.
    pub unclear: UsageTotal,
}

impl Sums {
    /// `on_plan` as in [`Row::on_plan`].
    pub fn of(on_plan: Option<bool>, total: UsageTotal) -> Self {
        let mut sums = Self::default();
        match on_plan {
            Some(true) => sums.covered = total,
            Some(false) => sums.paid = total,
            None => sums.unclear = total,
        }
        sums
    }

    pub fn merge(&mut self, other: &Self) {
        self.paid.merge(&other.paid);
        self.covered.merge(&other.covered);
        self.unclear.merge(&other.unclear);
    }

    pub fn tokens(&self) -> Tokens {
        [self.paid, self.covered, self.unclear]
            .iter()
            .map(|total| total.tokens)
            .sum()
    }

    /// For comparing sizes only: the value at API prices, whoever pays.
    pub fn size(&self, measure: Measure) -> u64 {
        match measure {
            Measure::Cost => self.paid.micro_usd + self.covered.micro_usd + self.unclear.micro_usd,
            Measure::Tokens => self.tokens().total(),
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    /// Index into the days.
    day: usize,
    harness: HarnessKind,
    model: Option<Arc<str>>,
    project: Option<ProjectId>,
    thread: Option<ThreadId>,
    machine: Option<MachineId>,
    sums: Sums,
}

#[derive(Debug, Default)]
pub struct Ledger {
    /// Every day of the period, spent on or not.
    pub days: Vec<Date>,
    entries: Vec<Entry>,
}

/// What to ask every daemon to fill a [`Ledger`] for `days`.
pub fn queries(days: &[Date], zone: &TimeZone) -> Vec<Query> {
    let query = |stretch: days::Stretch| Query {
        from: stretch.from,
        to: stretch.to,
        by: vec![
            By::Day,
            By::Harness,
            By::Model,
            By::Project,
            By::Machine,
            By::Thread,
            By::OnPlan,
        ],
        utc_offset_secs: stretch.utc_offset_secs,
        project: None,
        thread: None,
    };
    days::stretches(days, zone).into_iter().map(query).collect()
}

impl Ledger {
    /// One set of rows per daemon, for the [`queries`] of `days`. A thread lives in one
    /// daemon, so when two report it they are the same one reached twice, and the first
    /// counts.
    pub fn new(days: Vec<Date>, daemons: impl IntoIterator<Item = Vec<Row>>) -> Self {
        let mut homes: HashMap<Option<ThreadId>, usize> = HashMap::new();
        let mut models: HashMap<String, Arc<str>> = HashMap::new();
        let index: HashMap<Date, usize> = days.iter().copied().zip(0..).collect();
        let mut entries = Vec::new();
        for (daemon, rows) in daemons.into_iter().enumerate() {
            for row in rows {
                if row.thread.is_some() && *homes.entry(row.thread).or_insert(daemon) != daemon {
                    continue;
                }
                let day = row.day.and_then(|day| day.parse().ok());
                let day = day.and_then(|day: Date| index.get(&day).copied());
                let (Some(day), Some(harness)) = (day, row.harness) else {
                    continue; // not something that was asked for
                };
                entries.push(Entry {
                    day,
                    harness,
                    model: row.model.map(|name| {
                        let shared = models.entry(name);
                        shared.or_insert_with_key(|n| n.as_str().into()).clone()
                    }),
                    project: row.project,
                    thread: row.thread,
                    machine: row.machine,
                    sums: Sums::of(row.on_plan, row.total),
                });
            }
        }
        Self { days, entries }
    }

    /// Put what was deleted together, as nothing is left to tell it apart.
    pub fn forget(
        &mut self,
        project_exists: impl Fn(ProjectId) -> bool,
        thread_exists: impl Fn(ThreadId) -> bool,
    ) {
        for entry in &mut self.entries {
            entry.project = entry.project.filter(|id| project_exists(*id));
            entry.thread = entry.thread.filter(|id| thread_exists(*id));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn harnesses(&self) -> impl Iterator<Item = HarnessKind> {
        self.entries.iter().map(|entry| entry.harness)
    }

    /// Everything, or one day, largest first.
    pub fn table(
        &self,
        group: Group,
        measure: Measure,
        filter: Filter,
        day: Option<usize>,
    ) -> Table {
        let mut lines: BTreeMap<Key, Sums> = BTreeMap::new();
        let mut total = Sums::default();
        for entry in self.entries(filter) {
            if day.is_none_or(|day| day == entry.day) {
                lines
                    .entry(entry.key(group))
                    .or_default()
                    .merge(&entry.sums);
                total.merge(&entry.sums);
            }
        }
        let mut lines: Vec<_> = lines.into_iter().collect();
        // Stable, so equal ones keep the order of their keys. What has no price still
        // goes by its tokens.
        lines.sort_by_key(|(_, sums)| Reverse((sums.size(measure), sums.size(Measure::Tokens))));
        Table { lines, total }
    }

    /// `table` is the one for all days, which decides what gets a colour of its own.
    pub fn chart(&self, group: Group, filter: Filter, table: &Table) -> Chart {
        let mut series: Vec<Option<Key>> = table
            .lines
            .iter()
            .take(SERIES)
            .map(|(key, _)| Some(key.clone()))
            .collect();
        if table.lines.len() > SERIES {
            series.push(None);
        }
        let mut days = vec![vec![Sums::default(); series.len()]; self.days.len()];
        for entry in self.entries(filter) {
            let key = entry.key(group);
            let own = series.iter().position(|s| s.as_ref() == Some(&key));
            // The last one is the rest.
            days[entry.day][own.unwrap_or(series.len() - 1)].merge(&entry.sums);
        }
        Chart { series, days }
    }

    fn entries(&self, filter: Filter) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |entry| {
            filter.machine.is_none_or(|m| entry.machine == Some(m))
                && filter.harness.is_none_or(|h| entry.harness == h)
        })
    }
}

impl Entry {
    fn key(&self, group: Group) -> Key {
        match group {
            Group::Provider => Key::Provider(self.harness),
            Group::Model => Key::Model(self.harness, self.model.clone()),
            Group::Project => Key::Project(self.project),
            Group::Thread => Key::Thread(self.thread),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Table {
    pub lines: Vec<(Key, Sums)>,
    pub total: Sums,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Chart {
    /// Largest first. `None`, only at the end, is everything else together.
    pub series: Vec<Option<Key>>,
    /// For every day, what each series adds to its bar.
    pub days: Vec<Vec<Sums>>,
}

impl Chart {
    pub fn day(&self, day: usize) -> Sums {
        let mut total = Sums::default();
        self.days[day].iter().for_each(|sums| total.merge(sums));
        total
    }
}
