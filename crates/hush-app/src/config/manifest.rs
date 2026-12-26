//! The manifest as text: highlighted, checked while typing, and saved only over what
//! was read.

use super::{
    SaveManifest,
    model::{Config, Replaced, Saved},
    overview::{Find, strip},
};
use crate::{
    probe,
    theme::ActiveHush as _,
    ui::{DiffView, hairline},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        highlighter::{Diagnostic, DiagnosticSeverity},
        input::{Editor, EditorState, GutterStyle, InputEvent, Position},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_protocol::sync::Subject;
use hush_sync::ManifestError;

pub struct ManifestPane {
    config: Entity<Config>,
    editor: Entity<EditorState>,
    /// What the editor marks as wrong at the moment.
    marked: Option<ManifestError>,
    /// Someone else's version beside the draft, while the user looks at it.
    difference: Option<SharedString>,
    _subscriptions: [Subscription; 3],
}

impl ManifestPane {
    pub fn new(config: Entity<Config>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("toml")
                .line_number(true)
                .folding(false)
                .soft_wrap(false)
                .default_value(config.read(cx).draft.clone())
        });
        let _subscriptions = [
            cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = editor.read(cx).value();
                    this.config.update(cx, |config, cx| config.typed(text, cx));
                }
            }),
            cx.subscribe_in(&config, window, |this, config, _: &Replaced, window, cx| {
                let text = config.read(cx).draft.clone();
                this.editor
                    .update(cx, |editor, cx| editor.set_value(text, window, cx));
            }),
            cx.observe(&config, |this, _, cx| {
                this.mark(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            config,
            editor,
            marked: None,
            difference: None,
            _subscriptions,
        };
        this.mark(cx);
        this
    }

    /// Underline the line that is wrong.
    fn mark(&mut self, cx: &mut Context<Self>) {
        let config = self.config.read(cx);
        if config.theirs.is_none() {
            self.difference = None;
        }
        if config.problem == self.marked {
            return;
        }
        self.marked = config.problem.clone();
        let line = self.marked.as_ref().and_then(|problem| problem.line);
        let line = line.map(|line| line.saturating_sub(1));
        let length = line.and_then(|at| config.draft.lines().nth(at));
        let length = length.map_or(0, |line| line.encode_utf16().count());
        let message = self.marked.as_ref().map(|problem| problem.message.clone());
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            if let Some(marks) = editor.diagnostics_mut() {
                marks.reset(&text);
                if let (Some(line), Some(message)) = (line, message) {
                    let place = |character| Position::new(line as u32, character);
                    let mark = Diagnostic::new(place(0)..place(length as u32), message);
                    marks.push(mark.with_severity(DiagnosticSeverity::Error));
                }
            }
            cx.notify();
        });
    }

    fn go_to(&self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let place = Position::new(line.saturating_sub(1) as u32, 0);
        self.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(place, window, cx);
            editor.focus(window, cx);
        });
    }

    pub fn find(&self, what: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let line = place_of(&self.config.read(cx).draft, what);
        self.go_to(line.unwrap_or(1), window, cx);
    }

    fn revert(&self, window: &mut Window, cx: &mut Context<Self>) {
        let config = self.config.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let config = config.clone();
            alert
                .title("Drop your unsaved edits?")
                .description("The manifest goes back to how it was last saved.")
                .confirm()
                .ok_text("Drop edits")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    config.update(cx, |config, cx| {
                        config.revert(cx);
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let config = self.config.read(cx);
        let edited = config.is_edited();
        let state = match (&config.saved, config.saving, edited) {
            (_, true, _) => "Saving",
            (Saved::Known(None), ..) => "Not saved yet",
            (_, _, true) => "Unsaved edits",
            _ => "",
        };
        h_flex()
            .flex_none()
            .h(px(40.))
            .pl_4()
            .pr_2()
            .gap_2()
            .child(
                Icon::new(IconName::FileText)
                    .size(px(14.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div().font_medium().child("fleet.toml"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .child(state),
            )
            .child(
                Button::new("revert-manifest")
                    .ghost()
                    .small()
                    .icon(IconName::Undo2)
                    .accessibility_label("Drop unsaved edits")
                    .tooltip("Drop unsaved edits")
                    .disabled(!edited || config.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
            )
            .child(
                Button::new("save-manifest")
                    .small()
                    .label("Save")
                    .tooltip_with_action(
                        "Save, then see what it would change",
                        &SaveManifest,
                        Some("Config"),
                    )
                    .disabled(!config.can_save())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.config.update(cx, |config, cx| config.save(cx));
                    })),
            )
    }

    fn theirs(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theirs = self.config.read(cx).theirs.clone()?;
        let shown = self.difference.is_some();
        let say = "The manifest was changed elsewhere while you edited it.";
        Some(
            v_flex()
                .flex_none()
                .px_3()
                .pb_2()
                .gap_2()
                .child(strip(IconName::TriangleAlert, cx.hush().waiting, say, cx))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("show-difference")
                                .ghost()
                                .small()
                                .label(match shown {
                                    true => "Hide the difference",
                                    false => "Show the difference",
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.difference = match shown {
                                        true => None,
                                        false => {
                                            let mine = &this.config.read(cx).draft;
                                            Some(difference(&theirs.toml, mine).into())
                                        }
                                    };
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("use-theirs")
                                .small()
                                .label("Use the other version")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.config.update(cx, |config, cx| config.take_theirs(cx));
                                })),
                        )
                        .child(
                            Button::new("save-mine")
                                .small()
                                .label("Save mine over it")
                                .disabled(!self.config.read(cx).can_save_mine())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.config.update(cx, |config, cx| config.save_mine(cx));
                                })),
                        ),
                )
                .children(
                    self.difference
                        .clone()
                        .map(|patch| DiffView::new("difference", patch).max_height(px(260.))),
                ),
        )
    }

    fn problem(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let config = self.config.read(cx);
        let line = config.problem.as_ref().and_then(|problem| problem.line);
        let text = match (&config.save_failed, &config.problem) {
            (Some(why), _) => format!("Not saved. {why}"),
            (None, Some(problem)) => match line {
                Some(line) => format!("Line {line}: {}", problem.message),
                None => problem.message.clone(),
            },
            (None, None) => return None,
        };
        let failed = cx.hush().failed;
        Some(
            h_flex()
                .id("manifest-problem")
                .test_support()
                .flex_none()
                .items_start()
                .px_4()
                .py_2()
                .gap_2()
                .bg(failed.opacity(0.1))
                .child(
                    Icon::new(IconName::CircleAlert)
                        .flex_none()
                        .mt(px(3.))
                        .size(px(14.))
                        .text_color(failed),
                )
                .child(
                    div()
                        .id("manifest-problem-text")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .child(text),
                )
                .children(line.map(|line| {
                    Button::new("go-to-problem")
                        .flex_none()
                        .ghost()
                        .xsmall()
                        .label("Go to line")
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.go_to(line, window, cx)),
                        )
                })),
        )
    }
}

