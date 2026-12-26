//! Files of a machine behind ssh, by way of `sh` scripts.

use super::{Content, Item, KEEP, Node, QUICK, Want, Write, WriteError, servers_only};
use crate::tree::{Entry, Tree};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use hush_fleet::ssh::{Host, quote};
use std::io::Read as _;

async fn sh(host: &Host, script: &str) -> Result<Vec<u8>, String> {
    let out = host
        .run(script, b"", QUICK)
        .await
        .map_err(|e| e.to_string())?;
    match out.code {
        0 => Ok(out.stdout),
        code => Err(format!("{host} gave error {code}: {}", out.stderr.trim())),
    }
}

pub async fn read(host: &Host, wanted: &[(String, Want)]) -> Result<Vec<Node>, String> {
    let mut script = String::from(include_str!("../../assets/read.sh"));
    for (path, want) in wanted {
        let path = quote(path).ok_or("a path holds a NUL")?;
        let function = match want {
            Want::File => "file",
            Want::Servers => "servers",
            Want::Tree => "tree",
        };
        script += &format!("{function} {path}\n");
    }
    let out = sh(host, &script).await?;
    let out = String::from_utf8(out).map_err(|_| "gave an unreadable answer")?;
    let nodes: Option<Vec<Node>> = out
        .lines()
        .zip(wanted)
        .map(|(line, (_, want))| node(line, *want))
        .collect();
    match nodes {
        Some(nodes) if nodes.len() == wanted.len() => Ok(nodes),
        _ => Err("gave an incomplete answer".into()),
    }
}

fn node(line: &str, want: Want) -> Option<Node> {
    let mut fields = line.split('\t');
    let kind = fields.next()?;
    let mut decode = || BASE64_STANDARD.decode(fields.next()?).ok();
    let (link, real) = (decode()?, String::from_utf8(decode()?).ok()?);
    let content = decode()?;
    Some(Node {
        link: (!link.is_empty()).then(|| String::from_utf8_lossy(&link).into_owned()),
        real,
        content: match kind {
            "-" => Content::Missing,
            "d" => Content::Folder,
            "f" if want == Want::Servers => {
                Content::File(servers_only(&String::from_utf8_lossy(&content)))
            }
            "f" => Content::File(content),
            "t" => match unpack(&content) {
                Ok(tree) => Content::Tree(tree),
                Err(e) => Content::Unreadable(e),
            },
            "!" => Content::Unreadable("unreadable, or too large".into()),
            _ => return None,
        },
    })
}

fn unpack(bytes: &[u8]) -> Result<Tree, String> {
    let bad = |_| "not a readable folder".to_string();
    let mut tree = Tree::default();
    for entry in tar::Archive::new(bytes).entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let path = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|_| "a file name that is not UTF-8")?;
        let link = entry
            .link_name_bytes()
            .map(|l| String::from_utf8_lossy(&l).into_owned())
            .unwrap_or_default();
        let kind = entry.header().entry_type();
        let item = if kind.is_file() {
            let mut bytes = vec![];
            entry.read_to_end(&mut bytes).map_err(bad)?;
            Entry::File {
                bytes,
                executable: entry.header().mode().map_err(bad)? & 0o100 != 0,
            }
        } else if kind.is_symlink() {
            Entry::Link(link)
        } else if kind.is_hard_link() {
            let first = tree.get(link.strip_prefix("./").unwrap_or(&link));
            first.ok_or("a broken hard link")?.clone()
        } else {
            continue;
        };
        tree.insert(&path, item)?;
    }
    Ok(tree)
}

fn pack(tree: &Tree) -> std::io::Result<Vec<u8>> {
    let mut tar = tar::Builder::new(vec![]);
    for (path, entry) in tree.iter() {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        match entry {
            Entry::File { bytes, executable } => {
                if *executable {
                    header.set_mode(0o755);
                }
                header.set_size(bytes.len() as u64);
                tar.append_data(&mut header, path, bytes.as_slice())?;
            }
            Entry::Link(to) => {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                tar.append_link(&mut header, path, to)?;
            }
        }
    }
    tar.into_inner()
}

pub async fn write(host: &Host, w: &Write<'_>) -> Result<(), WriteError> {
    let failed = |e: &str| WriteError::Failed(e.into());
    let quoted = |text: &str| quote(text).ok_or_else(|| failed("a path holds a NUL"));
    if let Item::Tree(tree) = w.old {
        // A folder is too much to compare in the script. The old one is kept as a backup.
        let now = read(host, &[(w.path.into(), Want::Tree)]).await;
        let now = now.map_err(WriteError::Failed)?.remove(0);
        if now.link.is_some() || now.content != Content::Tree(tree.clone()) {
            return Err(WriteError::Changed);
        }
    }
    let mut script = String::new();
    for (function, item) in [("old", &w.old), ("new", &w.new)] {
        let (kind, bytes) = match item {
            Item::Nothing => ("none", vec![]),
            Item::File(bytes) => ("file", bytes.to_vec()),
            Item::Tree(_) if function == "old" => ("dir", vec![]),
            Item::Tree(tree) => ("dir", pack(tree).map_err(|e| failed(&e.to_string()))?),
            Item::Link(to) => ("link", to.as_bytes().to_vec()),
        };
        let bytes = BASE64_STANDARD.encode(bytes);
        let variable = function.to_uppercase();
        script += &format!("{variable}={kind}\n{function}() {{ base64 -d <<'END'\n");
        // Some `base64` refuse very long lines.
        for line in bytes.as_bytes().chunks(76) {
            script += std::str::from_utf8(line).expect("base64 is ASCII");
            script.push('\n');
        }
        script += "END\n}\n";
    }
    let backup = format!("{}/backups/{}{}", w.state, w.time, w.path);
    script += &format!(
        "P={}\nSTATE={}\nBACKUP={}\nKEEP={KEEP}\n{}",
        quoted(w.path)?,
        quoted(w.state)?,
        quoted(&backup)?,
        include_str!("../../assets/write.sh")
    );
    let out = sh(host, &script).await.map_err(WriteError::Failed)?;
    match out.as_slice() {
        b"done\n" => Ok(()),
        b"changed\n" => Err(WriteError::Changed),
        _ => Err(failed("gave an incomplete answer")),
    }
}
