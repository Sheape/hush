//! A configuration on its way from one daemon to another.

mod support;

use base64::{Engine as _, prelude::BASE64_STANDARD};
use hush_protocol::sync::{Configuration, Skill, SkillFile};
use hush_sync::Source;
use proptest::prelude::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
use support::{CONFIGS, Lab, differing, errors, put};

fn file(path: &str, bytes: &[u8]) -> SkillFile {
    SkillFile {
        path: path.into(),
        base64: BASE64_STANDARD.encode(bytes),
        executable: false,
    }
}

fn over_the_wire(source: &Source) -> Configuration {
    let sent = serde_json::to_string(&source.hand_over().unwrap()).unwrap();
    serde_json::from_str(&sent).unwrap()
}

/// The other daemon must come to the very plan that the first one would make.
#[tokio::test]
async fn what_arrives_plans_the_same_as_what_was_sent() {
    for lab in [Lab::local(), Lab::ssh()] {
        for (kind, path, text) in CONFIGS {
            lab.harness(kind);
            lab.write(path, text);
        }
        lab.skill("whole", "# Whole\n");
        let skill = lab.config.join("skills/whole");
        fs::write(skill.join("picture.png"), [0, 159, 146, 150, 255]).unwrap();
        put(&skill.join("bin/run it.sh"), "#!/bin/sh\n");
        fs::set_permissions(
            skill.join("bin/run it.sh"),
            PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        lab.skill("breaks", "# Breaks\n");
        lab.skill("elsewhere", "# Elsewhere\n");
        put(&lab.config.join("all.md"), "Be brief.\n\n");
        let manifest = "# Mine.\n[skills]\ninclude = [\"*\"]\n[skills.override.elsewhere]\n\
            targets = [\"!lab\"]\n[instructions]\nfile = \"all.md\"\n\
            [mcp.x]\ncommand = \"x\"\nenv = { T = { secret = \"T\" } }";
        lab.manifest(manifest);
        assert_eq!(errors(&lab.sync(true).await), [""; 0]);

        // Now the machine has a skill that cannot be handed out any more.
        symlink("/etc", lab.config.join("skills/breaks/out")).unwrap();
        lab.manifest(&manifest.replace("\"x\"", "\"y\""));
        put(&skill.join("new.txt"), "new\n");
        let source = Source::load(&lab.config).unwrap();
        let sent = over_the_wire(&source);
        assert!(sent.manifest.contains("# Mine."));
        let received = Source::receive(sent).unwrap();
        let (here, there) = (lab.plan_from(&source).await, lab.plan_from(&received).await);
        assert_eq!(here.plan.changes, there.plan.changes);
        assert_eq!(here.plan.notes, there.plan.notes);
        assert_eq!(here.plan.settled, there.plan.settled);
        let about = |name: &str| there.plan.changes.iter().any(|c| c.name == name);
        assert!(about("whole") && !about("breaks"), "{:#?}", there.plan);
        let notes = there.plan.notes.join("\n");
        assert!(notes.contains("`breaks` is not handed out"), "{notes}");

        assert_eq!(errors(&lab.apply(there, false).await), [""; 0]);
        let there = lab.home.join(".agents/skills/whole");
        let bytes = fs::read(there.join("picture.png")).unwrap();
        assert_eq!(bytes, [0, 159, 146, 150, 255]);
        let mode = fs::metadata(there.join("bin/run it.sh")).unwrap();
        assert_eq!(mode.permissions().mode() & 0o111, 0o111);
        assert!(lab.exists(".agents/skills/breaks/SKILL.md"));
    }
}

#[test]
fn only_what_the_manifest_includes_is_handed_over() {
    let lab = Lab::local();
    lab.skill("wanted", "# Wanted\n");
    lab.skill("private", "# Private\n");
    put(&lab.config.join("notes.md"), "Private too.\n");
    lab.manifest("[skills]\ninclude = [\"wanted\"]");
    let sent = Source::load(&lab.config).unwrap().hand_over().unwrap();
    let names: Vec<_> = sent.skills.iter().map(|s| &*s.name).collect();
    assert_eq!((names, sent.instructions), (vec!["wanted"], None));

    // What is good here is good there, also with an override that has no use yet.
    let over = "[skills]\ninclude = [\"wanted\"]\n[skills.override.private]\ntargets = [\"linux\"]";
    lab.manifest(over);
    let sent = Source::load(&lab.config).unwrap().hand_over().unwrap();
    Source::receive(sent).unwrap();
}

#[test]
fn a_configuration_that_is_too_large_says_what_makes_it_so() {
    let lab = Lab::local();
    for (name, size) in [("small", 1 << 20), ("videos", 6 << 20)] {
        lab.skill(name, "# Skill\n");
        let path = lab.config.join("skills").join(name).join("data.bin");
        fs::write(path, vec![7; size]).unwrap();
    }
    lab.manifest("[skills]\ninclude = [\"*\"]");
    let source = Source::load(&lab.config).unwrap();
    let fits = source.hand_over().unwrap();
    fs::write(lab.config.join("skills/small/more.bin"), vec![7; 2 << 20]).unwrap();
    let error = Source::load(&lab.config).unwrap().hand_over().unwrap_err();
    for part in ["at most 8 MB", "`videos` with 7 MB"] {
        assert!(error.message.contains(part), "{}", error.message);
    }
    // A client that does not keep to it is refused as well.
    let mut more = fits;
    let extra = file("more.bin", &vec![7; 2 << 20]);
    more.skills[0].files.push(extra);
    let error = Source::receive(more).unwrap_err();
    assert!(error.message.contains("at most 8 MB"), "{}", error.message);
}

fn part() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        12 => prop::sample::select(vec!["a", "b", "x y", "é", "-rf", "SKILL.md", "..."]),
        1 => prop::sample::select(vec!["..", ".", "", "a\nb", "a\0b", ".hush", ".git"]),
    ]
}

