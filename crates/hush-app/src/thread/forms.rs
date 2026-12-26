//! The two small dialogs of a thread: a link, and who an agent is.

use crate::{
    fleet::FleetExt as _,
    theme::ActiveHush as _,
    ui::{AgentAvatar, AvatarSize, ForFingers as _},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::mix,
    harness::HarnessKind,
    ids::{AgentId, ThreadId},
    project::Link,
};
use hush_protocol::Request;

/// Replace the links of a thread with what `change` makes of them.
pub fn change_links(thread: ThreadId, change: impl FnOnce(&mut Vec<Link>), cx: &mut App) {
    let Some((daemon, mut links)) = ({
        let fleet = cx.fleet();
        fleet.thread(thread).map(|t| (t.daemon, t.links.clone()))
    }) else {
        return;
    };
    change(&mut links);
    let request = Request::UpdateThread {
        thread,
        title: None,
        archived: None,
        links: Some(links),
    };
    cx.send(daemon, request);
}

struct LinkForm {
    thread: ThreadId,
    /// The one being edited, by its address; otherwise it is new.
    old: Option<String>,
    url: Entity<InputState>,
    title: Entity<InputState>,
    problem: Option<&'static str>,
    _subscription: Subscription,
}

/// Add a link, or edit the one with the address `old`. A web address in the clipboard
/// is filled in, since that is where it usually comes from.
pub fn link(thread: ThreadId, old: Option<&Link>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let copied = || {
        let text = cx.read_from_clipboard()?.text()?;
        Link::new(&text, None).map(|link| link.url)
    };
    let url = old.map(|link| link.url.clone()).or_else(copied);
    let title = old.and_then(|link| link.title.clone()).unwrap_or_default();
    let old = old.map(|link| link.url.clone());
    let heading = if old.is_some() {
        "Edit link"
    } else {
        "Add a link"
    };
    let form = cx.new(|cx| {
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://github.com/owner/repo/pull/12")
                .default_value(url.unwrap_or_default())
        });
        LinkForm {
            thread,
            old,
            _subscription: cx.subscribe(&url, |this: &mut LinkForm, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    cx.notify(); // the name it would get
                }
            }),
            url,
            title: cx.new(|cx| InputState::new(window, cx).default_value(title)),
            problem: None,
        }
    });
    let first = form.read(cx).url.clone();
    dialog(heading, form, LinkForm::save, window, cx);
    first.update(cx, |input, cx| input.focus(window, cx));
}

impl LinkForm {
    fn read(&self, cx: &App) -> Option<Link> {
        let title = self.title.read(cx).value();
        Link::new(&self.url.read(cx).value(), Some(title.into()))
    }

    /// Whether the dialog can close.
    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(link) = self.read(cx) else {
            self.problem = Some("Paste a web address that starts with https:// or http://.");
            cx.notify();
            return false;
        };
        let old = self.old.take();
        let change = move |links: &mut Vec<Link>| {
            let at = old.and_then(|old| links.iter().position(|l| l.url == old));
            match at.or_else(|| links.iter().position(|l| l.url == link.url)) {
                Some(at) => links[at] = link,
                None => links.push(link),
            }
        };
        change_links(self.thread, change, cx);
        true
    }
}

impl Render for LinkForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = Link::new(&self.url.read(cx).value(), None).map(|link| link.label());
        let hint = match (self.problem, name) {
            (Some(problem), _) => div().text_color(cx.hush().failed).child(problem),
            (None, Some(name)) => div().child(format!("Without a title it shows as {name}")),
            (None, None) => div().child("An issue, a pull request, or any other page"),
        };
        v_flex()
            .gap_3()
            .child(field("Address", Input::new(&self.url).id("link-url"), cx))
            .child(field(
                "Title, optional",
                Input::new(&self.title).id("link-title"),
                cx,
            ))
            .child(hint.text_xs().text_color(cx.hush().faint))
    }
}

