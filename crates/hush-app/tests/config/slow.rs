//! Against a real server that takes its time, changes its mind or does not answer.

use crate::{
    daemon::{Scripted, TOML, begun, copy, ended, refuse, usual},
    pages::{LARGE, act, click, draw, open},
};
use gpui_kit::{AnyWindowHandle, App, TestAppContext, test::TestWindowExt as _};
use hush_app::{
    config::model::{self, Config, Count, Notice},
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    prefs,
};
use hush_core::{
    fleet::{Machine, MachineLink},
    ids::MachineId,
    state::State,
    sync::{Run, StepState},
};
use hush_protocol::{ErrorCode, Failure, Request, Response, sync::*};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// The state of the demo's own machine, and a plan as its daemon would make it.
pub fn demo_state(cx: &mut App) -> (MachineId, State) {
    demo::install(cx);
    let view = demo::views().remove(0);
    let machine = view.daemon.as_ref().unwrap().machine;
    (machine, view.state)
}

pub fn demo_plan(cx: &mut App) -> Plan {
    let request = Request::PlanSync {
        machines: vec![],
        configuration: None,
    };
    let answer = cx.call(DaemonId::LOCAL, request);
    let answer = futures_util::FutureExt::now_or_never(answer);
    match answer {
        Some(Ok(Response::SyncPlan(plan))) => plan,
        other => panic!("{other:?}"),
    }
}

fn is_apply(request: &Request) -> bool {
    matches!(request, Request::ApplySync { .. })
}

fn is_plan(request: &Request) -> bool {
    matches!(request, Request::PlanSync { .. })
}

/// The config page of a daemon that answers as `script` says, and as usual otherwise.
async fn scripted(
    mut script: impl FnMut(&Request, &Plan) -> Option<Option<hush_net::server::Answer>> + Send + 'static,
    cx: &mut TestAppContext,
) -> (Scripted, Plan, AnyWindowHandle) {
    // Real threads wake these tests, so the deterministic executor may park.
    cx.executor().allow_parking();
    let (machine, state, plan) = cx.update(|cx| {
        hush_app::init(Default::default(), cx);
        let (machine, state) = demo_state(cx);
        (machine, state, demo_plan(cx))
    });
    let known = plan.clone();
    let server = Scripted::new(machine, state, move |request| {
        script(request, &known).unwrap_or_else(|| usual(request, TOML, &known))
    });
    let server = Arc::new(server);
    let shared = server.clone();
    let window = open(Route::Config, LARGE, move |cx| shared.connect(cx), cx).await;
    let server = Arc::into_inner(server).expect("only used to connect");
    (server, plan, window)
}

