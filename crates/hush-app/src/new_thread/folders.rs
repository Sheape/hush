//! Finding a project's folder. The daemon lists them, so it works the same for the
//! machine this app runs on and for any other.

use crate::{
    bind,
    fleet::{DaemonId, FleetExt as _},
    theme::ActiveHush as _,
    ui::{ForFingers as _, Mascot},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::ids::ProjectId;
use hush_protocol::{Folder, Request, Response};

actions!(folders, [Previous, Next, Enter, Leave]);

const CONTEXT: &str = "Folders";
const ROW: Pixels = px(28.);

pub(super) fn init(cx: &mut App) {
    let context = Some("Folders > Input");
    bind("up", Previous, context, cx);
    bind("down", Next, context, cx);
    bind("secondary-down", Enter, context, cx);
    bind("secondary-up", Leave, context, cx);
}

/// A project was added.
pub struct Added(pub ProjectId);

pub struct Folders {
    daemon: DaemonId,
    /// Where the browser starts. Too much to add by accident.
    home: String,
    path: String,
    parent: Option<String>,
    folders: Vec<Folder>,
    chosen: Option<usize>,
    /// Filters the list, or takes a path to go to.
    field: Entity<InputState>,
    problem: Option<SharedString>,
    /// The answer on its way. Asking for another folder drops it.
    loading: Option<Task<()>>,
    adding: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<Added> for Folders {}

/// Open the browser over the page. `on_added` gets the new project.
pub fn browse(
    daemon: DaemonId,
    window: &mut Window,
    cx: &mut App,
    on_added: impl Fn(ProjectId, &mut Window, &mut App) + 'static,
) {
    let folders = cx.new(|cx| Folders::new(daemon, window, cx));
    let added = window.subscribe(&folders, cx, move |_, Added(project), window, cx| {
        window.close_dialog(cx);
        on_added(*project, window, cx);
    });
    let added = std::rc::Rc::new(added);
    let focus = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        let _kept = &added;
        if focus.replace(false) {
            folders.update(cx, |this, cx| this.focus(window, cx));
        }
        let enter = folders.clone();
        dialog
            .title("Add a project")
            .w(px(520.))
            .margin_top(px(72.))
            .child(folders.clone())
            .on_ok(move |_, window, cx| {
                enter.update(cx, |this, cx| this.confirm(window, cx));
                false // it closes once there is a project
            })
    });
}

