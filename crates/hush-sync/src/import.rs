//! A first manifest from what a machine already has.

use crate::{
    manifest::{Manifest, Name, Transport, Value},
    mcp,
    slot::Machine,
    source::{MANIFEST, SKILLS},
    target::{Content, Target, Want},
    tree::{Entry, Tree},
    versions::{self, version_in},
};
use hush_core::{fleet::Os, harness::HarnessKind};
use hush_fleet::ssh::quote;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::Duration,
};

pub struct Import {
    /// The text of `fleet.toml`.
    pub manifest: String,
    /// What was left out and why, and what the user has to do.
    pub notes: Vec<String>,
    skills: BTreeMap<Name, Tree>,
}

/// Read a machine's setup. Writes nothing.
pub async fn import(target: &Target, name: &str) -> Result<Import, String> {
    let mut machine = Machine::new(target.probe(&BTreeSet::new()).await?)?;
    let kinds: Vec<_> = machine.probe.binaries.keys().copied().collect();
    let mut notes = vec![];

    let mut files = vec![];
    for kind in &kinds {
        let want = match kind {
            HarnessKind::ClaudeCode => Want::Servers,
            _ => Want::File,
        };
        let servers = machine.places.servers(*kind);
        files.extend(servers.into_iter().map(|path| (*kind, path, want)));
    }
    let mut folders = vec![machine.places.skills()];
    folders.extend(machine.places.skill_links(HarnessKind::ClaudeCode));
    let folders = list(target, &folders).await?;
    let reads = files.iter().map(|(_, path, want)| (path.clone(), *want));
    let trees = folders.iter().map(|(_, path)| (path.clone(), Want::Tree));
    machine.read(target, reads.chain(trees)).await?;

    let mut out = String::from(HEAD);
    let system = match machine.probe.os {
        Os::MacOs => "macos",
        Os::Linux => "linux",
    };
    let _ = writeln!(
        out,
        "# {} is os:{system}.\n[machines.{}]\ntags = []",
        quoted(name),
        key(name)
    );
    for (kind, binary) in &machine.probe.binaries {
        let version = version_in(&binary.version).unwrap_or("unknown version");
        let by = versions::detect(*kind, binary);
        let by = by.map_or("an unknown installer", |i| i.label());
        let _ = writeln!(out, "\n[harness.{}]\n# {version}, from {by}", kind.binary());
    }

    let skills = skills(&machine, folders, &mut notes);
    if !skills.is_empty() {
        out += "\n[skills]\ninclude = [\"*\"]\n";
    }

    // The first harness's spelling of a server wins; others join it if they agree.
    let mut servers: BTreeMap<Name, (Transport, Vec<HarnessKind>)> = BTreeMap::new();
    for (kind, path, _) in &files {
        let shown = machine.places.show(path);
        let found = machine.text(path).map(Option::unwrap_or_default);
        let found = found.and_then(|text| machine.table(*kind, text).servers(text));
        let found = match found {
            Ok(found) => found,
            Err(why) => {
                notes.push(format!("{shown} was not read: {why}."));
                continue;
            }
        };
        for (name, entry) in found {
            let label = kind.label();
            if entry.get("enabled") == Some(&false.into())
                || entry.get("disabled") == Some(&true.into())
            {
                notes.push(format!(
                    "Server `{name}` in {label} was left out: it is switched off."
                ));
                continue;
            }
            let imported = Name::new(&name).and_then(|name| {
                let import = mcp::import(*kind, &name, &entry)?;
                let mut text = String::new();
                write_server(&mut text, &name, &import.server, &[*kind], None);
                // The manifest may refuse what a harness accepts.
                Manifest::parse(&format!("version = 1\n{text}")).ok()?;
                Some((name, import))
            });
            let Some((name, import)) = imported else {
                notes.push(format!(
                    "Server `{name}` in {label} was left out: it holds a secret in its address or \
                     arguments, or settings the manifest has no word for."
                ));
                continue;
            };
            for variable in &import.lifted {
                notes.push(format!(
                    "Server `{}` in {label} has a secret in {shown}. The manifest names it \
                     `{variable}`; set that variable on each machine.",
                    name.as_str()
                ));
            }
            let shown = name.as_str().to_owned();
            let known = servers
                .entry(name)
                .or_insert_with(|| (import.server.clone(), vec![]));
            if known.0 != import.server {
                notes.push(format!(
                    "Server `{shown}` in {label} differs from the one in {}; it was left out.",
                    known.1.first().map_or("another file", |k| k.label())
                ));
            } else if mcp::render(*kind, &shown, &import.server).is_err() {
                notes.push(format!(
                    "{label} keeps its own `{shown}`: it cannot refer to secrets."
                ));
            } else if !known.1.contains(kind) {
                known.1.push(*kind);
            }
        }
    }
    for (server, (transport, kinds)) in &servers {
        if !kinds.is_empty() {
            // Other machines may not have the program in the same place.
            let local =
                matches!(transport, Transport::Stdio { command, .. } if command.contains('/'));
            write_server(&mut out, server, transport, kinds, local.then_some(name));
        }
    }
    notes.push(
        "Instructions were not imported. To share some, write them to a file and name it under \
         [instructions]; each harness's own file keeps its text."
            .into(),
    );
    Manifest::parse(&out).map_err(|e| format!("the imported manifest is not valid: {e}"))?;
    Ok(Import {
        manifest: out,
        notes,
        skills,
    })
}

