//! How an approval is put to the user. Nobody should allow what they cannot read, so
//! the harness's own words are handed over whole.
//!
//! What hush has to add comes first and stays on one line each. From there to the end
//! it is all the harness's text, so a command cannot pass its own words off as hush's.

use crate::prompt::one_line;
use hush_core::request::RequestBody;
use serde_json::{Map, Value};
use std::{
    fmt::Write,
    io::{Error, ErrorKind},
    path::Path,
};

const TITLE: usize = 200;
const REASON: usize = 500;
/// More than anyone reads, and little enough to send to every app.
const MOST: usize = 256 * 1024;

/// Reads a file an edit is about. Decoders do no I/O themselves, so the session gives
/// them this.
pub type Read = fn(&Path) -> std::io::Result<String>;

pub fn command(
    title: &str,
    notes: &[Option<String>],
    command: &str,
    always: Option<String>,
) -> RequestBody {
    in_full(title, notes, "The whole command:", command, always)
}

/// For tools hush cannot show better than by all they are given.
pub fn arguments(
    title: &str,
    notes: &[Option<String>],
    arguments: &Value,
    always: Option<String>,
) -> RequestBody {
    let text = match arguments {
        Value::Null => String::new(),
        Value::Object(none) if none.is_empty() => String::new(),
        some => format!("{some:#}"),
    };
    in_full(title, notes, "", &text, always)
}

/// `text` is left out if the title already says all of it.
pub fn in_full(
    title: &str,
    notes: &[Option<String>],
    heading: &str,
    text: &str,
    always: Option<String>,
) -> RequestBody {
    let title = one_line(title, TITLE);
    let notes: Vec<_> = notes.iter().flatten().map(String::as_str).collect();
    let mut parts = vec![notes.join("\n")];
    if text != title && !text.is_empty() {
        parts.push(format!("{heading}\n{text}").trim_start_matches('\n').into());
    }
    parts.retain(|part| !part.is_empty());
    let (detail, missing) = cut(parts.join("\n\n"));
    RequestBody::Approval {
        title,
        detail: Some(detail).filter(|d| !d.is_empty()),
        always: always.filter(|_| missing.is_none()),
    }
}

/// `diff` is a unified diff. Nothing may be written around it, because programs that
/// draw a diff skip what is not part of it. So the notes go into the title.
pub fn change(
    title: &str,
    notes: &[Option<String>],
    diff: &str,
    always: Option<String>,
) -> RequestBody {
    let (detail, missing) = cut(diff.into());
    let always = always.filter(|_| missing.is_none());
    let notes: Vec<_> = notes.iter().flatten().cloned().chain(missing).collect();
    let mut title = one_line(title, TITLE);
    if !notes.is_empty() {
        let _ = write!(title, " ({})", notes.join("; "));
    }
    RequestBody::Approval {
        title,
        detail: Some(detail),
        always,
    }
}

/// Shorten what is too large, and say so at the top, where it is seen.
fn cut(mut text: String) -> (String, Option<String>) {
    let all = text.len();
    if all <= MOST {
        return (text, None);
    }
    text.truncate(text.floor_char_boundary(MOST));
    let missing = all - text.len();
    let note = format!("Too long to show: the last {missing} of {all} bytes are missing here");
    (format!("{note}.\n\n{text}"), Some(note))
}

/// What "Always allow" would cover: phrases such as [`commands`] makes, and how long. If
/// that is more than one reads before a click, there is nothing to offer.
pub fn always(covers: &[String], how_long: &str) -> Option<String> {
    const READABLE: usize = 300;
    let text = format!("{}, {how_long}.", covers.join(" and "));
    let mut rest = text.chars();
    let first = rest.next().filter(|_| !covers.is_empty())?;
    let text: String = first.to_uppercase().chain(rest).collect();
    (text.chars().count() <= READABLE).then_some(text)
}

