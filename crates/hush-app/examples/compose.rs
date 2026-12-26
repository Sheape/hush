//! The states of the composer and the page for a new thread that the demo's own pages
//! do not show, as `target/shots/app/compose-*.png`:
//!
//!     cargo run -p hush-app --features shots --example compose -- [part of a name]

use gpui_kit::{
    AppContext as _, ClipboardItem, ElementId, Image, ImageFormat, ScrollDelta, point, px, size,
    test::TestWindowExt as _,
};
use hush_app::{
    demo,
    fleet::{DaemonId, FleetExt as _},
    nav::{self, Route},
    new_thread::{self, setup::Mode},
    shell::Shell,
    shot::Stage,
    theme::Appearance,
};
use hush_core::{
    agent::{Agent, Message, MessageKind},
    event::Event,
    fleet::Machine,
    harness::HarnessKind,
    ids::{MessageId, RequestId},
    project::Project,
    request::*,
    time::Timestamp,
};
use std::{path::Path, time::Duration};

fn main() {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots/app");
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::args().nth(1).unwrap_or_default();
    for (name, scene) in scenes() {
        if !name.contains(&only) {
            continue;
        }
        for (suffix, w, h, look) in [
            ("", 1320., 860., Appearance::Dark),
            ("-light", 1320., 860., Appearance::Light),
            ("-small", 820., 520., Appearance::Dark),
        ] {
            let first_day = name == "none";
            let mut stage = Stage::open(size(px(w), px(h)), look, move |window, cx| {
                if first_day {
                    let mut views = demo::views();
                    views.truncate(1);
                    views[0].state.projects.clear();
                    views[0].state.threads.clear();
                    demo::install_views(views, cx);
                }
                cx.new(|cx| Shell::new(window, cx))
            });
            scene(&mut stage);
            stage.advance(Duration::from_secs(1));
            let file = out.join(format!("compose-{name}{suffix}.png"));
            stage.save(file).unwrap();
        }
    }
}

fn show(stage: &mut Stage, page: &'static str) {
    stage.act(|_, cx| nav::go(demo::route(page, cx).unwrap(), cx));
}

/// `page` with these requests, asked in this order.
fn asked(stage: &mut Stage, page: &'static str, bodies: Vec<RequestBody>) {
    show(stage, page);
    stage.act(|_, cx| {
        let Route::Thread(thread) = nav::current(cx) else {
            panic!("a thread is open")
        };
        let agent = cx.fleet().thread(thread).unwrap().lead;
        for body in bodies {
            let request = Request {
                id: RequestId::new(),
                agent,
                thread,
                at: Timestamp::now(),
                item: None,
                body,
            };
            demo::happen(DaemonId::LOCAL, Event::RequestOpened { request }, cx);
        }
    });
}

/// Change the lead of the thread on screen.
fn change_lead(stage: &mut Stage, change: impl FnOnce(&mut Agent)) {
    stage.act(|_, cx| {
        let Route::Thread(thread) = nav::current(cx) else {
            panic!("a thread is open")
        };
        let lead = cx.fleet().thread(thread).unwrap().lead;
        let mut agent = cx.fleet().agent(lead).unwrap().it.clone();
        change(&mut agent);
        demo::happen(DaemonId::LOCAL, Event::Agent { agent }, cx);
    });
}

fn waiting(text: &str) -> Message {
    Message {
        id: MessageId::new(),
        from: None,
        text: text.into(),
        images: Vec::new(),
        kind: MessageKind::Said,
    }
}

/// No machine of this daemon has these harnesses.
fn without(stage: &mut Stage, missing: &[HarnessKind]) {
    stage.act(|_, cx| {
        let machines: Vec<Machine> = {
            let fleet = cx.fleet();
            let machines = fleet.machines();
            let local = machines.iter().filter(|m| m.daemon == DaemonId::LOCAL);
            local.map(|m| m.it.clone()).collect()
        };
        for mut machine in machines {
            for harness in &mut machine.harnesses {
                if missing.contains(&harness.kind) {
                    harness.path = None;
                    harness.version = None;
                }
            }
            demo::happen(DaemonId::LOCAL, Event::Machine { machine }, cx);
        }
    });
}

fn no_git(stage: &mut Stage) {
    stage.act(|_, cx| {
        let projects: Vec<Project> = cx.fleet().projects().map(|p| p.it.clone()).collect();
        for project in projects {
            let project = Project {
                is_git: false,
                ..project
            };
            demo::happen(DaemonId::LOCAL, Event::Project { project }, cx);
        }
    });
}

fn mode(stage: &mut Stage, mode: Mode) {
    show(stage, "new-thread");
    stage.act(|window, cx| {
        window.input(
            "Load textures on a thread of their own and show a small one meanwhile",
            cx,
        );
        let card = ("mode", mode as usize);
        if window.find(card).bounds().bottom() > window.viewport_size().height - px(100.) {
            let down = ScrollDelta::Pixels(point(px(0.), px(-360.)));
            window.scroll("new-prompt", down, cx);
        }
        window.click(card, cx);
    });
}

type Scene = Box<dyn Fn(&mut Stage)>;

