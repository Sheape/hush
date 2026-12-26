//! The store as the daemon uses it, against real files.

use hush_core::{
    agent::AgentStatus,
    event::{Event, Sequenced},
    fleet::*,
    harness::HarnessKind,
    ids::*,
    limits::{AccountLimits, LimitWindow},
    orchestration::{Task, TaskState},
    request::{Request, RequestBody},
    state::{State, Transcript},
    time::Timestamp,
    transcript::*,
    usage::*,
};
use hush_protocol::usage::{Group, Query, Row};
use hush_store::{CATCH_UP_ITEMS, Error, LOG_KEEP, Store};
use proptest::{
    collection::vec,
    prelude::*,
    sample::{select, subsequence},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The ids of one thread and its agent, and events about them.
struct World {
    project: ProjectId,
    thread: ThreadId,
    agent: AgentId,
    machine: MachineId,
}

impl World {
    fn new() -> Self {
        Self {
            project: ProjectId::new(),
            thread: ThreadId::new(),
            agent: AgentId::new(),
            machine: MachineId::new(),
        }
    }

    /// The same project and machine, another thread and agent.
    fn sibling(&self) -> Self {
        Self {
            project: self.project,
            machine: self.machine,
            ..Self::new()
        }
    }

    // Built from JSON so that fields added to hush-core, which must have defaults
    // for the sake of stored data, need no change here.
    fn setup(&self) -> Vec<Event> {
        let project = json!({
            "type": "project",
            "project": {
                "id": self.project,
                "name": "hush",
                "path": "/src/hush",
                "created_at": 1,
            },
        });
        let thread = json!({
            "type": "thread",
            "thread": {
                "id": self.thread,
                "project": self.project,
                "title": "A thread",
                "orchestration": { "mode": "solo", "agent": { "harness": "claude_code" } },
                "lead": self.agent,
                "created_at": 1,
                "updated_at": 1,
            },
        });
        vec![
            serde_json::from_value(project).unwrap(),
            serde_json::from_value(thread).unwrap(),
            self.agent(AgentStatus::Working),
        ]
    }

    fn agent(&self, status: AgentStatus) -> Event {
        let agent = json!({
            "type": "agent",
            "agent": {
                "id": self.agent,
                "thread": self.thread,
                "parent": null,
                "origin": "thread",
                "persona": { "name": "Ada", "avatar_seed": 1 },
                "role": "Lead",
                "spec": { "harness": "claude_code" },
                "status": status,
                "activity": "Reading",
                "machine": self.machine,
                "cwd": "/src/hush",
                "process": { "pid": 42, "started": 7 },
                "created_at": 1,
                "updated_at": 1,
            },
        });
        serde_json::from_value(agent).unwrap()
    }

    fn item(&self, id: ItemId, streaming: bool, body: ItemBody) -> Event {
        Event::Item {
            item: Item {
                id,
                agent: self.agent,
                thread: self.thread,
                turn: None,
                at: Timestamp(1),
                started_at: None,
                ended_at: None,
                reactions: Vec::new(),
                reply_to: None,
                streaming,
                body,
            },
        }
    }

    fn text(&self, id: ItemId, streaming: bool, text: &str) -> Event {
        self.item(id, streaming, ItemBody::Text { text: text.into() })
    }

    fn prompt(&self, text: &str) -> Event {
        let body = ItemBody::Prompt {
            text: text.into(),
            from: None,
            images: vec![],
        };
        self.item(ItemId::new(), false, body)
    }

    fn delta(&self, item: ItemId, offset: usize, text: &str) -> Event {
        Event::ItemDelta {
            item,
            thread: self.thread,
            offset: offset as u64,
            text: text.into(),
        }
    }

    fn request(&self, id: RequestId) -> Event {
        Event::RequestOpened {
            request: Request {
                id,
                agent: self.agent,
                thread: self.thread,
                at: Timestamp(1),
                item: None,
                body: RequestBody::Approval {
                    title: "rm -rf target".into(),
                    detail: None,
                    always: None,
                },
            },
        }
    }

    fn task(&self) -> Event {
        Event::Task {
            task: Task {
                id: TaskId::new(),
                thread: self.thread,
                title: "Fix it".into(),
                detail: String::new(),
                state: TaskState::Open,
                owner: None,
                blocked_by: vec![],
                updated_at: Timestamp(1),
            },
        }
    }

    fn lease(&self, id: LeaseId) -> Event {
        Event::Lease {
            lease: CoreLease {
                id,
                machine: self.machine,
                agent: self.agent,
                cores: "0-3".parse().unwrap(),
                reason: None,
                by_user: false,
                since: Timestamp(1),
            },
        }
    }

    fn job(&self, id: JobId) -> Event {
        Event::Job {
            job: Job {
                id,
                machine: self.machine,
                agent: Some(self.agent),
                argv: vec!["make".into()],
                cores: None,
                state: JobState::Running,
                started_at: Timestamp(1),
                ended_at: None,
            },
        }
    }

    fn machine(&self) -> Event {
        Event::Machine {
            machine: Machine {
                id: self.machine,
                name: "forge".into(),
                link: MachineLink::Local,
                accepts_jobs: true,
                info: None,
                status: MachineStatus::Online,
                harnesses: vec![],
            },
        }
    }

    fn limits(&self, account: Option<&str>, at: i64) -> Event {
        Event::Limits {
            limits: AccountLimits {
                harness: HarnessKind::Codex,
                machine: self.machine,
                account: account.map(Into::into),
                plan: None,
                // The second is what dividing by a missing quota gives.
                windows: [at as f32, f32::NAN, f32::INFINITY]
                    .map(|used_percent| LimitWindow {
                        label: "Weekly".into(),
                        used_percent,
                        resets_at: None,
                        length_secs: None,
                    })
                    .into(),
                credits: vec![],
                fetched_at: Timestamp(at),
                error: None,
            },
        }
    }

    fn record(&self, key: &str, output: u64, cost: Option<Cost>) -> UsageRecord {
        UsageRecord {
            key: key.into(),
            agent: self.agent,
            thread: self.thread,
            project: self.project,
            machine: self.machine,
            turn: None,
            harness: HarnessKind::ClaudeCode,
            model: "opus".into(),
            tokens: Tokens {
                input: 10,
                cache_read: 3,
                cache_write: 2,
                output,
                reasoning: 1,
            },
            cost,
            on_plan: Some(true),
            at: Timestamp(1),
        }
    }
}

fn tool(status: ToolStatus) -> ItemBody {
    ItemBody::Tool(ToolCall {
        call_id: "c1".into(),
        name: "Bash".into(),
        class: ToolClass::Command,
        title: "cargo test".into(),
        input: json!({ "command": "cargo test" }),
        output: String::new(),
        diff: None,
        status,
        exit_code: None,
    })
}

/// With a total no caller would compute, to show it is ignored.
fn usage(record: UsageRecord) -> Event {
    let total = UsageTotal {
        micro_usd: 999_999,
        ..Default::default()
    };
    Event::Usage { record, total }
}

fn texts(store: &Store, thread: ThreadId) -> Vec<String> {
    let items = store.transcript(thread, None, 1000).unwrap();
    let text = |mut i: Item| i.body.stream_text_mut().unwrap().clone();
    items.into_iter().map(text).collect()
}

fn fold(mut state: State, events: Vec<Sequenced>) -> State {
    for e in events {
        state.apply(e.event).unwrap();
    }
    state
}

/// A change to one of a few item slots, or any other event.
#[derive(Debug, Clone)]
enum Change {
    /// Create the slot's item, or replace all of it.
    Write {
        slot: usize,
        tool: bool,
        streaming: bool,
        text: String,
    },
    Append {
        slot: usize,
        text: String,
    },
    /// Send the end of the slot's text again.
    Repeat {
        slot: usize,
    },
    Other(Event),
}

#[derive(Debug, Clone)]
enum Step {
    Commit(Vec<Change>),
    /// Close the file and open it again.
    Reopen,
    Recover,
}

const SLOTS: usize = 6;

/// Events that open, change and close the same few entities of both threads.
fn other_events(worlds: &[World; 2]) -> Vec<Event> {
    let mut events = vec![];
    for w in worlds {
        for _ in 0..2 {
            let (request, lease, job) = (RequestId::new(), LeaseId::new(), JobId::new());
            events.extend([
                w.request(request),
                Event::RequestClosed {
                    request,
                    thread: w.thread,
                },
                w.lease(lease),
                Event::LeaseReleased { lease },
                w.task(),
                w.job(job),
                Event::JobRemoved { job },
            ]);
        }
        for (i, account) in [None, None, Some(""), Some("x")].into_iter().enumerate() {
            events.push(w.limits(account, i as i64));
        }
        for (key, output) in [("a", 1), ("a", 20), ("b", 300)] {
            events.push(usage(w.record(key, output, None)));
        }
        events.extend([
            w.agent(AgentStatus::Working),
            w.agent(AgentStatus::Done),
            w.machine(),
            Event::MachineRemoved { machine: w.machine },
        ]);
    }
    events
}

/// The thread that must exist for the store to accept this.
fn needs_thread(event: &Event) -> Option<ThreadId> {
    match event {
        Event::Agent { agent } => Some(agent.thread),
        Event::RequestOpened { request } => Some(request.thread),
        Event::Task { task } => Some(task.thread),
        Event::Usage { record, .. } => Some(record.thread),
        event => event.transcript_thread(),
    }
}

fn steps(worlds: &[World; 2]) -> impl Strategy<Value = Vec<Step>> + use<> {
    let slot = 0..SLOTS;
    let delete = Event::ThreadDeleted {
        thread: worlds[1].thread,
    };
    let change = prop_oneof![
        3 => (slot.clone(), any::<bool>(), any::<bool>(), any::<String>()).prop_map(
            |(slot, tool, streaming, text)| Change::Write { slot, tool, streaming, text }
        ),
        6 => (slot.clone(), any::<String>()).prop_map(|(slot, text)| Change::Append { slot, text }),
        1 => slot.prop_map(|slot| Change::Repeat { slot }),
        6 => select(other_events(worlds)).prop_map(Change::Other),
    ];
    let step = prop_oneof![
        12 => vec(change, 1..5).prop_map(Step::Commit),
        1 => Just(Step::Commit(vec![Change::Other(delete)])),
        1 => Just(Step::Reopen),
        1 => Just(Step::Recover),
    ];
    vec(step, 1..30)
}

/// A client's state: the snapshot, with every thread open. Transcripts are read in
/// pages of two.
fn stored_state(store: &Store, worlds: &[World; 2]) -> (u64, State) {
    let (seq, mut state) = store.snapshot().unwrap();
    for w in worlds {
        if !state.threads.contains_key(&w.thread) {
            continue;
        }
        let mut items: Vec<Item> = vec![];
        loop {
            let before = items.first().map(|i| i.id);
            let page = store.transcript(w.thread, before, 2).unwrap();
            if page.is_empty() {
                break;
            }
            items.splice(0..0, page);
        }
        state.transcripts.insert(w.thread, Transcript { items });
    }
    (seq, state)
}

/// Whatever happens, across restarts: a client that applied every event, one that
/// takes a snapshot now, and one that catches up from any earlier moment all hold
/// the same state.
#[test]
fn every_client_ends_at_the_same_state() {
    let worlds = [World::new(), World::new()];
    // Slots alternate between the threads.
    let ids: Vec<ItemId> = (0..SLOTS).map(|_| ItemId::new()).collect();
    proptest!(ProptestConfig::with_cases(64), |(steps in steps(&worlds))| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hush.db");
        let mut store = Store::open(&path).unwrap();
        let id = store.id().unwrap();
        store.commit(worlds.iter().flat_map(World::setup).collect()).unwrap();
        // What a client held at each moment, and the last seq it had seen.
        let mut history = vec![stored_state(&store, &worlds)];
        let mut texts: [Option<String>; SLOTS] = Default::default();
        let mut deleted = None;

        for step in steps {
            let done = match step {
                Step::Reopen => {
                    drop(store);
                    store = Store::open(&path).unwrap();
                    prop_assert_eq!(&store.id().unwrap(), &id);
                    vec![]
                }
                Step::Recover => store.recover().unwrap().changes,
                Step::Commit(changes) => {
                    let mut events = vec![];
                    for change in changes {
                        let event = match change {
                            Change::Other(event) => Some(event),
                            Change::Write { slot, tool: is_tool, streaming, text } => {
                                texts[slot] = Some(text.clone());
                                let body = if is_tool {
                                    let mut body = tool(ToolStatus::Running);
                                    *body.stream_text_mut().unwrap() = text;
                                    body
                                } else {
                                    ItemBody::Text { text }
                                };
                                Some(worlds[slot % 2].item(ids[slot], streaming, body))
                            }
                            Change::Append { slot, text } => texts[slot].as_mut().map(|have| {
                                let event = worlds[slot % 2].delta(ids[slot], have.len(), &text);
                                have.push_str(&text);
                                event
                            }),
                            Change::Repeat { slot } => texts[slot].as_ref().map(|have| {
                                let from = have.char_indices().nth_back(1).map_or(0, |(i, _)| i);
                                worlds[slot % 2].delta(ids[slot], from, &have[from..])
                            }),
                        };
                        let Some(event) = event else { continue };
                        if deleted.is_some() && needs_thread(&event) == deleted {
                            // Once that is committed, an agent that did not stop in
                            // time cannot bring the thread back.
                            if history.last().unwrap().1.threads.len() < 2 {
                                prop_assert!(store.commit(vec![event]).is_err());
                            }
                            continue;
                        }
                        if let Event::ThreadDeleted { thread } = event {
                            deleted = Some(thread);
                        }
                        events.push(event);
                    }
                    store.commit(events).unwrap()
                }
            };
            for e in done {
                let (seq, state) = history.last().unwrap().clone();
                let text = matches!(e.event, Event::ItemDelta { .. });
                prop_assert_eq!(e.seq, if text { seq } else { seq + 1 });
                history.push((e.seq, fold(state, vec![e])));
            }
            prop_assert_eq!(&stored_state(&store, &worlds), history.last().unwrap());
        }

        let (head, last) = history.last().unwrap().clone();
        let mut held: Vec<String> = last.transcripts.into_values().flat_map(|t| t.items)
            .map(|mut i| i.body.stream_text_mut().unwrap().clone()).collect();
        let kept = |slot: &usize| slot.is_multiple_of(2) || deleted.is_none();
        let mut sent: Vec<String> = (0..SLOTS).filter(kept).filter_map(|s| texts[s].take()).collect();
        held.sort();
        sent.sort();
        prop_assert_eq!(held, sent);

        let last = history.last().unwrap().1.clone();
        for (seq, state) in history {
            let missed = store.events_since(seq).unwrap().unwrap();
            prop_assert!(missed.iter().all(|e| (seq..=head).contains(&e.seq)));
            prop_assert!(missed.is_sorted_by_key(|e| e.seq));
            let metadata = store.metadata_since(seq).unwrap().unwrap();
            let visible = missed.iter().filter(|e| e.event.transcript_thread().is_none());
            prop_assert!(metadata.iter().eq(visible));
            let resume = metadata.last().map_or(seq, |e| e.seq);
            prop_assert_eq!(store.metadata_since(resume).unwrap(), Some(vec![]));
            prop_assert_eq!(fold(state, missed), last.clone(), "from {}", seq);
        }
        prop_assert_eq!(store.events_since(head + 1).unwrap(), None, "from elsewhere");
        prop_assert_eq!(store.metadata_since(head + 1).unwrap(), None);
    });
}

