//! How a row looks. Everything here runs for each visible row of each frame.

use super::{
    GoTo, Transcript, find,
    rows::{CLASSES, Row, Run, What},
    tool,
};
use crate::{
    fleet::{Fleet, FleetExt as _, Of},
    theme::ActiveHush as _,
    thread::{is_active, state},
    toast,
    ui::{AgentAvatar, Ago, AvatarSize, Chip, ForFingers as _, Markdown, fmt, is_touch},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    agent::Agent,
    ids::{AgentId, ItemId},
    transcript::{Item, ItemBody, NoticeLevel, PlanStep, StepState, ToolClass, ToolStatus},
};

/// Lines are comfortable to read up to here.
const WIDEST: f32 = 860.;
/// Characters shown of a long prompt until it is unfolded.
const EXCERPT: usize = 700;
const EXCERPT_LINES: usize = 10;

/// What rows need to know, borrowed for one of them.
struct Paint<'a> {
    this: &'a Transcript,
    view: &'a Entity<Transcript>,
    fleet: Fleet<'a>,
    at: usize,
    cx: &'a App,
}

pub fn row(view: &Entity<Transcript>, at: usize, cx: &App) -> AnyElement {
    let this = view.read(cx);
    let paint = Paint {
        this,
        view,
        fleet: cx.fleet(),
        at,
        cx,
    };
    let items = paint.fleet.transcript(this.thread).map(|t| &t.items[..]);
    let Some((row, item)) = this
        .rows
        .get(at)
        .and_then(|row| Some((row, find(items?, row.key.item)?)))
    else {
        return div().into_any_element();
    };
    div()
        .w_full()
        .flex()
        .justify_center()
        // Where there are no faces, the arrows of tool rows stand in the margin.
        .px(px(if this.plain { 24. } else { 16. }))
        .pt(px(f32::from(row.gap)))
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .max_w(px(WIDEST))
                .when(
                    matches!(&this.found, Some((found, _)) if *found == item.id),
                    |this| {
                        let theme = cx.theme();
                        this.rounded(theme.radius)
                            .bg(cx.hush().waiting.opacity(0.14))
                    },
                )
                .when(
                    this.picked.as_ref().is_some_and(|p| p.item == item.id),
                    |this| {
                        let theme = cx.theme();
                        this.rounded(theme.radius).bg(theme.ring.opacity(0.18))
                    },
                )
                .child(paint.row(row, item)),
        )
        .into_any_element()
}