fn until(
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
    what: &str,
    holds: impl Fn(&Config) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        // GPUI's timers are fake here, the network's are real.
        cx.executor().advance_clock(Duration::from_millis(20));
        draw(window, cx);
        let config = cx.update(model::get);
        if cx.update(|cx| holds(config.read(cx))) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn accept(window: AnyWindowHandle, cx: &mut TestAppContext) {
    click("apply-changes", window, cx);
    click("ok", window, cx);
}

#[gpui_kit::test]
async fn applying_goes_on_when_the_page_is_left(cx: &mut TestAppContext) {
    let (server, plan, window) = scripted(|request, _| is_apply(request).then_some(None), cx).await;
    until(window, cx, "a plan", |config| config.can_apply());
    // One conflict taken, the others left.
    let part = &plan.machines[0];
    let taken = part.changes.iter().find(|c| c.conflict.is_some()).unwrap();
    let picked = vec![Pick {
        machine: part.machine,
        change: taken.id.clone(),
    }];
    cx.update(|cx| {
        let config = model::get(cx);
        config.update(cx, |config, cx| {
            config.pick(part.machine, &taken.id, true, cx);
        });
    });
    accept(window, cx);
    until(window, cx, "the request arrives", |_| {
        server.is_waited_for()
    });
    config_is(cx, |config| assert!(config.applying.is_some()));
    let mut run = begun(&plan, &picked);
    let first = run.steps.iter().position(|step| !step.state.is_over());
    let first = first.unwrap();
    run.steps[first].state = StepState::Running;
    server.set_run(run.clone());
    server.release(|_| Ok(Response::Done));
    let total = Count::of(&run).tried();
    let at = |done| {
        move |config: &Config| {
            config
                .applying
                .is_some_and(|a| (a.done, a.total) == (done, total))
        }
    };
    until(window, cx, "it has begun", at(0));

    cx.update(|cx| nav::go(Route::Fleet, cx));
    draw(window, cx);
    run.steps[first].state = StepState::Failed {
        reason: "The disk is full.".into(),
    };
    server.set_run(run.clone());
    until(window, cx, "one is over", at(1));
    cx.update(|cx| nav::go(Route::Config, cx));
    draw(window, cx);
    act(window, cx, |window, _| {
        let id: &'static str = format!("step-0-{first}").leak();
        assert!(window.try_find(id).is_some(), "each change is there");
        assert!(
            window.try_find("dismiss").is_none(),
            "it cannot be put away"
        );
    });
    // Neither the button nor the keys start it again, and nothing is looked at yet.
    act(window, cx, |window, cx| {
        window.click("apply-changes", cx);
        window.press("secondary-enter", cx);
        window.press("secondary-r", cx);
    });
    draw(window, cx);
    config_is(cx, |config| assert!(config.applying.is_some()));
    let plans = server.asked(is_plan).len();

    let run = ended(run);
    server.set_run(run.clone());
    until(window, cx, "looked again", |config| {
        config.applying.is_none() && !config.looking
    });
    assert_eq!(server.asked(is_plan).len(), plans + 1);
    let wanted = Request::ApplySync {
        plan: plan.id.clone(),
        picked,
    };
    let sent = server.asked(is_apply);
    assert_eq!(sent, [wanted], "once, and just what was agreed to");

    // What came of it stays until it is put away, and then stays away.
    assert_eq!(shown(cx), std::slice::from_ref(&run));
    click("dismiss", window, cx);
    assert_eq!(shown(cx), []);
    let kept: Vec<String> = cx.update(|cx| prefs::get("config_hidden_runs", cx));
    assert_eq!(kept, [run.plan]);
}

/// The runs on the page.
fn shown(cx: &mut TestAppContext) -> Vec<Run> {
    cx.update(|cx| {
        let config = model::get(cx);
        let fleet = cx.fleet();
        let runs = config.read(cx).runs(&fleet);
        runs.iter().map(|run| run.it.clone()).collect()
    })
}

#[gpui_kit::test]
async fn what_someone_else_applies_is_shown_and_waited_for(cx: &mut TestAppContext) {
    let why = "hush is still applying another plan.";
    let (server, plan, window) = scripted(
        move |request, _| is_apply(request).then(|| refuse(ErrorCode::Busy, why)),
        cx,
    )
    .await;
    until(window, cx, "a plan", |config| config.can_apply());
    // It began just before, on another device, and the app does not know yet.
    accept(window, cx);
    let mut run = begun(&plan, &[]);
    run.plan = "theirs".into();
    server.set_run(run.clone());
    until(window, cx, "both are known", |config| {
        let refused =
            matches!(&config.notices[..], [Notice::Refused { why: said, .. }] if said == why);
        refused && config.applying.is_some()
    });
    assert_eq!(shown(cx), std::slice::from_ref(&run));
    let plans = server.asked(is_plan).len();
    server.set_run(ended(run));
    until(window, cx, "looked at what is left", |config| {
        config.can_apply()
    });
    assert_eq!(server.asked(is_plan).len(), plans + 1);
    assert_eq!(server.asked(is_apply).len(), 1, "not tried again by itself");
}

#[gpui_kit::test]
async fn a_lost_connection_settles_itself(cx: &mut TestAppContext) {
    let (server, plan, window) = scripted(|request, _| is_apply(request).then_some(None), cx).await;
    until(window, cx, "a plan", |config| config.can_apply());
    accept(window, cx);
    until(window, cx, "the request arrives", |_| {
        server.is_waited_for()
    });
    // It has begun, but the answer is lost.
    let run = begun(&plan, &[]);
    server.begin_unheard(run.clone());
    let server = server.restart();
    until(window, cx, "it had begun", |config| {
        config.notices.is_empty() && config.applying.is_some()
    });
    let plans = server.asked(is_plan).len();
    server.set_run(Run {
        interrupted: true,
        ..ended(run)
    });
    until(window, cx, "what is left", |config| config.can_apply());
    assert_eq!(server.asked(is_plan).len(), plans + 1);
    assert_eq!(server.asked(is_apply).len(), 1);
}

#[gpui_kit::test]
async fn a_stale_plan_is_made_again_and_not_applied(cx: &mut TestAppContext) {
    let why = "There is a newer plan. Look at that one first.";
    let mut plans = 0;
    let (server, _, window) = scripted(
        move |request, plan| match request {
            Request::ApplySync { .. } => Some(refuse(ErrorCode::Outdated, why)),
            Request::PlanSync { .. } => {
                plans += 1;
                let id = format!("plan {plans}");
                let plan = Plan { id, ..plan.clone() };
                Some(Some(Ok(Response::SyncPlan(plan))))
            }
            _ => None,
        },
        cx,
    )
    .await;
    until(window, cx, "a plan", |config| config.can_apply());
    accept(window, cx);
    until(window, cx, "the next plan", |config| {
        config
            .review
            .as_ref()
            .is_some_and(|r| r.shares()[0].plan.id == "plan 2")
    });
    until(
        window,
        cx,
        "the reason",
        |config| matches!(&config.notices[..], [Notice::Refused { why: said, .. }] if said == why),
    );
    assert_eq!(server.asked(is_apply).len(), 1, "not tried again by itself");
}

#[gpui_kit::test]
async fn without_an_answer_the_outcome_is_unknown(cx: &mut TestAppContext) {
    let (server, _, window) = scripted(
        |request, _| is_apply(request).then(|| refuse(ErrorCode::OutcomeUnknown, "Lost.")),
        cx,
    )
    .await;
    until(window, cx, "a plan", |config| config.can_apply());
    accept(window, cx);
    until(window, cx, "it says so", |config| {
        matches!(config.notices[..], [Notice::Unknown { .. }]) && config.applying.is_none()
    });
    let plans = server.asked(is_plan).len();
    // The old plan must not be applied again: only a new look shows what is left.
    click("apply-changes", window, cx);
    assert_eq!(server.asked(is_apply).len(), 1);
    click("check-machines", window, cx);
    until(window, cx, "a new plan", |config| config.can_apply());
    assert_eq!(server.asked(is_plan).len(), plans + 1);
}

#[gpui_kit::test]
async fn a_plan_that_was_lost_on_the_way_can_be_applied_again(cx: &mut TestAppContext) {
    let (server, _, window) = scripted(|request, _| is_apply(request).then_some(None), cx).await;
    until(window, cx, "a plan", |config| config.can_apply());
    accept(window, cx);
    until(window, cx, "the request arrives", |_| {
        server.is_waited_for()
    });
    let server = server.restart();
    // Once it is back, its state says that nothing was begun.
    until(window, cx, "it says so", |config| {
        matches!(config.notices[..], [Notice::Refused { .. }]) && config.can_apply()
    });
    assert_eq!(shown(cx), []);
    assert_eq!(server.asked(is_apply).len(), 1, "not tried again by itself");
}

#[gpui_kit::test]
async fn an_edit_made_elsewhere_is_not_overwritten(cx: &mut TestAppContext) {
    let file = Arc::new(Mutex::new((TOML.to_owned(), 1)));
    let kept = file.clone();
    let (server, _, window) = scripted(
        move |request, _| {
            let mut file = kept.lock().unwrap();
            if let Request::SetManifest { toml, base } = request {
                if base.as_deref() != Some(format!("r{}", file.1).as_str()) {
                    return Some(refuse(ErrorCode::Conflict, "It changed meanwhile."));
                }
                *file = (toml.clone(), file.1 + 1);
            } else if !matches!(request, Request::GetManifest) {
                return None;
            }
            let (toml, revision) = (file.0.clone(), format!("r{}", file.1));
            Some(Some(Ok(Response::Manifest { toml, revision })))
        },
        cx,
    )
    .await;
    until(window, cx, "a plan", |config| config.can_apply());
    let write = |text: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            model::get(cx).update(cx, |config, cx| config.write(text.to_owned(), cx));
        });
        draw(window, cx);
    };

    let (theirs, mine) = (format!("{TOML}# theirs\n"), format!("{TOML}# mine\n"));
    write(&mine, cx);
    *file.lock().unwrap() = (theirs.clone(), 7);
    act(window, cx, |window, cx| window.click("save-manifest", cx));
    until(window, cx, "the other version is offered", |config| {
        config
            .theirs
            .as_ref()
            .is_some_and(|text| text.toml == theirs)
    });
    assert_eq!(file.lock().unwrap().0, theirs, "nothing is overwritten");
    cx.update(|cx| {
        let config = model::get(cx);
        assert_eq!(config.read(cx).draft.as_ref(), mine, "and nothing is lost");
        assert!(!config.read(cx).can_save());
    });

    click("show-difference", window, cx);
    click("save-mine", window, cx);
    until(window, cx, "saved after the user saw both", |config| {
        !config.is_edited() && config.theirs.is_none()
    });
    assert_eq!(file.lock().unwrap().0, mine);

    // Without edits of one's own there is nothing to ask.
    *file.lock().unwrap() = (theirs.clone(), 20);
    cx.update(|cx| nav::go(Route::Fleet, cx));
    draw(window, cx);
    cx.update(|cx| nav::go(Route::Config, cx));
    until(window, cx, "the newer text", |config| {
        config.draft.as_ref() == theirs
    });
    drop(server);
}

