//! Starting a thread: project, prompt, mode and agents. See "New thread" and "Terms
//! notes" in `docs/design/app.md`.

mod crew;
mod folders;
mod modes;
pub mod setup;
pub(crate) mod terms;

use crate::{
    composer::prompt::{self, Prompt, PromptEvent},
    fleet::{DaemonId, FleetExt as _, Topic},
    nav::{self, Route},
    prefs,
    theme::ActiveHush as _,
    toast,
    ui::{
        ForFingers as _, Mascot, agent_spec::harnesses, fmt, is_touch, margin, menu_item, switch,
    },
};
use crew::{Crew, Edited};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::DropdownMenu as _,
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex,
    },
    prelude::*,
    *,
};
use hush_core::{harness::HarnessStatus, ids::ProjectId};
use hush_protocol::{Request, Response};
use serde::{Deserialize, Serialize};
use setup::{Mode, Setup};
use std::collections::BTreeMap;

pub(crate) fn init(cx: &mut App) {
    folders::init(cx);
}

/// Choose a folder on any machine, then start a thread in it.
pub fn add_project(window: &mut Window, cx: &mut App) {
    let online = cx.daemons();
    let online = online.read(cx).list().iter().find(|d| d.is_online());
    let Some(daemon) = online.map(|d| d.id) else {
        return toast::failed(
            "No machine is online, so there are no folders to choose from.",
            cx,
        );
    };
    folders::browse(daemon, window, cx, |project, _, cx| {
        nav::go(Route::NewThreadIn(project), cx)
    });
}

/// Stored under the preference `new_thread`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Remembered {
    last: Option<ProjectId>,
    setups: BTreeMap<ProjectId, Setup>,
}

const REMEMBERED: &str = "new_thread";

pub struct NewThreadView {
    /// The route that shows it.
    route: Route,
    project: Option<ProjectId>,
    prompt: Entity<Prompt>,
    crew: Entity<Crew>,
    /// The user has changed the setup, so it is theirs to keep.
    edited: bool,
    starting: Option<Task<()>>,
    trusting: Option<Task<()>>,
    looking: Option<Task<()>>,
    /// Enter was pressed while something was missing.
    pressed: bool,
    _subscriptions: Vec<Subscription>,
}

/// The project as far as this page needs it.
struct Place {
    daemon: DaemonId,
    online: bool,
    name: String,
    path: String,
    trusted: bool,
    is_git: bool,
    machine: Option<String>,
}

impl NewThreadView {
    pub(crate) fn can_discard(&self, cx: &App) -> bool {
        self.project.map(Route::NewThreadIn) == Some(self.route)
            && !self.edited
            && self.starting.is_none()
            && self.trusting.is_none()
            && self.looking.is_none()
            && self.prompt.read(cx).untouched(cx)
    }

    /// For `project` if it was chosen already.
    pub fn new(project: Option<ProjectId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let route = project.map_or(Route::NewThread, Route::NewThreadIn);
        let key = project.map_or("new".into(), |id| format!("new in {id}"));
        let prompt = cx.new(|cx| Prompt::new(key, 3, window, cx));
        prompt.update(cx, |prompt, cx| {
            prompt.set_placeholder("What should be done?", window, cx)
        });
        let setup = Setup::suggest(&harnesses(DaemonId::LOCAL, cx));
        let crew = cx.new(|cx| Crew::new(setup, DaemonId::LOCAL, window, cx));
        let _subscriptions = vec![
            cx.subscribe_in(&cx.daemons(), window, |this, _, changed, window, cx| {
                let shown = [Topic::Projects, Topic::Machines, Topic::Status];
                if shown.iter().any(|topic| changed.changes.touches(*topic)) {
                    this.catch_up(window, cx);
                }
            }),
            cx.subscribe_in(&prompt, window, |this, _, event, window, cx| match event {
                PromptEvent::Submit => this.start(window, cx),
                PromptEvent::Edited => {
                    this.pressed = false;
                    cx.notify();
                }
            }),
            cx.subscribe(&crew, |this, _, Edited, cx| {
                (this.edited, this.pressed) = (true, false);
                cx.notify();
            }),
            cx.observe_in(&nav::navigator(cx), window, |this, _, window, cx| {
                this.write_soon(window, cx)
            }),
        ];
        let mut this = Self {
            route,
            project,
            prompt,
            crew,
            edited: false,
            starting: None,
            trusting: None,
            looking: None,
            pressed: false,
            _subscriptions,
        };
        this.catch_up(window, cx);
        this.write_soon(window, cx);
        this
    }

