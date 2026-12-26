//! Whatever happens to the runs of several daemons, the page follows.

use gpui_kit::TestAppContext;
use hush_app::{
    config::model::{self, Count},
    demo,
    fleet::{DaemonId, FleetExt as _},
    prefs::{self, Prefs},
};
use hush_core::{
    event::Event,
    ids::MachineId,
    sync::{Action, Run, Step, StepState, Subject},
    time::Timestamp,
};
use proptest::{
    prelude::*,
    test_runner::{Config, TestRunner},
};
use std::cell::RefCell;

#[derive(Debug, Clone)]
enum Happens {
    /// Anyone can begin one, on any device.
    Begins(usize, usize),
    /// The next change of the run is over.
    Moves(usize, bool),
    Ends(usize, bool),
    GoesAway(usize),
    IsBack(usize),
    /// The user applies what is on screen, or puts away what came of it.
    Applies,
    Dismisses,
}

fn happens() -> impl Strategy<Value = Happens> {
    let at = 0..2usize;
    prop_oneof![
        (at.clone(), 1..4usize).prop_map(|(at, steps)| Happens::Begins(at, steps)),
        (at.clone(), any::<bool>()).prop_map(|(at, well)| Happens::Moves(at, well)),
        (at.clone(), any::<bool>()).prop_map(|(at, well)| Happens::Ends(at, well)),
        at.clone().prop_map(Happens::GoesAway),
        at.prop_map(Happens::IsBack),
        Just(Happens::Applies),
        Just(Happens::Dismisses),
    ]
}

fn run(name: String, steps: usize) -> Run {
    let step = |at: usize| Step {
        machine: MachineId::from(uuid::Uuid::from_u128(1)),
        change: format!("skill/{at}"),
        harness: None,
        subject: Subject::Skill,
        action: Action::Create,
        name: at.to_string(),
        target: "a folder".into(),
        state: StepState::Waiting,
    };
    Run {
        plan: name,
        started_at: Timestamp::now(),
        ended_at: None,
        interrupted: false,
        steps: (0..steps).map(step).collect(),
    }
}

fn over(well: bool) -> StepState {
    match well {
        true => StepState::Done,
        false => StepState::Failed {
            reason: "The disk is full.".into(),
        },
    }
}

fn run_of(at: usize, cx: &mut TestAppContext) -> Option<Run> {
    cx.update(|cx| {
        let fleet = cx.fleet();
        let run = fleet
            .runs()
            .find(|run| run.daemon == DaemonId::nth(at as u32));
        run.map(|run| run.it.clone())
    })
}

fn play(happens: &Happens, count: usize, online: &mut [bool; 2], cx: &mut TestAppContext) {
    let change = |at: usize, change: &dyn Fn(&mut Run), cx: &mut TestAppContext| {
        // Nothing is heard of a daemon that is away.
        let run = run_of(at, cx).filter(|run| run.ended_at.is_none() && online[at]);
        if let Some(mut run) = run {
            change(&mut run);
            cx.update(|cx| demo::happen(DaemonId::nth(at as u32), Event::Sync { run }, cx));
        }
    };
    match *happens {
        Happens::Begins(at, steps) => {
            // It does one at a time. While it is away, nobody hears of a new one.
            let is_free = run_of(at, cx).is_none_or(|run| run.ended_at.is_some());
            if is_free && online[at] {
                let run = run(format!("theirs {count}"), steps);
                cx.update(|cx| demo::happen(DaemonId::nth(at as u32), Event::Sync { run }, cx));
            }
        }
        Happens::Moves(at, well) => change(
            at,
            &|run| {
                let next = run.steps.iter_mut().find(|step| !step.state.is_over());
                if let Some(step) = next {
                    step.state = over(well);
                }
            },
            cx,
        ),
        Happens::Ends(at, well) => change(
            at,
            &|run| {
                let open = run.steps.iter_mut().filter(|step| !step.state.is_over());
                open.for_each(|step| step.state = over(well));
                run.ended_at = Some(Timestamp::now());
                run.interrupted = !well;
            },
            cx,
        ),
        Happens::GoesAway(at) => {
            online[at] = false;
            cx.update(|cx| demo::lose(DaemonId::nth(at as u32), Some("It sleeps."), cx));
        }
        Happens::IsBack(at) => {
            online[at] = true;
            cx.update(|cx| demo::lose(DaemonId::nth(at as u32), None, cx));
        }
        Happens::Applies => cx.update(|cx| {
            model::get(cx).update(cx, |config, cx| {
                if let Some(review) = config.review.as_ref().filter(|_| config.can_apply()) {
                    let accepted = review.accept();
                    config.apply(accepted, cx);
                }
            });
        }),
        Happens::Dismisses => cx.update(|cx| {
            model::get(cx).update(cx, |config, cx| config.dismiss(cx));
        }),
    }
    cx.run_until_parked();
}

