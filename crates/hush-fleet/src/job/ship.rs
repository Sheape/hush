//! Bringing a machine's copy of a project up to date.
//!
//! Git says which files belong to the project. The machine keeps a manifest of what it
//! was last sent, so only changes travel, and files that went away are deleted there.
//! Nothing else in the copy is touched: build output stays as the cache for next time.

use super::Notes;
use crate::ssh::{Host, Script};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

/// Paths relative to the project's root, each with a stamp that changes when the file does.
type Manifest = BTreeMap<Vec<u8>, String>;

const PATIENCE: Duration = Duration::from_secs(120);

/// Prints the paths in the manifest that are missing, or newer than the manifest, which was
/// the last to arrive.
const CHANGED: &str = r#"
[ -f manifest ] || exit 0
cd tree && xargs -0 sh -c '
  for file; do
    shift
    file=./${file#* }
    if [ -e "$file" ] || [ -L "$file" ]; then set -- "$@" "$file"; else printf "%s\0" "$file"; fi
  done
  [ $# -eq 0 ] || find "$@" -prune -newer ../manifest -print0
' sh < ../manifest
"#;

/// A git work tree and the folder in it where a command should run.
pub(super) struct Project {
    root: PathBuf,
    /// Relative to the root.
    pub folder: String,
}

impl Project {
    pub async fn find(cwd: &Path) -> Result<Self, String> {
        let cwd = cwd
            .canonicalize()
            .map_err(|e| format!("cannot open {}: {e}", cwd.display()))?;
        let top = git(&cwd, &["rev-parse", "--show-toplevel"])
            .await
            .map_err(|e| match e.contains("not a git repository") {
                true => format!(
                    "{} is not in a git repository. hush asks git which files to send, so that \
                     build output and ignored secrets stay here. Run the command locally, or \
                     `git init` the project first",
                    cwd.display()
                ),
                false => e,
            })?;
        let top = Path::new(OsStr::from_bytes(top.strip_suffix(b"\n").unwrap_or(&top)));
        let root = top.canonicalize().map_err(|e| e.to_string())?;
        let folder = cwd.strip_prefix(&root).ok().and_then(Path::to_str);
        let folder = folder.ok_or_else(|| format!("{} has an unusual path", cwd.display()))?;
        Ok(Self {
            folder: folder.into(),
            root,
        })
    }

    /// The name of this work tree's copy on other machines. Two machines, or two work
    /// trees of one repository, never share a copy.
    pub fn workspace(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(machine_key());
        hash.update(self.root.as_os_str().as_bytes());
        let hash: String = hash.finalize()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let name = self.root.file_name().unwrap_or_default().to_string_lossy();
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        let name: String = name.chars().filter(|c| plain(*c)).take(32).collect();
        format!("{name}-{hash}")
    }

    /// Make the copy equal to the project. The caller holds the workspace's lock.
    pub async fn ship(&self, host: &Host, include: &[String], notes: &Notes) -> Result<(), String> {
        let files = self.files(include, notes).await?;
        let work = format!("$HOME/{}/{}", super::WORK, self.workspace());
        let run = async |body: &str, input: &[u8]| {
            let script = format!("cd \"{work}\" || exit\n{body}");
            let out = host.run(&script, input, PATIENCE).await;
            let out = out.map_err(|e| e.to_string())?;
            match out.code {
                0 => Ok(out.stdout),
                _ => Err(format!("{host} could not store the files: {}", out.stderr)),
            }
        };

        // `touched` lists the paths of an attempt that did not finish, and `CHANGED` finds
        // what jobs have changed or deleted since. The state of those is unknown, which an
        // empty stamp says.
        let listing = format!(
            "for f in manifest touched; do cat $f 2>/dev/null; printf '\\0\\0'; done; {CHANGED}"
        );
        let was = parse(&run(&listing, b"").await?);
        let gone: Vec<&[u8]> = names(was.keys().filter(|p| !files.contains_key(*p)));
        let changed = files.iter().filter(|(p, stamp)| was.get(*p) != Some(stamp));
        let send: Vec<&[u8]> = names(changed.map(|(p, _)| p));
        if gone.is_empty() && send.is_empty() {
            return Ok(());
        }

        // Clear every path that will be written, as a folder may be where a file goes.
        let touched = lines(gone.iter().chain(&send).copied());
        let clear = format!(
            "cat > touched.new && [ $(($(wc -c < touched.new))) -eq {} ] || exit\n\
             mv touched.new touched && rm -f manifest.new && cd tree && \
             xargs -0 rm -rf -- < ../touched",
            touched.len()
        );
        run(&clear, &touched).await?;
        let empty = emptied(&gone, &files);
        if !empty.is_empty() {
            // One with build output in it stays, as git leaves it here too.
            let input = lines(empty.iter().map(Vec::as_slice));
            run("cd tree && xargs -0 rmdir -- 2>/dev/null; exit 0", &input).await?;
        }

        // The manifest goes last, so it arrives only if all the rest did. Files get the
        // time of arrival (-m): it is later than any earlier build by that machine's own
        // clock, which is what make and cargo compare.
        let unpack =
            format!("cd \"{work}\" && tar -xpmof - && mv manifest.new manifest && rm touched");
        let mut script = Script::start(host.shared(), &host.to_string(), &unpack, PATIENCE)
            .await
            .map_err(|e| e.to_string())?;
        let stdin = script.blocking_stdin().map_err(|e| e.to_string())?;
        let (root, count) = (self.root.clone(), send.len());
        let send: BTreeSet<Vec<u8>> = send.into_iter().map(Into::into).collect();
        let deleted = gone.len();
        let packed = tokio::task::spawn_blocking(move || pack(&root, files, &send, stdin));
        let mut rest = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut script.stdout, &mut rest).await;
        let packed = packed.await.map_err(|e| e.to_string())?;
        // Theirs first: when the disk is full there, all we see is a broken pipe.
        let out = script.ending.output(rest).await;
        match (out, packed) {
            (Ok(out), Ok(bytes)) if out.code == 0 => {
                let size = bytes as f64 / 1e6;
                let text = format!("sent {count} files ({size:.1} MB), deleted {deleted}");
                notes.say(text).await;
                Ok(())
            }
            (_, Err(e)) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.to_string()),
            (Ok(out), _) => Err(format!("{host} could not store the files: {}", out.stderr)),
            (Err(e), _) => Err(e.to_string()),
        }
    }

    /// Everything git tracks or would add, except what looks like a secret.
    async fn files(&self, include: &[String], notes: &Notes) -> Result<Manifest, String> {
        let mut found = Manifest::new();
        let mut secret = Vec::new();
        let mut skipped = Vec::new();
        // Submodules are listed as one entry, and get a pass of their own.
        let mut repos = vec![PathBuf::new()];
        while let Some(repo) = repos.pop() {
            let list = [
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ];
            let listed = git(&self.root.join(&repo), &list).await?;
            for name in listed.split(|b| *b == 0).filter(|n| !n.is_empty()) {
                let path = repo.join(OsStr::from_bytes(name));
                let text = path.to_string_lossy();
                if name.ends_with(b"/") {
                    skipped.push(text.into_owned());
                    continue;
                }
                // Git also lists files that are deleted but not yet committed.
                let Ok(meta) = self.root.join(&path).symlink_metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    if self.root.join(&path).join(".git").exists() {
                        repos.push(path);
                    }
                } else if looks_secret(&path) && !include.iter().any(|i| **i == *text) {
                    secret.push(text.into_owned());
                } else if meta.is_file() || meta.is_symlink() {
                    found.insert(path.into_os_string().as_bytes().into(), stamp(&meta));
                }
            }
        }
        if !secret.is_empty() {
            let list = some(&secret);
            notes
                .say(format!("not sent, as they look like secrets: {list}"))
                .await;
        }
        if !skipped.is_empty() {
            let list = some(&skipped);
            notes
                .say(format!(
                    "not sent, as they are separate repositories: {list}"
                ))
                .await;
        }
        // Filesystem clocks tick up to every 10 ms. Reading the files only after the next
        // tick means that a change after the read always gets a new stamp.
        tokio::time::sleep(Duration::from_millis(20)).await;
        Ok(found)
    }
}