/// However records replace each other, totals are what hush-core makes of the ones
/// that remain, and no way of grouping them loses or repeats any.
#[test]
fn usage_totals_count_each_remaining_record_once() {
    let a = World::new();
    let worlds = [a.sibling(), a];
    let price = proptest::option::of((0..1000_u64, any::<bool>()));
    let tokens = [0..5_u64, 0..5, 0..5, 0..5, 0..5];
    let model = select(vec!["opus", "haiku"]);
    let plan = proptest::option::of(any::<bool>());
    let records = vec((0..2_usize, "[a-c]", tokens, price, model, plan), 1..25);
    let groups = subsequence(
        vec![
            Group::Day,
            Group::Harness,
            Group::Model,
            Group::Project,
            Group::Machine,
            Group::Thread,
            Group::Agent,
            Group::OnPlan,
        ],
        0..=8,
    );
    proptest!(|(records in records, by in groups)| {
        let mut store = Store::in_memory().unwrap();
        store.commit(worlds.iter().flat_map(World::setup).collect()).unwrap();
        let mut kept = BTreeMap::new();
        for (at, (w, key, [input, cache_read, cache_write, output, reasoning], price, model, plan))
            in records.into_iter().enumerate()
        {
            let basis = |estimated| match estimated {
                true => CostBasis::Estimated,
                false => CostBasis::Reported,
            };
            let mut record = worlds[w].record(&key, 0, price.map(|(micro_usd, estimated)| Cost {
                micro_usd,
                basis: basis(estimated),
            }));
            record.tokens = Tokens { input, cache_read, cache_write, output, reasoning };
            record.model = model.into();
            record.on_plan = plan;
            record.at = Timestamp(at as i64 * 20_000_000);
            let agent = record.agent;
            kept.insert((agent, key), record.clone());

            let done = store.commit(vec![usage(record)]).unwrap();
            let Event::Usage { total, .. } = done[0].event else { panic!() };
            let expected = kept.values().filter(|r| r.agent == agent).collect();
            prop_assert_eq!(total, expected);
        }
        let mut sums = BTreeMap::new();
        for r in kept.values() {
            sums.entry(r.agent).or_insert_with(UsageTotal::default).add(r);
        }
        prop_assert_eq!(store.snapshot().unwrap().1.usage, sums);

        let rows = store.usage(&Query {
            from: Timestamp(0),
            to: Timestamp(i64::MAX),
            by,
            utc_offset_secs: 0,
            project: None,
            thread: None,
        }).unwrap();
        let mut all = UsageTotal::default();
        rows.iter().for_each(|r| all.merge(&r.total));
        prop_assert_eq!(all, kept.values().collect());

        // What nobody said is a case of its own, not money paid.
        let rows = store.usage(&Query {
            from: Timestamp(0),
            to: Timestamp(i64::MAX),
            by: vec![Group::OnPlan],
            utc_offset_secs: 0,
            project: None,
            thread: None,
        }).unwrap();
        for plan in [None, Some(false), Some(true)] {
            let shown: Vec<_> = rows.iter().filter(|r| r.on_plan == plan).map(|r| r.total).collect();
            let records: Vec<_> = kept.values().filter(|r| r.on_plan == plan).collect();
            let expected: UsageTotal = records.iter().copied().collect();
            let expected: Vec<_> = (!records.is_empty()).then_some(expected).into_iter().collect();
            prop_assert_eq!(shown, expected, "{:?}", plan);
        }
    });
}

