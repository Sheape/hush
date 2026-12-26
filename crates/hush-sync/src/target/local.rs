//! Files of this machine.

use super::{Content, Item, KEEP, Node, Want, Write, WriteError, servers_only};
use crate::tree::{Entry, Tree};
use rustix::fs::{AtFlags, CWD, RenameFlags};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};

pub fn read(path: &str, want: Want) -> Node {
    let path = Path::new(path);
    let link = fs::read_link(path).ok();
    let real = real(path);
    let content = match (fs::metadata(&real), want) {
        (Err(e), _) if e.kind() == io::ErrorKind::NotFound => Content::Missing,
        (Err(e), _) => Content::Unreadable(e.to_string()),
        (Ok(meta), Want::Tree) if meta.is_dir() => match Tree::read(&real) {
            Ok(tree) => Content::Tree(tree),
            Err(e) => Content::Unreadable(e.to_string()),
        },
        (Ok(meta), _) if meta.is_dir() => Content::Folder,
        (Ok(_), _) => match fs::read(&real) {
            Ok(bytes) if want == Want::Servers => servers(&bytes),
            Ok(bytes) => Content::File(bytes),
            Err(e) => Content::Unreadable(e.to_string()),
        },
    };
    Node {
        link: link.map(|l| l.to_string_lossy().into_owned()),
        real: real.to_string_lossy().into_owned(),
        content,
    }
}

fn servers(bytes: &[u8]) -> Content {
    let all: Result<serde_json::Value, _> = serde_json::from_slice(bytes);
    match all.map(|mut v| v["mcpServers"].take()) {
        Ok(serde_json::Value::Null) => Content::File(servers_only("")),
        Ok(servers) => Content::File(servers_only(&format!("\"mcpServers\": {servers}"))),
        Err(e) => Content::Unreadable(format!("line {}: not valid JSON", e.line())),
    }
}

/// Like `canonicalize`, and also for a path where nothing is yet.
fn real(path: &Path) -> PathBuf {
    let mut at = path.to_path_buf();
    for _ in 0..40 {
        match (fs::read_link(&at), at.parent()) {
            (Ok(to), Some(dir)) => at = dir.join(to),
            _ => break,
        }
    }
    for dir in at.ancestors() {
        if let (Ok(real), Ok(rest)) = (dir.canonicalize(), at.strip_prefix(dir)) {
            // Joining nothing would add a slash.
            return if rest.as_os_str().is_empty() {
                real
            } else {
                real.join(rest)
            };
        }
    }
    at
}

impl From<io::Error> for WriteError {
    fn from(e: io::Error) -> Self {
        Self::Failed(e.to_string())
    }
}

pub fn write(w: &Write) -> Result<(), WriteError> {
    let path = Path::new(w.path);
    let state = Path::new(w.state);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(state)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("lock"))?;
    lock.lock()?;
    check(path, &w.old)?;

    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(WriteError::Failed("is not a place for a file".into()));
    };
    fs::create_dir_all(dir)?;
    let stage = dir.join(format!(".hush-stage-{}", name.to_string_lossy()));
    remove(&stage)?;
    let result = replace(w, path, &stage);
    // After an exchange or an error something is left there.
    let _ = remove(&stage);
    result?;
    // Makes the new name last through a power cut.
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn replace(w: &Write, path: &Path, stage: &Path) -> Result<(), WriteError> {
    match w.new {
        Item::Nothing => {}
        Item::File(bytes) => {
            let mut options = OpenOptions::new();
            let mut file = options
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(stage)?;
            if let Item::File(_) = w.old {
                let mode = fs::metadata(path)?.permissions().mode() & 0o7777;
                file.set_permissions(fs::Permissions::from_mode(mode))?;
            }
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        Item::Tree(tree) => write_tree(stage, tree)?,
        Item::Link(to) => symlink(to, stage)?,
    }

    let backup = Path::new(w.state).join("backups").join(w.time.to_string());
    let backup = backup.join(w.path.trim_start_matches('/'));
    if !matches!(w.old, Item::Nothing) {
        let dir = backup.parent().expect("inside the state folder");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        if let Item::File(bytes) = w.old {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            match options.open(&backup) {
                Ok(mut file) => file.write_all(bytes)?,
                // One sync can change a file more than once. The first copy is the user's.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        prune(&Path::new(w.state).join("backups"))?;
        check(path, &w.old)?;
    }

    match (&w.old, &w.new) {
        (Item::Nothing, Item::Nothing) => {}
        (Item::File(_), Item::File(_)) => fs::rename(stage, path)?,
        (Item::File(_), Item::Nothing) => fs::remove_file(path)?,
        (Item::Nothing, _) => match rename(stage, path, RenameFlags::NOREPLACE) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(WriteError::Changed),
            other => other?,
        },
        (_, Item::Nothing) => put_away(path, &backup)?,
        _ => {
            if rename(stage, path, RenameFlags::EXCHANGE).is_ok() {
                put_away(stage, &backup)?;
            } else {
                // Not every file system can exchange. The record of an unfinished write
                // covers the moment in between.
                put_away(path, &backup)?;
                fs::rename(stage, path)?;
            }
        }
    }
    Ok(())
}

fn rename(from: &Path, to: &Path, flags: RenameFlags) -> io::Result<()> {
    match rustix::fs::renameat_with(CWD, from, CWD, to, flags) {
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::NOTSUP)
            if flags == RenameFlags::NOREPLACE =>
        {
            // A second name for the file, which fails if the name is taken.
            if fs::symlink_metadata(from)?.is_file() {
                rustix::fs::linkat(CWD, from, CWD, to, AtFlags::empty())?;
                return fs::remove_file(from);
            }
            fs::rename(from, to)
        }
        other => Ok(other?),
    }
}

/// Is the expected item still there?
fn check(path: &Path, old: &Item) -> Result<(), WriteError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let same = match (old, meta) {
        (Item::Nothing, None) => true,
        (Item::File(bytes), Some(m)) if m.is_file() => fs::read(path)? == *bytes,
        (Item::Tree(tree), Some(m)) if m.is_dir() => Tree::read(path)? == **tree,
        (Item::Link(to), Some(m)) if m.is_symlink() => fs::read_link(path)? == Path::new(to),
        _ => false,
    };
    if same {
        Ok(())
    } else {
        Err(WriteError::Changed)
    }
}

fn write_tree(dir: &Path, tree: &Tree) -> io::Result<()> {
    fs::create_dir(dir)?;
    for (path, entry) in tree.iter() {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().expect("inside the skill"))?;
        match entry {
            Entry::Link(to) => symlink(to, path)?,
            Entry::File { bytes, executable } => {
                let mut file = File::create(&path)?;
                file.write_all(bytes)?;
                if *executable {
                    file.set_permissions(fs::Permissions::from_mode(0o755))?;
                }
                file.sync_all()?;
            }
        }
    }
    Ok(())
}

/// Move something into the backups, which may be on another file system. What this sync
/// has put there before stays.
fn put_away(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_err() {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        copy(from, to)?;
    }
    remove(from)
}

/// All of it, also what does not belong to a skill, such as a `.git` folder.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let kind = fs::symlink_metadata(from)?.file_type();
    if kind.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    if !kind.is_dir() {
        return fs::copy(from, to).map(drop);
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    }
}

fn prune(backups: &Path) -> io::Result<()> {
    let mut times: Vec<u64> = fs::read_dir(backups)?
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    times.sort_unstable_by(|a, b| b.cmp(a));
    for old in times.iter().skip(KEEP) {
        fs::remove_dir_all(backups.join(old.to_string()))?;
    }
    Ok(())
}
