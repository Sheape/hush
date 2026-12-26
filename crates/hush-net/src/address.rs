//! Where a daemon is, and who else could be listening on the way there.

use hush_protocol::PORT;
use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::PathBuf,
    str::FromStr,
};

/// Who can reach an address, and so who could read plain `ws` traffic to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Loopback,
    /// Tailscale's ranges, `100.64.0.0/10` and `fd7a:115c:a1e0::/48`.
    Tailnet,
    /// A home or office network.
    Private,
    Public,
    /// `0.0.0.0` or `::`, meaning every network the machine is on.
    Everywhere,
}

impl Reach {
    pub fn of(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            ip if ip.is_loopback() => Self::Loopback,
            ip if ip.is_unspecified() => Self::Everywhere,
            IpAddr::V4(ip) if u32::from(ip) >> 22 == TAILNET_V4 => Self::Tailnet,
            IpAddr::V6(ip) if ip.segments()[..3] == TAILNET_V6 => Self::Tailnet,
            IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() => Self::Private,
            IpAddr::V6(ip) if ip.is_unique_local() || ip.is_unicast_link_local() => Self::Private,
            _ => Self::Public,
        }
    }

    /// Whether only this machine, or an encrypted tunnel, carries the traffic.
    pub fn is_protected(self) -> bool {
        matches!(self, Self::Loopback | Self::Tailnet)
    }
}

const TAILNET_V4: u32 = u32::from_be_bytes(Ipv4Addr::new(100, 64, 0, 0).octets()) >> 22;
const TAILNET_V6: [u16; 3] = [0xfd7a, 0x115c, 0xa1e0];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct BadAddress(String);

/// Where to find a daemon. Parses from an absolute socket path, `ws://host[:port]`
/// or `host[:port]`; the port defaults to [`PORT`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp { host: String, port: u16 },
}

impl FromStr for Endpoint {
    type Err = BadAddress;

    fn from_str(s: &str) -> Result<Self, BadAddress> {
        let s = s.trim();
        if s.starts_with('/') {
            return Ok(Self::Unix(s.into()));
        }
        if s.starts_with("wss://") {
            return Err(BadAddress(
                "hush daemons speak ws://, not wss://: Tailscale already encrypts the traffic"
                    .into(),
            ));
        }
        let rest = s.strip_prefix("ws://").unwrap_or(s);
        let (host, port) = host_and_port(rest.strip_suffix('/').unwrap_or(rest))?;
        Ok(Self::Tcp { host, port })
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unix(path) => path.display().fmt(f),
            Self::Tcp { host, port } => write!(f, "ws://{}:{port}", Bracketed(host)),
        }
    }
}

/// What `hush pair` prints and the phone scans: `hush://<host>:<port>?code=<code>`.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingUrl {
    pub host: String,
    pub port: u16,
    pub code: String,
}

impl PairingUrl {
    pub fn endpoint(&self) -> Endpoint {
        Endpoint::Tcp {
            host: self.host.clone(),
            port: self.port,
        }
    }
}

impl FromStr for PairingUrl {
    type Err = BadAddress;

    fn from_str(s: &str) -> Result<Self, BadAddress> {
        let not_ours = || BadAddress("this is not a hush pairing link".into());
        let s = s.trim();
        let (scheme, rest) = s.split_at_checked(7).ok_or_else(not_ours)?;
        if !scheme.eq_ignore_ascii_case("hush://") {
            return Err(not_ours());
        }
        let (address, query) = rest
            .split_once('?')
            .ok_or_else(|| BadAddress("the pairing link has no code".into()))?;
        // Some scanners and browsers put a slash before the query.
        let (host, port) = host_and_port(address.strip_suffix('/').unwrap_or(address))?;
        let query = query.split('#').next().unwrap_or_default();
        let code = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("code="))
            .filter(|c| !c.is_empty())
            .ok_or_else(|| BadAddress("the pairing link has no code".into()))?;
        if !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(BadAddress("the pairing link's code is damaged".into()));
        }
        Ok(Self {
            host,
            port,
            code: code.into(),
        })
    }
}

impl fmt::Display for PairingUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { host, port, code } = self;
        write!(f, "hush://{}:{port}?code={code}", Bracketed(host))
    }
}

/// Without the code, so that logging one is harmless.
impl fmt::Debug for PairingUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PairingUrl({}:{})", Bracketed(&self.host), self.port)
    }
}

/// An IPv6 address needs brackets in front of a port.
struct Bracketed<'a>(&'a str);