/// Text made of what FTS5 gives a meaning, and of anything else.
fn hostile_text() -> impl Strategy<Value = String> {
    let syntax = select(vec![
        "\"", "\"\"", "'", "*", "^", "+", "-", ":", ",", "(", ")", "{", "}", "NEAR(", "2)", "AND",
        "OR", "NOT", "text:", "{text}:", "search", "rowid", "\0", "\\", ";--", "needle", " ", " ",
    ]);
    let piece = prop_oneof![3 => syntax.prop_map(String::from), 1 => any::<String>()];
    vec(piece, 0..12).prop_map(|p| p.concat())
}

#[test]
fn search_takes_any_text_literally() {
    let w = World::new();
    proptest!(|(stored in hostile_text(), query in hostile_text(), after in hostile_text())| {
        let mut store = Store::in_memory().unwrap();
        store.commit(w.setup()).unwrap();
        store.commit(vec![w.prompt(&format!("{stored} needle"))]).unwrap();
        // Any text finds itself.
        let hits = store.search(&format!("{stored} needle"), 9).unwrap();
        prop_assert_eq!(hits.len(), 1);
        prop_assert_eq!(hits[0].thread, w.thread);
        // Every word is required, so nothing around a missing one can make a match.
        let missing = format!("{query} zzqqzz {after}");
        prop_assert_eq!(store.search(&missing, 9).unwrap(), vec![]);
        store.search(&query, 9).unwrap();
    });
}

