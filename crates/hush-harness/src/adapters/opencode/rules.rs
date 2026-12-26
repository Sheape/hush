//! What a session may do: permission rules, and providers hush must not drive.

use super::tools::mcp_prefix;
use crate::McpServer;
use hush_core::harness::Permission;
use serde_json::{Value, json};

/// Actions that neither change anything nor leave the project. `execute` runs a
/// script whose tool calls are checked one by one, and so is a subagent's work.
const HARMLESS: [&str; 8] = [
    "read",
    "grep",
    "glob",
    "question",
    "todowrite",
    "skill",
    "subagent",
    "execute",
];

/// The rules to put on a session whose agent has the rules `agent`.
///
/// OpenCode allows nearly everything and lets later rules win, so the agent's rules
/// are repeated here with "allow" turned into "ask" for what `mode` guards. That keeps
/// what the user denied. `allowed` are answers of "always" given in this session.
///
/// These are session rules because rules an agent is configured with outrank those of
/// `OPENCODE_CONFIG_CONTENT`.
pub fn session(
    agent: &[Value],
    mode: Permission,
    mcp: &[McpServer],
    allowed: &[Value],
) -> Vec<Value> {
    if mode == Permission::Full {
        // hush answers what the user's own rules still ask.
        return vec![];
    }
    let mut rules = vec![];
    for rule in agent {
        let (action, resource) = (&rule["action"], &rule["resource"]);
        if rule["effect"] != "allow" {
            rules.push(rule.clone());
            continue;
        }
        rules.push(json!({"action": action, "resource": resource, "effect": "ask"}));
        let edit = (mode == Permission::AcceptEdits).then_some("edit");
        for harmless in HARMLESS.into_iter().chain(edit) {
            if matches(action.as_str().unwrap_or_default(), harmless) {
                rules.push(json!({"action": harmless, "resource": resource, "effect": "allow"}));
            }
        }
    }
    for server in mcp.iter().filter(|s| s.trusted) {
        let action = mcp_prefix(&server.name) + "*";
        rules.push(json!({"action": action, "resource": "*", "effect": "allow"}));
    }
    if !allowed.is_empty() {
        rules.extend_from_slice(allowed);
        // What the user denied stays denied, even below something allowed since.
        let denied = agent
            .iter()
            .filter(|r| r["effect"] == "deny" && r["action"] != "*");
        rules.extend(denied.cloned());
    }
    if mode == Permission::Plan {
        rules.push(json!({"action": "edit", "resource": "*", "effect": "deny"}));
    }
    rules
}

/// OpenCode's wildcards: `*` is any text and `?` one character.
fn matches(pattern: &str, text: &str) -> bool {
    let mut pattern = pattern.chars();
    let mut rest = text.chars();
    match pattern.next() {
        None => text.is_empty(),
        Some('*') => {
            let starts = text.char_indices().map(|(i, _)| i).chain([text.len()]);
            let mut tails = starts.map(|i| &text[i..]);
            tails.any(|tail| matches(pattern.as_str(), tail))
        }
        Some(p) => {
            rest.next().is_some_and(|c| p == '?' || p == c)
                && matches(pattern.as_str(), rest.as_str())
        }
    }
}

