//! The revisions of the page: who saved them, what they changed, and the way back.

use super::{
    ThreadPage,
    word_diff::{self, Words},
};
use crate::{
    fleet::FleetExt as _,
    shell::chrome::pressable,
    theme::ActiveHush as _,
    ui::{AgentAvatar, Ago, AvatarSize, ForFingers as _},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, button::Button,
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_protocol::{
    Request, Response,
    page::{Page, Revision},
};

/// Places shown of one revision.
const SHOWN: usize = 12;

#[derive(Default)]
pub(super) struct History {
    opened: Option<Opened>,
}

struct Opened {
    revision: u64,
    what: What,
    _reading: Task<()>,
}

enum What {
    Reading,
    Failed(SharedString),
    Changed {
        markdown: SharedString,
        /// `None` if the revision before it is no longer kept.
        places: Option<Vec<Words>>,
    },
}

impl ThreadPage {
    pub(super) fn latest(&self) -> &Page {
        self.theirs.as_ref().unwrap_or(&self.page)
    }

    pub(super) fn toggle_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notes_open = false;
        match self.history.take() {
            Some(_) if crate::ui::is_touch(cx) => window.focus(&self.focus, cx),
            Some(_) => self.take_focus(window, cx),
            None => self.history = Some(History::default()),
        }
        cx.notify();
    }

    fn open_revision(&mut self, revision: u64, cx: &mut Context<Self>) {
        let opened = self.history.as_ref().and_then(|h| h.opened.as_ref());
        if opened.is_some_and(|opened| opened.revision == revision) {
            self.history = Some(History::default());
            return cx.notify();
        }
        let Some(daemon) = self.daemon(cx) else {
            return crate::toast::failed("Its machine is out of reach.", cx);
        };
        let thread = self.thread;
        let mut read = |revision| {
            let revision = Some(revision);
            cx.call(daemon, Request::ReadPage { thread, revision })
        };
        let this = read(revision);
        let kept = self.latest().history.iter();
        let kept = kept.map(|r| r.revision).any(|r| r + 1 == revision);
        let before = kept.then(|| read(revision - 1));
        let _reading = cx.spawn(async move |page, cx| {
            let what = async {
                let Response::Page { page: new } = this.await? else {
                    return Ok(None);
                };
                let old = match before {
                    Some(before) => match before.await? {
                        Response::Page { page } => Some(page.markdown),
                        _ => None,
                    },
                    None => (revision == 1).then(String::new),
                };
                let markdown = SharedString::from(new.markdown);
                let text = markdown.clone();
                let places = cx
                    .background_spawn(async move { old.map(|old| word_diff::places(&old, &text)) })
                    .await;
                Ok(Some(What::Changed { markdown, places }))
            };
            let what = match what.await {
                Ok(what) => what,
                Err(hush_protocol::Failure { message, .. }) => Some(What::Failed(message.into())),
            };
            let _ = page.update(cx, |page, cx| {
                let opened = page.history.as_mut().and_then(|h| h.opened.as_mut());
                if let Some(opened) = opened.filter(|opened| opened.revision == revision)
                    && let Some(what) = what
                {
                    opened.what = what;
                    cx.notify();
                }
            });
        });
        self.history = Some(History {
            opened: Some(Opened {
                revision,
                what: What::Reading,
                _reading,
            }),
        });
        cx.notify();
    }

    pub(super) fn history(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let history = self.history.as_ref()?;
        let revisions = self.latest().history.clone();
        let rows = revisions
            .iter()
            .enumerate()
            .map(|(at, revision)| self.revision(history, at == 0, *revision, cx))
            .collect::<Vec<_>>();
        let empty = rows.is_empty();
        Some(
            v_flex()
                .id("page-history")
                .test_support()
                .role(Role::Group)
                .aria_label("History")
                .gap_1()
                .children(rows)
                .when(empty, |this| {
                    this.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("Nothing was saved yet."),
                    )
                })
                .into_any_element(),
        )
    }

    fn revision(
        &self,
        history: &History,
        latest: bool,
        revision: Revision,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let number = revision.revision;
        let quiet = cx.theme().muted_foreground;
        let agent = revision.agent.and_then(|id| {
            let fleet = cx.fleet();
            let persona = &fleet.agent(id)?.persona;
            Some((persona.name.clone(), persona.avatar_seed))
        });
        let (name, face) = match (agent, revision.agent) {
            (Some((name, seed)), _) => (
                name,
                AgentAvatar::from_seed(seed)
                    .size(AvatarSize::Small)
                    .into_any_element(),
            ),
            (None, Some(_)) => (
                "An agent".into(),
                Icon::new(IconName::Bot).size(px(20.)).into_any_element(),
            ),
            (None, None) => (
                "You".into(),
                Icon::new(IconName::CircleUser)
                    .size(px(20.))
                    .text_color(quiet)
                    .into_any_element(),
            ),
        };
        let opened = history.opened.as_ref().filter(|o| o.revision == number);
        let wash = cx.hush().wash;
        let row = pressable(
            ("revision", number as usize),
            format!("Revision {number} by {name}"),
            cx,
        )
        .aria_expanded(opened.is_some())
        .for_fingers(cx)
        .w_full()
        .px_2()
        .py(px(7.))
        .gap_2()
        .rounded(px(12.))
        .hover(move |this| this.bg(wash))
        .on_click(cx.listener(move |this, _, _, cx| this.open_revision(number, cx)))
        .child(face)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_medium().child(name))
                .child(div().text_xs().text_color(quiet).child(match latest {
                    true => format!("Revision {number}, the latest"),
                    false => format!("Revision {number}"),
                })),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(quiet)
                .child(Ago::new(("saved", number as usize), revision.updated_at)),
        );
        v_flex()
            .child(row)
            .children(opened.map(|opened| self.what(&opened.what, latest, cx)))
            .into_any_element()
    }

    fn what(&self, what: &What, latest: bool, cx: &mut Context<Self>) -> AnyElement {
        let quiet = cx.theme().muted_foreground;
        let say = |words: SharedString| div().text_color(quiet).child(words);
        let column = v_flex().px_2().pb_3().gap_2().text_sm();
        let (markdown, places) = match what {
            What::Reading => return column.child(say("Reading it".into())).into_any_element(),
            What::Failed(why) => return column.child(say(why.clone())).into_any_element(),
            What::Changed { markdown, places } => (markdown.clone(), places),
        };
        let hidden = places.as_ref().map_or(0, |p| p.len().saturating_sub(SHOWN));
        let card = cx.hush().card;
        column
            .children(places.iter().flatten().take(SHOWN).map(|words| {
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(10.))
                    .bg(card)
                    .line_height(relative(1.5))
                    .child(word_diff::draw(words, cx))
            }))
            .when(hidden > 0, |this| {
                this.child(say(format!("And {hidden} more places").into()))
            })
            .when(places.is_none(), |this| {
                this.child(say("The revision before it is no longer kept.".into()))
            })
            .when(!latest, |this| {
                this.child(
                    h_flex().child(
                        Button::new("restore")
                            .small()
                            .for_fingers(cx)
                            .label("Restore this version")
                            .tooltip("What is on the page now stays in the history")
                            .disabled(self.theirs.is_some())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.asked_for = true;
                                this.put(markdown.to_string(), None, window, cx);
                                this.asked_for = false;
                            })),
                    ),
                )
            })
            .into_any_element()
    }
}