#[gpui_kit::test]
async fn failures_leave_a_way_on(cx: &mut TestAppContext) {
    let broken = Arc::new(Mutex::new(true));
    let is_broken = broken.clone();
    let (_server, _, window) = scripted(
        move |request, _| {
            let failure = Failure::new(ErrorCode::Failed, "The folder cannot be read.");
            let fails = *is_broken.lock().unwrap() && is_plan(request);
            fails.then_some(Some(Err(failure)))
        },
        cx,
    )
    .await;
    until(window, cx, "the reason", |config| {
        config.look_failed.as_deref() == Some("The folder cannot be read.")
    });
    *broken.lock().unwrap() = false;
    click("try-again", window, cx);
    until(window, cx, "a plan", |config| config.can_apply());
}

#[gpui_kit::test]
async fn more_machines_than_fit_are_reached_with_the_keys(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (machine, mut state, mut plan) = cx.update(|cx| {
        hush_app::init(Default::default(), cx);
        let (machine, state) = demo_state(cx);
        (machine, state, demo_plan(cx))
    });
    // Eight more like it, over ssh.
    let ssh = state.machines.values();
    let mut ssh: Vec<_> = ssh
        .filter(|m| matches!(m.link, MachineLink::Ssh { .. }))
        .cloned()
        .collect();
    let like = ssh.pop().unwrap();
    state.machines.retain(|id, _| *id == machine);
    plan.machines.retain(|part| part.machine == machine);
    for at in 0..8 {
        let id = MachineId::new();
        let name = format!("worker-{at}");
        let machine = Machine {
            id,
            name,
            ..like.clone()
        };
        state.machines.insert(id, machine);
        let part = plan.machines[0].clone();
        plan.machines.push(MachinePlan {
            machine: id,
            ..part
        });
    }
    let known = plan.clone();
    let script = move |request: &Request| usual(request, TOML, &known);
    let server = Arc::new(Scripted::new(machine, state, script));
    let shared = server.clone();
    let window = open(Route::Config, LARGE, move |cx| shared.connect(cx), cx).await;
    until(window, cx, "a plan", |config| config.can_apply());
    // The page's keys work although it was not there when the window opened.
    act(window, cx, |window, cx| window.press("secondary-enter", cx));
    click("cancel", window, cx);

    let change = &plan.machines[0].changes[0];
    let cell = |machine| -> &'static str {
        format!("cell-{:?}-{}-{machine}", change.subject, change.name).leak()
    };
    let seen = |cx: &mut TestAppContext| -> Vec<usize> {
        act(window, cx, |window, _| {
            let inside = |at: &usize| window.find(cell(*at)).visible();
            (0..9).filter(inside).collect()
        })
    };
    assert_eq!(seen(cx), [0, 1, 2, 3]);
    for _ in 0..9 {
        click("slide-right", window, cx);
    }
    assert_eq!(seen(cx), [5, 6, 7, 8], "no further than the last");
    for _ in 0..9 {
        act(window, cx, |window, cx| window.press("left", cx));
        draw(window, cx);
    }
    assert_eq!(seen(cx), [0, 1, 2, 3]);
}

