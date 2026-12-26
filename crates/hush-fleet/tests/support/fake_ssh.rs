#![allow(dead_code)]

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

pub struct Machine {
    pub name: String,
    pub home: PathBuf,
}

impl Machine {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let root = seal();
        let name = format!("fake-{}-{count}", std::process::id());
        let home = root.join(&name);
        fs::create_dir(&home).unwrap();
        Self { name, home }
    }

    pub fn refuse(&self, stderr: &str) {
        fs::write(root().join(format!("{}.refuse", self.name)), stderr).unwrap();
    }

    pub fn greet(&self, text: &str) {
        fs::write(self.home.join(".greeting"), text).unwrap();
    }

    pub fn install(&self, name: &str, script: &str) {
        let path = self.home.join("first").join(name);
        assert_inside(&self.home, &path);
        script_file(&path, script);
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
        let _ = fs::remove_file(root().join(format!("{}.refuse", self.name)));
    }
}

pub fn script_file(path: &Path, script: &str) {
    assert_fixture(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn seal() -> PathBuf {
    let root = root();
    for (key, subdir) in [("HOME", "home"), ("SHELL", "bin/login-shell")] {
        assert_eq!(env::var_os(key).unwrap(), root.join(subdir));
    }
    let path = env::var_os("PATH").unwrap();
    let dirs: Vec<_> = env::split_paths(&path).collect();
    assert_eq!(dirs, [root.join("bin"), root.join("tools")]);
    for (name, contents) in [
        ("ssh", include_str!("ssh")),
        ("login-shell", include_str!("login-shell")),
    ] {
        assert_eq!(
            fs::read_to_string(root.join("bin").join(name)).unwrap(),
            contents
        );
    }
    root
}

pub fn command(program: &str) -> Command {
    seal();
    let mut command = Command::new(program);
    command.env_clear();
    for key in [
        "HOME",
        "PATH",
        "SHELL",
        "TMPDIR",
        "HUSH_FAKE_SSH",
        "HUSH_RUNTIME_ROOT",
        "GIT_CONFIG_NOSYSTEM",
    ] {
        command.env(key, env::var_os(key).unwrap());
    }
    command
}

pub fn root() -> PathBuf {
    let root = env::var_os("HUSH_FAKE_SSH").expect("run offline tests with scripts/test-isolation");
    let root = PathBuf::from(root);
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .canonicalize()
        .unwrap();
    assert_eq!(root.parent(), Some(target.as_path()));
    assert_eq!(root.canonicalize().unwrap(), root);
    assert_eq!(root.join("tmp").canonicalize().unwrap(), env::temp_dir());
    assert_eq!(env::var_os("HUSH_RUNTIME_ROOT").unwrap(), env::temp_dir());
    root
}

pub fn assert_fixture(path: &Path) {
    let root = root();
    if path.starts_with(&root) {
        assert_inside(&root, path);
    } else {
        assert_inside(&env::temp_dir(), path);
    }
}

pub fn assert_inside(base: &Path, path: &Path) {
    assert_eq!(base.canonicalize().unwrap(), base);
    let relative = path.strip_prefix(base).expect("outside the fixture");
    assert!(
        !relative
            .components()
            .any(|part| part == Component::ParentDir)
    );
    follow(base, base.to_owned(), relative, 40);
}

fn follow(base: &Path, mut dir: PathBuf, path: &Path, remaining: usize) -> PathBuf {
    for part in path.components() {
        match part {
            Component::CurDir => continue,
            Component::ParentDir => {
                assert_ne!(dir, base, "link outside the fixture");
                dir.pop();
                continue;
            }
            Component::Normal(name) => dir.push(name),
            _ => panic!("absolute path outside the fixture"),
        }
        match dir.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                assert!(remaining > 0, "too many links");
                let target = dir.read_link().unwrap();
                dir.pop();
                if target.is_absolute() {
                    dir = base.to_owned();
                }
                let target = target.strip_prefix(base).unwrap_or(&target);
                dir = follow(base, dir, target, remaining - 1);
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => panic!("{error}"),
            _ => {}
        }
    }
    dir
}
