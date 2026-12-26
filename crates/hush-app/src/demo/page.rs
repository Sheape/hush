use hush_core::{
    ids::{AgentId, MachineId, ThreadId},
    time::Timestamp,
};
use hush_net::client::View;
use hush_protocol::{
    ErrorCode, Failure,
    page::{HISTORY_LIMIT, MAX_BYTES, Page, Revision},
};
use std::{cell::RefCell, collections::BTreeMap};

type Key = (MachineId, ThreadId);
type Revisions = Vec<(Revision, String)>;

thread_local! {
    static PAGES: RefCell<BTreeMap<Key, Revisions>> = RefCell::default();
}

pub(super) fn reset() {
    super::page_media::reset();
    PAGES.with_borrow_mut(BTreeMap::clear);
}

fn key(view: &View, thread: ThreadId) -> Key {
    (view.daemon.as_ref().expect("a demo daemon").machine, thread)
}

pub(super) fn delete(view: &View, thread: ThreadId) {
    super::page_media::delete(key(view, thread));
    PAGES.with_borrow_mut(|pages| pages.remove(&key(view, thread)));
}

pub(super) fn read(view: &View, thread: ThreadId, revision: Option<u64>) -> Result<Page, Failure> {
    PAGES.with_borrow(|pages| {
        let saved = pages.get(&key(view, thread)).map_or(&[][..], Vec::as_slice);
        if saved.is_empty() && revision.unwrap_or(0) == 0 {
            return Ok(Page::default());
        }
        let (selected, markdown) = saved
            .iter()
            .find(|(r, _)| revision.is_none_or(|n| n == r.revision))
            .ok_or_else(|| Failure::new(ErrorCode::NotFound, "That page revision is gone."))?;
        let history = saved.iter().map(|(r, _)| *r).collect();
        Ok(selected.page(markdown.clone(), history))
    })
}

pub(super) fn save(
    view: &View,
    thread: ThreadId,
    base: u64,
    markdown: String,
    agent: Option<AgentId>,
) -> Result<Page, Failure> {
    if markdown.len() > MAX_BYTES {
        return Err(Failure::new(
            ErrorCode::Invalid,
            "Shorten the page to 256 KiB or less.",
        ));
    }
    if let Some(id) = agent
        && view
            .state
            .agents
            .get(&id)
            .is_none_or(|a| a.thread != thread)
    {
        return Err(Failure::new(
            ErrorCode::Invalid,
            "Choose an agent from this thread.",
        ));
    }
    PAGES.with_borrow_mut(|pages| {
        let saved = pages.entry(key(view, thread)).or_default();
        if saved.first().map_or(0, |(r, _)| r.revision) != base {
            return Err(Failure::new(
                ErrorCode::Outdated,
                "The page changed. Review the latest revision before saving.",
            ));
        }
        let revision = Revision {
            revision: base + 1,
            agent,
            updated_at: Timestamp::now(),
        };
        super::page_media::retain(key(view, thread), revision.revision, &markdown)?;
        saved.insert(0, (revision, markdown));
        saved.truncate(HISTORY_LIMIT);
        Ok(())
    })?;
    read(view, thread, None)
}