/// Write the files to send, then the manifest, as a tar archive.
fn pack(
    root: &Path,
    mut files: Manifest,
    send: &BTreeSet<Vec<u8>>,
    to: impl Write,
) -> io::Result<u64> {
    let mut tar = tar::Builder::new(io::BufWriter::with_capacity(64 * 1024, to));
    let mut bytes = 0;
    for name in send {
        let path = Path::new(OsStr::from_bytes(name));
        match pack_one(&mut tar, root, path) {
            Ok(size) => bytes += size,
            // Deleted since it was listed. The next run will find out.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                files.remove(name);
            }
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Err(e),
            Err(e) => {
                let text = format!("cannot send {}: {e}", path.display());
                return Err(io::Error::new(e.kind(), text));
            }
        }
    }
    let mut manifest = Vec::new();
    for (name, stamp) in &files {
        manifest.extend([stamp.as_bytes(), b" ", name, b"\0"].concat());
    }
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest.len() as u64);
    header.set_mode(0o600);
    tar.append_data(&mut header, "manifest.new", &manifest[..])?;
    tar.into_inner()?.flush()?;
    Ok(bytes)
}

fn pack_one(tar: &mut tar::Builder<impl Write>, root: &Path, path: &Path) -> io::Result<u64> {
    let full = root.join(path);
    let name = Path::new("tree").join(path);
    let mut header = tar::Header::new_gnu();
    if full.symlink_metadata()?.is_symlink() {
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_mode(0o777);
        header.set_size(0);
        tar.append_link(&mut header, name, std::fs::read_link(&full)?)?;
        return Ok(0);
    }
    let file = File::open(&full)?;
    let meta = file.metadata()?;
    header.set_mode(meta.permissions().mode() & 0o777);
    header.set_size(meta.len());
    // The archive needs exactly the announced size, even if the file shrinks meanwhile.
    let content = file.chain(io::repeat(0)).take(meta.len());
    tar.append_data(&mut header, name, content)?;
    Ok(meta.len())
}