#[test]
fn search_finds_finished_text_as_people_type_it() {
    let mut store = Store::in_memory().unwrap();
    let w = World::new();
    store.commit(w.setup()).unwrap();
    let streamed = ItemId::new();
    store
        .commit(vec![
            w.prompt("Why does the café parser stop?"),
            w.item(ItemId::new(), false, tool(ToolStatus::Ok)),
            w.text(streamed, true, "partial"),
        ])
        .unwrap();
    let hits = |store: &Store, q: &str| store.search(q, 10).unwrap().len();
    for q in [
        "CAFE",
        "stop pars",
        "parser, why",
        &"parser ".repeat(20_000),
    ] {
        assert_eq!(hits(&store, q), 1, "{q:.40}");
    }
    assert_eq!(hits(&store, "cargo"), 0, "tool calls are not searched");
    let snippet = &store.search("parser", 1).unwrap()[0].snippet;
    assert!(snippet.contains("café parser stop"), "{snippet}");

    // Streaming text appears when it is finished, and edits replace what was there.
    assert_eq!(hits(&store, "partial"), 0);
    store
        .commit(vec![w.text(streamed, false, "finished")])
        .unwrap();
    assert_eq!(hits(&store, "finished"), 1);
    store
        .commit(vec![w.text(streamed, false, "again")])
        .unwrap();
    assert_eq!(hits(&store, "finished"), 0);
}

