//! Which rows a transcript has, and what must change on screen when it does. No
//! drawing here: this runs for every update of a transcript of any length.

use super::social::Replies;
use hush_core::{
    ids::{AgentId, ItemId},
    transcript::{Item, ItemBody, ToolClass, ToolStatus},
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

/// Finished steps in a row that fold into one line. Fewer would hide more than they save.
const FOLD: u16 = 3;

/// Characters of a one-line summary that can be on screen.
const LINE: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: Key,
    pub what: What,
    /// The first of several by the same author, so it says who that is.
    pub opens: bool,
    /// Space above, in pixels.
    pub gap: u8,
    /// Differs when the row has to be drawn again.
    pub print: usize,
    /// The same for what stands below a message: reactions and replies.
    pub notes: u64,
}

/// Rows are in the order of their keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub item: ItemId,
    /// Shown below the line of its unfolded run.
    pub inside: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Item,
    /// Finished steps, starting with the item of the key.
    Run(Run),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Run {
    pub steps: u16,
    pub failed: u16,
    pub open: bool,
    /// How many of each [`ToolClass`], in the order of [`CLASSES`].
    pub classes: [u16; 8],
}

pub const CLASSES: [ToolClass; 8] = [
    ToolClass::Read,
    ToolClass::Search,
    ToolClass::Command,
    ToolClass::Edit,
    ToolClass::Web,
    ToolClass::Mcp,
    ToolClass::Agent,
    ToolClass::Other,
];

/// What the reader unfolded.
#[derive(Debug, Default, Clone)]
pub struct Unfolded {
    /// Runs, by any of their items: loading older items can move a run's start.
    pub runs: HashSet<ItemId>,
    /// Items shown in full.
    pub items: HashSet<ItemId>,
    /// Items the reader unfolded while they stood alone. They never disappear into a
    /// run afterwards, which would move the text from under the reader's eyes.
    pub touched: HashSet<ItemId>,
}

/// Who a row is by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Author {
    User,
    Agent(AgentId),
}

fn author(item: &Item) -> Author {
    match item.body {
        ItemBody::Prompt { from: None, .. } => Author::User,
        ItemBody::Prompt { from: Some(a), .. } => Author::Agent(a),
        _ => Author::Agent(item.agent),
    }
}

/// Whether an item belongs to what `agent` was told, said and did.
pub fn concerns(item: &Item, agent: AgentId) -> bool {
    item.agent == agent || author(item) == Author::Agent(agent)
}

fn can_fold(item: &Item) -> bool {
    match &item.body {
        ItemBody::Tool(call) => call.status != ToolStatus::Running,
        ItemBody::Reasoning { .. } => !item.streaming,
        _ => false,
    }
}

/// One-line rows stand closer together than text.
fn is_step(item: &Item) -> bool {
    matches!(
        item.body,
        ItemBody::Tool(_) | ItemBody::Reasoning { .. } | ItemBody::AgentStarted { .. }
    )
}

fn print(item: &Item, unfolded: &Unfolded) -> usize {
    let full = unfolded.items.contains(&item.id);
    let size = match &item.body {
        ItemBody::Text { text } => text.len(),
        ItemBody::Prompt { text, .. } | ItemBody::Notice { text, .. } => text.len(),
        ItemBody::Reasoning { text } if full => text.len(),
        ItemBody::Reasoning { text } => text.len().min(LINE),
        ItemBody::Tool(call) => {
            let hidden = call.output.len() + call.diff.as_ref().map_or(0, String::len);
            let changes = usize::from(call.diff.is_some()) << 4 | call.status as usize;
            (call.title.len() + if full { hidden } else { 0 }) << 5 | changes
        }
        ItemBody::Plan { steps } => steps.iter().fold(0usize, |sum, s| {
            sum.wrapping_mul(31)
                .wrapping_add(s.text.len() * 3 + s.state as usize)
        }),
        ItemBody::AgentStarted { .. } => 0,
    };
    size << 2 | usize::from(full) << 1 | usize::from(item.streaming)
}

fn notes(item: &Item, replies: &HashMap<ItemId, Replies>) -> u64 {
    let given = item.reactions.iter().fold(0, |all, r| all | 1 << *r as u32);
    let replies = replies.get(&item.id);
    let (count, by) = replies.map_or((0, 0), |r| (r.count, r.by.len()));
    given | u64::from(count) << 8 | (by as u64) << 40
}

