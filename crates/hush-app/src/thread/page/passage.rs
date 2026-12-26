//! A passage of the page someone was asked about, and what they answered. Both are read
//! back from the thread's messages, so nothing about them has to be stored.

use hush_core::{
    ids::{AgentId, ItemId},
    time::Timestamp,
    transcript::{Item, ItemBody},
};
use std::{collections::BTreeSet, ops::Range};

const ABOUT: &str = "About this thread's page, revision ";
const ANSWER: &str = "If you suggest other words, ";
const NAME: &str = "passage";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    pub revision: u64,
    /// Where it starts, both counted from 1, the column in characters.
    pub line: usize,
    pub column: usize,
    pub text: String,
}

impl Passage {
    pub fn new(revision: u64, page: &str, range: Range<usize>) -> Option<Self> {
        let text = page.get(range.clone())?.to_string();
        let before = &page[..range.start];
        let line = before.rfind('\n').map_or(0, |at| at + 1);
        Some(Self {
            revision,
            line: before.matches('\n').count() + 1,
            column: before[line..].chars().count() + 1,
            text,
        })
    }

    pub fn place(&self) -> String {
        match self.text.trim_end_matches('\n').matches('\n').count() {
            0 => format!("line {}", self.line),
            more => format!("lines {} to {}", self.line, self.line + more),
        }
    }

    /// All the agent gets: this passage and how to answer. What the user asks follows.
    pub fn prompt(&self) -> String {
        let (revision, line, column) = (self.revision, self.line, self.column);
        let quoted: Vec<String> = self
            .text
            .split('\n')
            .map(|line| match line {
                "" => ">".into(),
                line => format!("> {line}"),
            })
            .collect();
        let longest = self.text.split(|c| c != '`').map(str::len).max();
        let fence = "`".repeat(longest.unwrap_or(0).max(2) + 1);
        format!(
            "{ABOUT}{revision}, line {line}, column {column}:\n\n{}\n\n{ANSWER}answer with the \
             whole new passage in a block that starts with {fence}{NAME} and ends with {fence}.",
            quoted.join("\n")
        )
    }

    /// The first passage in a message, and what follows it.
    fn read(message: &str) -> Option<(Self, &str)> {
        let (_, message) = message.split_once(ABOUT)?;
        let (place, rest) = message.split_once(":\n\n")?;
        let (revision, place) = place.split_once(", line ")?;
        let (line, column) = place.split_once(", column ")?;
        let (quoted, rest) = rest.split_once(&format!("\n\n{ANSWER}"))?;
        let text: Option<Vec<&str>> = quoted
            .split('\n')
            .map(|line| line.strip_prefix("> ").or_else(|| line.strip_prefix('>')))
            .collect();
        let passage = Self {
            revision: revision.parse().ok()?,
            line: line.parse().ok()?,
            column: column.parse().ok()?,
            text: text?.join("\n"),
        };
        Some((
            passage,
            rest.split_once("\n\n").map_or("", |(_, rest)| rest),
        ))
    }

    /// Where it is on the page now. `None` if its words changed, or if they moved and
    /// stand there more than once: then nobody can say which ones were meant.
    pub fn find(&self, page: &str) -> Option<Range<usize>> {
        if self.text.is_empty() {
            return None;
        }
        let start = self.start(page);
        if let Some(at) = start.filter(|at| page[*at..].starts_with(&self.text)) {
            return Some(at..at + self.text.len());
        }
        let at = page.find(&self.text)?;
        (page.rfind(&self.text) == Some(at)).then_some(at..at + self.text.len())
    }

    fn start(&self, page: &str) -> Option<usize> {
        let above = self.line.checked_sub(1)?;
        let line = match above.checked_sub(1) {
            None => 0,
            Some(nth) => page.match_indices('\n').nth(nth)?.0 + 1,
        };
        let words = page[line..].split('\n').next()?;
        let mut starts = words.char_indices().map(|(at, _)| at).chain([words.len()]);
        Some(line + starts.nth(self.column.checked_sub(1)?)?)
    }
}

