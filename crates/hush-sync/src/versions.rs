//! Which version of a harness is installed, by what, and the command to get another one.

use crate::{
    manifest::{self, Version},
    target::Binary,
};
use hush_core::harness::HarnessKind;

/// What put a harness where it is. Updating with anything else leaves two copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installer {
    /// Claude Code's own installer.
    Native,
    Brew {
        name: String,
        cask: bool,
    },
    Mise {
        tool: String,
    },
    Npm {
        package: String,
    },
    Uv {
        package: String,
    },
    VitePlus {
        package: String,
    },
}

/// `2.1.358 (Claude Code)`, `codex-cli 0.180.0`, `opencode v2.6.7`.
pub fn version_in(text: &str) -> Option<&str> {
    text.split([' ', '\t', '\n', '(', ')', ','])
        .map(|w| w.strip_prefix('v').unwrap_or(w))
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.'))
}

/// `14.1` is satisfied by 14.1.1, not by 14.10.
pub fn satisfies(found: &str, wanted: &str) -> bool {
    found
        .strip_prefix(wanted)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
}

fn npm_package(kind: HarnessKind) -> Option<&'static str> {
    match kind {
        HarnessKind::ClaudeCode => Some("@anthropic-ai/claude-code"),
        HarnessKind::Codex => Some("@openai/codex"),
        HarnessKind::OpenCode => Some("@opencode/cli"),
        HarnessKind::Pi => Some("@earendil-works/pi-coding-agent"),
        HarnessKind::DeepSeek => Some("@deepseek-ai/dsh"),
        HarnessKind::Antigravity | HarnessKind::Freehand => None,
    }
}

/// The path component after `parent`.
fn below<'a>(path: &'a str, parent: &str) -> Option<&'a str> {
    let (_, rest) = path.split_once(parent)?;
    rest.split('/').next().filter(|p| !p.is_empty())
}

/// `None` when the path does not say. hush reports that and leaves it alone.
pub fn detect(kind: HarnessKind, binary: &Binary) -> Option<Installer> {
    let Binary {
        path, real, hint, ..
    } = binary;
    let npm = |real: &str| {
        let (_, rest) = real.rsplit_once("/lib/node_modules/")?;
        let mut parts = rest.split('/');
        let first = parts.next()?;
        let package = match first.starts_with('@') {
            true => format!("{first}/{}", parts.next()?),
            false => first.into(),
        };
        (Some(package.as_str()) == npm_package(kind)).then_some(Installer::Npm { package })
    };
    if path.contains("/mise/shims/") || real.contains("/mise/installs/") {
        return match hint.as_str() {
            "" => None,
            // Installed with npm, which itself came from mise.
            "node" => npm(real),
            tool => Some(Installer::Mise { tool: tool.into() }),
        };
    }
    if let Some(name) = below(real, "/Caskroom/") {
        let name = name.into();
        return Some(Installer::Brew { name, cask: true });
    }
    if let Some(name) = below(real, "/Cellar/")
        && !real.contains("/lib/node_modules/")
    {
        let name = name.into();
        return Some(Installer::Brew { name, cask: false });
    }
    if let Some(package) = below(real, "/uv/tools/") {
        let package = package.into();
        // A build from a repository is not a version anybody can name.
        return (hint != "source").then_some(Installer::Uv { package });
    }
    if path.contains("/vite-plus/") {
        let package = npm_package(kind)?.into();
        return Some(Installer::VitePlus { package });
    }
    if kind == HarnessKind::ClaudeCode && real.contains("/.local/share/claude/versions/") {
        return Some(Installer::Native);
    }
    npm(real)
}