/// The change time covers content, mode and replacement, also where a tool sets the
/// modification time back.
fn stamp(meta: &Metadata) -> String {
    let (mode, size) = (meta.mode(), meta.size());
    format!("{mode:o}-{size}-{}.{}", meta.ctime(), meta.ctime_nsec())
}

fn parse(listing: &[u8]) -> Manifest {
    let mut was = Manifest::new();
    // Each list ends with an empty name, after the NUL that ends its last one.
    let mut names = listing.split(|b| *b == 0);
    for record in names.by_ref().take_while(|r| !r.is_empty()) {
        if let Some(at) = record.iter().position(|b| *b == b' ') {
            let stamp = String::from_utf8_lossy(&record[..at]).into();
            was.insert(record[at + 1..].into(), stamp);
        }
    }
    was.extend(
        names
            .filter(|n| !n.is_empty())
            .map(|n| (n.strip_prefix(b"./").unwrap_or(n).into(), "".into())),
    );
    was
}

/// Folders that held something before and hold nothing now, deepest first. An empty one
/// left behind can break a build, such as cargo's `members = ["crates/*"]`.
fn emptied(gone: &[&[u8]], files: &Manifest) -> Vec<Vec<u8>> {
    let folders = |name: &[u8]| -> Vec<Vec<u8>> {
        let parents = Path::new(OsStr::from_bytes(name)).ancestors().skip(1);
        let named = parents.filter(|p| !p.as_os_str().is_empty());
        named.map(|p| p.as_os_str().as_bytes().into()).collect()
    };
    let kept: BTreeSet<Vec<u8>> = files.keys().flat_map(|n| folders(n)).collect();
    let before: BTreeSet<Vec<u8>> = gone.iter().flat_map(|n| folders(n)).collect();
    let mut empty: Vec<Vec<u8>> = before.difference(&kept).cloned().collect();
    // A folder is a prefix of what is in it, so it sorts before.
    empty.reverse();
    empty
}

fn looks_secret(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy().to_ascii_lowercase();
    let ends = |all: &[&str]| all.iter().any(|e| name.ends_with(e));
    let starts = |all: &[&str]| all.iter().any(|e| name.starts_with(e));
    let is = |all: &[&str]| all.contains(&&*name);
    if ends(&[".example", ".sample", ".template", ".dist", ".pub"]) {
        return false;
    }
    is(&[
        ".env",
        ".netrc",
        ".pgpass",
        ".git-credentials",
        "credentials.json",
        "terraform.tfstate",
    ]) || starts(&[
        ".env.",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "service-account",
        "service_account",
    ]) || ends(&[
        ".env",
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        ".jks",
        ".keystore",
        ".kdbx",
    ])
}

fn some(names: &[String]) -> String {
    const SHOWN: usize = 8;
    let more = names.len().saturating_sub(SHOWN);
    let list = names[..names.len().min(SHOWN)].join(", ");
    match more {
        0 => list,
        _ => format!("{list} and {more} more"),
    }
}

fn names<'a>(all: impl Iterator<Item = &'a Vec<u8>>) -> Vec<&'a [u8]> {
    all.map(Vec::as_slice).collect()
}

fn lines<'a>(all: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
    all.flat_map(|n| [n, b"\0"].concat()).collect()
}

async fn git(folder: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut git = Command::new("git");
    git.arg("-C").arg(folder).args(args);
    // Set inside git hooks, where they would point at another repository.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        git.env_remove(name);
    }
    git.env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let out = git
        .output()
        .await
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().into());
    }
    Ok(out.stdout)
}

/// Something only this machine has. Host names repeat, and change with the network.
fn machine_key() -> Vec<u8> {
    #[cfg(target_os = "macos")]
    {
        let mut id = [0u8; 16];
        let wait = libc::timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        // SAFETY: `id` has the 16 bytes the call writes, and `wait` outlives it.
        unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) };
        id.into()
    }
    #[cfg(not(target_os = "macos"))]
    std::fs::read("/etc/machine-id").unwrap_or_default()
}