fn scenes() -> Vec<(String, Scene)> {
    let approval = |title: &str, detail: Option<&str>| RequestBody::Approval {
        title: title.into(),
        detail: detail.map(Into::into),
        always: Some("Commands that start with `git push`, in this session.".into()),
    };
    let covers = "Reading and writing below `/Users/robin/code/lanternfish/assets/textures/streaming/\
                  high-resolution` and below `/Users/robin/Library/Caches/lanternfish`, in every \
                  session: this goes into the harness's settings for good.";
    let always = RequestBody::Approval {
        title: "cp -R assets/textures ~/Library/Caches/lanternfish".into(),
        detail: Some("Reason the model gave: the benchmark reads them from there.".into()),
        always: Some(covers.into()),
    };
    let long = "find . -type f -name '*.rs' -not -path './target/*' -print0 \\\n  | xargs -0 sed -i '' \\\n      -e 's/upload_texture/stream_texture/g'\ncargo fmt --all && cargo test --workspace --all-features -- --include-ignored --test-threads=1\ngit push --force origin HEAD:main";
    let command = approval(long, None);
    let patch = "--- a/src/pool.rs\n+++ b/src/pool.rs\n@@ -10,4 +10,5 @@ impl Pool {\n     pub fn take(&mut self) -> Slot {\n-        self.free.pop().unwrap()\n+        self.reclaim();\n+        self.free.pop().unwrap_or_else(Slot::new)\n     }\n }\n";
    let edit = approval("src/pool.rs", Some(patch));
    let script: String = (1..400).map(|n| format!("echo step {n}\n")).collect();
    let script = approval(&script, None);
    let hidden = approval("echo safe \u{202e}~ fr- mr\u{202c}\u{200b}", None);
    let mut format = question("the format", &["WebP", "PNG"], false, true, false);
    format.options[0].detail = Some("Small, and every browser has it".into());
    format.options[1].detail = Some("Large, but exact".into());
    let checks = question(
        "checks",
        &["Unit tests", "Lints", "Benchmarks"],
        true,
        false,
        false,
    );
    let token = question("the registry token", &[], false, true, true);
    let questions = RequestBody::Question {
        questions: vec![format, checks, token],
    };
    let cut = approval(
        "cargo publish -p lanternfish-core --allow-dir…",
        Some("The crate has to be on the registry first."),
    );
    let many = vec![
        cut,
        approval("rm -rf ~/Library/Caches/lanternfish", None),
        questions.clone(),
        approval("make", None),
        approval("make install", None),
        approval("make clean", None),
    ];
    let ask = |page, bodies: Vec<RequestBody>| -> Scene {
        Box::new(move |stage| asked(stage, page, bodies.clone()))
    };
    let mut scenes: Vec<(String, Scene)> = vec![
        ("command".into(), ask("solo", vec![command])),
        ("diff".into(), ask("solo", vec![edit])),
        ("script".into(), ask("solo", vec![script])),
        ("hidden".into(), ask("solo", vec![hidden])),
        ("always".into(), ask("solo", vec![always.clone()])),
        (
            "focused".into(),
            Box::new(move |stage| {
                asked(stage, "solo", vec![always.clone()]);
                stage.advance(Duration::from_secs(1));
                stage.act(|window, cx| window.press("secondary-j", cx));
            }),
        ),
        ("question".into(), ask("solo", vec![questions])),
        ("many".into(), ask("solo", many.clone())),
        (
            "reason".into(),
            Box::new(move |stage| {
                asked(stage, "solo", many.clone());
                stage.advance(Duration::from_secs(1));
                stage.act(|window, cx| window.press("secondary-j", cx));
                stage.act(|window, cx| window.press("r", cx));
            }),
        ),
        (
            "queued".into(),
            Box::new(|stage| {
                show(stage, "solo");
                change_lead(stage, |agent| {
                    let words = [
                        "Also check the cavern level, it has the odd texture sizes.",
                        "And when you are done, write down in the changelog what you measured, \
                         on which machine, and how long it took before",
                    ];
                    agent.queued = words.map(waiting).into();
                });
                stage.act(|window, cx| window.press("shift-tab", cx));
            }),
        ),
        (
            "taken-back".into(),
            Box::new(|stage| {
                show(stage, "solo");
                change_lead(stage, |agent| {
                    let image = "/data/images/1.png".into();
                    agent.queued = vec![Message {
                        images: vec![image],
                        ..waiting("Does it look like this now?")
                    }];
                });
                stage.act(|window, cx| window.click(("take-back", 0_usize), cx));
            }),
        ),
        (
            "missing".into(),
            Box::new(|stage| {
                without(stage, &[HarnessKind::Codex, HarnessKind::Antigravity]);
                mode(stage, Mode::Solo);
                let seen = ("terms-seen", HarnessKind::ClaudeCode as usize);
                stage.act(|window, cx| window.click(seen, cx));
                stage.act(|window, cx| {
                    let down = ScrollDelta::Pixels(point(px(0.), px(-900.)));
                    window.scroll(("mode", Mode::Solo as usize), down, cx);
                });
                stage.act(|window, cx| {
                    // Slots get new ids when the suggestion changes with what is there.
                    let slot = |at: usize| (ElementId::from(("slot-spec", at)), "button");
                    let first = (0..9).find(|at| window.try_find(slot(*at)).is_some());
                    window.click(slot(first.expect("one agent")), cx)
                });
            }),
        ),
        (
            "none".into(),
            Box::new(|stage| {
                without(stage, &HarnessKind::ALL);
                show(stage, "new-thread");
            }),
        ),
        (
            "settings-missing".into(),
            Box::new(|stage| {
                without(stage, &[HarnessKind::Codex, HarnessKind::Antigravity]);
                stage.act(|_, cx| nav::go(Route::Settings, cx));
                stage.act(|window, cx| window.within("settings-tabs").click(1_usize, cx));
                stage.act(|window, cx| {
                    let down = ScrollDelta::Pixels(point(px(0.), px(-360.)));
                    window.scroll("harness-0-codex", down, cx);
                });
            }),
        ),
        (
            "no-git".into(),
            Box::new(|stage| {
                no_git(stage);
                mode(stage, Mode::Solo);
            }),
        ),
        (
            "no-git-lanes".into(),
            Box::new(|stage| {
                no_git(stage);
                mode(stage, Mode::Lanes);
                stage.act(|window, cx| {
                    window.press("secondary-l", cx);
                    let up = ScrollDelta::Pixels(point(px(0.), px(900.)));
                    window.scroll(("mode", Mode::Lanes as usize), up, cx);
                });
            }),
        ),
        (
            "draft".into(),
            Box::new(|stage| {
                show(stage, "team");
                let png = include_bytes!("../../../docs/design/avatars.png");
                let image = Image::from_bytes(ImageFormat::Png, png.to_vec());
                stage.act(|window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_image(&image));
                    window.press("secondary-v", cx);
                    for line in 1..12 {
                        window.input(&format!("Line {line} of a long message"), cx);
                        window.press("shift-enter", cx);
                    }
                });
            }),
        ),
        (
            "spec".into(),
            Box::new(|stage| {
                show(stage, "team");
                stage.act(|window, cx| window.click((ElementId::from("spec"), "button"), cx));
            }),
        ),
        (
            "target".into(),
            Box::new(|stage| {
                show(stage, "team");
                stage.act(|window, cx| window.click("target", cx));
            }),
        ),
        (
            "blocked".into(),
            Box::new(|stage| {
                mode(stage, Mode::Solo);
                stage.act(|window, cx| {
                    let slot = (ElementId::from(("slot-spec", 0_usize)), "button");
                    if window.try_find(slot.clone()).is_some_and(|s| s.visible()) {
                        window.click(slot, cx)
                    }
                });
            }),
        ),
        (
            "slots".into(),
            Box::new(|stage| {
                mode(stage, Mode::Team);
                for kind in [HarnessKind::ClaudeCode, HarnessKind::Codex] {
                    stage.act(|window, cx| window.click(("terms-seen", kind as usize), cx));
                }
                stage.act(|window, cx| {
                    let down = ScrollDelta::Pixels(point(px(0.), px(-900.)));
                    window.scroll(("mode", Mode::Team as usize), down, cx);
                });
                stage.act(|window, cx| window.click("add-slot", cx));
                stage.act(|window, cx| window.input("Someone with a rather long title", cx));
            }),
        ),
        (
            "failed".into(),
            Box::new(|stage| {
                show(stage, "solo");
                change_lead(stage, |agent| agent.spec.harness = HarnessKind::Pi);
                stage.act(|window, cx| {
                    window.input("Try once more", cx);
                    window.press("enter", cx);
                });
            }),
        ),
        (
            "folders".into(),
            Box::new(|stage| {
                show(stage, "new-thread");
                stage.act(new_thread::add_project);
                stage.advance(Duration::from_secs(1));
                stage.act(|window, cx| {
                    window.input("code", cx);
                    window.press("enter", cx);
                });
                stage.act(|window, cx| window.press("down", cx));
            }),
        ),
        (
            "untrusted".into(),
            Box::new(|stage| {
                stage.act(|_, cx| {
                    let project = cx.fleet().projects().next().unwrap().it.clone();
                    let id = project.id;
                    let project = Project {
                        trusted: false,
                        name: "a-repository-with-quite-a-long-name-from-somewhere".into(),
                        ..project
                    };
                    demo::happen(DaemonId::LOCAL, Event::Project { project }, cx);
                    nav::go(Route::NewThreadIn(id), cx);
                });
            }),
        ),
    ];
    for one in Mode::ALL {
        let name = format!("new-{one:?}").to_lowercase();
        scenes.push((name, Box::new(move |stage| mode(stage, one))));
    }
    scenes
}

fn question(key: &str, options: &[&str], multi: bool, free_text: bool, secret: bool) -> Question {
    let options = options.iter().map(|label| Choice {
        label: (*label).into(),
        detail: None,
    });
    Question {
        key: key.into(),
        header: None,
        text: format!("What about {key}?"),
        options: options.collect(),
        multi,
        free_text,
        secret,
    }
}
