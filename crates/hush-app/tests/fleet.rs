//! The fleet page on made-up machines: `basalt` runs its own daemon, `cirrus` is only
//! reached over ssh, `juniper` is the Mac the app runs on.

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Pixels, Point, TestAppContext,
    Window, WindowBounds, WindowOptions, component::WindowExt as _, px, size,
    test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    fleet_view::{self, grid::layout::layout},
    nav::{self, Route},
    prefs::Prefs,
    probe,
    shell::Shell,
};
use hush_core::{
    event::Event,
    fleet::{CoreRequest, JobState, Machine, MachineLink},
    ids::{AgentId, JobId, MachineId},
};
use hush_net::client::View;
use hush_protocol::Request;
use std::time::Duration;

struct Page<'a> {
    window: AnyWindowHandle,
    cx: &'a mut TestAppContext,
}

async fn open(views: Vec<View>, cx: &mut TestAppContext) -> Page<'_> {
    let opened = cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install_views(views, cx);
        cx.set_reduce_motion(true);
        nav::go(Route::Fleet, cx);
        let bounds = Bounds::new(Point::default(), size(px(1280.), px(1400.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Shell::new(window, cx))
        })
    });
    let window = opened.await.expect("the window opens").0;
    let mut page = Page { window, cx };
    page.settle();
    demo::heard();
    page
}

fn key(uuid: uuid::Uuid) -> u64 {
    uuid.as_u128() as u64
}

impl Page<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.executor().advance_clock(Duration::from_millis(200));
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        self.cx.run_until_parked();
    }

    fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| f(window, cx))
            .unwrap();
        self.settle();
        result
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.act(|window, cx| window.click(id, cx));
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.act(|window, cx| window.press(key, cx));
        }
    }

    fn input(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    fn shows(&mut self, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        self.act(|window, _| window.try_find(id).is_some())
    }

    fn dialog(&mut self) -> bool {
        self.act(|window, cx| window.has_active_dialog(cx))
    }

    fn machine(&mut self, name: &str) -> Machine {
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            let machine = fleet.machines().into_iter().find(|m| m.name == name);
            machine.expect("a demo machine").it.clone()
        })
    }

    fn agent(&mut self, name: &str) -> AgentId {
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            let agent = fleet.agents().find(|a| a.persona.name == name);
            agent.expect("a demo agent").id
        })
    }

    /// The cores an agent holds, and whether the user gave it them.
    fn held(&mut self, agent: &str, machine: &str) -> Option<(String, bool)> {
        let (agent, machine) = (self.agent(agent), self.machine(machine).id);
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            let mut leases = fleet.leases();
            let lease = leases.find(|l| l.agent == agent && l.machine == machine)?;
            Some((lease.cores.to_string(), lease.by_user))
        })
    }

    fn running_job(&mut self, machine: MachineId) -> JobId {
        self.cx.update(|cx| {
            let fleet = cx.fleet();
            let mut jobs = fleet.jobs();
            let job = jobs.find(|j| j.machine == machine && !j.state.is_over());
            job.expect("a running job").id
        })
    }

    /// The middle of a core's cell in the window.
    fn cell(&mut self, machine: &str, core: u16) -> Point<Pixels> {
        let machine = self.machine(machine);
        let cores = machine.info.expect("measured").cores;
        self.act(|window, _| {
            let area = window.find(("cores", key(machine.id.as_uuid()))).bounds();
            let layout = layout(&cores, area.size.width);
            let mut cells = layout.cells.iter();
            let cell = cells.find(|c| cores[c.core].index == core).expect("a cell");
            area.origin + cell.bounds.center()
        })
    }

    fn drag(&mut self, machine: &str, from: u16, to: u16) {
        let (from, to) = (self.cell(machine, from), self.cell(machine, to));
        self.act(|window, cx| window.drag(from, to, cx));
    }

    fn click_core(&mut self, machine: &str, core: u16) {
        self.drag(machine, core, core);
    }

    fn menu(&mut self, machine: MachineId, keys: &str) {
        self.click(("machine-menu", key(machine.as_uuid())));
        self.press(keys);
    }
}

#[gpui_kit::test]
async fn dragging_over_cores_claims_the_free_ones(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    // From a core Yara holds to a free one.
    page.drag("basalt", 11, 13);
    page.input("alma");
    page.press("enter");
    assert_eq!(
        page.held("Alma", "basalt"),
        Some(("0-7,12-13".into(), true))
    );
    assert_eq!(page.held("Yara", "basalt"), Some(("8-11".into(), false)));
    let claims: Vec<_> = demo::heard()
        .into_iter()
        .filter(|r| matches!(r, Request::ClaimCores { .. }))
        .collect();
    assert!(
        matches!(&claims[..], [Request::ClaimCores { request: CoreRequest::Exact { cores }, .. }]
            if cores.to_string() == "0-7,12-13"),
        "with those it had, which a claim replaces: {claims:?}"
    );
    assert!(!page.shows("core-details"), "done, so the details close");
}