/// Paths of up to four parts: even one that were followed would end inside the lab.
fn path() -> impl Strategy<Value = Vec<&'static str>> {
    prop_oneof![
        8 => prop::collection::vec(part(), 1..4),
        1 => Just(vec!["..", "..", "..", "escaped"]),
        1 => Just(vec!["LAB", "escaped"]),
    ]
}

fn name() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        12 => prop::sample::select(vec!["one", "two", "three"]),
        1 => prop::sample::select(vec!["..", ".", "", "a/b", "../two", ".git", "-rf", "LAB"]),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 96,
        failure_persistence: None,
        ..Default::default()
    })]

    /// Whatever arrives, it is refused or stays inside the folders of its skills.
    #[test]
    fn nothing_that_arrives_leads_out_of_the_skills(
        skills in prop::collection::vec((name(), prop::collection::vec(path(), 0..4)), 0..3),
        ssh in prop::bool::weighted(0.1),
    ) {
        let lab = if ssh { Lab::ssh() } else { Lab::local() };
        let root = if ssh { lab.home.clone() } else { lab.home.parent().unwrap().into() };
        // An absolute path, but one inside the lab.
        let real = |text: &str| text.replace("LAB", &root.display().to_string());
        let configuration = Configuration {
            manifest: "version = 1\n[skills]\ninclude = [\"*\"]\n".into(),
            instructions: Some("Nobody asked for these.".into()),
            skills: skills.iter().map(|(name, paths)| Skill {
                name: real(name),
                files: paths.iter().map(|p| file(&real(&p.join("/")), b"x"))
                    .chain([file("SKILL.md", b"# Skill\n")]).collect(),
                problem: None,
            }).collect(),
        };
        let bad = |part: &&str| ["..", ".", "", "a\nb", "a\0b", "LAB"].contains(part);
        let hostile = skills.iter().any(|(name, paths)| {
            !["one", "two", "three"].contains(name) || paths.iter().flatten().any(&bad)
        });
        let source = Source::receive(configuration);
        prop_assert!(!(hostile && source.is_ok()), "it was accepted");
        let Ok(source) = source else { return Ok(()) };
        let before = lab.snapshot_of(&root);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let prepared = lab.plan_from(&source).await;
            prop_assert_eq!(errors(&lab.apply(prepared, true).await), [""; 0]);
            Ok(())
        })?;
        let allowed = |path: &Path| {
            let own = [".agents", ".local"].map(|dir| lab.home.join(dir));
            path == lab.home || own.iter().any(|dir| path.starts_with(dir))
        };
        for path in differing(&before, &lab.snapshot_of(&root)) {
            prop_assert!(allowed(&path), "{} was written", path.display());
        }
        let skills_dir = lab.home.join(".agents/skills");
        for item in fs::read_dir(skills_dir).into_iter().flatten() {
            let name = item.unwrap().file_name();
            prop_assert!(["one", "two", "three"].iter().any(|n| name == *n), "{name:?}");
        }
    }
}

/// Bad input that has a shape of its own.
#[test]
fn damaged_and_contradictory_configurations_are_refused() {
    let good = || Configuration {
        manifest: "version = 1\n[skills]\ninclude = [\"*\"]\n[instructions]\nfile = \"a.md\""
            .into(),
        instructions: Some(String::new()),
        skills: vec![Skill {
            name: "one".into(),
            files: vec![file("SKILL.md", b"# One\n")],
            problem: None,
        }],
    };
    Source::receive(good()).unwrap();
    type Damage = fn(&mut Configuration);
    let cases: [(&str, Damage); 7] = [
        ("two of that name", |c| c.skills.push(c.skills[0].clone())),
        ("there twice", |c| {
            let again = c.skills[0].files[0].clone();
            c.skills[0].files.push(again);
        }),
        ("both a file and a folder", |c| {
            c.skills[0].files.push(file("a/b/c", b""));
            c.skills[0].files.push(file("a", b""));
        }),
        ("arrived damaged", |c| {
            c.skills[0].files[0].base64 = "?".into()
        }),
        ("no SKILL.md", |c| c.skills[0].files.clear()),
        ("a.md was not handed over", |c| c.instructions = None),
        ("hush's own markers", |c| {
            c.instructions = Some("<!-- hush:begin id=global -->\nx\n<!-- hush:end -->\n".into())
        }),
    ];
    for (why, damage) in cases {
        let mut bad = good();
        damage(&mut bad);
        let error = Source::receive(bad).unwrap_err();
        assert!(error.message.contains(why), "{}", error.message);
    }
}
