//! Finding machines to add, and naming who connects, by asking the Tailscale CLI.
//! It is the one interface that is the same on Linux and on both kinds of Mac install.

use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::process::Command;

const PLACES: [&str; 4] = [
    "/usr/bin/tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

#[derive(Debug, Clone)]
pub struct Tailscale {
    cli: PathBuf,
}

/// Another machine of the tailnet, or one shared into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Tailscale's stable id. The only thing here that names a machine for good.
    pub id: String,
    pub name: String,
    pub address: IpAddr,
    /// Full name to connect to. `None` when the tailnet has no MagicDNS.
    pub dns_name: Option<String>,
    /// As Tailscale spells it: `linux`, `macOS`, `windows`.
    pub os: String,
    pub online: bool,
    /// Its tags, or the login of its user.
    pub owner: Option<String>,
}

/// The machine behind an address. Not which user or program there: anyone on it can
/// connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// Allow and refuse by this.
    pub id: String,
    /// For display only. All tagged machines have the same.
    pub login: String,
    pub tags: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum TailnetError {
    #[error("Tailscale is not connected on this machine (its state is {0})")]
    NotConnected(String),
    #[error("cannot run {0}: {1}")]
    Run(PathBuf, std::io::Error),
    #[error("Tailscale did not answer within 10 seconds")]
    Silent,
    #[error("Tailscale failed: {0}")]
    Failed(String),
    #[error("cannot read Tailscale's answer: {0}")]
    Unreadable(#[from] serde_json::Error),
}

impl Tailscale {
    /// `None` when it is not installed.
    pub fn find() -> Option<Self> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .map(|directory| directory.join("tailscale"))
            .chain(PLACES.map(PathBuf::from))
            .find(|cli| cli.is_file())
            .map(|cli| Self::at(&cli))
    }

    pub fn at(cli: &Path) -> Self {
        Self { cli: cli.into() }
    }

    /// Machines that could be added, the reachable ones first. Leaves out phones,
    /// machines whose key expired, and those of people this one is shared with.
    pub async fn peers(&self) -> Result<Vec<Peer>, TailnetError> {
        let output = self.run(&["status", "--json"]).await?;
        if !output.status.success() {
            return Err(failed(&output));
        }
        let status: Status = serde_json::from_slice(&output.stdout)?;
        if status.backend_state != "Running" {
            return Err(TailnetError::NotConnected(status.backend_state));
        }
        let magic_dns = status.current_tailnet.is_some_and(|t| t.magic_dns_enabled);
        let users = status.user.unwrap_or_default();
        let mut peers: Vec<Peer> = status
            .peer
            .unwrap_or_default()
            .into_values()
            .filter(|node| !node.sharee_node && !node.expired)
            .filter(|node| !matches!(node.os.as_str(), "android" | "iOS" | "tvOS"))
            .filter_map(|node| node.into_peer(magic_dns, &users))
            .collect();
        peers.sort_by(|a, b| (!a.online, &a.name, &a.id).cmp(&(!b.online, &b.name, &b.id)));
        Ok(peers)
    }

    /// `None` when the address is not from the tailnet.
    pub async fn whois(&self, address: SocketAddr) -> Result<Option<Identity>, TailnetError> {
        // A socket that takes both kinds shows IPv4 peers as ::ffff:100.64.0.1.
        let address = SocketAddr::new(address.ip().to_canonical(), address.port());
        let output = self.run(&["whois", "--json", &address.to_string()]).await?;
        if output.status.success() {
            let Whois { node, user_profile } = serde_json::from_slice(&output.stdout)?;
            return Ok(Some(Identity {
                id: node.stable_id,
                login: user_profile.login_name,
                tags: node.tags.unwrap_or_default(),
            }));
        }
        if String::from_utf8_lossy(&output.stderr).contains("peer not found") {
            return Ok(None);
        }
        Err(failed(&output))
    }

    async fn run(&self, args: &[&str]) -> Result<Output, TailnetError> {
        let output = Command::new(&self.cli)
            .args(args)
            // The Mac app and its CLI are one program: never open the app.
            .env("TAILSCALE_BE_CLI", "1")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(Duration::from_secs(10), output).await {
            Ok(output) => output.map_err(|e| TailnetError::Run(self.cli.clone(), e)),
            Err(_) => Err(TailnetError::Silent),
        }
    }
}

fn failed(output: &Output) -> TailnetError {
    let said = String::from_utf8_lossy(&output.stderr);
    TailnetError::Failed(match said.trim() {
        "" => output.status.to_string(),
        said => said.into(),
    })
}

// Tailscale leaves most fields out, or null, when there is nothing to say.

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    current_tailnet: Option<Tailnet>,
    peer: Option<HashMap<String, Node>>,
    user: Option<BTreeMap<String, User>>,
}

#[derive(Deserialize)]
struct Tailnet {
    #[serde(rename = "MagicDNSEnabled", default)]
    magic_dns_enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[derive(Default)]
struct Node {
    #[serde(rename = "ID")]
    id: String,
    host_name: String,
    #[serde(rename = "DNSName")]
    dns_name: String,
    #[serde(rename = "OS")]
    os: String,
    #[serde(rename = "UserID")]
    user_id: i64,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<IpAddr>>,
    tags: Option<Vec<String>>,
    online: bool,
    expired: bool,
    sharee_node: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct User {
    login_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Whois {
    node: WhoisNode,
    user_profile: User,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WhoisNode {
    #[serde(rename = "StableID")]
    stable_id: String,
    tags: Option<Vec<String>>,
}

impl Node {
    /// `None` without an address, as there is nothing to connect to.
    fn into_peer(self, magic_dns: bool, users: &BTreeMap<String, User>) -> Option<Peer> {
        let ips = self.ips.unwrap_or_default();
        let address = *ips.iter().find(|ip| ip.is_ipv4()).or(ips.first())?;
        let dns_name = self.dns_name.trim_end_matches('.');
        // The host name is free text and may repeat. The DNS label is unique.
        let label = dns_name.split('.').next().filter(|label| !label.is_empty());
        let user = users.get(&self.user_id.to_string());
        Some(Peer {
            id: self.id,
            name: label.unwrap_or(&self.host_name).to_string(),
            address,
            dns_name: (magic_dns && !dns_name.is_empty()).then(|| dns_name.to_string()),
            os: self.os,
            online: self.online,
            owner: match self.tags {
                Some(tags) if !tags.is_empty() => Some(tags.join(", ")),
                _ => user.map(|user| user.login_name.clone()),
            },
        })
    }
}