impl Paint<'_> {
    fn row(&self, row: &Row, item: &Item) -> AnyElement {
        if let ItemBody::Prompt {
            text,
            from: None,
            images,
        } = &item.body
        {
            return self.prompt(item, text, images);
        }
        let from = match &item.body {
            ItemBody::Prompt { from, .. } => *from,
            _ => Some(item.agent),
        };
        let author = from.and_then(|id| self.fleet.agent(id));
        let body = match &row.what {
            What::Run(run) => self.run(run),
            What::Item => self.body(row, item),
        };
        let message = matches!(item.body, ItemBody::Prompt { .. });
        let named = message || (row.opens && !self.this.plain);
        let column = v_flex()
            .flex_1()
            .min_w_0()
            .when(named, |this| {
                this.child(self.byline(item, author, message.then_some(item.agent)))
            })
            .child(body);
        if self.this.plain {
            return column.into_any_element();
        }
        div()
            .flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                div()
                    .flex_none()
                    .w(AvatarSize::Medium.px())
                    .when(row.opens, |this| {
                        this.children(author.map(|a| {
                            div()
                                .id(("face", self.at))
                                .cursor_pointer()
                                .child(AgentAvatar::new(&a))
                                .on_click(self.go_to(a.id))
                        }))
                    }),
            )
            .child(column)
            .into_any_element()
    }

    fn go_to(&self, agent: AgentId) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let view = self.view.clone();
        move |_, _, cx| view.update(cx, |_, cx| cx.emit(GoTo(agent)))
    }

    fn toggle(&self) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let (view, at) = (self.view.clone(), self.at);
        move |_, _, cx| view.update(cx, |this, cx| this.toggle(at, cx))
    }

    fn id(&self, part: &'static str, item: &Item) -> ElementId {
        (ElementId::from(part), item.id.to_string()).into()
    }

    /// Who wrote it, to whom if to another agent, and when.
    fn byline(
        &self,
        item: &Item,
        author: Option<Of<Agent>>,
        to: Option<AgentId>,
    ) -> impl IntoElement + use<> {
        let faint = self.cx.hush().faint;
        let name = |agent: Option<Of<Agent>>| match agent {
            Some(agent) => agent.persona.name.clone(),
            None => "Someone who left".into(),
        };
        let to = to.map(|id| self.fleet.agent(id));
        let label = match to {
            Some(to) => format!("{} to {}", name(author), name(to)),
            None => name(author),
        };
        h_flex()
            .id(self.id("byline", item))
            .test_support()
            .role(Role::Heading)
            .aria_label(label)
            .h(px(22.))
            .min_w_0()
            .gap(px(6.))
            .child(div().flex_none().font_medium().child(name(author)))
            .children(to.map(|to| {
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::ArrowRight)
                            .size(px(12.))
                            .text_color(faint),
                    )
                    .children(to.map(|a| AgentAvatar::new(&a).size(AvatarSize::Small)))
                    .child(div().truncate().font_medium().child(name(to)))
            }))
            .child(self.when(item))
    }

    fn when(&self, item: &Item) -> Div {
        div()
            .flex_none()
            .text_xs()
            .text_color(self.cx.hush().faint)
            .child(Ago::new(self.id("at", item), item.at))
    }

    /// Something the user wrote.
    fn prompt(&self, item: &Item, text: &str, images: &[String]) -> AnyElement {
        // Without a name it went to the agent everyone expects: the lead.
        let lead = self.fleet.thread(self.this.thread).map(|t| t.lead);
        let to = (self.this.only.is_none() && lead != Some(item.agent))
            .then(|| self.fleet.agent(item.agent))
            .flatten();
        let faint = self.cx.hush().faint;
        let bubble = self.written(item, text, images).bg(self.cx.theme().muted);
        v_flex()
            .w_full()
            .min_w_0()
            .items_end()
            .children(to.map(|agent| {
                h_flex()
                    .h(px(24.))
                    .gap(px(6.))
                    .text_xs()
                    .text_color(faint)
                    .child("To")
                    .child(AgentAvatar::new(&agent).size(AvatarSize::Small))
                    .child(agent.persona.name.clone())
            }))
            .child(self.copyable(item, div().max_w(relative(0.85)).child(bubble)))
            .into_any_element()
    }

    /// The text of a prompt in a box, long ones cut.
    fn written(&self, item: &Item, text: &str, images: &[String]) -> Div {
        let full = self.this.unfolded.items.contains(&item.id);
        let cut = excerpt(text);
        let shown = cut.filter(|_| !full).unwrap_or(text);
        v_flex()
            .min_w_0()
            .px_3()
            .py_2()
            .gap_2()
            .rounded(self.cx.theme().radius_lg)
            .child(Markdown::new(self.id("text", item), shown.to_string()))
            .when(!images.is_empty(), |this| {
                this.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .children(images.iter().map(|path| {
                            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                            Chip::new(name.to_string()).icon(IconName::Image)
                        })),
                )
            })
            .when(cut.is_some(), |this| {
                let label = if full { "Show less" } else { "Show all" };
                this.child(
                    div().child(
                        Button::new(self.id("more", item))
                            .for_fingers(self.cx)
                            .ghost()
                            .xsmall()
                            .ml(px(-6.))
                            .label(label)
                            .on_click(self.toggle()),
                    ),
                )
            })
    }

    /// Adds a copy button at the corner and in the context menu.
    fn copyable(&self, item: &Item, body: Div) -> AnyElement {
        let group = SharedString::from(format!("copy-{}", item.id));
        let (view, id) = (self.view.downgrade(), item.id);
        let read = move |cx: &App| text_of(&view, id, cx).unwrap_or_default();
        let menu = read.clone();
        let touch = is_touch(self.cx);
        body.relative()
            .group(group.clone())
            // Nothing hovers over a touch screen, so there it stands below.
            .when(touch, |this| {
                let read = read.clone();
                let icon = Icon::new(IconName::Copy).text_color(self.cx.hush().faint);
                this.child(
                    Button::new(self.id("copy", item))
                        .ghost()
                        .xsmall()
                        .for_fingers(self.cx)
                        .ml(px(-16.))
                        .my(px(-6.))
                        .icon(icon)
                        .accessibility_label("Copy message")
                        .on_click(move |_, _, cx| copy(read(cx), cx)),
                )
            })
            .when(!touch, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-8.))
                        .right(px(-4.))
                        .rounded(self.cx.theme().radius)
                        .bg(self.cx.theme().popover)
                        .opacity(0.)
                        .group_hover(group, |this| this.opacity(1.))
                        .child(
                            Button::new(self.id("copy", item))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Copy)
                                .accessibility_label("Copy message")
                                .tooltip("Copy message")
                                // It cannot be seen while the pointer is elsewhere. The keys
                                // have `PickMessage`.
                                .tab_stop(false)
                                .on_click(move |_, _, cx| copy(read(cx), cx)),
                        ),
                )
            })
            .id(self.id("message", item))
            .test_support()
            .context_menu(move |popup, _, _| {
                let read = menu.clone();
                popup.item(
                    PopupMenuItem::new("Copy message")
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| copy(read(cx), cx)),
                )
            })
            .into_any_element()
    }

    fn body(&self, row: &Row, item: &Item) -> AnyElement {
        let (muted, faint) = (self.cx.theme().muted_foreground, self.cx.hush().faint);
        match &item.body {
            ItemBody::Prompt { text, images, .. } => {
                let hairline = self.cx.hush().hairline;
                let text = self.written(item, text, images);
                let framed = div()
                    .mt_1()
                    .child(text.border_1().border_color(hairline).text_color(muted));
                self.copyable(item, framed)
            }
            ItemBody::Text { text } => {
                let markdown = match self.this.texts.get(&item.id) {
                    Some(kept) => {
                        // About as tall as it will be, so that little moves.
                        let parsing = kept.parsed.read(self.cx).is_parsing();
                        div()
                            .when(parsing, |this| {
                                this.min_h(px(text.len() as f32 / 90. * 20.))
                            })
                            .child(Markdown::streaming(&kept.parsed))
                    }
                    None => div().child(Markdown::new(self.id("text", item), text.clone())),
                };
                self.copyable(item, markdown)
            }
            ItemBody::Reasoning { text } => self.reasoning(item, text),
            ItemBody::Tool(call) => {
                let details = self.this.details.get(&item.id);
                let (id, open) = (self.id("tool", item), details.is_some());
                let online = self
                    .fleet
                    .thread(self.this.thread)
                    .is_some_and(|t| t.online);
                let mut asked = self.fleet.thread_requests(self.this.thread);
                let waits = call.status == ToolStatus::Running
                    && asked.any(|request| request.item == Some(item.id));
                let now = tool::Now { online, waits };
                let line = tool::line(id, call, item, now, self.toggle(), open, self.cx);
                v_flex()
                    .when(row.key.inside, |this| this.pl_4())
                    .child(line)
                    .children(details.map(|details| {
                        let (view, id) = (self.view.downgrade(), item.id);
                        let all = move |cx: &App| text_of(&view, id, cx).unwrap_or_default();
                        tool::details(details, item.id, all, self.cx)
                    }))
                    .into_any_element()
            }
            ItemBody::Plan { steps } => self.plan(steps),
            ItemBody::AgentStarted { agent } => self.delegated(*agent),
            ItemBody::Notice { level, text } => {
                let hush = self.cx.hush();
                let (icon, color) = match level {
                    NoticeLevel::Info => (IconName::Info, faint),
                    NoticeLevel::Warning => (IconName::TriangleAlert, hush.waiting),
                    NoticeLevel::Error => (IconName::CircleX, hush.failed),
                };
                h_flex()
                    .items_start()
                    .gap_2()
                    .text_color(color)
                    .when(*level != NoticeLevel::Info, |this| {
                        this.px_3()
                            .py_2()
                            .rounded(self.cx.theme().radius)
                            .bg(color.opacity(0.1))
                    })
                    .child(Icon::new(icon).size(px(14.)).flex_none().mt(px(3.)))
                    .child(div().min_w_0().child(text.clone()))
                    .into_any_element()
            }
        }
    }

    fn reasoning(&self, item: &Item, text: &str) -> AnyElement {
        let open = self.this.unfolded.items.contains(&item.id);
        let muted = self.cx.theme().muted_foreground;
        let first = text.lines().find(|line| !line.trim().is_empty());
        let words = match (item.streaming, first) {
            (true, _) | (_, None) => "Thinking".to_string(),
            (false, Some(line)) => line.chars().take(200).collect(),
        };
        v_flex()
            .child(
                tool::disclosure(self.id("thought", item), open, self.cx)
                    .aria_label(format!("Reasoning: {words}"))
                    .child(tool::glyph(IconName::Brain, self.cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .italic()
                            .text_color(muted)
                            .child(if open { "Reasoning".into() } else { words }),
                    )
                    .on_click(self.toggle()),
            )
            .when(open, |this| {
                let text = Markdown::new(self.id("text", item), text.to_string());
                this.child(div().pl_6().pb_2().text_color(muted).child(text))
            })
            .into_any_element()
    }

    /// Several finished steps in one line.
    fn run(&self, run: &Run) -> AnyElement {
        let faint = self.cx.hush().faint;
        let counts = CLASSES.iter().zip(run.classes).filter(|(_, n)| *n > 0);
        let kinds: Vec<String> = counts
            .map(|(class, n)| {
                let one = match class {
                    ToolClass::Read => "read",
                    ToolClass::Search => "search",
                    ToolClass::Command => "command",
                    ToolClass::Edit => "edit",
                    ToolClass::Web => "page",
                    ToolClass::Mcp => "tool call",
                    ToolClass::Agent => "agent call",
                    ToolClass::Other => "other",
                };
                match (class, n) {
                    (ToolClass::Search, 2..) => format!("{n} searches"),
                    (ToolClass::Other, _) => format!("{n} other"),
                    _ => fmt::plural(n.into(), one),
                }
            })
            .collect();
        let steps = fmt::plural(run.steps.into(), "step");
        tool::disclosure(("run", self.at), run.open, self.cx)
            .aria_label(format!("{steps}: {}", kinds.join(", ")))
            .child(tool::glyph(IconName::ListChecks, self.cx))
            .child(div().flex_none().child(steps))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(faint)
                    .child(kinds.join(", ")),
            )
            .when(run.failed > 0, |this| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(self.cx.hush().failed)
                        .child(format!("{} failed", run.failed)),
                )
            })
            .on_click(self.toggle())
            .into_any_element()
    }

    /// An agent that was started here, with how it is doing now.
    fn delegated(&self, id: AgentId) -> AnyElement {
        let (theme, hush) = (self.cx.theme(), self.cx.hush());
        let Some(agent) = self.fleet.agent(id) else {
            return div()
                .text_color(hush.faint)
                .child("Started an agent that is gone")
                .into_any_element();
        };
        let (tone, words, _) = state(&agent);
        let line = match (&agent.activity, &agent.problem) {
            (_, Some(problem)) => problem.clone(),
            (Some(activity), _) if is_active(&agent) => activity.clone(),
            _ => String::new(),
        };
        h_flex()
            .id(("started", self.at))
            .test_support()
            .tab_index(0)
            .role(Role::Button)
            .aria_label(format!("Show {}, {words}", agent.persona.name))
            .w_full()
            .my(px(2.))
            .px_3()
            .py_2()
            .gap_3()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(hush.hairline)
            .cursor_pointer()
            .hover(|this| this.bg(theme.list_hover))
            .focus_visible(|this| this.border_color(theme.ring))
            .child(AgentAvatar::new(&agent))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .font_medium()
                                    .child(agent.persona.name.clone()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.muted_foreground)
                                    .child(agent.task.clone().unwrap_or(agent.role.clone())),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .min_w_0()
                            .text_xs()
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(tone.color(self.cx))
                                    .child(words),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(hush.faint)
                                    .child(line),
                            ),
                    ),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.))
                    .text_color(hush.faint),
            )
            .on_click(self.go_to(id))
            .into_any_element()
    }

    fn plan(&self, steps: &[PlanStep]) -> AnyElement {
        let (theme, hush) = (self.cx.theme(), self.cx.hush());
        let done = steps.iter().filter(|s| s.state == StepState::Done).count();
        v_flex()
            .my_1()
            .px_3()
            .py_2()
            .gap(px(2.))
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(hush.hairline)
            .child(
                h_flex()
                    .h(px(22.))
                    .gap_2()
                    .child(div().font_medium().child("Plan"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(hush.faint)
                            .child(format!("{done} of {} done", steps.len())),
                    ),
            )
            .children(steps.iter().map(|step| {
                let (icon, color, text) = match step.state {
                    StepState::Done => (IconName::CircleCheck, hush.done, hush.faint),
                    StepState::Active => (IconName::CircleDot, hush.working, theme.foreground),
                    StepState::Pending => (IconName::Circle, hush.idle, theme.muted_foreground),
                };
                h_flex()
                    .items_start()
                    .gap_2()
                    .py(px(1.))
                    .text_color(text)
                    .child(
                        Icon::new(icon)
                            .size(px(14.))
                            .flex_none()
                            .mt(px(3.))
                            .text_color(color),
                    )
                    .child(div().min_w_0().child(step.text.clone()))
            }))
            .into_any_element()
    }
}

fn text_of(view: &WeakEntity<Transcript>, id: ItemId, cx: &App) -> Option<String> {
    view.upgrade()?.read(cx).text_of(id, cx)
}

pub fn copy(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    toast::done("Copied", cx);
}

/// The beginning of a long text, or `None` if it is short enough to show.
fn excerpt(text: &str) -> Option<&str> {
    let lines = text.match_indices('\n').map(|(at, _)| at);
    let by_line = lines.clone().nth(EXCERPT_LINES - 1);
    let by_length = text.char_indices().nth(EXCERPT).map(|(at, _)| at);
    // Not worth a button for a line or two more.
    let much = lines.count() > EXCERPT_LINES + 3 || text.len() > EXCERPT * 3 / 2;
    let end = by_line.into_iter().chain(by_length).min()?;
    much.then(|| text[..end].trim_end())
}