/// The rows for `items`, which must be in the order of their ids.
pub fn rows<'a>(
    items: impl Iterator<Item = &'a Item>,
    unfolded: &Unfolded,
    replies: &HashMap<ItemId, Replies>,
    previous: usize,
) -> Vec<Row> {
    let mut rows = Rows {
        rows: Vec::with_capacity(previous.max(items.size_hint().0)),
        last: None,
        unfolded,
        replies,
    };
    let mut run: Vec<&Item> = Vec::new();
    for item in items {
        let goes_on = run.last().is_some_and(|last| last.agent == item.agent);
        let folded = can_fold(item);
        if !folded || !goes_on {
            rows.finish(&mut run);
        }
        if folded {
            run.push(item);
        } else {
            rows.push(item, false);
        }
    }
    rows.finish(&mut run);
    rows.rows
}

struct Rows<'a> {
    rows: Vec<Row>,
    /// Author of the last row, and whether it was a step.
    last: Option<(Author, bool)>,
    unfolded: &'a Unfolded,
    replies: &'a HashMap<ItemId, Replies>,
}

impl Rows<'_> {
    fn finish(&mut self, items: &mut Vec<&Item>) {
        let mut run = Run::default();
        for item in &*items {
            if let ItemBody::Tool(call) = &item.body {
                run.steps += 1;
                run.failed += u16::from(call.status == ToolStatus::Failed);
                let at = CLASSES.iter().position(|c| *c == call.class);
                run.classes[at.expect("every class is listed")] += 1;
            }
        }
        let any = |set: &HashSet<ItemId>| {
            !set.is_empty() && items.iter().any(|item| set.contains(&item.id))
        };
        run.open = any(&self.unfolded.runs);
        if run.steps < FOLD || any(&self.unfolded.touched) {
            items.iter().for_each(|item| self.push(item, false));
        } else {
            let first = items[0];
            let open = run.open;
            let (opens, gap) = self.follow(first);
            self.rows.push(Row {
                key: Key {
                    item: first.id,
                    inside: false,
                },
                what: What::Run(run),
                opens,
                gap,
                print: 0,
                notes: 0,
            });
            if open {
                items.iter().for_each(|item| self.push(item, true));
            }
        }
        items.clear();
    }

    fn push(&mut self, item: &Item, inside: bool) {
        let (opens, gap) = self.follow(item);
        self.rows.push(Row {
            key: Key {
                item: item.id,
                inside,
            },
            what: What::Item,
            opens,
            gap,
            print: print(item, self.unfolded),
            notes: notes(item, self.replies),
        });
    }

    /// How an item's row stands to the one before it.
    fn follow(&mut self, item: &Item) -> (bool, u8) {
        let now = (author(item), is_step(item));
        let last = self.last.replace(now);
        // A message names its sender and its receiver, whoever spoke before.
        let message = matches!(item.body, ItemBody::Prompt { .. });
        let opens = message || last.is_none_or(|last| last.0 != now.0);
        let gap = match last {
            None => 0,
            Some(_) if opens => 26,
            Some((_, true)) if now.1 => 2,
            Some(_) => 10,
        };
        (opens, gap)
    }
}

/// How to bring a list in line. Apply in order: positions count what came before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Replace { rows: Range<usize>, with: usize },
    Redraw(usize),
}

