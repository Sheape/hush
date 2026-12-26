//! Keeping the daemon running, through launchd or systemd.

use anyhow::{Context, bail};
use clap::Subcommand;
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};
use std::{path::PathBuf, process::Command};

#[derive(Subcommand)]
pub enum Action {
    /// Start the daemon now and at every login.
    Install,
    /// Stop it and do not start it again. Threads and settings stay.
    Uninstall,
}

pub fn run(action: Action) -> anyhow::Result<()> {
    match action {
        Action::Install => install(),
        Action::Uninstall => uninstall(),
    }
}

fn home() -> anyhow::Result<PathBuf> {
    Ok(std::env::var_os("HOME").context("HOME is not set")?.into())
}

fn check(program: &str, args: &[&str]) -> anyhow::Result<()> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| program.to_string())?;
    if !out.status.success() {
        bail!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
const LABEL: &str = "dev.hush.daemon";

#[cfg(target_os = "macos")]
fn install() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let log = home()?.join("Library/Logs/hush.log");
    let escape = |s: String| s.replace('&', "&amp;").replace('<', "&lt;");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array><string>{exe}</string><string>daemon</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#,
        exe = escape(exe.display().to_string()),
        log = escape(log.display().to_string()),
    );
    let path = home()?.join(format!("Library/LaunchAgents/{LABEL}.plist"));
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    std::fs::write(&path, plist)?;
    stop_old()?;
    check(
        "launchctl",
        &["bootstrap", &domain(), &path.display().to_string()],
    )?;
    println!("The hush daemon is running. Its log is {}.", log.display());
    Ok(())
}

/// End an older version that may be running. `bootout` returns before the daemon has ended
/// its agents, and until then launchd refuses to start another.
#[cfg(target_os = "macos")]
fn stop_old() -> anyhow::Result<()> {
    // By default launchd kills a program that takes 20 s to stop.
    const LIMIT: Duration = Duration::from_secs(30);
    let service = format!("{}/{LABEL}", domain());
    let _ = check("launchctl", &["bootout", &service]);
    let since = Instant::now();
    while check("launchctl", &["print", &service]).is_ok() {
        if since.elapsed() > LIMIT {
            bail!("The old hush daemon does not stop. Try again in a minute.");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn uninstall() -> anyhow::Result<()> {
    let _ = check("launchctl", &["bootout", &format!("{}/{LABEL}", domain())]);
    remove(home()?.join(format!("Library/LaunchAgents/{LABEL}.plist")))
}

#[cfg(target_os = "macos")]
fn domain() -> String {
    // SAFETY: always succeeds and touches no memory.
    format!("gui/{}", unsafe { libc::getuid() })
}

#[cfg(target_os = "linux")]
fn unit() -> anyhow::Result<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.map_or_else(|| home().map(|h| h.join(".config")), Ok)?;
    Ok(config.join("systemd/user/hush.service"))
}

#[cfg(target_os = "linux")]
fn install() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?.display().to_string();
    let exe = exe
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    let unit_text = format!(
        "[Unit]\nDescription=hush daemon\n\n[Service]\nExecStart=\"{exe}\" daemon\n\
         Restart=on-failure\nRestartSec=2\n# Lets the daemon end its agents itself.\n\
         KillMode=mixed\n\n[Install]\nWantedBy=default.target\n"
    );
    let path = unit()?;
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    std::fs::write(&path, unit_text)?;
    check("systemctl", &["--user", "daemon-reload"])?;
    check("systemctl", &["--user", "enable", "hush.service"])?;
    check("systemctl", &["--user", "restart", "hush.service"])?;
    println!("The hush daemon is running. Its log: journalctl --user -u hush");
    let lingers = Command::new("loginctl")
        .args([
            "show-user",
            &std::env::var("USER").unwrap_or_default(),
            "-p",
            "Linger",
        ])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("yes"));
    if !lingers {
        println!("To keep it running while you are logged out: loginctl enable-linger");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn uninstall() -> anyhow::Result<()> {
    let _ = check("systemctl", &["--user", "disable", "--now", "hush.service"]);
    remove(unit()?)
}

fn remove(path: PathBuf) -> anyhow::Result<()> {
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| path.display().to_string())
        }
        _ => {
            println!("The hush daemon is stopped and will not start again.");
            Ok(())
        }
    }
}