impl Folders {
    fn new(daemon: DaemonId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find a folder, or type a path"));
        let _typing = cx.subscribe(&field, |this, _, event, cx| {
            if let InputEvent::Change = event {
                this.chosen = None;
                cx.notify();
            }
        });
        let mut this = Self {
            daemon,
            home: String::new(),
            path: String::new(),
            parent: None,
            folders: Vec::new(),
            chosen: None,
            field,
            problem: None,
            loading: None,
            adding: None,
            scroll: UniformListScrollHandle::new(),
            _typing,
        };
        this.go(None, window, cx);
        this
    }

    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.focus(window, cx));
    }

    fn go(&mut self, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let start = path.is_none();
        let listed = cx.call(self.daemon, Request::ListFolders { path });
        self.problem = None;
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = listed.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = None;
                match listed {
                    Ok(Response::Folders {
                        path,
                        parent,
                        folders,
                    }) => {
                        if start {
                            this.home = path.clone();
                        }
                        (this.path, this.parent, this.folders) = (path, parent, folders);
                        this.chosen = None;
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        this.field
                            .update(cx, |field, cx| field.set_value("", window, cx));
                    }
                    Ok(_) => this.problem = Some("The daemon gave no list.".into()),
                    Err(failure) => this.problem = Some(failure.message.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ask_system(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = None;
                if let Ok(Ok(Some(paths))) = chosen
                    && let Some(path) = paths.first()
                {
                    this.go(Some(path.display().to_string()), window, cx);
                }
            });
        }));
    }

    fn typed(&self, cx: &App) -> String {
        self.field.read(cx).value().trim().to_string()
    }

    /// Indices of the folders that match what was typed.
    fn shown(&self, cx: &App) -> Vec<usize> {
        let typed = self.typed(cx).to_lowercase();
        let all = self.folders.iter().enumerate();
        if is_path(&typed) {
            return all.map(|(at, _)| at).collect();
        }
        all.filter(|(_, folder)| folder.name.to_lowercase().contains(&typed))
            .map(|(at, _)| at)
            .collect()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        if shown.is_empty() {
            return;
        }
        let at = self.chosen.and_then(|c| shown.iter().position(|s| *s == c));
        let next = match at {
            None if by > 0 => 0,
            None => shown.len() - 1,
            Some(at) => at.saturating_add_signed(by).min(shown.len() - 1),
        };
        self.chosen = Some(shown[next]);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn enter(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(folder) = self.folders.get(at) {
            let path = folder.path.clone();
            self.go(Some(path), window, cx);
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.parent.clone() {
            self.go(Some(parent), window, cx);
        }
    }

    /// Enter: go to a typed path, add a repository, open any other folder. With nothing
    /// typed or chosen, add the folder the user has gone to.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        if is_path(&typed) {
            return self.go(Some(typed), window, cx);
        }
        let gone = self.path != self.home && self.problem.is_none();
        let settled = self.loading.is_none();
        if typed.is_empty() && self.chosen.is_none() && gone && settled {
            return self.add(cx);
        }
        let only = Some(self.shown(cx)).filter(|shown| !typed.is_empty() && shown.len() == 1);
        let at = self.chosen.or(only.map(|shown| shown[0]));
        match at.and_then(|at| Some((at, self.folders.get(at)?.is_git))) {
            Some((at, true)) => {
                self.chosen = Some(at);
                self.add(cx);
            }
            Some((at, false)) => self.enter(at, window, cx),
            None => {}
        }
    }

    /// What would be added: the chosen folder, else the one that is open.
    fn candidate(&self) -> Option<(String, String)> {
        let chosen = self.chosen.and_then(|at| self.folders.get(at));
        let (path, name) = match chosen {
            Some(folder) => (folder.path.clone(), folder.name.clone()),
            None => {
                let name = self.path.rsplit('/').find(|part| !part.is_empty())?;
                (self.path.clone(), name.to_string())
            }
        };
        Some((path, name))
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        if self.adding.is_some() {
            return;
        }
        let Some((path, _)) = self.candidate() else {
            return;
        };
        // Trust is a question of its own, asked on the page.
        let request = Request::AddProject {
            path,
            name: None,
            trusted: false,
        };
        let added = cx.call(self.daemon, request);
        self.problem = None;
        self.adding = Some(cx.spawn(async move |this, cx| {
            let added = added.await;
            let _ = this.update(cx, |this, cx| {
                this.adding = None;
                match added {
                    Ok(Response::Project { project }) => cx.emit(Added(project)),
                    Ok(_) => this.problem = Some("The daemon did not add it.".into()),
                    Err(failure) => this.problem = Some(failure.message.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Which machine's folders these are, when there is a choice.
    fn machines(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let machines: Vec<(DaemonId, String, Mascot)> = {
            let fleet = cx.fleet();
            let daemons = cx.daemons();
            let online = daemons.read(cx).list().iter().filter(|d| d.is_online());
            online
                .filter_map(|d| {
                    let machine = fleet.machine_of(d.id)?;
                    let animal = Mascot::of_machine(&machine).size(px(18.));
                    Some((d.id, machine.name.clone(), animal))
                })
                .collect()
        };
        (machines.len() > 1).then(|| {
            h_flex()
                .gap_1()
                .flex_wrap()
                .children(machines.into_iter().map(|(daemon, name, animal)| {
                    Button::new(("machine", daemon.0))
                        .for_fingers(cx)
                        .small()
                        .ghost()
                        .selected(daemon == self.daemon)
                        .accessibility_label(format!("Folders on {name}"))
                        .child(h_flex().gap(px(6.)).child(animal).child(name))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.daemon = daemon;
                            this.folders.clear();
                            this.path.clear();
                            this.parent = None;
                            this.go(None, window, cx);
                            this.focus(window, cx);
                        }))
                }))
        })
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shown = self.shown(cx);
        let quiet = cx.theme().muted_foreground;
        let count = shown.len();
        let rows = cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let rows = shown[range].iter().filter_map(|at| {
                let (at, folder) = (*at, this.folders.get(*at)?);
                let on = this.chosen == Some(at);
                let (hover, active) = (cx.theme().list_hover, cx.theme().list_active);
                let icon = if folder.is_git {
                    IconName::GitBranch
                } else {
                    IconName::Folder
                };
                Some(
                    h_flex()
                        .id(("folder", at))
                        .role(Role::ListItem)
                        .aria_selected(on)
                        .h(ROW)
                        .for_fingers(cx)
                        .w_full()
                        .px_2()
                        .gap_2()
                        .rounded(cx.theme().radius)
                        .cursor_pointer()
                        .map(|this| match on {
                            true => this.bg(active),
                            false => this.hover(|this| this.bg(hover)),
                        })
                        .child(
                            Icon::new(icon)
                                .small()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(folder.name.clone()),
                        )
                        .when(folder.is_git, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.hush().faint)
                                    .child("Repository"),
                            )
                        })
                        .child(
                            Button::new(("open-folder", at))
                                .for_fingers(cx)
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronRight)
                                .tooltip("Look inside")
                                .tab_stop(false)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.enter(at, window, cx)
                                })),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() > 1 {
                                return this.enter(at, window, cx);
                            }
                            this.chosen = Some(at);
                            cx.notify();
                        }))
                        .test_support(),
                )
            });
            rows.collect::<Vec<_>>()
        });
        let words = match (
            &self.problem,
            self.loading.is_some(),
            self.folders.is_empty(),
        ) {
            (Some(why), ..) => Some(why.clone()),
            (_, true, true) => Some("Looking".into()),
            (_, _, true) => Some("No folders in here".into()),
            _ if count == 0 => Some("Nothing matches".into()),
            _ => None,
        };
        let failed = self.problem.is_some();
        div()
            .h(px(236.))
            .p_1()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.hush().hairline)
            .map(|this| match words {
                Some(words) => this.child(
                    div()
                        .id("folders-empty")
                        .p_3()
                        .text_color(if failed { cx.hush().failed } else { quiet })
                        .child(words)
                        .test_support(),
                ),
                None => this.child(
                    uniform_list("folders", count, rows)
                        .track_scroll(&self.scroll)
                        .size_full(),
                ),
            })
    }
}

