//! Finding messages, by asking every daemon that is online.

use super::Sidebar;
use crate::fleet::FleetExt as _;
use gpui_kit::*;
use hush_core::ids::{ItemId, ThreadId};
use hush_protocol::{Request, Response, SearchHit};
use std::{collections::HashMap, ops::Range, time::Duration};

/// Titles are filtered at once. For messages wait until the typing pauses.
const PAUSE: Duration = Duration::from_millis(250);
/// One letter is in every message.
const SHORTEST: usize = 2;
/// One long thread must not push out all others.
const PER_THREAD: usize = 3;

#[derive(Default)]
pub struct Search {
    /// Best first, those of the daemon that answered first before the others'.
    pub hits: Vec<Hit>,
    asking: bool,
    /// The daemons that did not answer.
    failed: usize,
    task: Option<Task<()>>,
}

pub struct Hit {
    pub thread: ThreadId,
    pub item: ItemId,
    pub snippet: SharedString,
    /// Where the words that were searched for are in the snippet.
    pub marks: Vec<Range<usize>>,
}

impl Search {
    /// Whether messages are searched at all, or the text is too short for it.
    pub fn is_on(&self) -> bool {
        self.task.is_some()
    }

    pub fn thread_of(&self, item: ItemId) -> Option<ThreadId> {
        let hit = self.hits.iter().find(|hit| hit.item == item)?;
        Some(hit.thread)
    }

    pub fn heading(&self, titles: bool) -> &'static str {
        match (self.hits.is_empty(), self.asking, self.failed) {
            (true, true, _) => "Searching messages",
            (true, false, 0) if titles => "No message matches",
            (true, false, 0) => "No thread or message matches",
            (_, false, 1..) => "In messages, not all machines answered",
            _ => "In messages",
        }
    }
}

/// Search the transcripts for `text`. What was found before stays until there is
/// something new, so that the list does not blink with every letter.
pub fn start(sidebar: &mut Sidebar, text: &str, cx: &mut Context<Sidebar>) {
    if text.chars().count() < SHORTEST {
        sidebar.search = Search::default();
        return;
    }
    let text = text.to_string();
    let search = &mut sidebar.search;
    search.asking = true;
    search.task = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(PAUSE).await;
        let Ok(answers) = this.update(cx, |_, cx| {
            let daemons = cx.daemons();
            let online: Vec<_> = (daemons.read(cx).list().iter())
                .filter(|daemon| daemon.is_online())
                .map(|daemon| daemon.id)
                .collect();
            let ask = |id| cx.call(id, Request::Search { text: text.clone() });
            online.into_iter().map(ask).collect::<Vec<_>>()
        }) else {
            return;
        };
        let words: Vec<String> = text
            .to_lowercase()
            .split_whitespace()
            .map(Into::into)
            .collect();
        let (mut fresh, mut failed, last) = (true, 0, answers.len());
        if answers.is_empty() {
            let _ = this.update(cx, |this, cx| this.found(Vec::new(), true, 0, true, cx));
        }
        for (n, answer) in answers.into_iter().enumerate() {
            let hits = match answer.await {
                Ok(Response::SearchHits { hits }) => tidy(hits, &words),
                _ => {
                    failed += 1;
                    Vec::new()
                }
            };
            let done = n + 1 == last;
            if this
                .update(cx, |this, cx| this.found(hits, fresh, failed, done, cx))
                .is_err()
            {
                return;
            }
            fresh = false;
        }
    }));
}

impl Sidebar {
    fn found(
        &mut self,
        hits: Vec<Hit>,
        fresh: bool,
        failed: usize,
        done: bool,
        cx: &mut Context<Self>,
    ) {
        if fresh {
            self.search.hits.clear();
        }
        self.search.hits.extend(hits);
        self.search.failed = failed;
        self.search.asking = !done;
        self.lay_out(cx);
    }
}

fn tidy(hits: Vec<SearchHit>, words: &[String]) -> Vec<Hit> {
    let mut of_thread: HashMap<ThreadId, usize> = HashMap::new();
    let few = |hit: &SearchHit| {
        let n = of_thread.entry(hit.thread).or_default();
        *n += 1;
        *n <= PER_THREAD
    };
    let hits = hits.into_iter().filter(few);
    hits.map(|hit| {
        let snippet = hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
        Hit {
            thread: hit.thread,
            item: hit.item,
            marks: marks(&snippet, words),
            snippet: snippet.into(),
        }
    })
    .collect()
}

/// Where `words`, which are in lower case, begin a word of `text`. In order and apart.
pub fn marks(text: &str, words: &[String]) -> Vec<Range<usize>> {
    let mut marks: Vec<Range<usize>> = Vec::new();
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let begins = !before.is_alphanumeric() && c.is_alphanumeric();
        before = c;
        if !begins {
            continue;
        }
        let longest = words
            .iter()
            .filter_map(|word| starts(&text[at..], word))
            .max();
        if let Some(length) = longest
            && marks.last().is_none_or(|last| last.end <= at)
        {
            marks.push(at..at + length);
        }
    }
    marks
}

/// How many bytes of `text` are `word`, whatever the case, if it starts with it.
fn starts(text: &str, word: &str) -> Option<usize> {
    let mut left = word.chars();
    let mut next = left.next()?;
    for (at, c) in text.char_indices() {
        for c in c.to_lowercase() {
            if c != next {
                return None;
            }
            match left.next() {
                Some(c) => next = c,
                None => return Some(at + text[at..].chars().next()?.len_utf8()),
            }
        }
    }
    None
}
