//! Bringing build results back.
//!
//! The other machine is not trusted with this one's files. Only what was asked for is
//! written, only below the job's folder, and never through a link that leaves it.

use super::Notes;
use crate::ssh::{Host, Script, quote};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{self, File, Permissions},
    io::{self, Read},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

/// Copy `paths`, relative to `cwd` here and to `folder` of the copy at `tree` there.
/// Problems become notes: the command has run, and its exit code still counts.
pub(super) async fn fetch(
    host: &Host,
    (tree, folder): (&str, &str),
    cwd: &Path,
    paths: Vec<PathBuf>,
    notes: &Notes,
) {
    match copy(host, (tree, folder), cwd, paths).await {
        Ok((files, problems)) => {
            for problem in problems {
                notes.say(problem).await;
            }
            notes.say(format!("fetched {files} files")).await;
        }
        Err(e) => notes.say(format!("could not fetch the results: {e}")).await,
    }
}

/// Paths an agent may ask for: plain ones below the job's folder.
pub(super) fn check(path: &str) -> Result<PathBuf, String> {
    let refuse = |why| Err(format!("cannot fetch `{path}`: {why}"));
    let mut clean = PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) if name.eq_ignore_ascii_case(".git") => {
                return refuse("git's own files stay as they are");
            }
            Component::Normal(name) => clean.push(name),
            Component::CurDir => {}
            _ => return refuse("give a path below the job's folder, without `..`"),
        }
    }
    if clean.as_os_str().is_empty() {
        return refuse("name the files or folders to bring back");
    }
    if path.contains('\0') {
        return refuse("it holds a NUL byte");
    }
    Ok(clean)
}