#[gpui_kit::test]
async fn cores_are_claimed_and_released_by_keyboard(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    page.press("secondary-k");
    page.input("cirrus");
    page.press("enter");
    // On cirrus, whose first four cores Sage holds.
    page.press("right right right right right shift-right enter");
    page.input("sage");
    page.press("enter");
    assert_eq!(page.held("Sage", "cirrus"), Some(("0-3,5-6".into(), true)));

    page.press("enter");
    assert!(
        page.shows("release-cores"),
        "a held core offers to be released"
    );
    page.press("enter");
    assert_eq!(page.held("Sage", "cirrus"), None);
    page.press("shift-right escape");
    assert!(!page.shows("core-details"));
}

#[gpui_kit::test]
async fn a_core_is_released_from_its_cell(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    page.click_core("basalt", 2);
    page.click("release-cores");
    assert_eq!(page.held("Alma", "basalt"), None);
    assert!(!page.shows("core-details"));
}

#[gpui_kit::test]
async fn a_refused_claim_says_why_and_stays_open(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    page.drag("basalt", 12, 13);
    // Meanwhile Yara takes one of them.
    let (agent, machine) = (page.agent("Yara"), page.machine("basalt"));
    page.act(|_, cx| {
        let daemon = cx.fleet().machine(machine.id).unwrap().daemon;
        let request = Request::ClaimCores {
            agent,
            machine: machine.id,
            request: CoreRequest::Exact {
                cores: [13].into_iter().collect(),
            },
            reason: None,
        };
        cx.send(daemon, request);
    });
    page.input("alma");
    page.press("enter");
    assert!(page.shows("claim-problem"));
    assert_eq!(page.held("Alma", "basalt"), Some(("0-7".into(), false)));
    page.press("escape");
    // What is left of the same cores is free.
    page.drag("basalt", 12, 13);
    page.input("alma");
    page.press("enter");
    assert_eq!(page.held("Alma", "basalt"), Some(("0-7,12".into(), true)));
}

#[gpui_kit::test]
async fn an_agent_leads_to_its_thread(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    let agent = page.agent("Yara");
    page.click(("fleet-agent", key(agent.as_uuid())));
    let (now, thread) =
        page.act(|_, cx| (nav::current(cx), cx.fleet().agent(agent).unwrap().thread));
    assert_eq!(now, Route::Thread(thread));
}

#[gpui_kit::test]
async fn a_machine_is_renamed_and_stops_accepting_jobs(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    let cirrus = page.machine("cirrus").id;
    page.menu(cirrus, "down enter");
    assert!(page.dialog());
    page.press("secondary-a");
    page.input("nimbus");
    page.press("enter");
    assert!(!page.dialog());
    assert_eq!(page.machine("nimbus").id, cirrus);

    page.menu(cirrus, "down down enter");
    assert!(!page.machine("nimbus").accepts_jobs);
    page.menu(cirrus, "down down enter");
    assert!(page.machine("nimbus").accepts_jobs);
}

#[gpui_kit::test]
async fn removing_a_machine_asks_first(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    let count = |page: &mut Page| page.act(|_, cx| cx.fleet().machines().len());
    let cirrus = page.machine("cirrus").id;
    page.menu(cirrus, "up enter");
    page.press("enter"); // on Cancel, which has the focus
    assert_eq!(count(&mut page), 3);
    page.menu(cirrus, "up enter");
    page.click("ok");
    assert_eq!(count(&mut page), 2);
    // One with its own daemon is disconnected.
    let basalt = page.machine("basalt").id;
    page.menu(basalt, "up enter");
    page.click("ok");
    assert_eq!(count(&mut page), 1);
}

/// Both daemons have a different running job on basalt.
fn paired_worker() -> (Vec<View>, MachineId, JobId) {
    let mut views = demo::views();
    let machine = views[1].daemon.as_ref().unwrap().machine;
    let mut worker = views[1].state.machines[&machine].clone();
    worker.link = MachineLink::Ssh {
        destination: "build@basalt".into(),
        port: None,
    };
    views[0].state.machines.insert(machine, worker);
    let job = views[0]
        .state
        .jobs
        .values_mut()
        .find(|j| !j.state.is_over())
        .unwrap();
    job.machine = machine;
    let id = job.id;
    (views, machine, id)
}

