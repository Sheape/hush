//! One tool call: a line that unfolds to what went in and what came out.

use crate::{
    theme::ActiveHush as _,
    ui::{CodeBlock, DiffView, Elapsed, ForFingers as _, changed_lines, fmt, status, status::Tone},
};
use gpui_kit::{
    assets::IconName,
    base::ObservedElement,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{
    ids::ItemId,
    transcript::{Item, ToolCall, ToolClass, ToolStatus},
};
use std::fmt::Write as _;

/// Bytes shown of an input or an output. All of it can be copied.
const SHOWN: usize = 64 << 10;

/// Prepared when a call is unfolded: outputs can be large, and frames are many.
pub struct Details {
    input: Option<SharedString>,
    output: SharedString,
    diff: Option<SharedString>,
    /// Bytes of the whole output.
    printed: usize,
    ended: bool,
}

impl Details {
    pub fn new(call: &ToolCall) -> Self {
        Self {
            input: input(call).map(Into::into),
            output: end_of(&call.output).to_string().into(),
            diff: call.diff.clone().map(Into::into),
            printed: call.output.len(),
            ended: call.status != ToolStatus::Running,
        }
    }

    pub fn update(&mut self, call: &ToolCall) {
        let ended = call.status != ToolStatus::Running;
        if self.printed != call.output.len() || self.ended != ended {
            *self = Self::new(call);
        }
    }
}

fn end_of(text: &str) -> &str {
    let start = text.len().saturating_sub(SHOWN);
    &text[text.ceil_char_boundary(start)..]
}

/// The input as `key: value` lines, unless the title says it all.
fn input(call: &ToolCall) -> Option<String> {
    let serde_json::Value::Object(fields) = &call.input else {
        let text = call.input.as_str()?;
        return (text != call.title).then(|| text.to_string());
    };
    let mut lines = String::new();
    for (key, value) in fields {
        match value {
            serde_json::Value::String(text) if *text == call.title => {}
            // The diff shows what an edit was given.
            serde_json::Value::String(text) if call.diff.is_some() && text.contains('\n') => {}
            serde_json::Value::String(text) if text.contains('\n') => {
                let _ = writeln!(lines, "{key}:\n{}", end_of(text));
            }
            serde_json::Value::String(text) => {
                let _ = writeln!(lines, "{key}: {text}");
            }
            other => {
                let _ = writeln!(lines, "{key}: {other}");
            }
        }
    }
    (!lines.is_empty()).then_some(lines)
}

fn icon(class: ToolClass) -> (IconName, &'static str) {
    match class {
        ToolClass::Command => (IconName::Terminal, "Command"),
        ToolClass::Read => (IconName::FileText, "Read"),
        ToolClass::Edit => (IconName::FilePen, "Edit"),
        ToolClass::Search => (IconName::Search, "Search"),
        ToolClass::Web => (IconName::Globe, "Web page"),
        ToolClass::Mcp => (IconName::Plug, "Tool"),
        ToolClass::Agent => (IconName::Bot, "Agent"),
        ToolClass::Other => (IconName::Wrench, "Tool"),
    }
}

pub fn glyph(icon: IconName, cx: &App) -> Icon {
    Icon::new(icon)
        .size(px(14.))
        .flex_none()
        .text_color(cx.hush().faint)
}

/// A one-line row that unfolds. Its content lines up with text above and below.
pub fn disclosure(
    id: impl Into<ElementId>,
    open: bool,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let theme = cx.theme();
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_expanded(open)
        .tab_index(0)
        .h(px(26.))
        .for_fingers(cx)
        .ml(px(-19.))
        .pl(px(1.))
        .pr_2()
        .gap_2()
        .min_w_0()
        .rounded(theme.radius)
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .hover(|this| this.bg(theme.list_hover))
        .focus_visible(|this| this.border_color(theme.ring))
        .child(
            Icon::new(chevron)
                .size(px(12.))
                .flex_none()
                .mr(px(-5.))
                .text_color(cx.hush().faint),
        )
}

/// What else there is to know about a call that is not over.
pub struct Now {
    /// Its machine is connected.
    pub online: bool,
    /// The user has to allow it first.
    pub waits: bool,
}

pub fn line(
    id: ElementId,
    call: &ToolCall,
    item: &Item,
    Now { online, waits }: Now,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    open: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (tone, words) = match call.status {
        ToolStatus::Running if waits && online => (Tone::Waiting, "Waiting for you"),
        ToolStatus::Running if waits => (Tone::Quiet, "Was waiting for you"),
        ToolStatus::Running if !online => (Tone::Quiet, "Was running"),
        status => status::tool(status),
    };
    let words = match (call.status, call.exit_code) {
        (ToolStatus::Failed, Some(code)) => format!("Exit {code}"),
        _ => words.to_string(),
    };
    // The time it waited for the user is not its own.
    let started = item.started_at.unwrap_or(item.at);
    // One that was stopped may have done nothing but wait.
    let ran = matches!(call.status, ToolStatus::Ok | ToolStatus::Failed);
    let ran = item.ended_at.filter(|_| ran);
    let took = ran.map(|end| end.since(started));
    let took = took.filter(|took| took.as_secs() > 0).map(fmt::duration);
    let (glyph_name, kind) = icon(call.class);
    let counts = call.status == ToolStatus::Running && online && !waits;
    let elapsed = ElementId::from((id.clone(), "elapsed"));
    let path = matches!(call.class, ToolClass::Read | ToolClass::Edit);
    let title = call.title.lines().next().unwrap_or_default().to_string();
    // The title of an MCP call is its server and tool. Others often begin with the name.
    let own_name = call.class == ToolClass::Other && !title.starts_with(&call.name);
    let mut label = match own_name {
        true => format!("{kind}: {} {title}, {words}", call.name),
        false => format!("{kind}: {title}, {words}"),
    };
    if let Some(took) = &took {
        label = format!("{label}, {took}");
    }
    disclosure(id, open, cx)
        .aria_label(label)
        .child(glyph(glyph_name, cx))
        .when(own_name, |this| {
            this.child(div().flex_none().child(call.name.clone()))
        })
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                // The end of a path says more than its middle.
                .map(|this| {
                    if path {
                        this.text_ellipsis_middle()
                    } else {
                        this.text_ellipsis()
                    }
                })
                .font_family(theme.mono_font_family.clone())
                .text_size(theme.mono_font_size)
                .text_color(theme.muted_foreground)
                .child(title),
        )
        .children(call.diff.as_deref().map(|diff| {
            let (added, removed) = changed_lines(diff);
            h_flex()
                .flex_none()
                .gap_1()
                .text_xs()
                .child(div().text_color(cx.hush().added).child(format!("+{added}")))
                .child(
                    div()
                        .text_color(cx.hush().removed)
                        .child(format!("−{removed}")),
                )
        }))
        .when(call.status != ToolStatus::Ok, |this| {
            let color = tone.color(cx);
            this.child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .text_xs()
                    .text_color(color)
                    .child(words)
                    .when(counts, |this| this.child(Elapsed::new(elapsed, started))),
            )
        })
        .children(took.map(|took| {
            div()
                .flex_none()
                .text_xs()
                .text_color(cx.hush().faint)
                .child(took)
        }))
        .on_click(toggle)
        .into_any_element()
}