impl fmt::Display for Bracketed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.contains(':') {
            write!(f, "[{}]", self.0)
        } else {
            f.write_str(self.0)
        }
    }
}

fn host_and_port(s: &str) -> Result<(String, u16), BadAddress> {
    let bad = || {
        BadAddress(format!(
            "`{s}` is not an address like nuc or 100.101.102.103:7717"
        ))
    };
    if let Ok(ip) = s.parse::<Ipv6Addr>() {
        return Ok((ip.to_string(), PORT));
    }
    let (host, port) = match s.strip_prefix('[') {
        Some(rest) => {
            let (ip, port) = rest.split_once(']').ok_or_else(bad)?;
            ip.parse::<Ipv6Addr>().map_err(|_| bad())?;
            match port {
                "" => (ip, None),
                _ => (ip, Some(port.strip_prefix(':').ok_or_else(bad)?)),
            }
        }
        None => {
            let (host, port) = match s.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (s, None),
            };
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_');
            if host.is_empty() || !host.chars().all(plain) {
                return Err(bad());
            }
            (host, port)
        }
    };
    let port = match port {
        Some(port) => port.parse().ok().filter(|p| *p != 0).ok_or_else(bad)?,
        None => PORT,
    };
    Ok((host.into(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach_of_addresses() {
        for (ip, reach) in [
            ("127.0.0.1", Reach::Loopback),
            ("::1", Reach::Loopback),
            ("::ffff:127.0.0.1", Reach::Loopback),
            ("100.64.0.0", Reach::Tailnet),
            ("100.127.255.255", Reach::Tailnet),
            ("fd7a:115c:a1e0::53", Reach::Tailnet),
            ("192.168.1.4", Reach::Private),
            ("fd00::1", Reach::Private),
            ("100.63.255.255", Reach::Public),
            ("100.128.0.0", Reach::Public),
            ("8.8.8.8", Reach::Public),
            ("::ffff:8.8.8.8", Reach::Public),
            ("2606:4700::1", Reach::Public),
            ("0.0.0.0", Reach::Everywhere),
            ("::", Reach::Everywhere),
        ] {
            assert_eq!(Reach::of(ip.parse().unwrap()), reach, "{ip}");
        }
    }

    #[test]
    fn endpoints_parse_and_print() {
        for (text, printed) in [
            ("/run/hush/hush.sock", "/run/hush/hush.sock"),
            ("nuc", "ws://nuc:7717"),
            ("ws://nuc.tail1.ts.net/", "ws://nuc.tail1.ts.net:7717"),
            ("ws://100.1.2.3:99", "ws://100.1.2.3:99"),
            ("[fd7a::1]:99", "ws://[fd7a::1]:99"),
            ("fd7a::1", "ws://[fd7a::1]:7717"),
        ] {
            let endpoint: Endpoint = text.parse().unwrap();
            assert_eq!(endpoint.to_string(), printed);
            assert_eq!(printed.parse::<Endpoint>().unwrap(), endpoint);
        }
        for bad in [
            "",
            "wss://nuc",
            "nuc:0",
            "nuc:x",
            "a b",
            "nuc/path",
            "[nuc]",
            "http://nuc",
        ] {
            assert!(bad.parse::<Endpoint>().is_err(), "{bad}");
        }
    }

    #[test]
    fn pairing_urls_parse_and_print() {
        let url: PairingUrl = "hush://100.64.1.2:7717?code=ABCD-2345".parse().unwrap();
        assert_eq!((url.host.as_str(), url.port), ("100.64.1.2", 7717));
        assert_eq!(url.code, "ABCD-2345");
        assert_eq!(url.to_string(), "hush://100.64.1.2:7717?code=ABCD-2345");
        assert!(!format!("{url:?}").contains("ABCD"));

        let odd: PairingUrl = " HUSH://[fd7a::1]/?x=1&code=q7#top ".parse().unwrap();
        assert_eq!(
            (odd.host.as_str(), odd.port, odd.code.as_str()),
            ("fd7a::1", PORT, "q7")
        );
        assert_eq!(odd.to_string().parse::<PairingUrl>().unwrap(), odd);

        for bad in [
            "",
            "https://nuc:1?code=x",
            "hush://nuc:1",
            "hush://nuc:1?code=",
            "hush://nuc:1?code=a%20b",
            "hush://?code=x",
            "hush://nuc:99999?code=x",
            "hüsh://é",
        ] {
            assert!(bad.parse::<PairingUrl>().is_err(), "{bad}");
        }
    }
}