#[gpui_kit::test]
async fn disconnect_survives_a_change_of_display_owner(cx: &mut TestAppContext) {
    let (views, machine, job) = paired_worker();
    let mut page = open(views, cx).await;
    let paired = page.act(|_, cx| cx.fleet().machine(machine).unwrap().daemon);
    assert_ne!(paired, DaemonId::LOCAL);
    page.menu(machine, "up enter");
    page.act(|_, cx| demo::lose(paired, Some("No connection."), cx));
    assert_eq!(
        page.act(|_, cx| cx.fleet().machine(machine).unwrap().daemon),
        DaemonId::LOCAL
    );
    page.click("ok");
    assert!(page.dialog(), "it now needs an offline warning");
    assert!(page.act(|_, cx| cx.daemons().read(cx).get(paired).is_some()));
    page.click("ok");
    assert!(!page.dialog());
    assert!(page.act(|_, cx| cx.daemons().read(cx).get(paired).is_none()));
    assert!(matches!(
        page.machine("basalt").link,
        MachineLink::Ssh { .. }
    ));
    assert_eq!(page.running_job(machine), job);
    assert!(!demo::heard().iter().any(|r| matches!(
        r,
        Request::RemoveMachine { .. } | Request::RemoveWorker(_) | Request::CancelJob { .. }
    )));
}

#[gpui_kit::test]
async fn settings_disconnects_only_the_pairing(cx: &mut TestAppContext) {
    let (views, machine, job) = paired_worker();
    let mut page = open(views, cx).await;
    let paired = DaemonId::nth(1);
    page.act(|_, cx| {
        demo::lose(paired, Some("No connection."), cx);
        nav::go(Route::Settings, cx);
    });
    page.click("disconnect-1");
    page.click("ok");
    assert!(page.act(|_, cx| cx.daemons().read(cx).get(paired).is_none()));
    assert!(matches!(
        page.machine("basalt").link,
        MachineLink::Ssh { .. }
    ));
    assert_eq!(page.running_job(machine), job);
}

#[gpui_kit::test]
async fn removing_a_worker_rechecks_job_ids_and_keeps_the_pairing(cx: &mut TestAppContext) {
    let (views, machine, original) = paired_worker();
    let mut replacement = views[0].state.jobs[&original].clone();
    let other = views[1]
        .state
        .jobs
        .values()
        .find(|j| !j.state.is_over())
        .unwrap()
        .id;
    let mut page = open(views, cx).await;
    let paired = DaemonId::nth(1);
    page.act(|_, cx| demo::lose(paired, Some("No connection."), cx));
    page.menu(machine, "up enter");
    let new_job = JobId::new();
    replacement.id = new_job;
    page.act(|_, cx| {
        demo::happen(DaemonId::LOCAL, Event::JobRemoved { job: original }, cx);
        demo::happen(DaemonId::LOCAL, Event::Job { job: replacement }, cx);
        demo::lose(paired, None, cx);
    });
    page.click("ok");
    assert!(page.dialog(), "same count but a different job");
    assert!(page.act(|_, cx| {
        cx.fleet()
            .jobs()
            .any(|j| j.id == new_job && !j.state.is_over())
    }));
    page.click("ok");
    assert!(!page.dialog());
    page.act(|_, cx| {
        let fleet = cx.fleet();
        assert!(fleet.known_to(DaemonId::LOCAL).all(|m| m.id != machine));
        assert_eq!(fleet.machine(machine).unwrap().daemon, paired);
        assert_eq!(
            fleet.jobs().find(|j| j.id == new_job).unwrap().state,
            JobState::Cancelled
        );
        assert_eq!(
            fleet.jobs().find(|j| j.id == other).unwrap().state,
            JobState::Running
        );
    });
}

#[gpui_kit::test]
async fn a_new_ssh_link_cannot_replace_the_one_being_removed(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    let mut worker = page.machine("cirrus");
    let job = page.running_job(worker.id);
    page.menu(worker.id, "up enter");
    worker.link = MachineLink::Ssh {
        destination: "other@cirrus".into(),
        port: None,
    };
    page.act(|_, cx| {
        demo::happen(
            DaemonId::LOCAL,
            Event::Machine {
                machine: worker.clone(),
            },
            cx,
        )
    });
    page.click("ok");
    assert!(!page.dialog());
    assert_eq!(page.machine("cirrus").link, worker.link);
    assert_eq!(page.running_job(worker.id), job);
}

