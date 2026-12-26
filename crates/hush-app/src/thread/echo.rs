//! An answer that came while the user looks at the map: a few words of it above the
//! composer, and the way to the rest. The page shows answers beside its text.

use super::{Focused, View};
use crate::{
    fleet::{self, FleetExt as _, Topic},
    probe,
    shell::chrome::{Glass as _, pressable},
    theme::ActiveHush as _,
    ui::AgentAvatar,
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, StyledExt as _, h_flex, v_flex},
    prelude::*,
    *,
};
use hush_core::{
    ids::{AgentId, ItemId, ThreadId},
    transcript::ItemBody,
};

/// Characters that can be on screen.
const SHOWN: usize = 260;

pub struct Echo {
    thread: ThreadId,
    focused: Entity<Focused>,
    /// What is shown, looked up when the transcript changes.
    said: Option<Said>,
    /// The user does not want to see this one, nor any before it.
    closed: Option<ItemId>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, PartialEq, Eq)]
struct Said {
    item: ItemId,
    agent: AgentId,
    text: String,
}

impl Echo {
    pub fn new(thread: ThreadId, focused: Entity<Focused>, cx: &mut Context<Self>) -> Self {
        Self {
            thread,
            said: None,
            closed: None,
            _subscriptions: [
                fleet::on_change([Topic::Transcript(thread)], cx, |this, _, cx| this.look(cx)),
                cx.observe(&focused, |this, _, cx| {
                    this.look(cx);
                    cx.notify(); // the composer may be of another height
                }),
            ],
            focused,
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let said = self.latest(cx);
        if self.said != said {
            self.said = said;
            cx.notify();
        }
    }

    fn latest(&self, cx: &App) -> Option<Said> {
        let focused = self.focused.read(cx);
        if focused.view != View::Map {
            return None;
        }
        let since = focused.read_to.max(self.closed);
        let fleet = cx.fleet();
        let items = fleet.transcript(self.thread)?.items.iter().rev();
        items
            .take_while(|item| Some(item.id) > since)
            .find_map(|item| match &item.body {
                ItemBody::Text { text } if !item.streaming && item.reply_to.is_none() => {
                    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    Some(Said {
                        item: item.id,
                        agent: item.agent,
                        text: words.chars().take(SHOWN).collect(),
                    })
                }
                _ => None,
            })
    }
}

impl Render for Echo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("echo", cx);
        let Some(said) = self.said.clone() else {
            return div().into_any_element();
        };
        let fleet = cx.fleet();
        let agent = fleet.agent(said.agent);
        let name = agent.map_or("Someone".into(), |a| a.persona.name.clone());
        let face = agent.map(|a| AgentAvatar::new(&a).on(cx.hush().card));
        drop(fleet);
        let (item, focused) = (said.item, self.focused.clone());
        let quiet = cx.theme().muted_foreground;
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(self.focused.read(cx).room + px(10.))
            .flex()
            .justify_center()
            .px(px(20.))
            .child(
                h_flex()
                    .id("echo")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(format!("{name}: {}", said.text))
                    .occlude()
                    .w_full()
                    .max_w(px(660.))
                    .items_start()
                    .gap(px(12.))
                    .p(px(14.))
                    .glass_float(cx)
                    .rounded(px(20.))
                    .children(face)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .items_start()
                            .gap(px(3.))
                            .child(div().font_semibold().child(name))
                            .child(div().w_full().line_clamp(2).child(said.text))
                            .child(
                                pressable("open-in-chat", "Open in the chat", cx)
                                    .text_color(cx.theme().primary)
                                    .text_size(rems(0.8125))
                                    .font_medium()
                                    .hover(|this| this.underline())
                                    .child("Open in the chat")
                                    .on_click(move |_, _, cx| {
                                        focused.update(cx, |f, cx| f.open_item(item, cx))
                                    }),
                            ),
                    )
                    .child(
                        pressable("close-echo", "Close", cx)
                            .size(px(26.))
                            .justify_center()
                            .rounded_full()
                            .text_color(quiet)
                            .child(Icon::new(IconName::X).size(px(15.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.closed = Some(item);
                                this.look(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