#[test]
fn a_failed_commit_changes_nothing() {
    let mut store = Store::in_memory().unwrap();
    let w = World::new();
    store.commit(w.setup()).unwrap();
    let id = ItemId::new();
    store.commit(vec![w.text(id, true, "abc")]).unwrap();
    let before = store.snapshot().unwrap();

    let gap = vec![w.delta(id, 3, "def"), w.task(), w.delta(id, 9, "lost")];
    assert!(matches!(store.commit(gap), Err(Error::BadDelta(i)) if i == id));
    let partial = vec![w.delta(id, 1, "bcd")];
    assert!(matches!(store.commit(partial), Err(Error::BadDelta(_))));
    let unknown = vec![w.delta(ItemId::new(), 0, "x")];
    assert!(matches!(store.commit(unknown), Err(Error::BadDelta(_))));

    assert_eq!(store.snapshot().unwrap(), before);
    assert_eq!(texts(&store, w.thread), ["abc"]);
}

#[test]
fn usage_groups_by_local_day_and_anything_else() {
    const HOUR: i64 = 3_600_000;
    let mut store = Store::in_memory().unwrap();
    let a = World::new();
    let b = a.sibling();
    store.commit(a.setup()).unwrap();
    store.commit(b.setup()).unwrap();
    let day = 20_000 * 24 * HOUR;
    let add = |w: &World, key: &str, output, model: &str, at| {
        let mut r = w.record(key, output, None);
        r.model = model.into();
        r.at = Timestamp(at);
        usage(r)
    };
    store
        .commit(vec![
            add(&a, "1", 1, "opus", day + HOUR),
            add(&a, "2", 10, "opus", day + 23 * HOUR),
            add(&b, "1", 100, "haiku", day + 23 * HOUR),
            add(&b, "2", 1000, "opus", day + 48 * HOUR), // at `to`, so outside
        ])
        .unwrap();
    let ask = |by: &[Group], hours: i32, thread| -> Vec<Row> {
        store
            .usage(&Query {
                from: Timestamp(day),
                to: Timestamp(day + 48 * HOUR),
                by: by.to_vec(),
                utc_offset_secs: hours * 3600,
                project: Some(a.project),
                thread,
            })
            .unwrap()
    };
    let query = |by: &[Group], hours| ask(by, hours, None);
    let outputs =
        |rows: &[Row]| -> Vec<u64> { rows.iter().map(|r| r.total.tokens.output).collect() };

    assert_eq!(outputs(&query(&[], 0)), [111]);
    assert_eq!(outputs(&query(&[Group::Day], 0)), [111]);
    // Two hours east, 23:00 is already the next day; two west, 01:00 is the last.
    let east = query(&[Group::Day], 2);
    assert_eq!(outputs(&east), [1, 110]);
    assert_eq!(east[1].day.as_deref(), Some("2024-10-05"));
    let west = query(&[Group::Day], -2);
    assert_eq!(outputs(&west), [1, 110]);
    assert_eq!(west[1].day.as_deref(), Some("2024-10-04"));

    assert_eq!(outputs(&ask(&[], 0, Some(a.thread))), [11]);
    let rows = query(&[Group::Thread], 0);
    assert_eq!(rows[0].thread, Some(a.thread.min(b.thread)));
    let rows = query(&[Group::Model, Group::Agent], 0);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].model.as_deref(), Some("haiku"));
    assert_eq!(rows[0].agent, Some(b.agent));
    assert_eq!((&rows[0].day, rows[0].harness), (&None, None));
    let rows = query(&[Group::Harness, Group::Project, Group::Machine], 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].harness, Some(HarnessKind::ClaudeCode));
    assert_eq!(rows[0].project, Some(a.project));
    assert_eq!(rows[0].machine, Some(a.machine));
}