/// As often as one likes, also while another is away in the middle of its run.
#[gpui_kit::test]
fn what_was_put_away_stays_away(cx: &mut TestAppContext) {
    cx.update(|cx| {
        hush_app::init(Prefs::default(), cx);
        demo::install(cx);
        model::get(cx);
    });
    cx.run_until_parked();
    let mut online = [true; 2];
    let begun = [Happens::Begins(0, 2), Happens::Ends(0, true)];
    let away = [Happens::Begins(1, 2), Happens::Dismisses];
    for (count, happens) in begun.iter().chain(&away).enumerate() {
        play(happens, count, &mut online, cx);
    }
    for _ in 0..40 {
        play(&Happens::Dismisses, 0, &mut online, cx);
    }
    let shown = cx.update(|cx| {
        let config = model::get(cx);
        let fleet = cx.fleet();
        let runs = config.read(cx).runs(&fleet);
        runs.iter().map(|run| run.daemon).collect::<Vec<_>>()
    });
    assert_eq!(shown, [DaemonId::nth(1)], "only the one that goes on");
}

#[gpui_kit::test]
fn the_page_follows_whatever_happens(cx: &mut TestAppContext) {
    cx.update(|cx| hush_app::init(Prefs::default(), cx));
    let cx = RefCell::new(cx);
    let config = Config {
        cases: 256,
        failure_persistence: None,
        ..Config::default()
    };
    let all = proptest::collection::vec(happens(), 1..30);
    let checked = TestRunner::new(config).run(&all, |all| {
        let cx = &mut **cx.borrow_mut();
        cx.update(|cx| {
            prefs::set("config_hidden_runs", &(), cx);
            demo::install(cx);
            // Look at machines as if the page were there.
            hush_app::nav::go(hush_app::nav::Route::Config, cx);
            model::get(cx);
        });
        cx.run_until_parked();
        let mut online = [true; 2];
        for (count, happens) in all.iter().enumerate() {
            play(happens, count, &mut online, cx);

            let runs = [run_of(0, cx), run_of(1, cx)];
            let going = (0..2).filter(|at| online[*at]).filter_map(|at| {
                let run = runs[at].as_ref()?;
                run.ended_at.is_none().then(|| Count::of(run))
            });
            let going: Vec<Count> = going.collect();
            let (applying, looking, shown) = cx.update(|cx| {
                let config = model::get(cx);
                let config = config.read(cx);
                let fleet = cx.fleet();
                let shown = config.runs(&fleet);
                let shown: Vec<_> = shown.iter().map(|run| run.it.clone()).collect();
                (config.applying, config.looking, shown)
            });
            // It says how far everyone in reach is, and is never stuck.
            let wanted = (!going.is_empty()).then(|| {
                let over = |count: &Count| count.done + count.failed;
                let all = |count: &Count| count.tried();
                (
                    going.iter().map(over).sum::<usize>(),
                    going.iter().map(all).sum::<usize>(),
                )
            });
            prop_assert_eq!(applying.map(|a| (a.done, a.total)), wanted);
            prop_assert!(!looking);
            // What goes on is always there to see.
            for (at, run) in runs.iter().enumerate() {
                let Some(run) = run else { continue };
                if online[at] && run.ended_at.is_none() {
                    prop_assert!(shown.contains(run), "{run:?}");
                }
            }
            if matches!(happens, Happens::Dismisses) {
                let gone = |run: &Run| run.ended_at.is_some();
                prop_assert!(!shown.iter().any(gone), "{shown:?}");
            }
        }
        Ok(())
    });
    checked.unwrap();
}