impl Render for ManifestPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        probe::rendered("config_manifest", cx);
        v_flex()
            .size_full()
            .child(self.header(cx))
            .child(hairline(cx))
            .children(self.theirs(cx))
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.editor)
                        .aria_label("Manifest")
                        .appearance(false)
                        .gutter_style(GutterStyle::default().with_gap(px(14.)))
                        .h(relative(1.)),
                ),
            )
            .children(self.problem(cx))
    }
}

/// The line of a thing's table, counted from 1.
fn place_of(toml: &str, what: &Find) -> Option<usize> {
    let kind = match what.subject {
        Subject::Harness => "harness",
        Subject::Skill => "skills",
        Subject::McpServer => "mcp",
        Subject::Tool => "tool",
        Subject::Instructions => "instructions",
    };
    let names: Vec<&str> = match (what.subject, what.harness) {
        (Subject::Harness, Some(kind)) => vec![kind.binary(), kind.slug()],
        (Subject::Harness | Subject::McpServer | Subject::Tool, _) => vec![&what.name],
        _ => vec![],
    };
    let speaks = |line: &str| {
        let Some(header) = line.trim_start().strip_prefix('[') else {
            return false;
        };
        let header = header.split(']').next().unwrap_or_default();
        let mut parts = header.split('.').map(|part| part.trim().trim_matches('"'));
        parts.next() == Some(kind)
            && (names.is_empty() || parts.next().is_some_and(|name| names.contains(&name)))
    };
    toml.lines().position(speaks).map(|at| at + 1)
}

fn difference(theirs: &str, mine: &str) -> String {
    let diff = similar::TextDiff::from_lines(theirs, mine);
    let mut diff = diff.unified_diff();
    diff.context_radius(2)
        .header("a/fleet.toml", "b/fleet.toml")
        .to_string()
}