#[test]
fn the_log_is_bounded_and_says_when_it_falls_short() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hush.db");
    let w = World::new();
    let mut store = Store::open(&path).unwrap();
    store.commit(w.setup()).unwrap();
    let mut client = store.snapshot().unwrap();
    let extra = LOG_KEEP / 5;
    for _ in 0..(LOG_KEEP + extra) / 100 {
        let batch = (0..100).map(|i| w.limits(None, i)).collect();
        store.commit(batch).unwrap();
        // One that keeps up is never cut off.
        let missed = store.events_since(client.0).unwrap().unwrap();
        client.0 = missed.last().unwrap().seq;
        client.1 = fold(client.1, missed);
    }
    drop(store);

    let store = Store::open(&path).unwrap();
    assert_eq!(store.snapshot().unwrap(), client);
    let head = client.0;
    assert_eq!(store.events_since(0).unwrap(), None);
    assert_eq!(store.events_since(head).unwrap(), Some(vec![]));
    let kept = store.events_since(head - LOG_KEEP).unwrap().unwrap();
    assert_eq!(kept.len() as u64, LOG_KEEP);
    let reach = (0..head)
        .find(|s| store.events_since(*s).unwrap().is_some())
        .unwrap();
    assert!(head - reach < LOG_KEEP + extra, "{reach} of {head}");
    assert_eq!(store.metadata_since(reach - 1).unwrap(), None);
    assert_eq!(
        store.metadata_since(reach).unwrap(),
        store.events_since(reach).unwrap()
    );
}

#[test]
fn deltas_do_not_use_up_the_log() {
    let mut store = Store::in_memory().unwrap();
    let w = World::new();
    store.commit(w.setup()).unwrap();
    let id = ItemId::new();
    store.commit(vec![w.text(id, true, "")]).unwrap();
    let n = 2 * LOG_KEEP as usize;
    store
        .commit((0..n).map(|i| w.delta(id, i, "x")).collect())
        .unwrap();

    let missed = store.events_since(0).unwrap().unwrap();
    assert_eq!(missed.len(), 4);
    assert_eq!(missed[3].seq, 4);
    assert_eq!(texts(&store, w.thread), ["x".repeat(n)]);

    // Many changed items do mean a snapshot is cheaper.
    let many = (0..CATCH_UP_ITEMS).map(|_| w.prompt("p")).collect();
    store.commit(many).unwrap();
    assert_eq!(store.events_since(0).unwrap(), None);
    assert!(store.events_since(5).unwrap().is_some());
    assert_eq!(store.metadata_since(0).unwrap().unwrap().len(), 3);
    assert_eq!(store.metadata_since(3).unwrap(), Some(vec![]));
    let next = store.commit(vec![w.task()]).unwrap();
    assert_eq!(store.metadata_since(3).unwrap(), Some(next));
}

#[test]
fn the_byte_budget_is_shared_by_whole_items_and_streamed_text() {
    let w = World::new();
    let mut store = Store::in_memory().unwrap();
    store.commit(w.setup()).unwrap();
    let id = ItemId::new();
    store
        .commit(vec![
            w.text(id, true, "a"),
            w.delta(id, 1, "日"),
            w.prompt("b"),
        ])
        .unwrap();
    let all = store.transcript(w.thread, None, 2).unwrap();
    let bytes: usize = all
        .iter()
        .map(|item| serde_json::to_vec(item).unwrap().len())
        .sum();
    let (items, complete) = store
        .transcript_page(w.thread, None, 200, bytes - 1)
        .unwrap();
    assert_eq!(items, all[1..]);
    assert!(!complete);
    assert_eq!(
        store.transcript_page(w.thread, None, 200, bytes).unwrap(),
        (all, true)
    );
}