fn field(label: &'static str, input: Input, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(input.aria_label(label))
}

struct PersonaForm {
    agent: AgentId,
    harness: HarnessKind,
    name: Entity<InputState>,
    /// The face in use and others to choose from.
    faces: Vec<u64>,
    chosen: u64,
}

const FACES: usize = 12;

/// Rename an agent and choose its face.
pub fn persona(agent: AgentId, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let Some((persona, harness)) = ({
        let fleet = cx.fleet();
        fleet
            .agent(agent)
            .map(|a| (a.persona.clone(), a.spec.harness))
    }) else {
        return;
    };
    let form = cx.new(|cx| PersonaForm {
        agent,
        harness,
        name: cx.new(|cx| InputState::new(window, cx).default_value(persona.name)),
        faces: others(persona.avatar_seed),
        chosen: persona.avatar_seed,
    });
    let name = form.read(cx).name.clone();
    dialog("Name and face", form, PersonaForm::save, window, cx);
    name.update(cx, |input, cx| input.focus(window, cx));
}

/// A face and eleven that follow from it.
fn others(seed: u64) -> Vec<u64> {
    std::iter::successors(Some(seed), |seed| Some(mix(*seed)))
        .take(FACES)
        .collect()
}

impl PersonaForm {
    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        let name = self.name.read(cx).value().trim().to_string();
        let daemon = cx.fleet().agent(self.agent).map(|a| a.daemon);
        let (Some(daemon), false) = (daemon, name.is_empty()) else {
            return false;
        };
        cx.send(
            daemon,
            Request::RenameAgent {
                agent: self.agent,
                name,
                avatar_seed: Some(self.chosen),
            },
        );
        true
    }
}

impl Render for PersonaForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let primary = cx.theme().primary;
        let hover = cx.theme().list_hover;
        h_flex()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(AgentAvatar::from_seed(self.chosen).size(AvatarSize::Huge))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.hush().faint)
                            .child(self.harness.label()),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(field("Name", Input::new(&self.name).id("agent-name"), cx))
                    .child(h_flex().flex_wrap().gap_1().children(
                        self.faces.iter().enumerate().map(|(at, seed)| {
                            let seed = *seed;
                            let on = seed == self.chosen;
                            div()
                                .id(("face", at))
                                .test_support()
                                .role(Role::Button)
                                .aria_label(format!("Face {}", at + 1))
                                .aria_selected(on)
                                .tab_index(0)
                                .p(px(2.))
                                .rounded_full()
                                .border_2()
                                .border_color(if on { primary } else { transparent_black() })
                                .cursor_pointer()
                                .hover(|this| this.bg(hover))
                                .focus_visible(|this| this.border_color(primary.opacity(0.6)))
                                .child(AgentAvatar::from_seed(seed).size(AvatarSize::Large))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.chosen = seed;
                                    cx.notify();
                                }))
                        }),
                    ))
                    .child(
                        h_flex().child(
                            Button::new("other-faces")
                                .for_fingers(cx)
                                .ghost()
                                .icon(IconName::Dices)
                                .label("Other faces")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let last = this.faces.last().copied().unwrap_or_default();
                                    this.faces = others(mix(last));
                                    cx.notify();
                                })),
                        ),
                    ),
            )
    }
}

/// `save` says whether the dialog can close. Enter saves, Escape leaves.
fn dialog<F: Render>(
    title: &'static str,
    form: Entity<F>,
    save: fn(&mut F, &mut Context<F>) -> bool,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let (confirm, click) = (form.clone(), form.clone());
        dialog
            .title(title)
            .w(px(460.))
            .child(form.clone())
            .on_ok(move |_, _, cx| confirm.update(cx, save))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .for_fingers(cx)
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("save")
                            .for_fingers(cx)
                            .primary()
                            .label("Save")
                            .on_click(move |_, window, cx| {
                                if click.update(cx, save) {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
}