/// A message about passages as the user means it, without what tells the agent how to
/// answer: each passage with its place, and then the user's own words.
pub fn asked(message: &str) -> Option<(Vec<Passage>, &str)> {
    let mut rest = message;
    let mut passages = Vec::new();
    while rest.starts_with(ABOUT)
        && let Some((passage, after)) = Passage::read(rest)
    {
        passages.push(passage);
        rest = after;
    }
    (!passages.is_empty()).then_some((passages, rest.trim()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// The message, and which of its passages this is.
    pub id: (ItemId, usize),
    pub agent: AgentId,
    pub passage: Passage,
    pub asked: String,
    pub answer: Answer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Waiting,
    /// The agent stopped without a word.
    None,
    /// It said something, but gave no other words for the passage.
    Said(ItemId),
    Suggests {
        text: String,
        at: Timestamp,
    },
}

/// What was asked about the page and what came of it, oldest first.
pub fn questions(items: &[Item], works: impl Fn(AgentId) -> bool) -> Vec<Question> {
    let mut asked: Vec<Question> = Vec::new();
    for item in items {
        match &item.body {
            ItemBody::Prompt {
                text, from: None, ..
            } => asked.extend(read(item, text)),
            ItemBody::Text { text } if !item.streaming => {
                let Some(open) = last_of(&mut asked, item.agent) else {
                    continue;
                };
                if open
                    .iter()
                    .any(|q| matches!(q.answer, Answer::Suggests { .. }))
                {
                    continue;
                }
                let new = suggestions(text);
                // With fewer answers than passages nobody can say which is for which.
                let clear = new.len() == open.len();
                for (question, at) in open.iter_mut().zip(0..) {
                    let new = new.get(at).filter(|_| clear);
                    question.answer = match new.map(|new| fit(new, &question.passage.text)) {
                        Some(text) if text != question.passage.text => {
                            Answer::Suggests { text, at: item.at }
                        }
                        _ => Answer::Said(item.id),
                    };
                }
            }
            _ => {}
        }
    }
    // Only the last question can be what an agent is working on.
    let agents: BTreeSet<AgentId> = asked.iter().map(|q| q.agent).collect();
    for agent in agents.into_iter().filter(|agent| works(*agent)) {
        for question in last_of(&mut asked, agent).into_iter().flatten() {
            if !matches!(question.answer, Answer::Suggests { .. }) {
                question.answer = Answer::Waiting;
            }
        }
    }
    asked
}

fn read(item: &Item, message: &str) -> Vec<Question> {
    let mut rest = message;
    let mut passages = Vec::new();
    while let Some((passage, after)) = Passage::read(rest) {
        passages.push(passage);
        rest = after;
    }
    let question = |(at, passage)| Question {
        id: (item.id, at),
        agent: item.agent,
        passage,
        asked: rest.trim().to_string(),
        answer: Answer::None,
    };
    passages.into_iter().enumerate().map(question).collect()
}

/// The passages of the last message to an agent that has any.
fn last_of(asked: &mut [Question], agent: AgentId) -> Option<&mut [Question]> {
    let last = asked.iter().rposition(|q| q.agent == agent)?;
    let first = last - asked[last].id.1;
    Some(&mut asked[first..=last])
}

/// The blocks named `passage` in an answer, as far as they are complete.
fn suggestions(answer: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut open: Option<(usize, Vec<&str>)> = None;
    for line in answer.lines() {
        let words = line.trim();
        let name = words.trim_start_matches('`');
        let ticks = words.len() - name.len();
        match &mut open {
            Some((fence, lines)) if ticks >= *fence && name.is_empty() => {
                found.push(lines.join("\n"));
                open = None;
            }
            Some((_, lines)) => lines.push(line),
            None if ticks >= 3 && name.trim() == NAME => open = Some((ticks, Vec::new())),
            None => {}
        }
    }
    found
}

/// A block cannot say whether its passage ended with a line break.
fn fit(new: &str, old: &str) -> String {
    match old.ends_with('\n') {
        true => format!("{new}\n"),
        false => new.to_string(),
    }
}