// Several daemons -----------------------------------------------------------------------

/// `juniper` keeps the manifest and has a worker over ssh. `basalt` has its own daemon,
/// answers as `script` says, and is known to both.
struct Two {
    juniper: Scripted,
    basalt: Scripted,
    plans: [Plan; 2],
    window: AnyWindowHandle,
}

async fn two(
    mut script: impl FnMut(&Request) -> Option<Option<hush_net::server::Answer>> + Send + 'static,
    cx: &mut TestAppContext,
) -> Two {
    cx.executor().allow_parking();
    let (views, plans) = cx.update(|cx| {
        hush_app::init(Default::default(), cx);
        demo::install(cx);
        let mut views = demo::views();
        let machine = views[1].daemon.as_ref().unwrap().machine;
        let mut alias = views[1].state.machines[&machine].clone();
        alias.link = MachineLink::Daemon {
            address: "ws://basalt:7717".into(),
        };
        views[0].state.machines.insert(machine, alias);
        let request = Request::PlanSync {
            machines: vec![machine],
            configuration: Some(copy(TOML)),
        };
        let answer = cx.call(DaemonId::nth(1), request);
        let answer = futures_util::FutureExt::now_or_never(answer);
        let Some(Ok(Response::SyncPlan(theirs))) = answer else {
            panic!("{answer:?}");
        };
        let mine = demo_plan(cx);
        (
            views,
            [
                Plan {
                    id: "mine".into(),
                    ..mine
                },
                Plan {
                    id: "theirs".into(),
                    ..theirs
                },
            ],
        )
    });
    let start = |at: usize, script: Script| {
        let machine = views[at].daemon.as_ref().unwrap().machine;
        Scripted::new(machine, views[at].state.clone(), script)
    };
    let (mine, theirs) = (plans[0].clone(), plans[1].clone());
    let juniper = Arc::new(start(
        0,
        Box::new(move |request| usual(request, TOML, &mine)),
    ));
    let basalt = start(
        1,
        Box::new(move |request| {
            // It has no manifest of its own.
            script(request).unwrap_or_else(|| usual(request, "", &theirs))
        }),
    );
    let shared = juniper.clone();
    let window = open(Route::Config, LARGE, move |cx| shared.connect(cx), cx).await;
    // It comes later than the first look, as after a start.
    until(window, cx, "the first plan", |config| config.can_apply());
    cx.update(|cx| basalt.pair(cx)).await.unwrap();
    Two {
        juniper: Arc::into_inner(juniper).unwrap(),
        basalt,
        plans,
        window,
    }
}

