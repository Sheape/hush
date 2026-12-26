//! What the user has written and not sent, per thread. Kept outside the composer, so
//! that it survives leaving the thread, closing the app and a message that could not be
//! sent.

use super::images::Picture;
use crate::prefs;
use gpui_kit::*;
use std::{collections::BTreeMap, time::Duration};

/// Text is saved under the preference `drafts` once the user pauses.
const PAUSE: Duration = Duration::from_millis(500);
/// Older drafts are dropped. Keys are thread ids, which sort by age.
const KEPT: usize = 50;

#[derive(Debug, Default, Clone)]
pub struct Draft {
    pub text: String,
    /// Not saved, only kept while the app runs.
    pub images: Vec<Picture>,
    /// Why it came back instead of being sent.
    pub problem: Option<SharedString>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }
}

/// A message was not sent, and is back in the draft of this thread.
pub struct Returned(pub String);

pub struct Drafts {
    drafts: BTreeMap<String, Draft>,
    saving: Option<Task<()>>,
}

impl EventEmitter<Returned> for Drafts {}

struct GlobalDrafts(Entity<Drafts>);
impl Global for GlobalDrafts {}

pub(super) fn init(cx: &mut App) {
    let saved: BTreeMap<String, String> = prefs::get("drafts", cx);
    let draft = |(key, text)| {
        let draft = Draft {
            text,
            ..Draft::default()
        };
        (key, draft)
    };
    let drafts = cx.new(|_| Drafts {
        drafts: saved.into_iter().map(draft).collect(),
        saving: None,
    });
    cx.set_global(GlobalDrafts(drafts));
}

pub fn drafts(cx: &App) -> Entity<Drafts> {
    cx.global::<GlobalDrafts>().0.clone()
}

pub fn get(key: &str, cx: &App) -> Draft {
    drafts(cx)
        .read(cx)
        .drafts
        .get(key)
        .cloned()
        .unwrap_or_default()
}

pub fn set(key: &str, draft: Draft, cx: &mut App) {
    drafts(cx).update(cx, |this, cx| this.set(key, draft, cx));
}

/// Give a message back that was not sent, before whatever was written since. Its problem
/// says why.
pub fn give_back(key: &str, sent: Draft, cx: &mut App) {
    drafts(cx).update(cx, |this, cx| {
        let since = this.drafts.remove(key).unwrap_or_default();
        let mut text = sent.text;
        if !since.text.trim().is_empty() {
            text = format!("{text}\n\n{}", since.text);
        }
        let images = sent.images.into_iter().chain(since.images).collect();
        let draft = Draft {
            text,
            images,
            problem: sent.problem,
        };
        this.set(key, draft, cx);
        cx.emit(Returned(key.to_string()));
    });
}

impl Drafts {
    fn set(&mut self, key: &str, draft: Draft, cx: &mut Context<Self>) {
        if draft.is_empty() {
            self.drafts.remove(key);
        } else {
            self.drafts.insert(key.to_string(), draft);
        }
        while self.drafts.len() > KEPT {
            self.drafts.pop_first();
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                let drafts = this
                    .drafts
                    .iter()
                    .filter(|(_, d)| !d.text.trim().is_empty());
                let texts: BTreeMap<_, _> = drafts.map(|(key, d)| (key, &d.text)).collect();
                prefs::set("drafts", &texts, cx);
            });
        }));
    }
}