/// The commands that `pattern` covers, when `asked` is the one the user sees.
/// `wildcards` are the characters that stand for something else: `*`, or also `?`.
pub fn commands(pattern: &str, wildcards: &[char], asked: Option<&str>) -> String {
    if is_everything(pattern) {
        return "every command".into();
    }
    let start = pattern.strip_suffix(" *");
    match start.filter(|start| !start.is_empty() && !start.contains(wildcards)) {
        Some(start) => format!("commands that start with {}", code(start)),
        None if pattern.contains(wildcards) => format!("commands like {}", like(pattern)),
        None if asked == Some(pattern) => "this exact command".into(),
        None => format!("the command {}", code(pattern)),
    }
}

/// Whether nothing is left of a pattern but `*`.
pub fn is_everything(pattern: &str) -> bool {
    pattern.chars().all(|c| c == '*' || c.is_whitespace())
}

/// A pattern that is not only a beginning.
pub fn like(pattern: &str) -> String {
    match pattern.contains('*') {
        true => format!("{} (* is any text)", code(pattern)),
        false => code(pattern),
    }
}

/// The harness's own words inside a sentence of hush's, on one line and with nothing in
/// them that stays invisible.
pub fn code(text: &str) -> String {
    let mut out = String::from("`");
    for c in text.chars() {
        match c {
            '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}' => out.extend(c.escape_unicode()),
            ' ' => out.push(c),
            c if c.is_control() || c.is_whitespace() => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out + "`"
}

/// Words that explain the call but are not what will run, with who says them.
pub fn said(who: &str, words: &Value) -> Option<String> {
    let words = one_line(words.as_str()?, REASON);
    (!words.is_empty()).then(|| format!("{who}: {words}"))
}

/// Where a command runs, if that is not the agent's own folder.
pub fn folder(own: &Path, given: &Value) -> Option<String> {
    let given = given.as_str().filter(|dir| !dir.is_empty())?;
    // Quoted, so that no line break in the name can add a line here.
    (own.join(given) != own).then(|| format!("Runs in {given:?}"))
}

/// Arguments beside the ones shown already, such as one that turns a sandbox off.
pub fn also(arguments: &Value, shown: &[&str]) -> Option<String> {
    let rest = arguments.as_object()?.iter();
    let rest = rest.filter(|(key, value)| !shown.contains(&key.as_str()) && !value.is_null());
    let rest: Map<_, _> = rest.map(|(k, v)| (k.clone(), v.clone())).collect();
    (!rest.is_empty()).then(|| format!("Also set: {}", Value::Object(rest)))
}

/// What a tool that writes a file or replaces text in it would do, as a diff. `None` if
/// that cannot be told for sure, for example because of an argument not known here.
pub fn preview(read: Option<Read>, cwd: &Path, arguments: &Value) -> Option<String> {
    let mut rest = arguments.as_object()?.clone();
    let path = rest.remove("file_path").or_else(|| rest.remove("path"))?;
    let content = rest.remove("content");
    let edits = match rest.remove("edits") {
        Some(Value::Array(edits)) if rest.is_empty() => edits,
        None if content.is_none() => vec![Value::Object(rest)],
        None if rest.is_empty() => vec![],
        _ => return None,
    };
    diff_of(read?, cwd, path.as_str()?, |old| match &content {
        Some(content) => content.as_str().map(Into::into),
        None => edits
            .iter()
            .try_fold(old.unwrap_or_default().into(), replace),
    })
}

fn replace(text: String, edit: &Value) -> Option<String> {
    let (mut old, mut new, mut all) = (None, None, false);
    for (key, value) in edit.as_object()? {
        match key.as_str() {
            "old_string" | "oldText" | "oldString" => old = value.as_str(),
            "new_string" | "newText" | "newString" => new = value.as_str(),
            "replace_all" | "replaceAll" => all = value.as_bool()?,
            _ => return None,
        }
    }
    let (old, new) = (old?, new?);
    if old.is_empty() {
        // This creates a file.
        return text.is_empty().then(|| new.into());
    }
    match text.matches(old).count() {
        0 => None,
        1 => Some(text.replacen(old, new, 1)),
        _ => all.then(|| text.replace(old, new)),
    }
}

/// The diff that `edit` makes to the file at `path`. It is given the text of the file,
/// or `None` if there is none yet.
pub fn diff_of(
    read: Read,
    cwd: &Path,
    path: &str,
    edit: impl FnOnce(Option<&str>) -> Option<String>,
) -> Option<String> {
    // Some harnesses take these for another path, and the wrong file must not be shown.
    let odd = |c: char| c.is_whitespace() && c != ' ' || c.is_control();
    if path.starts_with(['~', '@']) || path.starts_with("file:") || path.contains(odd) {
        return None;
    }
    let file = cwd.join(path);
    let old = match read(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let new = edit(old.as_deref())?;
    let inside = file.strip_prefix(cwd).unwrap_or(&file);
    diff(&inside.display().to_string(), old.as_deref(), &new)
}

pub fn read_file(path: &Path) -> std::io::Result<String> {
    const LARGEST: u64 = 1024 * 1024;
    let meta = path.metadata()?;
    // Opening a pipe would wait for its other end.
    if !meta.is_file() || meta.len() > LARGEST {
        return Err(Error::new(ErrorKind::InvalidData, "not a text file"));
    }
    std::fs::read_to_string(path)
}

/// A diff with one hunk that spans everything changed. `None` if nothing is.
fn diff(path: &str, old: Option<&str>, new: &str) -> Option<String> {
    const CONTEXT: usize = 3;
    // With their line ends, as those may be all that changes.
    let a: Vec<&str> = old.unwrap_or_default().split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if old.is_some() && same == a.len() && same == b.len() {
        return None;
    }
    let (rest_a, rest_b) = (&a[same..], &b[same..]);
    let tail = rest_a.iter().rev().zip(rest_b.iter().rev());
    let tail = tail.take_while(|(x, y)| x == y).count();
    let start = same.saturating_sub(CONTEXT);
    let after = tail.min(CONTEXT);
    let (end_a, end_b) = (a.len() - tail, b.len() - tail);

    let from = match old {
        Some(_) => format!("a/{path}"),
        None => "/dev/null".into(),
    };
    let range = |end: usize| match end + after - start {
        0 => format!("{start},0"),
        count => format!("{},{count}", start + 1),
    };
    let mut out = format!("--- {from}\n+++ b/{path}\n");
    let _ = writeln!(out, "@@ -{} +{} @@", range(end_a), range(end_b));
    let mut lines = |sign: char, lines: &[&str]| {
        for line in lines {
            out.push(sign);
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
    };
    lines(' ', &a[start..same]);
    lines('-', &a[same..end_a]);
    lines('+', &b[same..end_b]);
    lines(' ', &a[end_a..end_a + after]);
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::{prelude::*, test_runner::TestRunner};
    use serde_json::json;

    /// Pieces of commands that get lost easily: line breaks, what a terminal hides, quotes,
    /// the marks of a diff, and hush's own words.
    pub fn text() -> impl Strategy<Value = String> {
        let pieces = [
            "rm -rf x",
            "echo",
            " ",
            "  ",
            "\n",
            "\r\n",
            "\r",
            "\t",
            "\u{1b}[2K",
            "\u{8}",
            "\0",
            "'",
            "\"",
            "\\",
            "$(id)",
            ";",
            "/bin/bash",
            " -lc ",
            " -c ",
            "…",
            "\u{a0}",
            "\u{202e}",
            "\n@@ -1 +1 @@\n",
            "--- a/x\n+++ b/x\n",
            "Runs in \"/tmp\"",
            "é",
        ];
        let piece = prop_oneof![
            30 => prop::sample::select(pieces.to_vec()).prop_map(String::from),
            5 => "\\PC{0,20}",
            1 => (100..400usize).prop_map(|n| "long ".repeat(n)),
        ];
        let text = prop::collection::vec(piece, 1..12).prop_map(|p| p.concat());
        prop_oneof![40 => text.clone(), 1 => text.prop_map(|t| t + &"y".repeat(MOST + 10))]
    }

    fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value)) {
        let config = ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        };
        let mut runner = TestRunner::new(config);
        let result = runner.run(&strategy, |value| {
            test(value);
            Ok(())
        });
        result.unwrap_or_else(|e| panic!("{e}"));
    }

    fn parts(body: RequestBody) -> (String, String, bool) {
        match body {
            RequestBody::Approval {
                title,
                detail,
                always,
            } => (title, detail.unwrap_or_default(), always.is_some()),
            other => panic!("not an approval: {other:?}"),
        }
    }

    /// `ask` makes the adapter's approval of a command.
    pub fn commands_are_shown_whole(ask: impl Fn(&str) -> RequestBody) {
        check(text(), |command| {
            let (title, detail, always) = parts(ask(&command));
            if command.len() < MOST {
                assert!(
                    title == command || detail.ends_with(&command),
                    "{command:?} became {title:?} and {detail:?}"
                );
                return;
            }
            assert!(detail.starts_with("Too long to show: the last "), "{title}");
            assert!(detail.contains(&command[..MOST / 2]) && !always);
        });
    }

    /// `ask` makes the adapter's approval of a tool hush does not know.
    pub fn arguments_are_shown_whole(ask: impl Fn(&Value) -> RequestBody) {
        let few = prop::collection::btree_map("[a-z]{1,8}", text(), 1..4);
        check(few, |arguments| {
            // Two adapters look for a command by this name.
            let mut arguments = json!(arguments);
            arguments["command"] = "ls".into();
            let (_, detail, always) = parts(ask(&arguments));
            if detail.starts_with("Too long to show: the last ") {
                assert!(!always);
                return;
            }
            let shown = &detail[detail.find('{').expect("no arguments")..];
            assert_eq!(serde_json::from_str::<Value>(shown).unwrap(), arguments);
        });
    }

    /// Patterns as a harness proposes them, few and short enough to always be readable.
    pub fn patterns() -> impl Strategy<Value = Vec<String>> {
        let end = prop::sample::select(&["", "", "*", " *", ":*"][..]);
        let pattern = (text(), end).prop_map(|(text, end)| format!("{text}{end}"));
        // An empty one covers nothing.
        let pattern = pattern.prop_filter("empty or long", |p| {
            !p.is_empty() && p.escape_unicode().count() < 900
        });
        prop::collection::vec(pattern, 1..3)
    }

    /// Check that whatever an "always" lets through is named in the text of its button.
    /// `ask` returns the text and the patterns that the harness would get back.
    pub fn whatever_is_allowed_is_named(ask: impl Fn(&[String]) -> (Option<String>, Vec<String>)) {
        check(patterns(), |proposed| {
            let (always, sent) = ask(&proposed);
            assert_eq!(sent, proposed);
            let Some(always) = always else {
                let size: usize = proposed.iter().map(|p| code(p).chars().count()).sum();
                assert!(size > 100, "nothing offered for {proposed:?}");
                return;
            };
            assert!(always.ends_with(", in this session.") && !always.contains('\n'));
            for pattern in sent {
                let all = always.to_lowercase().contains("every ");
                assert!(all || !is_everything(&pattern), "{pattern:?}: {always}");
                if all && is_everything(pattern.trim_end_matches(":*")) {
                    continue;
                }
                let start = pattern.strip_suffix(" *").or(pattern.strip_suffix(":*"));
                let named = code(start.unwrap_or(&pattern));
                assert!(
                    always.contains(named.trim_matches('`')),
                    "{pattern:?}: {always}"
                );
            }
        });
    }

    pub const OLD: &str = "one\ntwo\r\nthree";

    /// A folder with one file, `a.txt`, that holds [`OLD`].
    pub fn only_a_txt(path: &Path) -> std::io::Result<String> {
        match path.file_name().is_some_and(|name| name == "a.txt") {
            true => Ok(OLD.into()),
            false => Err(ErrorKind::NotFound.into()),
        }
    }

    /// `ask` makes the adapter's approval for writing a text to a file.
    pub fn changes_are_shown_whole(ask: impl Fn(&str, &str) -> RequestBody) {
        check((any::<bool>(), text()), |(exists, new)| {
            let (path, old) = match exists {
                true => ("a.txt", Some(OLD)),
                false => ("b.txt", None),
            };
            let (title, detail, always) = parts(ask(path, &new));
            assert!(title.contains(path), "{title}");
            match diff(path, old, &new) {
                Some(diff) if diff.len() <= MOST => assert_eq!(detail, diff),
                Some(_) => assert!(title.contains("Too long to show") && !always),
                None => assert!(detail.contains("three")),
            }
        });
    }

    /// The file a diff with one hunk leads to.
    fn apply(old: &str, diff: &str) -> String {
        let (head, hunk) = diff.split_once(" @@\n").unwrap();
        let (_, range) = head.rsplit_once("@@ -").unwrap();
        let (start, count) = range.split_once(' ').unwrap().0.split_once(',').unwrap();
        let (start, count): (usize, usize) = (start.parse().unwrap(), count.parse().unwrap());
        // For no lines it is the number of the line before them.
        let start = start - usize::from(count > 0);
        let old: Vec<_> = old.split_inclusive('\n').collect();
        let kept = hunk.split_inclusive('\n').filter(|l| !l.starts_with('-'));
        let hunk: String = kept.map(|l| &l[1..]).collect();
        old[..start].concat() + &hunk + &old[start + count..].concat()
    }

    #[test]
    fn a_diff_leads_to_the_new_text() {
        let line = prop::sample::select(&["a\n", "b\n", "c\r\n", "-x\n", "@@ -1 +1 @@\n"][..]);
        let lines = prop::collection::vec(line, 0..12).prop_map(|l| l.concat());
        check((lines.clone(), lines), |(old, new)| {
            match diff("f", Some(&old), &new) {
                Some(diff) => assert_eq!(apply(&old, &diff), new),
                None => assert_eq!(old, new),
            }
        });
    }

    #[test]
    fn a_diff_tells_what_a_line_ends_with() {
        assert_eq!(
            diff("f", None, "hi").unwrap(),
            "--- /dev/null\n+++ b/f\n@@ -0,0 +1,1 @@\n+hi\n\\ No newline at end of file\n"
        );
        assert_eq!(
            diff("f", Some("a\n"), "a\r\n").unwrap(),
            "--- a/f\n+++ b/f\n@@ -1,1 +1,1 @@\n-a\n+a\r\n"
        );
    }

    #[test]
    fn a_preview_does_not_guess() {
        let preview = |args: Value| preview(Some(only_a_txt), Path::new("/repo"), &args);
        let edit =
            |old: &str| json!({"file_path": "/repo/a.txt", "old_string": old, "new_string": "2"});
        let shown = "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n-one\n+2\n two\r\n three\n\
                     \\ No newline at end of file\n";
        assert_eq!(preview(edit("one")).as_deref(), Some(shown));
        let pi = json!({"path": "a.txt", "edits": [{"oldText": "one", "newText": "2"}]});
        assert_eq!(preview(pi).as_deref(), Some(shown));
        // Not there, there more than once, and with an argument that is new.
        assert_eq!(preview(edit("four")), None);
        assert_eq!(preview(edit("e")), None);
        let mut new = edit("one");
        new["line"] = 7.into();
        assert_eq!(preview(new), None);
        // pi would write this to the home folder.
        assert_eq!(preview(json!({"path": "~/.zshrc", "content": "x"})), None);
    }
}