type Script = Box<dyn FnMut(&Request) -> Option<hush_net::server::Answer> + Send>;

fn covers(plans: &[Plan]) -> impl Fn(&Config) -> bool {
    let ids: Vec<_> = plans.iter().map(|plan| plan.id.clone()).collect();
    move |config| {
        let shares = config.review.as_ref().map(|review| review.shares());
        let shown = shares
            .unwrap_or_default()
            .iter()
            .map(|share| share.plan.id.clone());
        !config.looking && shown.eq(ids.iter().cloned())
    }
}

#[gpui_kit::test]
async fn one_manifest_is_for_all_daemons(cx: &mut TestAppContext) {
    let two = two(|request| is_apply(request).then_some(None), cx).await;
    let (window, [mine, theirs]) = (two.window, &two.plans);
    until(window, cx, "both plans", covers(&two.plans));

    // Each is asked for its own machines, and only the others are handed the manifest.
    let machines = |plan: &Plan| plan.machines.iter().map(|part| part.machine).collect();
    let ask = |plan, configuration| Request::PlanSync {
        machines: machines(plan),
        configuration,
    };
    assert_eq!(two.juniper.asked(is_plan).last(), Some(&ask(mine, None)));
    assert_eq!(two.basalt.asked(is_plan), [ask(theirs, Some(copy(TOML)))]);

    let conflict = |plan: &Plan| {
        let mut all = plan.machines.iter().flat_map(|part| {
            let conflicts = part.changes.iter().filter(|c| c.conflict.is_some());
            conflicts.map(|c| Pick {
                machine: part.machine,
                change: c.id.clone(),
            })
        });
        all.next().unwrap()
    };
    let picks = [conflict(mine), conflict(theirs)];
    cx.update(|cx| {
        model::get(cx).update(cx, |config, cx| {
            for pick in &picks {
                config.pick(pick.machine, &pick.change, true, cx);
            }
        });
    });
    accept(window, cx);
    until(window, cx, "both are asked", |_| two.basalt.is_waited_for());
    let apply = |plan: &Plan, pick: &Pick| Request::ApplySync {
        plan: plan.id.clone(),
        picked: vec![pick.clone()],
    };
    until(window, cx, "it is told", |_| {
        !two.juniper.asked(is_apply).is_empty()
    });
    assert_eq!(two.juniper.asked(is_apply), [apply(mine, &picks[0])]);
    assert_eq!(two.basalt.asked(is_apply), [apply(theirs, &picks[1])]);

    // The first is done while the second is at it, and both count.
    let runs = [begun(mine, &picks[..1]), begun(theirs, &picks[1..])];
    let [done, open] = runs.each_ref().map(|run| Count::of(run).tried());
    two.basalt.set_run(runs[1].clone());
    until(window, cx, "one of two is done", |config| {
        config.applying.is_some_and(|a| a.total == open)
    });
    two.basalt.release(|_| Ok(Response::Done));
    two.basalt.set_run(ended(runs[1].clone()));
    until(window, cx, "both are done", covers(&two.plans));
    let all: usize = shown(cx).iter().map(|run| Count::of(run).done).sum();
    assert_eq!(all, done + open);
}