/// For a harness that is not there yet.
pub fn chosen(kind: HarnessKind, by: manifest::Installer) -> Option<Installer> {
    let package = npm_package(kind).map(String::from);
    match (by, kind) {
        (manifest::Installer::Npm, _) => Some(Installer::Npm { package: package? }),
        (manifest::Installer::VitePlus, _) => Some(Installer::VitePlus { package: package? }),
        (manifest::Installer::Mise, _) => {
            let tool = format!("npm:{}", package?);
            Some(Installer::Mise { tool })
        }
        (manifest::Installer::Uv, HarnessKind::Freehand) => {
            let package = "freehand-ai".into();
            Some(Installer::Uv { package })
        }
        (manifest::Installer::Brew, _) => {
            let (name, cask) = match kind {
                HarnessKind::ClaudeCode => ("claude-code", true),
                HarnessKind::Codex => ("codex", true),
                HarnessKind::OpenCode => ("anomalyco/tap/opencode-v2", false),
                _ => return None,
            };
            let name = name.into();
            Some(Installer::Brew { name, cask })
        }
        _ => None,
    }
}

impl Installer {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Native => "its own installer",
            Self::Brew { .. } => "Homebrew",
            Self::Mise { .. } => "mise",
            Self::Npm { .. } => "npm",
            Self::Uv { .. } => "uv",
            Self::VitePlus { .. } => "Vite+",
        }
    }

    /// Homebrew installs what it has, not what one asks for.
    pub fn only_newest(&self) -> bool {
        matches!(self, Self::Brew { .. })
    }

    /// A shell command that prints the newest version this installer would give.
    pub fn query(&self) -> String {
        let npm = |package: &str| {
            format!("curl -fsSL --max-time 20 https://registry.npmjs.org/{package}/latest")
        };
        match self {
            Self::Native => npm("@anthropic-ai/claude-code"),
            Self::Brew { name, cask } => {
                let kind = if *cask { "--cask" } else { "--formula" };
                format!("HOMEBREW_NO_AUTO_UPDATE=1 brew info --json=v2 {kind} {name}")
            }
            Self::Mise { tool } => format!("mise latest {tool}"),
            Self::Npm { package } | Self::VitePlus { package } => npm(package),
            Self::Uv { package } => {
                format!("curl -fsSL --max-time 20 https://pypi.org/pypi/{package}/json")
            }
        }
    }

    /// Reads what [`Self::query`] printed.
    pub fn newest(&self, output: &str) -> Option<String> {
        let version = match self {
            Self::Mise { .. } => output.lines().last()?.trim().to_owned(),
            _ => {
                // Warnings may come before and after.
                let json = &output[output.find('{')?..];
                let json = serde_json::Deserializer::from_str(json);
                let json = json.into_iter::<serde_json::Value>().next()?.ok()?;
                let version = match self {
                    Self::Brew { cask: true, .. } => &json["casks"][0]["version"],
                    Self::Brew { .. } => &json["formulae"][0]["versions"]["stable"],
                    Self::Uv { .. } => &json["info"]["version"],
                    _ => &json["version"],
                };
                // Casks add a build number after a comma.
                version.as_str()?.split(',').next()?.to_owned()
            }
        };
        // It becomes part of a command line.
        match Version::try_from(version) {
            Ok(Version::Exact(version)) => Some(version),
            _ => None,
        }
    }

    /// The command that brings `version`.
    pub fn command(&self, version: &str, installed: bool) -> String {
        match self {
            Self::Native => format!("claude install {version}"),
            Self::Brew { name, cask } => {
                let verb = if installed { "upgrade" } else { "install" };
                let kind = if *cask { "--cask" } else { "--formula" };
                format!("brew {verb} {kind} {name}")
            }
            Self::Mise { tool } => format!("mise use --global {tool}@{version}"),
            Self::Npm { package } => format!("npm install --global {package}@{version}"),
            Self::Uv { package } => format!("uv tool install {package}=={version}"),
            Self::VitePlus { package } => format!("vp install --global {package}@{version}"),
        }
    }

    /// Names from paths and other programs' output end up in commands.
    pub fn is_plain(&self) -> bool {
        let name = match self {
            Self::Native => return true,
            Self::Brew { name, .. } => name,
            Self::Mise { tool } => tool,
            Self::Npm { package } | Self::Uv { package } | Self::VitePlus { package } => package,
        };
        let ok = |b: u8| b.is_ascii_alphanumeric() || b"@/._:-".contains(&b);
        !name.starts_with('-') && name.bytes().all(ok)
    }
}
