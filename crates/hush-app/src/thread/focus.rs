use super::handoff::{Ghost, Handoff};
use crate::{
    fleet::FleetExt as _,
    nav::{self, Route, Spot},
    ui::is_touch,
};
use gpui_kit::{Context, Pixels, WeakEntity};
use hush_core::ids::{AgentId, ItemId, RequestId, ThreadId};

/// How the user looks at a thread.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum View {
    #[default]
    Chat,
    Map,
    Page,
}

/// What of a thread the user is looking at, and whom they talk to. The thread view, its
/// composer and its side panel share one: observe it, and change it with its methods.
#[derive(Default)]
pub struct Focused {
    /// `None` is everyone; the composer then talks to the thread's lead.
    pub agent: Option<AgentId>,
    pub view: View,
    /// The message whose side conversation is open beside the chat.
    pub talk: Option<ItemId>,
    /// The task that is being handed to someone, in the side panel.
    pub(crate) hand: Option<Handoff>,
    pub(super) carried: Option<WeakEntity<Ghost>>,
    /// What the composer covers of the lower end of every view.
    pub room: Pixels,
    pub(super) pending_item: Option<ItemId>,
    pub(crate) pending_request: Option<RequestId>,
    /// The latest item when the user left the chat.
    pub(super) read_to: Option<ItemId>,
}

impl Focused {
    pub(crate) fn new(thread: ThreadId, cx: &mut Context<Self>) -> Self {
        let mut this = Self::default();
        this.show_spot(thread, cx);
        this
    }

    pub(crate) fn show_spot(&mut self, thread: ThreadId, cx: &mut Context<Self>) -> bool {
        let Some(spot) = nav::take_spot(thread, cx) else {
            return false;
        };
        self.view = View::Chat;
        self.hand = None;
        self.talk = None;
        (self.agent, self.pending_item, self.pending_request) = match spot {
            Spot::Agent(agent) => (Some(agent), None, None),
            Spot::Item(item) => (None, Some(item), None),
            Spot::Request(id) => {
                let agent = cx
                    .fleet()
                    .thread_requests(thread)
                    .find(|r| r.id == id)
                    .map(|r| r.agent);
                (agent, None, Some(id))
            }
        };
        cx.notify();
        true
    }

    pub(super) fn reveal_reply(&mut self, head: ItemId, cx: &mut Context<Self>) {
        self.pending_item = Some(head);
        self.talk = Some(head);
        self.hand = None;
        cx.notify();
    }

    /// Go to something that was said or done.
    pub(super) fn open_item(&mut self, item: ItemId, cx: &mut Context<Self>) {
        if is_touch(cx)
            && let Route::Thread(thread) = nav::current(cx)
        {
            return nav::go_to(thread, Spot::Item(item), cx);
        }
        self.view = View::Chat;
        self.pending_request = None;
        self.pending_item = Some(item);
        cx.notify();
    }

    pub(super) fn show(&mut self, view: View, thread: ThreadId, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        if self.view == View::Chat {
            let fleet = cx.fleet();
            let items = fleet.transcript(thread).map(|t| &t.items[..]);
            self.read_to = items.and_then(<[_]>::last).map(|item| item.id);
        }
        self.view = view;
        self.pending_request = None;
        cx.notify();
    }

    pub(crate) fn talk_about(&mut self, head: Option<ItemId>, cx: &mut Context<Self>) {
        if self.talk != head {
            self.talk = head;
            self.hand = None;
            cx.notify();
        }
    }

    pub(super) fn resolve(
        &mut self,
        lane: Option<AgentId>,
        owner: AgentId,
        cx: &mut Context<Self>,
    ) -> bool {
        if lane.is_some() && self.agent != Some(owner) {
            self.agent = Some(owner);
            cx.notify();
        }
        if lane != self.agent {
            return false;
        }
        self.pending_item = None;
        true
    }

    pub(crate) fn recipient(&self, lead: AgentId) -> AgentId {
        self.agent.unwrap_or(lead)
    }

    pub fn select(&mut self, agent: Option<AgentId>, cx: &mut Context<Self>) {
        if self.agent != agent
            || self.pending_item.is_some()
            || self.pending_request.is_some()
            || self.hand.is_some()
        {
            self.pending_item = None;
            self.pending_request = None;
            self.hand = None;
            self.agent = agent;
            cx.notify();
        }
    }

    /// Open the form for a task, or close it. What was written there is kept.
    pub fn hand_off(&mut self, handoff: Option<Handoff>, cx: &mut Context<Self>) {
        if self.hand != handoff {
            self.hand = handoff;
            cx.notify();
        }
    }

    /// Whether someone is being dragged. Nothing says when that ends, but the window is
    /// drawn again.
    pub(crate) fn is_carrying(&self) -> bool {
        self.carried
            .as_ref()
            .is_some_and(|it| it.upgrade().is_some())
    }
}
