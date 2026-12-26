//! Random usage goes through real stores, the queries the app sends and the sums it
//! shows, and must come out as what adding up the records by hand gives.

use hush_app::{
    demo,
    usage::{
        days::{Period, day_end},
        ledger::{Filter, Group, Key, Ledger, Measure, Sums, queries},
    },
};
use hush_core::{
    agent::Agent, event::Event, harness::HarnessKind, ids::ProjectId, project::*, time::Timestamp,
    usage::*,
};
use hush_store::Store;
use jiff::{ToSpan as _, civil::Date, tz::TimeZone};
use proptest::{collection::vec, option, prelude::*, sample::select};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Clocks that change at night, at midnight, by half an hour, in the south, and never.
const ZONES: [&str; 8] = [
    "UTC0",
    "CET-1CEST,M3.5.0,M10.5.0/3",
    "EST5EDT,M3.2.0,M11.1.0",
    "PYT4PYST,M10.1.0/0,M3.4.0/0",
    "<+1030>-10:30<+11>-11,M10.1.0,M4.1.0",
    "<+0545>-5:45",
    "<+14>-14",
    "<-11>11",
];
const THREADS: u8 = 12;
const JANUARY: i64 = 1_767_225_600_000;
const DAY: i64 = 86_400_000;

fn id<T: From<Uuid>>(n: u8) -> T {
    Uuid::from_u128(u128::from(n) + 1).into()
}

fn project(thread: u8) -> ProjectId {
    id(thread % 9)
}

/// What a store wants to know before it takes a thread's usage.
fn threads() -> Vec<Event> {
    let example = demo::views().remove(0).state;
    let project_example = example.projects.values().next().unwrap();
    let thread_example = example.threads.values().next().unwrap();
    let agent_example = example.agents.values().next().unwrap();
    let one = |n: u8| {
        let project = Project {
            id: project(n),
            ..project_example.clone()
        };
        let thread = Thread {
            id: id(n),
            project: project.id,
            lead: id(n),
            ..thread_example.clone()
        };
        let agent = Agent {
            id: id(n),
            thread: thread.id,
            parent: None,
            ..agent_example.clone()
        };
        [
            Event::Project { project },
            Event::Thread { thread },
            Event::Agent { agent },
        ]
    };
    (0..THREADS).flat_map(one).collect()
}

fn date(at: Timestamp, zone: &TimeZone) -> Date {
    let at = jiff::Timestamp::from_millisecond(at.0).unwrap();
    at.to_zoned_datetime(zone.clone()).date()
}

#[derive(Debug, Clone)]
struct Spent {
    /// Days before now, and whether it happened next to that day's midnight.
    ago: f64,
    edge: Option<i64>,
    thread: u8,
    harness: HarnessKind,
    model: &'static str,
    on_plan: Option<bool>,
    tokens: [u64; 4],
    cost: Option<(u64, bool)>,
}

prop_compose! {
    fn spent()(
        ago in -1.0..95.0,
        edge in option::of(-2..=2_i64),
        thread in 0..THREADS,
        harness in select(HarnessKind::ALL.to_vec()),
        model in select(vec!["a", "b", "c", "d"]),
        on_plan in option::of(any::<bool>()),
        tokens in [0..9_u64, 0..9, 0..9, 0..9],
        cost in option::of((0..9_u64, any::<bool>())),
    ) -> Spent {
        Spent { ago, edge, thread, harness, model, on_plan, tokens, cost }
    }
}

impl Spent {
    /// Threads live in one of two daemons, projects on one of three machines.
    fn record(&self, n: usize, now: i64, zone: &TimeZone) -> UsageRecord {
        let mut at = Timestamp(now - (self.ago * DAY as f64) as i64);
        if let Some(edge) = self.edge {
            at = Timestamp(day_end(date(at, zone), zone).0 + edge);
        }
        let [input, cache_read, cache_write, output] = self.tokens;
        UsageRecord {
            key: n.to_string(),
            agent: id(self.thread),
            thread: id(self.thread),
            project: project(self.thread),
            machine: id(self.thread % 3),
            turn: None,
            harness: self.harness,
            model: self.model.into(),
            tokens: Tokens {
                input,
                cache_read,
                cache_write,
                output,
                reasoning: output / 2,
            },
            cost: self.cost.map(|(micro_usd, estimated)| Cost {
                micro_usd,
                basis: if estimated {
                    CostBasis::Estimated
                } else {
                    CostBasis::Reported
                },
            }),
            on_plan: self.on_plan,
            at,
        }
    }
}

fn add(sums: &mut Sums, record: &UsageRecord) {
    match record.on_plan {
        Some(true) => sums.covered.add(record),
        Some(false) => sums.paid.add(record),
        None => sums.unclear.add(record),
    }
}

fn key(record: &UsageRecord, group: Group) -> Key {
    match group {
        Group::Provider => Key::Provider(record.harness),
        Group::Model => Key::Model(record.harness, Some(record.model.as_str().into())),
        Group::Project => Key::Project(Some(record.project)),
        Group::Thread => Key::Thread(Some(record.thread)),
    }
}

