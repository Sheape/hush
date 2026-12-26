use super::{LOGIN_PATH, Target};
use crate::ssh::{Script, SshError};
use hush_core::fleet::Os;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// What a machine offers for builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preflight {
    pub os: Os,
    /// As `uname -m` says it: `x86_64`, `aarch64`, or `arm64` on macOS.
    pub arch: String,
    pub cores: usize,
    /// Free space where project copies are kept.
    pub disk_free_bytes: u64,
    /// Build tools found on the login shell's PATH.
    pub tools: Vec<Tool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    /// The first line it prints about itself. Empty if it fails to run.
    pub version: String,
}

const LOOK: &str = r#"
echo "os $(uname -s)"
echo "arch $(uname -m)"
echo "cores $(getconf _NPROCESSORS_ONLN)"
echo "disk $(df -Pk "$HOME" | awk 'END { print $(NF - 2) }')"
for tool in cargo rustc cc clang make cmake ninja node npm pnpm bun go python3 uv java zig docker git; do
  command -v $tool >/dev/null || continue
  # On a Mac without developer tools these open an installer window.
  if [ "$(uname -s)" = Darwin ]; then
    case $(command -v $tool) in /usr/bin/*) xcode-select -p >/dev/null 2>&1 || continue ;; esac
  fi
  case $tool in go) ask=version ;; *) ask=--version ;; esac
  echo "tool $tool $($tool $ask </dev/null 2>/dev/null | sed -n '/./{p;q;}')"
done
"#;

/// Ask a machine what it has, so an agent can pick one.
pub async fn preflight(target: &Target) -> Result<Preflight, SshError> {
    let (command, host) = target.shell();
    let body = format!("{LOGIN_PATH}\n{LOOK}");
    let out = Script::run(command, &host, &body, b"", Duration::from_secs(60)).await?;
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |name: &str| {
        let mut lines = text.lines().filter_map(|l| l.split_once(' '));
        lines.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let unusable = |detail: String| SshError::Shell {
        host: host.clone(),
        detail,
    };
    let tools = text.lines().filter_map(|l| l.strip_prefix("tool "));
    Ok(Preflight {
        os: match field("os") {
            Some("Linux") => Os::Linux,
            Some("Darwin") => Os::MacOs,
            other => {
                let other = other.unwrap_or("unknown");
                return Err(unusable(format!("hush does not know the system {other}")));
            }
        },
        arch: field("arch").unwrap_or_default().into(),
        cores: field("cores").and_then(|n| n.parse().ok()).unwrap_or(1),
        disk_free_bytes: field("disk")
            .and_then(|n| n.parse::<u64>().ok())
            .map_or(0, |kib| kib * 1024),
        tools: tools
            .map(|line| {
                let (name, version) = line.split_once(' ').unwrap_or((line, ""));
                Tool {
                    name: name.into(),
                    version: version.trim().chars().take(100).collect(),
                }
            })
            .collect(),
    })
}