/// `$1` is the workspace's tree, `$2` the folder in it, and the rest what to send. Says
/// which paths it leaves out by number, then sends an archive.
const SEND: &str = r#"
unset CDPATH
cd -P "$1" && tree=$(pwd -P) && cd "./$2" || exit
shift 2
left=$# n=0
while [ $left -gt 0 ]; do
  path=./$1; shift; left=$((left - 1))
  if here=$(cd -P "${path%/*}" 2>/dev/null && pwd -P) && { [ -e "$path" ] || [ -L "$path" ]; }; then
    case $here/ in
      "$tree"/*) set -- "$@" "$path" ;;
      *) echo "outside $n" ;;
    esac
  else
    echo "missing $n"
  fi
  n=$((n + 1))
done
echo archive
[ $# -eq 0 ] || COPYFILE_DISABLE=1 tar -cf - "$@"
"#;

async fn copy(
    host: &Host,
    (tree, folder): (&str, &str),
    cwd: &Path,
    paths: Vec<PathBuf>,
) -> Result<(usize, Vec<String>), String> {
    let words = paths.iter().map(|p| p.to_string_lossy());
    let words: Option<Vec<String>> = words.map(|w| quote(&w)).collect();
    let (words, folder) = words.zip(quote(folder)).ok_or("a path holds a NUL byte")?;
    let set = format!("set -- \"$HOME/{tree}\" {folder} {}", words.join(" "));
    let body = format!("{set}\n{SEND}");
    let mut script = Script::start(
        host.shared(),
        &host.to_string(),
        &body,
        Duration::from_secs(60),
    )
    .await
    .map_err(|e| e.to_string())?;

    let mut problems = Vec::new();
    loop {
        let Some(line) = script.line().await else {
            return Err(script.ending.failure(true).await.to_string());
        };
        let about = |n: &str| Some(paths.get(n.parse::<usize>().ok()?)?.display());
        match line.split_once(' ') {
            Some(("missing", n)) => {
                problems.extend(about(n).map(|p| format!("{p} does not exist")))
            }
            Some(("outside", n)) => {
                let text = |p| format!("{p} is outside the job's workspace; not fetched");
                problems.extend(about(n).map(text));
            }
            _ if line == "archive" => break,
            // The script gave up before it got there.
            _ => return Err(script.ending.failure(true).await.to_string()),
        }
    }

    let root = cwd.canonicalize().map_err(|e| e.to_string())?;
    let (mut stdout, ending) = script.blocking_stdout().map_err(|e| e.to_string())?;
    let unpack = move || {
        let mut landing = Landing {
            real: paths.iter().map(|path| real(&root, path)).collect(),
            root,
            asked: paths,
            placed: HashMap::new(),
            problems: Vec::new(),
        };
        let done = landing.unpack(&mut stdout);
        let mut rest = Vec::new();
        let _ = stdout.read_to_end(&mut rest);
        (done, landing, rest)
    };
    let (done, landing, rest) = tokio::task::spawn_blocking(unpack)
        .await
        .map_err(|e| e.to_string())?;
    let out = ending.output(rest).await.map_err(|e| e.to_string())?;
    problems.extend(landing.problems);
    if out.code != 0 {
        problems.push(format!(
            "some files could not be read there: {}",
            out.stderr
        ));
    }
    done.map_err(|e| e.to_string())?;
    Ok((landing.placed.len(), problems))
}

/// The path below `root` that `path` leads to now, through links. What is not there yet
/// stays as it is.
fn real(root: &Path, path: &Path) -> PathBuf {
    for there in path.ancestors() {
        if let (Ok(real), Ok(rest)) = (root.join(there).canonicalize(), path.strip_prefix(there))
            && let Ok(below) = real.strip_prefix(root)
        {
            return below.join(rest).components().collect();
        }
    }
    path.into()
}

/// Where an archive from another machine is unpacked.
struct Landing {
    /// Free of links.
    root: PathBuf,
    asked: Vec<PathBuf>,
    /// Where those were before anything was unpacked, below the root. A link in the
    /// archive can make one of its names lead somewhere else.
    real: Vec<PathBuf>,
    /// Files by their name in the archive, which later entries can be hard links to.
    placed: HashMap<PathBuf, PathBuf>,
    problems: Vec<String>,
}

impl Landing {
    fn unpack(&mut self, from: impl Read) -> io::Result<()> {
        let mut archive = tar::Archive::new(from);
        for entry in archive.entries()? {
            let mut entry = entry?;
            let name = entry.path()?.into_owned();
            if let Err(why) = self.place(&name, &mut entry) {
                self.problems.push(format!("{}: {why}", name.display()));
            }
        }
        Ok(())
    }

    fn place(&mut self, name: &Path, entry: &mut tar::Entry<impl Read>) -> Result<(), String> {
        let path = check(&name.to_string_lossy())?;
        if !self.asked.iter().any(|a| path.starts_with(a)) {
            return Err("not asked for".into());
        }
        let failed = |e: io::Error| e.to_string();
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            return self.folder(&path).map(drop);
        }
        let parent = self.folder(path.parent().unwrap_or(Path::new("")))?;
        let target = parent.join(path.file_name().ok_or("it has no name")?);
        if target.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err("a folder is in its place".into());
        }

        if !self.real.iter().any(|a| self.below(&target).starts_with(a)) {
            return Err("a link leads to a place that was not asked for".into());
        }

        // Put it beside its place and move it there, so nobody sees half a file. Another
        // fetch can be at work in the same folder.
        static FRESH: AtomicU64 = AtomicU64::new(0);
        let number = FRESH.fetch_add(1, Ordering::Relaxed);
        let fresh = parent.join(format!(".hush-fetch-{}-{number}", std::process::id()));
        let _ = fs::remove_file(&fresh);
        if kind.is_symlink() {
            let to = entry
                .link_name()
                .map_err(failed)?
                .ok_or("it links nowhere")?;
            if !self.stays_inside(&parent, &to) {
                return Err(format!(
                    "it links to {}, outside the job's folder",
                    to.display()
                ));
            }
            symlink(&to, &fresh).map_err(failed)?;
        } else if kind.is_hard_link() {
            let to = entry
                .link_name()
                .map_err(failed)?
                .ok_or("it links nowhere")?;
            let earlier = check(&to.to_string_lossy()).ok();
            let earlier = earlier.and_then(|to| self.placed.get(&to));
            let earlier = earlier.ok_or("it links to a file that was not sent")?;
            fs::copy(earlier, &fresh).map_err(failed)?;
        } else if kind.is_file() {
            let mut file = File::create_new(&fresh).map_err(failed)?;
            let mode = entry.header().mode().map_err(failed)? & 0o777;
            io::copy(entry, &mut file)
                .and_then(|_| file.set_permissions(Permissions::from_mode(mode)))
                .inspect_err(|_| drop(fs::remove_file(&fresh)))
                .map_err(failed)?;
        } else {
            return Err("it is neither a file, a folder nor a link".into());
        }
        fs::rename(&fresh, &target).map_err(failed)?;
        if !kind.is_symlink() {
            self.placed.insert(path, target);
        }
        Ok(())
    }

    /// Make a folder below the root and return its real path.
    fn folder(&self, path: &Path) -> Result<PathBuf, String> {
        let mut real = self.root.clone();
        for part in path {
            let next = real.join(part);
            let leads_out = || format!("{} leads out of what was asked for", next.display());
            real = match next.canonicalize() {
                Ok(real) => real,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !self.is_on_the_way(&next) {
                        return Err(leads_out());
                    }
                    fs::create_dir(&next).map_err(|e| e.to_string())?;
                    next.clone()
                }
                Err(e) => return Err(e.to_string()),
            };
            if !real.starts_with(&self.root) || !self.is_on_the_way(&real) {
                return Err(leads_out());
            }
        }
        Ok(real)
    }

    fn below<'a>(&self, real: &'a Path) -> &'a Path {
        real.strip_prefix(&self.root).unwrap_or(Path::new(""))
    }

    /// Whether a real path is in something that was asked for, or above it.
    fn is_on_the_way(&self, real: &Path) -> bool {
        let below = self.below(real);
        let git = |name: &OsStr| name.eq_ignore_ascii_case(".git");
        !below.iter().any(git)
            && self
                .real
                .iter()
                .any(|a| below.starts_with(a) || a.starts_with(below))
    }

    /// `..` is fine at the start, where it climbs from a real folder. Further on it could
    /// follow another link and climb from somewhere else.
    fn stays_inside(&self, parent: &Path, to: &Path) -> bool {
        let below = self.below(parent);
        let mut parts = to.components().peekable();
        let up = |p: &Component| *p == Component::ParentDir;
        let climbs = std::iter::from_fn(|| parts.next_if(up)).count();
        climbs <= below.components().count()
            && parts.all(|p| matches!(p, Component::Normal(_) | Component::CurDir))
    }
}
