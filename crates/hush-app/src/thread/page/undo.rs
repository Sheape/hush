use super::{ThreadPage, document::BlockId, merge::merge};
use crate::toast;
use gpui_kit::*;
use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, Instant},
};

const STEPS: usize = 200;
const BYTES: usize = 4 * 1024 * 1024;
const PAUSE: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    Nowhere,
    Words(usize, Range<usize>),
    Blocks(usize, usize),
}

struct Step {
    text: SharedString,
    spot: Spot,
    before_remote: Option<SharedString>,
}

impl Step {
    fn bytes(&self) -> usize {
        self.text.len() + self.before_remote.as_ref().map_or(0, |text| text.len())
    }
}

#[derive(Default)]
pub struct Past {
    back: VecDeque<Step>,
    forth: VecDeque<Step>,
    typing: Option<(BlockId, Instant)>,
    pending: Option<Task<()>>,
}

impl Past {
    fn trim(&mut self) {
        let mut bytes = self
            .back
            .iter()
            .chain(&self.forth)
            .map(Step::bytes)
            .sum::<usize>();
        while self.back.len() + self.forth.len() > STEPS || bytes > BYTES {
            let distant = if self.back.len() >= self.forth.len() {
                &mut self.back
            } else {
                &mut self.forth
            };
            let Some(step) = distant.pop_front() else {
                break;
            };
            bytes -= step.bytes();
        }
    }

    fn stacks(&mut self, back: bool) -> (&mut VecDeque<Step>, &mut VecDeque<Step>) {
        if back {
            (&mut self.back, &mut self.forth)
        } else {
            (&mut self.forth, &mut self.back)
        }
    }
}

impl ThreadPage {
    fn step(&self, spot: Spot) -> Step {
        Step {
            text: self.text.clone(),
            spot,
            before_remote: None,
        }
    }

    pub(super) fn hold(&mut self, spot: Spot) {
        let step = self.step(spot);
        self.past.pending = None;
        self.past.typing = None;
        self.past.forth.clear();
        self.past.back.push_back(step);
        self.past.trim();
    }

    pub(super) fn hold_typing(&mut self, id: BlockId, typed: bool, spot: Spot, cx: &App) {
        let now = cx.background_executor().now();
        let goes_on = typed
            && self
                .past
                .typing
                .is_some_and(|(block, at)| block == id && now - at < PAUSE);
        if !goes_on {
            self.hold(spot);
        }
        self.past.typing = typed.then_some((id, now));
    }

    pub(super) fn heard(&mut self, new: SharedString) {
        self.past.pending = None;
        self.past.typing = None;
        for stack in [&mut self.past.back, &mut self.past.forth] {
            if let Some(step) = stack.back_mut() {
                let base = step.before_remote.get_or_insert_with(|| self.text.clone());
                if *base == new {
                    step.before_remote = None;
                }
            }
        }
        self.past.trim();
    }

    pub(super) fn can_undo(&self) -> (bool, bool) {
        (!self.past.back.is_empty(), !self.past.forth.is_empty())
    }

    pub(super) fn undo(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_writing(cx) || self.theirs.is_some() || self.past.pending.is_some() {
            return;
        }
        let Some(step) = self.past.stacks(back).0.back() else {
            return;
        };
        let target = step.text.clone();
        let base = step.before_remote.clone();
        self.past.typing = None;
        let Some(base) = base else {
            return self.restore_step(back, Some(target), window, cx);
        };
        let current = self.text.clone();
        let work = cx.background_spawn(async move {
            let merged = merge(&base, &target, &current).ok().map(SharedString::from);
            (current, merged)
        });
        self.past.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let (current, merged) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.past.pending = None;
                if this.text == current && this.is_writing(cx) && this.theirs.is_none() {
                    this.restore_step(back, merged, window, cx);
                }
            });
        }));
    }

    fn restore_step(
        &mut self,
        back: bool,
        text: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.step(self.spot(cx));
        let (from, to) = self.past.stacks(back);
        let Some(step) = from.pop_back() else { return };
        if text.as_ref() != Some(&step.text)
            && let Some(next) = from.back_mut()
        {
            next.before_remote.get_or_insert(step.text);
        }
        let Some(text) = text else {
            self.past.trim();
            cx.notify();
            let why =
                "Someone else changed the same words since. The history has the older version.";
            return toast::failed(why, cx);
        };
        if text != now.text {
            to.push_back(now);
        }
        self.past.trim();
        self.menu = None;
        self.dismiss_link(cx);
        self.doc.adopt(&text);
        self.text = text;
        self.refresh(window, cx);
        self.text_changed(window, cx);
        self.go_to(step.spot, window, cx);
    }
}