pub fn details(
    details: &Details,
    item: ItemId,
    all: impl Fn(&App) -> String + 'static,
    cx: &App,
) -> AnyElement {
    let id = |part: &'static str| ElementId::from((ElementId::from(part), item.to_string()));
    let label = |text: &'static str| {
        div()
            .text_xs()
            .font_medium()
            .text_color(cx.hush().faint)
            .child(text)
    };
    let cut = details.printed > details.output.len();
    let nothing = details.output.trim().is_empty();
    v_flex()
        .id(id("details"))
        .test_support()
        .pl(px(21.))
        .pt_1()
        .pb_2()
        .gap_2()
        .min_w_0()
        .children(details.input.clone().map(|input| {
            v_flex()
                .gap_1()
                .child(label("Input"))
                .child(CodeBlock::new(id("input"), input).max_height(px(200.)))
        }))
        .children(
            details
                .diff
                .clone()
                .map(|diff| DiffView::new(id("diff"), diff)),
        )
        .when(!nothing, |this| {
            this.child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(label("Output"))
                            .when(cut, |this| {
                                this.child(
                                    Button::new(id("copy-all"))
                                        .for_fingers(cx)
                                        .ghost()
                                        .xsmall()
                                        .label("Copy all of it")
                                        .on_click(move |_, _, cx| super::draw::copy(all(cx), cx)),
                                )
                            }),
                    )
                    .child(CodeBlock::new(id("output"), details.output.clone())),
            )
        })
        .when(nothing && details.diff.is_none(), |this| {
            let words = if details.ended {
                "It printed nothing"
            } else {
                "Nothing printed yet"
            };
            this.child(label(words))
        })
        .into_any_element()
}