/// The fewest changes that make `old` into `new`, so that rows the reader looks at
/// stay where they are.
pub fn changes(old: &[Row], new: &[Row]) -> Vec<Change> {
    let mut changes = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        let (gone_from, new_from) = (i, j);
        loop {
            match (old.get(i), new.get(j)) {
                (Some(a), Some(b)) if a.key == b.key => break,
                (Some(a), Some(b)) if a.key < b.key => i += 1,
                (Some(_), None) => i += 1,
                (_, Some(_)) => j += 1,
                (None, None) => break,
            }
        }
        let (gone, with) = (i - gone_from, j - new_from);
        if gone + with > 0 {
            changes.push(Change::Replace {
                rows: new_from..new_from + gone,
                with,
            });
        }
        while let (Some(a), Some(b)) = (old.get(i), new.get(j)) {
            if a.key != b.key {
                break;
            }
            if a != b {
                changes.push(Change::Redraw(j));
            }
            (i, j) = (i + 1, j + 1);
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use hush_core::{
        ids::ThreadId,
        time::Timestamp,
        transcript::{PlanStep, StepState, ToolCall},
    };
    use proptest::{collection::vec, prelude::*};
    use uuid::Uuid;

    fn id(n: usize) -> Uuid {
        Uuid::from_u128(n as u128 + 1)
    }

    fn body(kind: u8, agent: usize) -> (ItemBody, bool) {
        let tool = |status, class| {
            ItemBody::Tool(ToolCall {
                call_id: String::new(),
                name: String::new(),
                class,
                title: "cargo test".into(),
                input: serde_json::Value::Null,
                output: String::new(),
                diff: None,
                status,
                exit_code: None,
            })
        };
        let prompt = |from| ItemBody::Prompt {
            text: "Hello".into(),
            from,
            images: Vec::new(),
        };
        let text = String::from("Some text");
        match kind {
            0 => (prompt(None), false),
            1 => (prompt(Some(id(1000 + (agent + 1) % 3).into())), false),
            2 => (ItemBody::Text { text }, false),
            3 => (ItemBody::Text { text }, true),
            4 => (ItemBody::Reasoning { text }, false),
            5 => (tool(ToolStatus::Running, ToolClass::Command), true),
            6 => (tool(ToolStatus::Failed, ToolClass::Command), false),
            7 => (
                ItemBody::Plan {
                    steps: vec![
                        PlanStep {
                            text,
                            state: StepState::Pending
                        };
                        20
                    ],
                },
                false,
            ),
            _ => (tool(ToolStatus::Ok, ToolClass::Read), false),
        }
    }

    /// Mostly finished tools, so that there are runs.
    fn items() -> impl Strategy<Value = Vec<Item>> {
        vec((0u8..20, 0usize..3, any::<bool>()), 0..60).prop_map(|parts| {
            let parts = parts.into_iter().enumerate();
            // Some ids are missing: other agents' items, or ones not loaded.
            let kept = parts.filter(|(n, (.., keep))| *keep || n % 5 > 0);
            kept.map(|(n, (kind, agent, _))| {
                let (body, streaming) = body(kind, agent);
                Item {
                    id: id(n).into(),
                    agent: id(1000 + agent).into(),
                    thread: ThreadId::from(id(0)),
                    turn: None,
                    at: Timestamp(0),
                    started_at: None,
                    ended_at: None,
                    reactions: Vec::new(),
                    reply_to: None,
                    streaming,
                    body,
                }
            })
            .collect()
        })
    }

    fn unfolded() -> impl Strategy<Value = Unfolded> {
        let ids = || vec(0usize..60, 0..4);
        (ids(), ids(), ids()).prop_map(|(runs, items, touched)| {
            let set = |ids: Vec<usize>| ids.into_iter().map(|n| id(n).into()).collect();
            Unfolded {
                runs: set(runs),
                items: set(items),
                touched: set(touched),
            }
        })
    }

    proptest! {
        #[test]
        fn every_item_is_shown_or_counted_once(items in items(), unfolded in unfolded()) {
            let rows = rows(items.iter(), &unfolded, &HashMap::new(), 0);
            prop_assert!(rows.is_sorted_by(|a, b| a.key < b.key));
            let item = |id: ItemId| items.iter().position(|i| i.id == id).unwrap();
            let mut next = 0;
            for (at, row) in rows.iter().enumerate() {
                match &row.what {
                    What::Item => {
                        prop_assert_eq!(item(row.key.item), next);
                        next += 1;
                    }
                    What::Run(run) => {
                        prop_assert_eq!(item(row.key.item), next);
                        prop_assert!(run.steps >= FOLD);
                        prop_assert_eq!(run.classes.iter().sum::<u16>(), run.steps);
                        let end = rows.get(at + 1).map_or(items.len(), |r| item(r.key.item));
                        prop_assert_eq!(run.open, end == next);
                        let hidden = &items[next..end];
                        prop_assert!(hidden.iter().all(|i| i.agent == items[next].agent));
                        prop_assert!(hidden.iter().all(can_fold));
                        if !run.open {
                            next = end;
                        }
                    }
                }
            }
            prop_assert_eq!(next, items.len());
        }

        #[test]
        fn a_face_is_shown_once_per_turn_to_speak(items in items()) {
            let rows = rows(items.iter(), &Unfolded::default(), &HashMap::new(), 0);
            let by = |row: &Row| author(items.iter().find(|i| i.id == row.key.item).unwrap());
            for pair in rows.windows(2) {
                prop_assert!(pair[1].opens || by(&pair[0]) == by(&pair[1]));
            }
            prop_assert!(rows.first().is_none_or(|row| row.opens));
        }

        #[test]
        fn changes_lead_from_any_rows_to_any_others(
            before in items(),
            after in items(),
            folds in (unfolded(), unfolded()),
        ) {
            let old = rows(before.iter(), &folds.0, &HashMap::new(), 0);
            let new = rows(after.iter(), &folds.1, &HashMap::new(), old.len());
            let mut list = old.clone();
            for change in changes(&old, &new) {
                match change {
                    Change::Replace { rows, with } => {
                        let start = rows.start;
                        // What is put in at the wrong place, or not needed, shows below.
                        drop(list.splice(rows, new[start..start + with].iter().cloned()));
                    }
                    Change::Redraw(at) => {
                        prop_assert_eq!(list[at].key, new[at].key);
                        list[at] = new[at].clone();
                    }
                }
            }
            prop_assert_eq!(list, new);
        }
    }
}