fn total<'a>(parts: impl IntoIterator<Item = &'a Sums>) -> Sums {
    let mut total = Sums::default();
    parts.into_iter().for_each(|sums| total.merge(sums));
    total
}

#[test]
fn bars_table_and_totals_are_the_records_added_up() {
    let known = threads();
    proptest!(ProptestConfig::with_cases(128), |(
        zone in select(ZONES.to_vec()),
        now in JANUARY..JANUARY + 366 * DAY,
        period in select(Period::ALL.to_vec()),
        spent in vec(spent(), 0..40),
        group in select(Group::ALL.to_vec()),
        measure in select(vec![Measure::Cost, Measure::Tokens]),
        filter in (option::of(0..4_u8), option::of(select(HarnessKind::ALL.to_vec()))),
    )| {
        let zone = TimeZone::posix(zone).unwrap();
        let records: Vec<_> = spent.iter().enumerate()
            .map(|(n, spent)| spent.record(n, now, &zone)).collect();
        let mut stores = [Store::in_memory().unwrap(), Store::in_memory().unwrap()];
        for store in &mut stores {
            store.commit(known.clone()).unwrap();
        }
        for record in &records {
            let home = usize::from(record.thread > id(5));
            let total = UsageTotal::default();
            stores[home].commit(vec![Event::Usage { record: record.clone(), total }]).unwrap();
        }

        let days = period.ending(Timestamp(now), &zone);
        prop_assert_eq!(days.len(), period.days());
        prop_assert_eq!(days.last(), Some(&date(Timestamp(now), &zone)));
        prop_assert!(days.windows(2).all(|d| d[0].saturating_add(1.day()) == d[1]));

        // The first daemon is reached twice, as one paired with itself would be.
        let asked = queries(&days, &zone);
        let answer = |store: &Store| asked.iter().flat_map(|q| store.usage(q).unwrap()).collect();
        let answers = [answer(&stores[0]), answer(&stores[1]), answer(&stores[0])];
        let ledger = Ledger::new(days.clone(), answers);

        let filter = Filter { machine: filter.0.map(id), harness: filter.1 };
        let counted = |filter: Filter| {
            let (days, zone) = (&days, &zone);
            records.iter().filter(move |r| {
                filter.machine.is_none_or(|m| m == r.machine)
                    && filter.harness.is_none_or(|h| h == r.harness)
            }).filter_map(move |r| {
                let day = date(r.at, zone);
                Some((days.iter().position(|d| *d == day)?, r))
            })
        };

        let table = ledger.table(group, measure, filter, None);
        let mut lines = BTreeMap::new();
        let mut sum = Sums::default();
        for (_, record) in counted(filter) {
            add(lines.entry(key(record, group)).or_default(), record);
            add(&mut sum, record);
        }
        prop_assert_eq!(table.total, sum);
        prop_assert!(table.lines.is_sorted_by(|a, b| a.1.size(measure) >= b.1.size(measure)));
        prop_assert_eq!(table.lines.iter().cloned().collect::<BTreeMap<_, _>>(), lines);
        prop_assert_eq!(total(table.lines.iter().map(|(_, sums)| sums)), table.total);

        // Every day's bar is that day's table, and all bars together are the whole.
        let chart = ledger.chart(group, filter, &table);
        prop_assert_eq!(chart.days.len(), days.len());
        for (day, date) in days.iter().enumerate() {
            let mut sum = Sums::default();
            counted(filter).filter(|(d, _)| *d == day).for_each(|(_, r)| add(&mut sum, r));
            prop_assert_eq!(chart.day(day), sum, "{}", date);
            prop_assert_eq!(ledger.table(group, measure, filter, Some(day)).total, sum);
        }
        prop_assert_eq!(total(chart.days.iter().flatten()), table.total);
        for (at, series) in chart.series.iter().enumerate() {
            let shown = total(chart.days.iter().map(|day| &day[at]));
            let line = |key: &Key| table.lines.iter().find(|(k, _)| k == key).unwrap().1;
            match series {
                Some(key) => prop_assert_eq!(shown, line(key)),
                None => prop_assert_eq!(shown, total(table.lines[at..].iter().map(|(_, s)| s))),
            }
        }

        // A filter takes lines away or makes them smaller, and the parts make the whole.
        let all = ledger.table(group, measure, Filter::default(), None);
        for (key, sums) in &table.lines {
            let whole = all.lines.iter().find(|(k, _)| k == key);
            prop_assert!(whole.is_some_and(|(_, w)| w.size(measure) >= sums.size(measure)));
        }
        let by_machine: Vec<_> = (0..3).map(|m| {
            let filter = Filter { machine: Some(id(m)), harness: None };
            ledger.table(group, measure, filter, None).total
        }).collect();
        prop_assert_eq!(total(&by_machine), all.total);
        let by_harness = HarnessKind::ALL.map(|h| {
            let filter = Filter { machine: None, harness: Some(h) };
            ledger.table(group, measure, filter, None).total
        });
        prop_assert_eq!(total(&by_harness), all.total);
    });
}