    /// The shell takes the focus when it shows another page, so go after it.
    fn write_soon(&self, window: &mut Window, cx: &mut Context<Self>) {
        if is_touch(cx) {
            return; // the keyboard would cover half the page
        }
        let this = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| {
                if nav::current(cx) == this.route {
                    this.prompt
                        .update(cx, |prompt, cx| prompt.focus(window, cx));
                }
            });
        });
    }

    /// Projects and harnesses may only be known after the page opened.
    fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self
            .project
            .is_none_or(|id| cx.fleet().project(id).is_none());
        if gone && let Some(project) = usual_project(cx) {
            return self.choose(project, window, cx);
        }
        if !self.edited {
            self.load_setup(window, cx);
        }
        cx.notify();
    }

    fn choose(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.project = Some(project);
        self.pressed = false;
        self.load_setup(window, cx);
        cx.notify();
    }

    /// What this project was last started with, or a suggestion.
    fn load_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place(cx);
        let daemon = place.map_or(DaemonId::LOCAL, |place| place.daemon);
        let known = harnesses(daemon, cx);
        let mut remembered: Remembered = prefs::get(REMEMBERED, cx);
        let setup = self.project.and_then(|id| remembered.setups.remove(&id));
        let setup = match setup {
            Some(setup) => setup.repaired(&known),
            None => Setup::suggest(&known),
        };
        self.edited = false;
        self.crew
            .update(cx, |crew, cx| crew.load(setup, daemon, window, cx));
    }

    fn place(&self, cx: &App) -> Option<Place> {
        let fleet = cx.fleet();
        let project = fleet.project(self.project?)?;
        Some(Place {
            daemon: project.daemon,
            online: project.online,
            name: project.name.clone(),
            path: project.path.clone(),
            trusted: project.trusted,
            is_git: project.is_git,
            machine: fleet.machine_of(project.daemon).map(|m| m.name.clone()),
        })
    }

    /// What is still missing before this can start.
    fn missing(&self, place: Option<&Place>, known: &[HarnessStatus], cx: &App) -> Option<String> {
        let Some(place) = place else {
            return Some("Choose a project first.".into());
        };
        if !place.online {
            let machine = place.machine.as_deref().unwrap_or("Its machine");
            return Some(format!("{machine} is out of reach."));
        }
        if !place.trusted {
            return Some(format!("Say whether you trust {} first.", place.name));
        }
        let setup = &self.crew.read(cx).setup;
        if let Some(why) = setup.problem(known, place.is_git) {
            return Some(why);
        }
        let prompt = self.prompt.read(cx);
        if prompt.has_images() {
            let blind = setup.slots().iter().map(|s| s.spec.harness).find(|kind| {
                let status = known.iter().find(|h| h.kind == *kind);
                status.is_some_and(|h| !h.capabilities.images)
            });
            if let Some(kind) = blind {
                return Some(format!("{} cannot look at pictures.", kind.label()));
            }
        }
        // Pictures alone say nothing about what to do with them.
        (!prompt.has_words(cx)).then(|| "Write what should be done.".into())
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting.is_some() {
            return;
        }
        let place = self.place(cx);
        let daemon = place.as_ref().map(|place| place.daemon);
        let is_git = place.as_ref().is_some_and(|place| place.is_git);
        let known = daemon.map_or(Vec::new(), |daemon| harnesses(daemon, cx));
        let missing = self.missing(place.as_ref(), &known, cx);
        let (Some(daemon), Some(project), None) = (daemon, self.project, missing) else {
            self.pressed = true;
            return cx.notify();
        };
        let Some(message) = self.prompt.update(cx, |prompt, cx| prompt.message(cx)) else {
            return;
        };
        let setup = self.crew.read(cx).setup.clone();
        let images = message.images.iter().map(|p| (*p.upload).clone());
        let request = Request::CreateThread {
            project,
            title: None,
            orchestration: setup.build(),
            prompt: message.text.trim().to_string(),
            images: images.collect(),
            worktree: setup.in_worktree(is_git),
        };
        let created = cx.call(daemon, request);
        self.starting = Some(cx.spawn_in(window, async move |this, cx| {
            let created = created.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.starting = None;
                match created {
                    Ok(Response::Thread { thread }) => {
                        remember(project, setup, cx);
                        this.prompt
                            .update(cx, |prompt, cx| prompt.clear(window, cx));
                        this.edited = false;
                        if nav::current(cx) == this.route {
                            nav::replace(Route::Thread(thread), cx);
                        } else {
                            toast::done("The new thread has started", cx);
                        }
                    }
                    Ok(_) => this.complain("The daemon did not start it.".into(), cx),
                    Err(failure) => this.complain(failure.message, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn complain(&self, why: String, cx: &mut Context<Self>) {
        self.prompt
            .update(cx, |prompt, cx| prompt.complain(why, cx));
    }

    fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.place(cx).filter(|p| p.online).map(|p| p.daemon);
        let this = cx.weak_entity();
        let daemon = daemon.unwrap_or(DaemonId::LOCAL);
        window.defer(cx, move |window, cx| {
            folders::browse(daemon, window, cx, move |project, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.choose(project, window, cx);
                    this.write_soon(window, cx);
                });
            })
        });
    }

    fn trust(&mut self, cx: &mut Context<Self>) {
        let Some((project, place)) = self.project.zip(self.place(cx)) else {
            return;
        };
        let request = Request::UpdateProject {
            project,
            name: None,
            trusted: Some(true),
            archived: None,
        };
        let trusted = cx.call(place.daemon, request);
        self.trusting = Some(cx.spawn(async move |this, cx| {
            let trusted = trusted.await;
            let _ = this.update(cx, |this, cx| {
                this.trusting = None;
                if let Err(failure) = trusted {
                    toast::failed(failure.message, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The user may have made the folder a repository since. The daemon looks when a
    /// project it knows is added.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.place(cx) else { return };
        let request = Request::AddProject {
            path: place.path,
            name: None,
            trusted: false, // does not take back what was said before
        };
        let looked = cx.call(place.daemon, request);
        self.looking = Some(cx.spawn(async move |this, cx| {
            let looked = looked.await;
            let _ = this.update(cx, |this, cx| {
                this.looking = None;
                if let Err(failure) = looked {
                    toast::failed(failure.message, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn project_button(
        &self,
        window: &Window,
        place: Option<&Place>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let quiet = cx.theme().muted_foreground;
        let room =
            window.viewport_size().width.min(WIDTH) - margin(cx).to_pixels(window.rem_size()) * 2.;
        struct Machine {
            name: SharedString,
            projects: Vec<(ProjectId, SharedString)>,
        }
        let machines: Vec<Machine> = {
            let fleet = cx.fleet();
            let mut machines: BTreeMap<DaemonId, Machine> = BTreeMap::new();
            for project in fleet
                .projects()
                .filter(|p| !p.archived && p.online && p.workspace.is_none())
            {
                let machine = machines.entry(project.daemon).or_insert_with(|| {
                    let machine = fleet.machine_of(project.daemon);
                    let name = machine.map_or("This machine".into(), |m| m.name.clone());
                    Machine {
                        name: name.into(),
                        projects: Vec::new(),
                    }
                });
                machine
                    .projects
                    .push((project.id, project.name.clone().into()));
            }
            machines.into_values().collect()
        };
        let many = cx.daemons().read(cx).list().len() > 1;
        let (current, this) = (self.project, cx.weak_entity());
        let label = place.map_or("Choose a project".into(), |place| place.name.clone());
        let animal = many.then(|| {
            let fleet = cx.fleet();
            let machine = fleet.machine_of(place?.daemon)?;
            let name = div()
                .min_w_0()
                .text_color(quiet)
                .child(machine.name.clone());
            let animal = Mascot::of_machine(&machine).size(px(20.));
            Some(
                h_flex()
                    .flex_none()
                    .when(is_touch(cx), |row| row.max_w_full())
                    .gap(px(6.))
                    .child(animal)
                    .child(name),
            )
        });
        h_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .when(is_touch(cx), |row| row.flex_wrap().gap_y_1())
            .child(
                Button::new("project")
                    .for_fingers(cx)
                    .outline()
                    .flex_none()
                    .icon(IconName::Folder)
                    .map(|button| caption(button, shorten(&label, 32), cx))
                    .when(is_touch(cx), |button| button.max_w(room).px(px(8.)))
                    .dropdown_caret(true)
                    .accessibility_label(format!("Project: {label}"))
                    .dropdown_menu(move |menu, _, cx| {
                        let mut menu = menu.scrollable(true).max_h(px(360.)).min_w(px(220.));
                        for machine in &machines {
                            if many {
                                menu = menu.label(machine.name.clone());
                            }
                            for (id, name) in &machine.projects {
                                let (id, this) = (*id, this.clone());
                                let item = menu_item(name.clone(), cx);
                                menu = menu.item(item.checked(current == Some(id)).on_click(
                                    move |_, window, cx| {
                                        let _ =
                                            this.update(cx, |this, cx| this.choose(id, window, cx));
                                    },
                                ));
                            }
                        }
                        let this = this.clone();
                        menu.separator().item(
                            menu_item("Add a project", cx)
                                .icon(IconName::Plus)
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        this.update(cx, |this, cx| this.add_project(window, cx));
                                }),
                        )
                    }),
            )
            .children(animal.flatten())
            .children(place.map(|place| {
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_xs()
                    .text_color(cx.hush().faint)
                    .child(place.path.clone())
            }))
    }

    fn trust_question(&self, place: &Place, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let machine = place.machine.as_deref().unwrap_or("that machine");
        v_flex()
            .id("trust")
            .p_3()
            .gap_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.hush().waiting.opacity(0.35))
            .child(
                div()
                    .font_semibold()
                    .child(format!("Do you trust {}?", place.name)),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(format!(
                "A repository can bring its own hooks, skills and MCP servers. They run commands \
                 on {machine} as soon as an agent starts, before you are asked anything. Trust it \
                 if you wrote it or know who did.",
            )))
            .child(
                h_flex().child(
                    Button::new("trust-project")
                        .for_fingers(cx)
                        .small()
                        .outline()
                        .map(|button| {
                            caption(button, format!("Trust {}", shorten(&place.name, 28)), cx)
                        })
                        .loading(self.trusting.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.trust(cx))),
                ),
            )
            .test_support()
    }

    fn worktree(&self, place: Option<&Place>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let setup = &self.crew.read(cx).setup;
        let lanes = setup.mode == Mode::Lanes;
        // Nothing is said about git before there is a project.
        let is_git = place.is_none_or(|place| place.is_git);
        let label = if lanes {
            "A new worktree for every lane"
        } else {
            "Work in a new worktree"
        };
        let control = Switch::new("worktree")
            .small()
            .map(|switch| match is_touch(cx) {
                true => switch.accessibility_label(label),
                false => switch.label(label),
            })
            .tooltip("A folder of its own on a new branch. Your checkout stays as it is.");
        let change = |this: &mut Self, on, cx: &mut Context<Self>| {
            this.edited = true;
            this.crew.update(cx, |crew, _| crew.setup.worktree = on);
            cx.notify();
        };
        let on = setup.in_worktree(is_git);
        let works = is_git && !lanes;
        let changed = cx.listener(move |this, on: &bool, _, cx| change(this, *on, cx));
        let control = switch(control, on, works, changed, cx);
        h_flex()
            .px_3()
            .py_2()
            .gap_x_3()
            .flex_wrap()
            .when(is_touch(cx), |row| row.px(px(8.)).gap_x_1())
            .child(control)
            .when(is_touch(cx), |row| {
                row.child(
                    div()
                        .id("worktree-label")
                        .flex_1()
                        .min_w_0()
                        .child(label)
                        .test_support()
                        .when(works, |label| {
                            label.on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                change(this, !on, cx);
                            }))
                        }),
                )
            })
            .when(!is_git, |this| {
                this.child(
                    h_flex()
                        .when(is_touch(cx), |row| row.flex_wrap().max_w_full())
                        .id("no-git")
                        .test_support()
                        .gap_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("This folder is not a git repository.")
                        .child(
                            Button::new("look-again")
                                .for_fingers(cx)
                                .xsmall()
                                .ghost()
                                .map(|button| caption(button, "Look again", cx))
                                .tooltip("After you ran git init in it")
                                .loading(self.looking.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.look_again(cx))),
                        ),
                )
            })
    }

    fn prompt_box(
        &self,
        place: Option<&Place>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let worktree = self.worktree(place, cx);
        let theme = cx.theme();
        let field = theme.input_background();
        let edge = match self.prompt.read(cx).has_focus(window, cx) {
            true => theme.ring,
            false => theme.input,
        };
        let field = v_flex()
            .id("new-prompt")
            .w_full()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(edge)
            .bg(field)
            .child(self.prompt.clone())
            .on_click(cx.listener(|this, _, window, cx| {
                this.prompt
                    .update(cx, |prompt, cx| prompt.focus(window, cx))
            }))
            .child(worktree);
        prompt::takes_files(field, &self.prompt, cx).test_support()
    }

    fn footer(
        &self,
        compact: bool,
        missing: Option<String>,
        place: Option<&Place>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let setup = &self.crew.read(cx).setup;
        let ready = missing.is_none();
        let color = if self.pressed && !ready {
            cx.hush().waiting
        } else {
            cx.theme().muted_foreground
        };
        let words = missing.unwrap_or_else(|| {
            let now = setup.build().initial_agents().len();
            let machine = place.and_then(|p| p.machine.clone());
            let machine = machine.map(|m| format!(" on {m}")).unwrap_or_default();
            match setup.mode {
                Mode::Pipeline => format!(
                    "{}, one after the other{machine}",
                    fmt::plural(now, "stage")
                ),
                Mode::Orchestrator => format!("The lead starts{machine}"),
                _ => format!("{}{machine}", fmt::plural(now, "agent")),
            }
        });
        h_flex()
            .flex_none()
            .w_full()
            .justify_center()
            .border_t_1()
            .border_color(cx.hush().hairline)
            .child(
                h_flex()
                    .w_full()
                    .max_w(WIDTH)
                    .px(margin(cx))
                    .py_3()
                    .gap_3()
                    .justify_end()
                    .when(compact, |row| row.flex_col().gap(px(4.)).py(px(4.)))
                    .child(
                        div()
                            .id(if ready { "ready" } else { "missing" })
                            .when(!compact, |words| words.flex_1())
                            .when(compact, |words| {
                                words.w_full().max_h(rems(2.6)).overflow_y_scroll()
                            })
                            .min_w_0()
                            .text_color(color)
                            .child(words)
                            .test_support(),
                    )
                    .child(
                        Button::new("start")
                            .for_fingers(cx)
                            .primary()
                            .label("Start")
                            .tooltip("Start (Enter)")
                            .loading(self.starting.is_some())
                            .disabled(!ready || self.starting.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}

fn caption(button: Button, label: impl Into<SharedString>, cx: &App) -> Button {
    let label = label.into();
    if !is_touch(cx) {
        return button.label(label);
    }
    button
        .max_w_full()
        .h_auto()
        .py_1()
        .accessibility_label(label.clone())
        .child(div().min_w_0().whitespace_normal().child(label))
}

/// Button labels do not truncate, and folder names can be long.
fn shorten(name: &str, most: usize) -> String {
    if name.chars().count() <= most {
        return name.to_string();
    }
    let start: String = name.chars().take(most - 1).collect();
    format!("{}…", start.trim_end())
}

const WIDTH: Pixels = px(784.);

/// The last one started in, else the one with the newest thread, else any.
fn usual_project(cx: &App) -> Option<ProjectId> {
    let remembered: Remembered = prefs::get(REMEMBERED, cx);
    let fleet = cx.fleet();
    let open = |id: &ProjectId| {
        fleet
            .project(*id)
            .is_some_and(|p| p.online && !p.archived && p.workspace.is_none())
    };
    let recent = || {
        let threads = fleet.threads().filter(|t| open(&t.project));
        threads.max_by_key(|t| t.updated_at).map(|t| t.project)
    };
    let any = || fleet.projects().map(|p| p.id).find(open);
    remembered.last.filter(open).or_else(recent).or_else(any)
}

fn remember(project: ProjectId, setup: Setup, cx: &mut App) {
    terms::mark_seen(&setup.harnesses(), cx);
    let mut remembered: Remembered = prefs::get(REMEMBERED, cx);
    remembered.last = Some(project);
    remembered.setups.insert(project, setup);
    prefs::set(REMEMBERED, &remembered, cx);
}

impl Render for NewThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.place(cx);
        let known = place
            .as_ref()
            .map_or(Vec::new(), |p| harnesses(p.daemon, cx));
        let missing = self.missing(place.as_ref(), &known, cx);
        let compact =
            is_touch(cx) && window.viewport_size().width < rems(16.).to_pixels(window.rem_size());
        let unseen = terms::unseen(self.crew.read(cx).setup.harnesses(), cx);
        let untrusted = place.as_ref().filter(|p| !p.trusted && p.online);
        let this = cx.weak_entity();
        let notes: Vec<_> = unseen
            .into_iter()
            .map(|kind| {
                let this = this.clone();
                let seen = move |_: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                };
                terms::note(kind, seen, cx)
            })
            .collect();
        v_flex()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    v_flex()
                        .id("new-thread")
                        .size_full()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_none()
                                .w_full()
                                .max_w(WIDTH)
                                .px(margin(cx))
                                .py_6()
                                .gap_5()
                                .child(
                                    v_flex()
                                        .gap_3()
                                        // A small screen says it at its top.
                                        .when(!is_touch(cx), |this| {
                                            let title = div().text_lg().font_semibold();
                                            this.child(title.child("New thread"))
                                        })
                                        .child(self.project_button(window, place.as_ref(), cx))
                                        .children(
                                            untrusted.map(|place| self.trust_question(place, cx)),
                                        )
                                        .child(self.prompt_box(place.as_ref(), window, cx)),
                                )
                                .child(self.crew.clone()),
                        )
                        .overflow_y_scrollbar(),
                ),
            )
            // Next to Start, so that it has been on screen by then.
            .when(!notes.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("notes")
                        .test_support()
                        .flex_none()
                        .max_h(window.viewport_size().height * 0.4)
                        .when(compact, |notes| notes.max_h(relative(0.3)))
                        .items_center()
                        .border_t_1()
                        .border_color(cx.hush().hairline)
                        .overflow_y_scroll()
                        .child(div().w_full().max_w(WIDTH).px(margin(cx)).children(notes)),
                )
            })
            .child(self.footer(compact, missing, place.as_ref(), cx))
    }
}