fn is_path(typed: &str) -> bool {
    typed.starts_with(['/', '~'])
}

impl Render for Folders {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = match self.candidate() {
            Some((_, name)) => format!("Add {}", super::shorten(&name, 28)),
            None => "Add".into(),
        };
        let quiet = cx.theme().muted_foreground;
        v_flex()
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|this, _: &Enter, window, cx| {
                if let Some(at) = this.chosen {
                    this.enter(at, window, cx)
                }
            }))
            .gap_3()
            .text_sm()
            .children(self.machines(cx))
            .child(Input::new(&self.field).aria_label("Find a folder, or type a path"))
            .child(
                h_flex()
                    .h(px(24.))
                    .gap_1()
                    .child(
                        Button::new("parent-folder")
                            .for_fingers(cx)
                            .small()
                            .ghost()
                            .icon(IconName::ArrowUp)
                            .tooltip_with_action("The folder around this one", &Leave, None)
                            .disabled(self.parent.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_start()
                            .text_color(quiet)
                            .child(self.path.clone()),
                    )
                    // The system's own dialog knows this machine only.
                    .when(self.daemon == DaemonId::LOCAL, |this| {
                        this.child(
                            Button::new("choose-folder")
                                .for_fingers(cx)
                                .small()
                                .ghost()
                                .label("Choose…")
                                .tooltip("Pick the folder in the system's own window")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.ask_system(window, cx)),
                                ),
                        )
                    }),
            )
            .child(self.list(cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-folder")
                            .for_fingers(cx)
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("add-folder")
                            .for_fingers(cx)
                            .small()
                            .primary()
                            .label(add)
                            .loading(self.adding.is_some())
                            .disabled(self.candidate().is_none() || self.adding.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                    ),
            )
    }
}