#[gpui_kit::test]
async fn a_job_shows_its_output_and_is_cancelled_after_asking(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    let cirrus = page.machine("cirrus").id;
    let job = page.running_job(cirrus);
    let id = key(job.as_uuid());
    page.click(("job", id));
    assert!(page.shows("job-output"));
    page.click(("job", id));
    assert!(!page.shows("job-output"));

    page.click(("cancel-job", id));
    assert!(!page.shows("job-output"), "the button is not the row");
    let state = |page: &mut Page| {
        page.act(|_, cx| {
            let fleet = cx.fleet();
            fleet.jobs().find(|j| j.id == job).unwrap().state.clone()
        })
    };
    assert!(!state(&mut page).is_over(), "not before the user agrees");
    page.click("ok");
    assert_eq!(state(&mut page), JobState::Cancelled);
}

#[gpui_kit::test]
async fn a_worker_is_added_over_ssh_once_the_login_works(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    page.click("add-machine");
    page.click("by-hand");
    page.input("root@nimbus-2:2222");
    page.press("enter");
    assert!(page.shows("add-problem"), "the reason is in the dialog");
    page.press("secondary-a");
    page.input("build@nimbus-2:2222");
    page.click("accepts-jobs");
    page.click("submit");
    assert!(!page.dialog());
    let machine = page.machine("build@nimbus-2");
    assert!(!machine.accepts_jobs);
    let link = MachineLink::Ssh {
        destination: "build@nimbus-2".into(),
        port: Some(2222),
    };
    assert_eq!(machine.link, link);
    let card = ("machine", key(machine.id.as_uuid()));
    assert!(page.shows(card), "and the page goes to it");
}

#[gpui_kit::test]
async fn enter_in_an_unfinished_form_does_nothing(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    page.click("add-machine");
    page.click(("peer", 0_usize)); // it runs hush, so it wants a code
    page.press("enter");
    assert!(page.dialog());
    assert!(!page.shows("add-problem"));
    page.press("escape");
    assert!(!page.dialog());
}

#[gpui_kit::test]
async fn a_machine_can_be_added_from_any_page(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    page.act(|_, cx| nav::go(Route::Settings, cx));
    page.act(fleet_view::add_machine);
    page.act(fleet_view::add_machine);
    assert!(page.dialog());
    page.press("escape");
    assert!(!page.dialog(), "a second request does not stack another");

    page.press("secondary-k");
    page.input("add a machine");
    page.press("enter");
    assert!(page.dialog());
    assert_eq!(page.act(|_, cx| nav::current(cx)), Route::Fleet);
}

#[gpui_kit::test]
async fn every_machine_of_a_large_fleet_is_reached(cx: &mut TestAppContext) {
    let mut page = open(demo::crowd(), cx).await;
    let machines = page.act(|_, cx| -> Vec<_> {
        cx.fleet()
            .machines()
            .iter()
            .map(|m| (m.id, m.info.is_some()))
            .collect()
    });
    assert_eq!(machines.len(), 12);
    for (machine, known) in machines {
        let id = key(machine.as_uuid());
        page.click(("overview", id));
        assert!(page.shows(("machine", id)));
        // Keys on machines without cores or readings are harmless.
        page.press("right enter escape");
        assert_eq!(
            known,
            page.act(|_, cx| cx.fleet().machine(machine).unwrap().info.is_some())
        );
    }
}

#[gpui_kit::test]
async fn an_unreachable_daemon_can_be_tried_again(cx: &mut TestAppContext) {
    let mut page = open(demo::views(), cx).await;
    let basalt = page.machine("basalt").id;
    let daemon = page.act(|_, cx| cx.fleet().machine(basalt).unwrap().daemon);
    assert_ne!(daemon, DaemonId::LOCAL);
    page.act(|_, cx| demo::lose(daemon, Some("basalt does not answer."), cx));
    let button = ("try-now", key(basalt.as_uuid()));
    assert!(page.shows(button));
    page.act(|_, cx| demo::lose(daemon, None, cx));
    assert!(!page.shows(button));
}

#[gpui_kit::test]
async fn the_page_rests_when_nothing_is_measured(cx: &mut TestAppContext) {
    let page = open(demo::views(), cx).await;
    let before = page
        .cx
        .update(|cx| (probe::renders("fleet", cx), probe::renders("core_grid", cx)));
    page.cx.executor().advance_clock(Duration::from_secs(5));
    page.cx.run_until_parked();
    let after = page
        .cx
        .update(|cx| (probe::renders("fleet", cx), probe::renders("core_grid", cx)));
    assert_eq!(before, after);
}

#[gpui_kit::test]
async fn a_machine_can_be_added_to_an_empty_fleet(cx: &mut TestAppContext) {
    let mut views = demo::views();
    views.truncate(1);
    views[0].state.machines.clear();
    let mut page = open(views, cx).await;
    page.click("add-machine");
    assert!(page.dialog());
}