#[test]
fn transcript_pages_are_contiguous_across_large_items_and_chunks() {
    const BUDGET: usize = 4 << 20;
    let w = World::new();
    let mut store = Store::in_memory().unwrap();
    store.commit(w.setup()).unwrap();
    store
        .commit((0..201).map(|_| w.prompt("small")).collect())
        .unwrap();
    let large = ItemId::new();
    let streamed = ItemId::new();
    store
        .commit(vec![
            w.text(large, true, &"a".repeat(BUDGET)),
            w.text(streamed, true, "b"),
            w.delta(streamed, 1, &"\0".repeat(1 << 20)),
            w.delta(streamed, (1 << 20) + 1, &"c".repeat(3 << 20)),
            w.prompt("last"),
        ])
        .unwrap();
    let all = store.transcript(w.thread, None, 1000).unwrap();
    assert_eq!(all.len(), 204);
    let mut end = all.len();
    for count in [1, 1, 1, 200, 1] {
        let before = all.get(end).map(|item| item.id);
        let (items, complete) = store
            .transcript_page(w.thread, before, 200, BUDGET)
            .unwrap();
        assert_eq!(items.len(), count);
        assert_eq!(items, all[end - count..end]);
        end -= count;
        assert_eq!(complete, end == 0);
        let frame = hush_protocol::Frame::Reply(hush_protocol::Reply {
            id: u64::MAX,
            result: Ok(hush_protocol::Response::Transcript {
                transcript: Transcript { items },
                complete,
            }),
        });
        assert!(serde_json::to_vec(&frame).unwrap().len() < 32 << 20);
    }
    let (items, complete) = store
        .transcript_page(w.thread, Some(all[200].id), 200, BUDGET)
        .unwrap();
    assert!(complete);
    assert_eq!(items, all[..200]);
    assert_eq!(
        store
            .transcript_page(w.thread, Some(all[0].id), 200, BUDGET)
            .unwrap(),
        (vec![], true)
    );
}

#[test]
fn a_deleted_thread_leaves_search_but_not_the_charts() {
    let mut store = Store::in_memory().unwrap();
    let keep = World::new();
    let gone = keep.sibling();
    for w in [&keep, &gone] {
        store.commit(w.setup()).unwrap();
        let spent = usage(w.record("m", 5, None));
        store.commit(vec![w.prompt("findme"), spent]).unwrap();
    }
    let thread = gone.thread;
    store.commit(vec![Event::ThreadDeleted { thread }]).unwrap();

    let hits = store.search("findme", 9).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].thread, keep.thread);
    assert!(store.transcript(thread, None, 9).unwrap().is_empty());
    let agents: Vec<_> = store.snapshot().unwrap().1.usage.into_keys().collect();
    assert_eq!(agents, [keep.agent]);
    let rows = store
        .usage(&Query {
            from: Timestamp(0),
            to: Timestamp(100),
            by: vec![Group::Project],
            utc_offset_secs: 0,
            project: None,
            thread: None,
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].total.tokens.output, 10);
}

#[test]
fn pages_stay_out_of_replay_and_are_deleted_with_the_thread() {
    let mut store = Store::in_memory().unwrap();
    let gone = World::new();
    let keep = gone.sibling();
    let thread = gone.thread;
    store.commit(gone.setup()).unwrap();
    store.commit(keep.setup()).unwrap();
    let before = store.snapshot().unwrap();
    for w in [&gone, &keep] {
        store
            .save_page(w.thread, 0, "Original".into(), None)
            .unwrap();
        store
            .save_page(w.thread, 1, "Edit".into(), Some(w.agent))
            .unwrap();
    }
    assert!(store.events_since(before.0).unwrap().unwrap().is_empty());
    assert_eq!(store.snapshot().unwrap(), before);
    store.commit(vec![Event::ThreadDeleted { thread }]).unwrap();
    store.commit(gone.setup()).unwrap();
    assert_eq!(store.read_page(thread, None).unwrap(), Default::default());
    assert_eq!(
        store.read_page(keep.thread, Some(1)).unwrap().markdown,
        "Original"
    );
}

#[test]
fn recovery_ends_whatever_was_running() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hush.db");
    let w = World::new();
    let idle = w.sibling();
    let mut store = Store::open(&path).unwrap();
    store.commit(w.setup()).unwrap();
    store.commit(idle.setup()).unwrap();
    let (text, call) = (ItemId::new(), ItemId::new());
    store
        .commit(vec![
            idle.agent(AgentStatus::Done),
            idle.item(ItemId::new(), false, tool(ToolStatus::Ok)),
            w.agent(AgentStatus::Waiting),
            w.request(RequestId::new()),
            w.text(text, true, "half a "),
            w.item(call, false, tool(ToolStatus::Running)),
            w.delta(text, 7, "sentence"),
            w.delta(call, 0, "Compiling"),
        ])
        .unwrap();
    let (seq, before) = store.snapshot().unwrap();
    drop(store);

    let mut store = Store::open(&path).unwrap();
    let recovery = store.recover().unwrap();
    assert_eq!(recovery.before, before);
    let events = recovery.changes;
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].seq, seq + 1);
    let (after, state) = store.snapshot().unwrap();
    assert_eq!(recovery.seq, after);
    assert_eq!(state, fold(before.clone(), events));
    assert_eq!(state.agents[&w.agent].status, AgentStatus::Interrupted);
    assert_eq!(state.agents[&w.agent].process, None);
    assert_eq!(state.agents[&idle.agent], before.agents[&idle.agent]);
    assert!(state.requests.is_empty());

    assert_eq!(texts(&store, w.thread), ["half a sentence", "Compiling"]);
    let items = store.transcript(w.thread, None, 9).unwrap();
    assert!(items.iter().all(|i| !i.streaming));
    let ItemBody::Tool(tool) = &items[1].body else {
        panic!()
    };
    assert_eq!(tool.status, ToolStatus::Cancelled);
    assert_eq!(store.search("sentence", 9).unwrap().len(), 1);
    assert_eq!(store.recover().unwrap().changes, []);
}