fn config_is(cx: &mut TestAppContext, check: impl FnOnce(&Config)) {
    cx.update(|cx| check(model::get(cx).read(cx)));
}

#[gpui_kit::test]
async fn one_daemon_that_fails_does_not_stop_the_others(cx: &mut TestAppContext) {
    let broken = Arc::new(Mutex::new(false));
    let is_broken = broken.clone();
    let two = two(
        move |request| {
            let fails = is_apply(request) || (is_plan(request) && *is_broken.lock().unwrap());
            fails.then(|| refuse(ErrorCode::Failed, "The disk is full."))
        },
        cx,
    )
    .await;
    let window = two.window;
    until(window, cx, "both plans", covers(&two.plans));
    accept(window, cx);
    until(window, cx, "both have answered", |config| {
        !config.notices.is_empty() && config.applying.is_none()
    });
    config_is(cx, |config| {
        let [Notice::Refused { by, why, .. }] = &config.notices[..] else {
            panic!("one notice");
        };
        assert_eq!((*by, why.as_str()), (DaemonId::nth(1), "The disk is full."));
    });
    assert_eq!(two.juniper.asked(is_apply).len(), 1);
    until(window, cx, "looked again", covers(&two.plans));

    // It cannot even look: its machine says why, and the others can still be set up.
    *broken.lock().unwrap() = true;
    click("check-machines", window, cx);
    until(window, cx, "a plan without it", covers(&two.plans[..1]));
    let left_out = two.plans[1].machines[0].machine;
    config_is(cx, |config| {
        let review = config.review.as_ref().unwrap();
        let part = review
            .machines()
            .find(|part| part.machine == left_out)
            .unwrap();
        assert_eq!(part.error.as_deref(), Some("The disk is full."));
        assert!(config.can_apply());
    });
    accept(window, cx);
    until(window, cx, "applied", |config| config.applying.is_none());
    assert_eq!(two.juniper.asked(is_apply).len(), 2);
    assert_eq!(
        two.basalt.asked(is_apply).len(),
        1,
        "nothing new was sent there"
    );
}