/// Why a model's provider is a problem for the account behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// The vendor's terms are unclear: warn.
    Unclear(&'static str),
    /// The vendor forbids it and suspends accounts: refuse.
    Forbidden(&'static str),
}

const CLAUDE_AGENT: Risk = Risk::Unclear(
    "This model runs on your Claude subscription through OpenCode, which Anthropic neither clearly \
     allows nor forbids; hush's own Claude Code harness is the safer choice.",
);
const CLAUDE_LOGIN: Risk = Risk::Forbidden(
    "This model uses a Claude subscription login inside OpenCode, which Anthropic forbids and may \
     answer with a ban, so hush does not run it; use the Claude Code harness or an API key.",
);
const ANTIGRAVITY_LOGIN: Risk = Risk::Forbidden(
    "This model uses an Antigravity login inside OpenCode, which Google forbids and may answer with \
     a suspension, so hush does not run it; use the Antigravity harness or an API key.",
);

/// Judge a provider by OpenCode's lists of integrations and plugins. They name logins
/// and packages and contain no credentials.
pub fn risk(provider: &str, integrations: &Value, plugins: &Value) -> Option<Risk> {
    if provider == "claude-agent" {
        return Some(CLAUDE_AGENT);
    }
    if provider.contains("antigravity") {
        return Some(ANTIGRAVITY_LOGIN);
    }
    let all = |list: &Value| list.as_array().cloned().unwrap_or_default();
    let connections: Vec<Value> = all(integrations)
        .iter()
        .filter(|i| i["id"] == provider)
        .flat_map(|i| all(&i["connections"]))
        .collect();
    let login = connections.iter().any(|c| c["method"] == "oauth");
    let plugin = |parts: &[&str]| {
        all(plugins).iter().any(|p| {
            let source = &p["source"];
            let name = source["target"].as_str().or(source["path"].as_str());
            let name = name.unwrap_or_default().to_lowercase();
            parts.iter().any(|part| name.contains(part))
        })
    };
    match provider {
        // OpenCode has no Claude login of its own, so one comes from a plugin. A plugin
        // may also bring the login itself, which shows as no connection at all.
        "anthropic" if login || (connections.is_empty() && plugin(&["claude", "anthropic"])) => {
            Some(CLAUDE_LOGIN)
        }
        "google" if plugin(&["antigravity"]) && (login || connections.is_empty()) => {
            Some(ANTIGRAVITY_LOGIN)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The effect of the last matching rule, as OpenCode decides.
    fn effect(rules: &[Value], action: &str, resource: &str) -> String {
        let hit = rules.iter().rev().find(|r| {
            matches(r["action"].as_str().unwrap(), action)
                && matches(r["resource"].as_str().unwrap(), resource)
        });
        hit.map_or("ask", |r| r["effect"].as_str().unwrap()).into()
    }

    fn rule(action: &str, resource: &str, effect: &str) -> Value {
        json!({"action": action, "resource": resource, "effect": effect})
    }

    #[test]
    fn asking_covers_what_the_agent_allows_and_keeps_what_it_denies() {
        let agent = [
            rule("*", "*", "allow"),
            rule("read", "*.env", "ask"),
            rule("shell", "git push*", "deny"),
            rule("shell", "*ls*", "allow"),
        ];
        let hush = McpServer {
            name: "hu.sh".into(),
            command: "x".into(),
            args: vec![],
            env: vec![],
            trusted: true,
        };
        let other = McpServer {
            name: "other".into(),
            trusted: false,
            ..hush.clone()
        };
        let mcp = [hush, other];
        let expect = |mode, allowed: &[Value], cases: &[(&str, &str, &str)]| {
            let rules = [&agent[..], &session(&agent, mode, &mcp, allowed)].concat();
            for (action, resource, wanted) in cases {
                let got = effect(&rules, action, resource);
                assert_eq!(&got, wanted, "{mode:?} {action} {resource}");
            }
        };
        let common = [
            ("read", "src/a", "allow"),
            ("read", "x.env", "ask"),
            ("shell", "make", "ask"),
            ("shell", "ls", "ask"),
            ("shell", "git push", "deny"),
            ("webfetch", "https://x", "ask"),
            ("external_directory", "/etc/*", "ask"),
            ("hu_sh_spawn", "*", "allow"),
            ("other_tool", "*", "ask"),
            ("some_new_tool", "*", "ask"),
        ];
        for mode in [Permission::Ask, Permission::AcceptEdits, Permission::Plan] {
            expect(mode, &[], &common);
        }
        expect(Permission::Ask, &[], &[("edit", "a", "ask")]);
        expect(Permission::AcceptEdits, &[], &[("edit", "a", "allow")]);
        expect(Permission::Plan, &[], &[("edit", "a", "deny")]);
        let always = [rule("shell", "git *", "allow")];
        let cases = [
            ("shell", "git status", "allow"),
            ("shell", "git push x", "deny"),
        ];
        expect(Permission::Ask, &always, &cases);
        assert!(session(&agent, Permission::Full, &mcp, &[]).is_empty());
    }

    #[test]
    fn a_read_only_agent_stays_read_only() {
        let explore = [
            rule("*", "*", "allow"),
            rule("*", "*", "deny"),
            rule("read", "*", "allow"),
            rule("shell", "*", "allow"),
        ];
        let rules = session(&explore, Permission::AcceptEdits, &[], &[]);
        assert_eq!(effect(&rules, "edit", "a"), "deny");
        assert_eq!(effect(&rules, "read", "a"), "allow");
        assert_eq!(effect(&rules, "shell", "a"), "ask");
    }

    #[test]
    fn wildcards() {
        for (pattern, text, wanted) in [
            ("*", "", true),
            ("*", "ab", true),
            ("a*c", "abbc", true),
            ("a*c", "abcd", false),
            ("a?", "ab", true),
            ("a?", "a", false),
            ("*b", "aéb", true),
        ] {
            assert_eq!(matches(pattern, text), wanted, "{pattern} {text}");
        }
    }

    #[test]
    fn subscription_logins_are_told_from_api_keys() {
        let integration =
            |id: &str, connections: Value| json!([{"id": id, "connections": connections}]);
        let plugin = |name: &str| json!([{"source": {"type": "package", "target": name}}]);
        let none = json!([]);
        let oauth = json!([{"type": "credential", "method": "oauth"}]);
        let key = json!([{"type": "env", "name": "ANTHROPIC_API_KEY"}]);

        assert_eq!(risk("claude-agent", &none, &none), Some(CLAUDE_AGENT));
        let login = integration("anthropic", oauth.clone());
        assert_eq!(risk("anthropic", &login, &none), Some(CLAUDE_LOGIN));
        let auth = plugin("opencode-claude-auth@1");
        assert_eq!(risk("anthropic", &none, &auth), Some(CLAUDE_LOGIN));
        let keyed = integration("anthropic", key.clone());
        assert_eq!(risk("anthropic", &keyed, &auth), None);
        assert_eq!(risk("opencode", &none, &auth), None);

        let antigravity = plugin("opencode-antigravity-auth");
        assert_eq!(risk("google", &none, &antigravity), Some(ANTIGRAVITY_LOGIN));
        assert_eq!(
            risk("google", &integration("google", key), &antigravity),
            None
        );
        assert_eq!(risk("google", &integration("google", oauth), &none), None);
    }
}