const HEAD: &str = "\
# What hush puts on every machine. See docs/config-sync.md.
version = 1

";

/// Names and paths of the folders in some folders, first ones first.
async fn list(target: &Target, folders: &[String]) -> Result<Vec<(Name, String)>, String> {
    let mut found = vec![];
    for folder in folders {
        let quoted = quote(folder).ok_or("a path holds a NUL")?;
        let ran = target
            .run(&format!("ls -1 {quoted}/"), Duration::from_secs(30))
            .await?;
        if ran.code == Some(0) {
            let names = ran.output.lines().filter_map(Name::new);
            found.extend(names.map(|n| (n.clone(), format!("{folder}/{}", n.as_str()))));
        }
    }
    Ok(found)
}

fn skills(
    machine: &Machine,
    folders: Vec<(Name, String)>,
    notes: &mut Vec<String>,
) -> BTreeMap<Name, Tree> {
    let mut skills: BTreeMap<Name, Tree> = BTreeMap::new();
    for (name, path) in folders {
        let shown = machine.places.show(&path);
        let mut skip = |why: &str| notes.push(format!("Skill {shown} was left out: {why}."));
        match &machine.node(&path).content {
            Content::Tree(tree) if tree.get("SKILL.md").is_none() => {}
            Content::Tree(tree) if tree.iter().any(|(_, e)| matches!(e, Entry::Link(_))) => {
                skip("it has links inside");
            }
            Content::Tree(tree) => match skills.get(&name) {
                Some(known) if known != tree => skip("another one has the same name"),
                Some(_) => {}
                None => drop(skills.insert(name, tree.clone())),
            },
            Content::Unreadable(why) => skip(why),
            _ => {}
        }
    }
    skills
}

fn quoted(text: &str) -> String {
    toml_edit::Value::from(text).to_string()
}

fn key(name: &str) -> String {
    toml_edit::Key::new(name).display_repr().into_owned()
}

fn write_server(
    out: &mut String,
    name: &Name,
    server: &Transport,
    kinds: &[HarnessKind],
    only: Option<&str>,
) {
    let list = |items: Vec<&str>| {
        let items: Vec<_> = items.into_iter().map(quoted).collect();
        format!("[{}]", items.join(", "))
    };
    let table = |values: &BTreeMap<String, Value>| {
        let values = values.iter().map(|(k, v)| {
            let value = match v {
                Value::Plain(text) => quoted(text),
                Value::Secret(name) => format!("{{ secret = {} }}", quoted(name)),
                Value::Bearer(name) => format!("{{ bearer = {} }}", quoted(name)),
            };
            format!("{} = {value}", key(k))
        });
        format!("{{ {} }}", values.collect::<Vec<_>>().join(", "))
    };
    let _ = writeln!(out, "\n[mcp.{}]", key(name.as_str()));
    match server {
        Transport::Stdio { command, args, env } => {
            let _ = writeln!(out, "command = {}", quoted(command));
            if !args.is_empty() {
                let args = args.iter().map(String::as_str).collect();
                let _ = writeln!(out, "args = {}", list(args));
            }
            if !env.is_empty() {
                let _ = writeln!(out, "env = {}", table(env));
            }
        }
        Transport::Http { url, headers } => {
            let _ = writeln!(out, "url = {}", quoted(url));
            if !headers.is_empty() {
                let _ = writeln!(out, "headers = {}", table(headers));
            }
        }
    }
    let kinds = kinds.iter().map(|k| k.binary()).collect();
    let _ = writeln!(out, "harnesses = {}", list(kinds));
    if let Some(machine) = only {
        let _ = writeln!(out, "targets = {}", list(vec![machine]));
    }
}

impl Import {
    /// Names of the skills that [`Self::save`] writes.
    pub fn skills(&self) -> impl Iterator<Item = &str> {
        self.skills.keys().map(Name::as_str)
    }

    /// Write the manifest and the skills to hush's configuration folder. Fails if either
    /// is there already.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        if fs::exists(dir.join(MANIFEST))? {
            return Err(io::Error::other(format!("{MANIFEST} exists already")));
        }
        let folder = dir.join(SKILLS);
        for (name, tree) in &self.skills {
            let skill = folder.join(name.as_str());
            fs::create_dir_all(&folder)?;
            fs::create_dir(&skill)?;
            for (path, entry) in tree.iter() {
                let Entry::File { bytes, executable } = entry else {
                    continue;
                };
                let path = skill.join(path);
                fs::create_dir_all(path.parent().expect("inside the skill"))?;
                fs::write(&path, bytes)?;
                if *executable {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
                }
            }
        }
        // Last, so that a save cut short can be repeated after a look.
        fs::write(dir.join(MANIFEST), &self.manifest)
    }
}