#[gpui_kit::test]
async fn one_that_goes_away_in_the_middle_does_not_block_the_others(cx: &mut TestAppContext) {
    let two = two(|request| is_apply(request).then_some(None), cx).await;
    let window = two.window;
    until(window, cx, "both plans", covers(&two.plans));
    accept(window, cx);
    until(window, cx, "both are asked", |_| two.basalt.is_waited_for());
    two.basalt.set_run(begun(&two.plans[1], &[]));
    two.basalt.release(|_| Ok(Response::Done));
    until(window, cx, "it has begun", |config| {
        config.applying.is_some()
    });
    drop(two.basalt);
    until(window, cx, "the others can go on", covers(&two.plans[..1]));
    until(window, cx, "and be set up", |config| config.can_apply());
    let open = shown(cx).into_iter().find(|run| run.ended_at.is_none());
    assert_eq!(open.unwrap().plan, two.plans[1].id, "it is still named");
    // Coming and going of others is no reason to look again and again.
    let plans = two.juniper.asked(is_plan).len();
    for _ in 0..20 {
        two.juniper.set_run(ended(begun(&two.plans[0], &[])));
        draw(window, cx);
    }
    assert_eq!(two.juniper.asked(is_plan).len(), plans);
}

#[gpui_kit::test]
async fn a_daemon_that_is_away_is_named(cx: &mut TestAppContext) {
    let two = two(|_| None, cx).await;
    let window = two.window;
    until(window, cx, "both plans", covers(&two.plans));
    drop(two.basalt);
    let basalt = two.plans[1].machines[0].machine;
    until(window, cx, "it is gone", |_| true);
    let deadline = Instant::now() + Duration::from_secs(20);
    while cx.update(|cx| cx.daemons().read(cx).list()[1].is_online()) {
        assert!(Instant::now() < deadline);
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    click("check-machines", window, cx);
    until(window, cx, "a plan without it", covers(&two.plans[..1]));
    config_is(cx, |config| {
        let last = config.review.as_ref().unwrap().machines().last().unwrap();
        assert_eq!(last.machine, basalt);
        assert_eq!(last.error.as_deref(), Some("Its hush cannot be reached."));
    });
}
