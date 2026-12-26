//! A skill's files, held in memory.

use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Large enough for skills with scripts and pictures, small enough to hold and send.
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_FILES: usize = 2000;

/// Says that hush wrote the folder, and holds its hash.
pub const MARKER: &str = ".hush";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tree {
    entries: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    File {
        bytes: Vec<u8>,
        executable: bool,
    },
    /// Only found on machines. hush writes contents, never links.
    Link(String),
}

/// Left behind by running or looking at a skill.
fn is_litter(name: &str) -> bool {
    matches!(name, ".git" | ".DS_Store" | "__pycache__" | MARKER) || name.starts_with("._")
}

impl Tree {
    pub fn get(&self, path: &str) -> Option<&Entry> {
        self.entries.get(path)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.entries.iter().map(|(p, e)| (p.as_str(), e))
    }

    /// `path` is relative, below the skill's folder. Litter is ignored.
    pub fn insert(&mut self, path: &str, entry: Entry) -> Result<(), String> {
        let path = path.strip_prefix("./").unwrap_or(path);
        let plain = |part: &str| !matches!(part, "" | "." | "..");
        if path.contains(char::is_control) || !path.split('/').all(plain) {
            return Err(format!("a file with an unusable name: {path:?}"));
        }
        if self.entries.len() == MAX_FILES {
            return Err(format!("more than {MAX_FILES} files"));
        }
        if !path.split('/').any(is_litter) {
            self.entries.insert(path.into(), entry);
        }
        Ok(())
    }

    /// The tree as hush writes it, with the file that says so.
    pub fn marked(&self) -> Self {
        let mut tree = self.clone();
        let bytes = format!("{}\n", self.hash()).into_bytes();
        let executable = false;
        tree.entries
            .insert(MARKER.into(), Entry::File { bytes, executable });
        tree
    }

    pub fn hash(&self) -> String {
        let mut hash = Sha256::new();
        for (path, entry) in self.iter() {
            let (kind, bytes) = match entry {
                Entry::File {
                    bytes,
                    executable: false,
                } => (b'f', bytes.as_slice()),
                Entry::File { bytes, .. } => (b'x', bytes.as_slice()),
                Entry::Link(to) => (b'l', to.as_bytes()),
            };
            for part in [path.as_bytes(), &[kind], bytes] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
        hex(&hash.finalize())
    }

    /// What is in a folder, links as links.
    pub fn read(dir: &Path) -> io::Result<Self> {
        Reader::new(dir, false).read()
    }

    /// A skill to hand out: links are replaced by what they point to, and refused if
    /// that lies outside the skill, since other machines would not have it.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let tree = Reader::new(&dir.canonicalize()?, true).read()?;
        match tree.get("SKILL.md") {
            Some(_) => Ok(tree),
            None => Err(io::Error::other("no SKILL.md in it")),
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Reader {
    root: PathBuf,
    follow: bool,
    tree: Tree,
    bytes: u64,
}

impl Reader {
    fn new(root: &Path, follow: bool) -> Self {
        Self {
            root: root.into(),
            follow,
            tree: Tree::default(),
            bytes: 0,
        }
    }

    fn read(mut self) -> io::Result<Tree> {
        let root = self.root.clone();
        self.dir(&root, "", 0)?;
        Ok(self.tree)
    }

    fn dir(&mut self, dir: &Path, prefix: &str, depth: usize) -> io::Result<()> {
        // A link to a folder above itself never ends.
        if depth > 32 {
            return Err(io::Error::other("nested too deeply"));
        }
        for item in fs::read_dir(dir)? {
            let item = item?;
            let name = item.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| io::Error::other("a file name that is not UTF-8"))?;
            if is_litter(name) {
                continue;
            }
            let path = format!("{prefix}{name}");
            let mut from = item.path();
            let mut meta = fs::symlink_metadata(&from)?;
            if meta.is_symlink() {
                if !self.follow {
                    let to = fs::read_link(&from)?.to_string_lossy().into_owned();
                    self.insert(&path, Entry::Link(to))?;
                    continue;
                }
                let real = from.canonicalize();
                from = real
                    .ok()
                    .filter(|r| r.starts_with(&self.root))
                    .ok_or_else(|| io::Error::other(format!("{path} links out of the skill")))?;
                meta = fs::metadata(&from)?;
            }
            if meta.is_dir() {
                self.dir(&from, &format!("{path}/"), depth + 1)?;
            } else if meta.is_file() {
                self.bytes += meta.len();
                if self.bytes > MAX_BYTES {
                    let mb = MAX_BYTES / 1024 / 1024;
                    return Err(io::Error::other(format!("larger than {mb} MB")));
                }
                let entry = Entry::File {
                    bytes: fs::read(&from)?,
                    executable: meta.permissions().mode() & 0o100 != 0,
                };
                self.insert(&path, entry)?;
            }
        }
        Ok(())
    }

    fn insert(&mut self, path: &str, entry: Entry) -> io::Result<()> {
        self.tree.insert(path, entry).map_err(io::Error::other)
    }
}
