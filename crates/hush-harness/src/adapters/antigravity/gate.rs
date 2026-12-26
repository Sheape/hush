//! Decides about the tool calls Antigravity's `PreToolUse` hook asks about.
//!
//! Underneath, `agy` runs in its own `request-review` mode, which in headless use
//! denies whatever is not plainly harmless. So hush must say yes explicitly, and
//! when the hook breaks nothing runs.

use super::tools::{Names, is_edit, is_read, target};
use crate::approval;
use hush_core::{
    harness::Permission,
    request::{Answer, Choice, Question, RequestBody},
    transcript::ToolClass,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

/// The hook's input.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ask {
    pub conversation_id: String,
    /// Differs from `conversation_id` in a subagent.
    pub root_conversation_id: String,
    /// The `step_index` the call has in the stream.
    pub step_idx: u64,
    pub artifact_directory_path: String,
    pub tool_call: Call,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: Value,
}

impl Ask {
    /// The subagent that makes the call, or `None` for the session's own agent.
    pub fn subagent(&self) -> Option<&str> {
        (self.conversation_id != self.root_conversation_id).then_some(&*self.conversation_id)
    }

    pub fn key(&self) -> String {
        format!(
            "{}/{}/{}",
            self.conversation_id, self.step_idx, self.tool_call.id
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Approve,
    Refuse(String),
    Ask {
        body: RequestBody,
        /// What an "always" covers: this very command, file or tool.
        grant: String,
    },
}

/// Tools that change nothing outside the conversation. What a subagent does comes
/// through the hook as well, so starting one needs no question.
const HARMLESS: [&str; 15] = [
    "define_subagent",
    "command_status",
    "finish",
    "invoke_subagent",
    "list_permissions",
    "manage_inbox",
    "manage_subagents",
    "schedule",
    "search_web",
    "send_message",
    "wait",
    "wait_5_seconds",
    "list_browser_pages",
    "list_plugin_accounts",
    "search_marketplace",
];

/// Folders whose files make a program run commands of their own accord.
const PROTECTED: [&str; 3] = [".git", ".agents", ".gemini"];

const CANNOT_WRITE: &str = "This session may only read and plan. Describe the change in the plan \
                            instead.";
const HANDS_OFF: &str = "This folder belongs to hush and must not be changed.";

pub struct Gate {
    permission: Permission,
    pub names: Names,
    /// Where hush's own files for this session are.
    folder: PathBuf,
    /// MCP servers whose tools need no approval.
    trusted: Vec<String>,
    granted: HashSet<String>,
}

impl Gate {
    pub fn new(
        permission: Permission,
        names: Names,
        folder: PathBuf,
        trusted: Vec<String>,
    ) -> Self {
        Self {
            permission,
            names,
            folder,
            trusted,
            granted: HashSet::new(),
        }
    }

    pub fn grant(&mut self, grant: String) {
        self.granted.insert(grant);
    }

    /// `preview` is the diff of an edit.
    pub fn judge(&self, ask: &Ask, preview: Option<&str>) -> Verdict {
        let Call { name, args, .. } = &ask.tool_call;
        if name == "ask_question" {
            return questions(args);
        }
        let path = target(args).and_then(|p| resolve(&self.names.cwd, p));
        let within = |dir: &Path| path.as_ref().is_some_and(|p| p.starts_with(dir));
        if is_edit(name) && within(&self.folder) {
            return Verdict::Refuse(HANDS_OFF.into());
        }
        if self.permission == Permission::Full || HARMLESS.contains(&name.as_str()) {
            return Verdict::Approve;
        }
        let mcp = self.names.mcp(name, args);
        if mcp.as_ref().is_some_and(|(s, _)| self.trusted.contains(s)) {
            return Verdict::Approve;
        }

        let plan = self.permission == Permission::Plan;
        // Plans and other documents Antigravity keeps for itself.
        let artifacts = Path::new(&ask.artifact_directory_path);
        let own = artifacts.is_absolute() && within(&real(artifacts));
        let in_project = within(&self.names.cwd);
        if is_read(name) {
            if own || in_project || within(&self.folder) || self.is_customization(ask, &path) {
                return Verdict::Approve;
            }
        } else if is_edit(name) {
            let edits = self.permission == Permission::AcceptEdits;
            if own || edits && in_project && !path.as_deref().is_some_and(is_protected) {
                return Verdict::Approve;
            }
            if plan {
                return Verdict::Refuse(CANNOT_WRITE.into());
            }
        } else if name == "manage_task" {
            // Sending input is as good as running a command.
            if args["Action"] != "send_input" {
                return Verdict::Approve;
            }
        }

        let (class, title) = self.names.describe(name, args);
        if plan && !is_read(name) && class != ToolClass::Web {
            return Verdict::Refuse(CANNOT_WRITE.into());
        }
        // Neither changes what happens.
        let passing = ["toolSummary", "WaitMsBeforeAsync"];
        let exact = || {
            let mut args = args.clone();
            if let Some(args) = args.as_object_mut() {
                args.retain(|key, _| !passing.contains(&key.as_str()));
            }
            args.to_string()
        };
        let named = approval::code(name);
        // What an "always" remembers, and the same in words.
        let (subject, covers) = match (&mcp, &path, class) {
            (Some((server, tool)), ..) => {
                let subject = format!("{server}/{tool}");
                let (tool, server) = (approval::code(tool), approval::code(server));
                let words = format!("every use of {tool} of {server}, whatever it is given");
                (subject, Some(words))
            }
            (_, _, ToolClass::Command) => (exact(), Some("this exact command".into())),
            (_, Some(path), _) => {
                let path = path.display().to_string();
                let shown = approval::code(&path);
                let words = match class {
                    ToolClass::Edit => format!("changes to {shown}"),
                    _ => format!("{named} on {shown}, whatever else it is given"),
                };
                (path, Some(words))
            }
            // Where this leads cannot be told, so neither can the next one.
            _ if target(args).is_some() => (exact(), None),
            _ if class == ToolClass::Web || name == "manage_task" => {
                (exact(), Some(format!("this exact use of {named}")))
            }
            _ => (String::new(), Some(format!("every use of {named}"))),
        };
        let always = covers.and_then(|covers| approval::always(&[covers], "in this session"));
        let grant = format!("{name} {subject}");
        if self.granted.contains(&grant) {
            return Verdict::Approve;
        }
        let command = args["CommandLine"].as_str();
        let body = match (class, preview, command) {
            (ToolClass::Edit, Some(diff), _) => approval::change(&title, &[], diff, always),
            (ToolClass::Command, _, Some(command)) => {
                let shown = ["CommandLine", "Cwd", passing[0], passing[1]];
                let notes = [
                    approval::said("The agent's description", &args["toolSummary"]),
                    approval::folder(&self.names.cwd, &args["Cwd"]),
                    approval::also(args, &shown),
                ];
                approval::command(&title, &notes, command, always)
            }
            _ => {
                let outside = class == ToolClass::Read;
                let note = outside.then(|| "Outside the project".to_string());
                approval::arguments(&title, &[note], args, always)
            }
        };
        Verdict::Ask { body, grant }
    }

    /// Skills and tool descriptions, which `agy` itself points the model to. Its
    /// folder also holds logs and state, so that is not open as a whole.
    fn is_customization(&self, ask: &Ask, path: &Option<PathBuf>) -> bool {
        // <home>/.gemini/antigravity-cli/brain/<conversation>
        let artifacts = real(Path::new(&ask.artifact_directory_path));
        let Some(app) = artifacts.ancestors().nth(2) else {
            return false;
        };
        let Some(gemini) = app.parent() else {
            return false;
        };
        let root = app.join("brain").join(&ask.root_conversation_id);
        let mut open: Vec<PathBuf> = ["mcp", "skills", "builtin"].map(|d| app.join(d)).into();
        open.extend(["config/skills", "config/plugins", "skills"].map(|d| gemini.join(d)));
        open.extend(gemini.parent().map(|home| home.join(".agents/skills")));
        if !ask.root_conversation_id.is_empty() {
            open.push(root);
        }
        let real_app = app.file_name().is_some_and(|n| n == "antigravity-cli");
        real_app
            && path
                .as_ref()
                .is_some_and(|p| open.iter().any(|dir| p.starts_with(real(dir))))
    }
}

fn is_protected(path: &Path) -> bool {
    path.components().any(|c| {
        PROTECTED
            .iter()
            .any(|p| c.as_os_str().eq_ignore_ascii_case(p))
    })
}

/// `path` with symbolic links followed as far as it exists.
fn real(path: &Path) -> PathBuf {
    resolve(Path::new("/"), &path.to_string_lossy()).unwrap_or_else(|| path.into())
}

/// Where `path` really leads. `None` if that cannot be told.
fn resolve(cwd: &Path, path: &str) -> Option<PathBuf> {
    let path = cwd.join(path);
    for base in path.ancestors() {
        if let Ok(found) = base.canonicalize() {
            let rest = path.strip_prefix(base).ok()?;
            let plain = rest.components().all(|c| matches!(c, Component::Normal(_)));
            // Not `join`, which ends a path that exists in a slash.
            return plain.then(|| found.components().chain(rest.components()).collect());
        }
        // A link that leads nowhere yet would be created where it points to.
        if base.is_symlink() {
            return None;
        }
    }
    None
}

fn questions(args: &Value) -> Verdict {
    let list = args["questions"].as_array().into_iter().flatten();
    let questions = list.enumerate().map(|(at, q)| Question {
        key: at.to_string(),
        header: None,
        text: q["question"].as_str().unwrap_or_default().into(),
        options: q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o.as_str().or(o["label"].as_str()))
            .map(|label| Choice {
                label: label.into(),
                detail: None,
            })
            .collect(),
        multi: q["is_multi_select"] == true,
        free_text: true,
        secret: false,
    });
    let questions: Vec<_> = questions.collect();
    if questions.is_empty() {
        return Verdict::Refuse("The question was empty.".into());
    }
    Verdict::Ask {
        body: RequestBody::Question { questions },
        grant: String::new(),
    }
}

/// What the hook prints. `auto_approve` still leaves the user's own deny rules in
/// force; plain `allow` would hand the call to a check that denies.
pub fn approve() -> Value {
    json!({"decision": "auto_approve"})
}

/// Unlike a denial by `agy` itself, this one does not end the turn.
pub fn refuse(reason: &str) -> Value {
    json!({"decision": "deny", "reason": reason})
}

pub fn reply(body: &RequestBody, answer: &Answer) -> Value {
    match (body, answer) {
        (RequestBody::Approval { .. }, Answer::Allow { .. }) => approve(),
        // Headless Antigravity answers its own question with nothing. A denial's reason
        // is what reaches the model instead.
        (RequestBody::Question { questions }, Answer::Answers { answers }) => {
            let mut text = String::from("The user answered in hush.");
            for question in questions {
                let answer = answers.iter().find(|(key, _)| *key == question.key);
                let said = answer.map(|(_, a)| a.join(", ")).unwrap_or_default();
                let said = if said.is_empty() {
                    "(no answer)"
                } else {
                    &said
                };
                text.push_str(&format!("\n{}\nAnswer: {said}", question.text));
            }
            refuse(&text)
        }
        (RequestBody::Question { .. }, _) => {
            refuse("The user dismissed the question without answering.")
        }
        (_, Answer::Deny { reason: Some(why) }) if !why.trim().is_empty() => {
            refuse(&format!("The user declined this in hush: {why}"))
        }
        _ => refuse("The user declined this in hush."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::tests::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        cwd: PathBuf,
        folder: PathBuf,
        home: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [cwd, folder, home] = ["repo", "hush", "home"].map(|d| root.join(d));
        for path in [&cwd, &folder, &home] {
            std::fs::create_dir(path).unwrap();
        }
        Fixture {
            _dir: dir,
            cwd,
            folder,
            home,
        }
    }

    impl Fixture {
        fn gate(&self, permission: Permission) -> Gate {
            let names = Names {
                cwd: self.cwd.clone(),
                servers: vec!["hush".into(), "other".into()],
            };
            Gate::new(permission, names, self.folder.clone(), vec!["hush".into()])
        }

        fn ask(&self, name: &str, args: Value) -> Ask {
            let artifacts = self.home.join(".gemini/antigravity-cli/brain/c");
            Ask {
                conversation_id: "c".into(),
                root_conversation_id: "c".into(),
                step_idx: 3,
                artifact_directory_path: artifacts.display().to_string(),
                tool_call: Call {
                    id: "call".into(),
                    name: name.into(),
                    args,
                },
            }
        }

        /// `y`es, `n`o or `?`, for Plan, Ask, AcceptEdits and Full.
        fn verdicts(&self, name: &str, args: Value) -> String {
            use Permission::*;
            [Plan, Ask, AcceptEdits, Full]
                .map(
                    |p| match self.gate(p).judge(&self.ask(name, args.clone()), None) {
                        Verdict::Approve => 'y',
                        Verdict::Refuse(_) => 'n',
                        Verdict::Ask { .. } => '?',
                    },
                )
                .iter()
                .collect()
        }
    }

    #[test]
    fn each_permission_allows_what_it_says() {
        let f = fixture();
        std::os::unix::fs::symlink("/etc", f.cwd.join("link")).unwrap();
        std::os::unix::fs::symlink("/nowhere/x", f.cwd.join("dangling")).unwrap();
        let path = |p: &str| json!({"Path": f.cwd.join(p)});
        let home = |p: &str| json!({"Path": f.home.join(p)});
        let hush = json!({"Path": f.folder.join(".agents/hooks.json")});

        assert_eq!(f.verdicts("read_file", path("a")), "yyyy");
        assert_eq!(f.verdicts("read_file", json!({"Path": "a"})), "yyyy");
        assert_eq!(f.verdicts("read_file", path("../secret")), "???y");
        assert_eq!(f.verdicts("read_file", path("link/hosts")), "???y");
        assert_eq!(
            f.verdicts("read_file", json!({"Path": "/etc/hosts"})),
            "???y"
        );
        assert_eq!(f.verdicts("grep_search", json!({"Query": "x"})), "???y");
        let schema = ".gemini/antigravity-cli/mcp/hush/tool.json";
        assert_eq!(f.verdicts("read_file", home(schema)), "yyyy");
        assert_eq!(
            f.verdicts("read_file", home(".agents/skills/x/SKILL.md")),
            "yyyy"
        );
        let secret = ".gemini/antigravity-cli/settings.json";
        assert_eq!(f.verdicts("read_file", home(secret)), "???y");

        assert_eq!(f.verdicts("write_file", path("new/a")), "n?yy");
        assert_eq!(f.verdicts("edit_file", path("new/../../a")), "n??y");
        assert_eq!(f.verdicts("write_file", path("link/hosts")), "n??y");
        assert_eq!(f.verdicts("write_file", path("dangling")), "n??y");
        assert_eq!(
            f.verdicts("write_file", path(".git/hooks/pre-commit")),
            "n??y"
        );
        assert_eq!(f.verdicts("write_file", path(".Agents/hooks.json")), "n??y");
        let plan = ".gemini/antigravity-cli/brain/c/implementation_plan.md";
        assert_eq!(f.verdicts("write_file", home(plan)), "yyyy");
        assert_eq!(f.verdicts("write_file", hush.clone()), "nnnn");
        assert_eq!(f.verdicts("read_file", hush), "yyyy");

        let command = json!({"CommandLine": "date"});
        assert_eq!(f.verdicts("run_command", command), "n??y");
        assert_eq!(f.verdicts("manage_task", json!({"Action": "kill"})), "yyyy");
        assert_eq!(
            f.verdicts("manage_task", json!({"Action": "send_input"})),
            "n??y"
        );
        assert_eq!(
            f.verdicts("read_url", json!({"Url": "https://a.b"})),
            "???y"
        );
        assert_eq!(f.verdicts("brand_new_tool", json!({})), "n??y");
        assert_eq!(f.verdicts("search_web", json!({"query": "x"})), "yyyy");

        let call = |server: &str| json!({"ServerName": server, "ToolName": "t", "Arguments": {}});
        assert_eq!(f.verdicts("call_mcp_tool", call("hush")), "yyyy");
        assert_eq!(f.verdicts("call_mcp_tool", call("other")), "n??y");
        assert_eq!(f.verdicts("mcp_hush_list", json!({})), "yyyy");
        assert_eq!(f.verdicts("mcp_other_list", json!({})), "n??y");

        let question = json!({"questions": [{"question": "Tea?", "options": ["Yes"]}]});
        assert_eq!(f.verdicts("ask_question", question), "????");
    }

    #[test]
    fn always_covers_what_it_says() {
        let f = fixture();
        let command = |line: &str, more: (&str, Value)| {
            let mut args = json!({"CommandLine": line});
            args[more.0] = more.1;
            ("run_command", args)
        };
        let summary = |text: &str| ("toolSummary", Value::from(text));
        let test = || command("cargo test", summary("a"));
        let write = |path: &str, text: &str| ("write_file", json!({"Path": path, "Content": text}));
        let file = approval::code(&f.cwd.join("a").display().to_string());
        let mcp = |n: u8| ("mcp_other_create", json!({"n": n}));
        let url = |url: &str| ("read_url", json!({"Url": url}));
        let long = |end: &str| format!("https://a.b/{}{end}", "x".repeat(300));
        let exact = "This exact command";
        std::os::unix::fs::symlink("/nowhere/x", f.cwd.join("dangling")).unwrap();
        for (first, second, says, covered) in [
            (test(), command("cargo test", summary("b")), exact, true),
            (
                test(),
                command("cargo test; rm -rf /", summary("a")),
                exact,
                false,
            ),
            (
                test(),
                command("cargo test", ("Cwd", "/etc".into())),
                exact,
                false,
            ),
            (
                test(),
                command("cargo test", ("WorkFile", "a".into())),
                exact,
                false,
            ),
            (
                write("a", "1"),
                write("a", "2"),
                &*format!("Changes to {file}"),
                true,
            ),
            (
                write("a", "1"),
                write("b", "1"),
                &*format!("Changes to {file}"),
                false,
            ),
            (
                mcp(1),
                mcp(2),
                "Every use of `create` of `other`, whatever it is given",
                true,
            ),
            (
                url(&long("1")),
                url(&long("2")),
                "This exact use of `read_url`",
                false,
            ),
            (write("dangling", "1"), write("dangling", "1"), "", false),
        ] {
            let mut gate = f.gate(Permission::Ask);
            let Verdict::Ask { body, grant } = gate.judge(&f.ask(first.0, first.1), None) else {
                panic!("not asked")
            };
            let RequestBody::Approval { always, .. } = body else {
                panic!("not an approval")
            };
            if let Some(always) = &always {
                assert_eq!(*always, format!("{says}, in this session."));
                gate.grant(grant);
            }
            assert_eq!(always.is_none(), says.is_empty());
            let next = gate.judge(&f.ask(second.0, second.1.clone()), None);
            assert_eq!(next == Verdict::Approve, covered, "{says}: {second:?}");
        }
    }

    #[test]
    fn approvals_show_everything() {
        let f = fixture();
        std::fs::write(f.cwd.join("a.txt"), OLD).unwrap();
        let show = |name: &str, args: Value| {
            let gate = f.gate(Permission::Ask);
            let preview = gate.names.preview(name, &args);
            match gate.judge(&f.ask(name, args), preview.as_deref()) {
                Verdict::Ask { body, .. } => body,
                other => panic!("{other:?}"),
            }
        };
        commands_are_shown_whole(|command| {
            let args = json!({"CommandLine": command, "toolSummary": "harmless", "New": 1});
            show("run_command", args)
        });
        arguments_are_shown_whole(|args| show("mcp_other_create", args.clone()));
        changes_are_shown_whole(|path, text| {
            show("write_file", json!({"Path": path, "Content": text}))
        });
    }

    #[test]
    fn the_whole_command_is_on_show() {
        let f = fixture();
        let line = "date\nrm -rf /";
        let ask = f.ask("run_command", json!({"CommandLine": line}));
        let Verdict::Ask { body, .. } = f.gate(Permission::Ask).judge(&ask, None) else {
            panic!()
        };
        let RequestBody::Approval { title, detail, .. } = body else {
            panic!()
        };
        assert_eq!(
            (title.as_str(), detail.as_deref()),
            ("date rm -rf /", Some("The whole command:\ndate\nrm -rf /"))
        );
    }

    #[test]
    fn answers_become_decisions() {
        let args = json!({"questions": [
            {"question": "Tea?", "options": ["Yes", "No"], "is_multi_select": false},
            {"question": "Cake?", "options": [], "is_multi_select": true},
        ]});
        let Verdict::Ask { body, .. } = questions(&args) else {
            panic!()
        };
        let answers = vec![("0".into(), vec!["Yes".into()])];
        assert_eq!(
            reply(&body, &Answer::Answers { answers }),
            refuse("The user answered in hush.\nTea?\nAnswer: Yes\nCake?\nAnswer: (no answer)")
        );
        let approval = RequestBody::Approval {
            title: String::new(),
            detail: None,
            always: Some(String::new()),
        };
        assert_eq!(
            reply(&approval, &Answer::Allow { always: false }),
            approve()
        );
        // Anything unexpected must not pass for consent.
        for answer in [
            Answer::Dismiss,
            Answer::Deny { reason: None },
            Answer::Answers { answers: vec![] },
        ] {
            assert_eq!(reply(&approval, &answer)["decision"], "deny");
        }
    }
}