/// Run `child_process` below in a process of its own.
fn spawn_child(mode: &str, path: &Path) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_process", "--ignored", "--nocapture"])
        .env("HUSH_STORE_CHILD", mode)
        .env("HUSH_STORE_PATH", path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

/// The nth streamed word. Lengths vary, and one is not ASCII.
fn word(n: usize) -> String {
    format!("{} ", ["a", "bé", "ccc"][n % 3].repeat(n % 7 + 1))
}

#[test]
#[ignore = "not a test: the other process in the tests around it"]
fn child_process() {
    let Ok(mode) = std::env::var("HUSH_STORE_CHILD") else {
        return;
    };
    let opened = Store::open(std::env::var_os("HUSH_STORE_PATH").unwrap());
    if mode == "open" {
        println!(
            "\nresult {}",
            opened.map_or_else(|e| e.to_string(), |_| "opened".into())
        );
        return;
    }
    let mut store = opened.unwrap();
    let w = World::new();
    store.commit(w.setup()).unwrap();
    let id = ItemId::new();
    store.commit(vec![w.text(id, true, "")]).unwrap();
    println!("\nthread {}", w.thread);
    let (mut n, mut len) = (0, 0);
    loop {
        let word = word(n);
        n += 1;
        store.commit(vec![w.delta(id, len, &word)]).unwrap();
        len += word.len();
        println!("stored {len}");
    }
}

#[test]
fn killed_mid_stream_loses_nothing_acknowledged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hush.db");
    let mut child = spawn_child("stream", &path);
    let mut thread = None;
    let mut acknowledged = 0;
    let mut killed = false;
    // Read to the end of the pipe, so that every acknowledgement counts.
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if let Some(id) = line.strip_prefix("thread ") {
            thread = Some(id.parse::<ThreadId>().unwrap());
        } else if let Some(len) = line.strip_prefix("stored ") {
            // The last line may have been cut short by the kill.
            acknowledged = acknowledged.max(len.parse::<usize>().unwrap_or(0));
        }
        if acknowledged > 5_000 && !killed {
            child.kill().unwrap();
            killed = true;
        }
    }
    assert!(!child.wait().unwrap().success());
    assert!(acknowledged > 5_000);

    let mut store = Store::open(&path).unwrap();
    let thread = thread.unwrap();
    let [text] = texts(&store, thread).try_into().unwrap();
    assert!(text.len() >= acknowledged);
    let expected: String = (0..).map(word).take(text.len()).collect();
    assert!(expected.starts_with(&text));
    store.recover().unwrap();
    assert_eq!(texts(&store, thread), [text]);
}

#[test]
fn a_second_daemon_fails_fast() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hush.db");
    let child_says = || {
        let out = spawn_child("open", &path).wait_with_output().unwrap();
        let out = String::from_utf8(out.stdout).unwrap();
        let line = out.lines().find_map(|l| l.strip_prefix("result "));
        line.unwrap().to_owned()
    };
    let w = World::new();
    let mut store = Store::open(&path).unwrap();
    // Even before the first write, and again once there is a log to share.
    assert!(child_says().contains("already running"));
    store.commit(w.setup()).unwrap();
    let start = Instant::now();
    let error = Store::open(&path).unwrap_err();
    assert!(matches!(&error, Error::AlreadyOpen(p) if *p == path));
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "SQLite's own wait"
    );
    assert!(child_says().contains("already running"));

    store.commit(vec![w.task()]).unwrap();
    assert_eq!(store.snapshot().unwrap().1.tasks.len(), 1);
    drop(store);
    assert_eq!(child_says(), "opened");
}

/// `cargo test -p hush-store --release -- --ignored --nocapture speed`
#[test]
#[ignore = "a benchmark"]
fn speed() {
    let dir = tempfile::tempdir().unwrap();
    let w = World::new();
    let mut store = Store::open(dir.path().join("hush.db")).unwrap();
    store.commit(w.setup()).unwrap();
    let rate = |what: &str, n: usize, run: &mut dyn FnMut(usize)| {
        let start = Instant::now();
        (0..n).for_each(run);
        println!("{what}: {:.0}/s", n as f64 / start.elapsed().as_secs_f64());
    };
    rate("commits of one agent update", 2_000, &mut |_| {
        store.commit(vec![w.agent(AgentStatus::Working)]).unwrap();
    });
    rate("commits of one finished 2 kB item", 2_000, &mut |_| {
        let event = w.text(ItemId::new(), false, &"word ".repeat(400));
        store.commit(vec![event]).unwrap();
    });
    let id = ItemId::new();
    store.commit(vec![w.text(id, true, "")]).unwrap();
    rate("deltas, one per commit", 50_000, &mut |n| {
        store.commit(vec![w.delta(id, n * 4, "word")]).unwrap();
    });
    rate("reads of that 200 kB item", 100, &mut |_| {
        store.transcript(w.thread, None, 1).unwrap();
    });
    rate("snapshots", 100, &mut |_| {
        store.snapshot().unwrap();
    });
}
