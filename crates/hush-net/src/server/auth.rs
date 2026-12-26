//! Paired devices and pairing codes.
//!
//! A tailnet identity is not accepted as proof of anything: the user's machines may
//! be signed in to different tailnet accounts, and a tailnet may hold other people's.

use crate::{Reach, lock};
use hush_core::time::Timestamp;
use hush_protocol::{Device, ErrorCode, Failure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

/// Crockford's base 32, which has no I, L, O or U. Eight of them are 40 bits.
const CODE_SYMBOLS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 8;
/// Codes that can be waiting at once. A new one replaces the oldest.
const MAX_CODES: usize = 8;

/// Wrong codes one address may send at once, and how long one takes to be forgiven.
const PEER_TRIES: Allowance = Allowance {
    burst: 5.0,
    refill: Duration::from_secs(12),
};
/// The same for all addresses together. In a code's ten minutes this allows some 330
/// guesses at a trillion possibilities.
const ALL_TRIES: Allowance = Allowance {
    burst: 30.0,
    refill: Duration::from_secs(2),
};

type Hash = [u8; 32];

fn hash(secret: &str) -> Hash {
    Sha256::digest(secret.as_bytes()).into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex<const N: usize>() -> io::Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(hex(&bytes))
}

pub struct Auth {
    path: PathBuf,
    code_life: Duration,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    file: File,
    codes: Vec<(Hash, Instant)>,
    tries: Tries,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    devices: Vec<Stored>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    id: String,
    name: String,
    /// SHA-256 of the token, in hex.
    token_hash: String,
    paired_at: Timestamp,
    last_seen: Option<Timestamp>,
}

impl Auth {
    pub fn open(path: &Path, code_life: Duration) -> io::Result<Self> {
        let file = match fs::read(path) {
            Ok(json) => serde_json::from_slice(&json)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => File::default(),
            Err(e) => return Err(e),
        };
        Ok(Self {
            path: path.into(),
            code_life,
            state: Mutex::new(State {
                file,
                ..State::default()
            }),
        })
    }

    pub fn devices(&self, connected: &[String]) -> Vec<Device> {
        let state = lock(&self.state);
        let device = |d: &Stored| Device {
            id: d.id.clone(),
            name: d.name.clone(),
            paired_at: d.paired_at,
            last_seen: d.last_seen,
            connected: connected.contains(&d.id),
        };
        state.file.devices.iter().map(device).collect()
    }

    pub fn is_paired(&self, device: &str) -> bool {
        let state = lock(&self.state);
        state.file.devices.iter().any(|d| d.id == device)
    }

    /// The id of the device `token` belongs to.
    pub fn device(&self, token: &str) -> Result<String, Failure> {
        let presented = hex(&hash(token));
        let mut state = lock(&self.state);
        let mut found = None;
        for device in &mut state.file.devices {
            if bool::from(device.token_hash.as_bytes().ct_eq(presented.as_bytes())) {
                found = Some(device);
            }
        }
        let device = found.ok_or_else(|| {
            Failure::new(
                ErrorCode::Unauthorized,
                "This device is not paired with the daemon any more. Pair it again.",
            )
        })?;
        device.last_seen = Some(Timestamp::now());
        let id = device.id.clone();
        // Only a date for display: not worth refusing over.
        if let Err(error) = self.save(&state.file) {
            tracing::warn!(%error, "cannot update the device list");
        }
        Ok(id)
    }

    /// A new code, shown as `ABCD-2345`.
    pub fn new_code(&self) -> io::Result<String> {
        let mut bytes = [0; CODE_LEN];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let code = bytes.map(|b| CODE_SYMBOLS[usize::from(b) % CODE_SYMBOLS.len()] as char);
        let code = String::from_iter(code);

        let mut state = lock(&self.state);
        let now = Instant::now();
        state.codes.retain(|(_, expires)| *expires > now);
        if state.codes.len() == MAX_CODES {
            state.codes.remove(0);
        }
        state.codes.push((hash(&code), now + self.code_life));
        Ok(format!("{}-{}", &code[..4], &code[4..]))
    }

    /// Exchange a code for a new device's id and token. `peer` is `None` on the Unix
    /// socket.
    pub fn pair(
        &self,
        code: &str,
        name: &str,
        peer: Option<IpAddr>,
    ) -> Result<(String, String), Failure> {
        let presented = hash(&normalise(code));
        let mut state = lock(&self.state);
        let now = Instant::now();
        // Checked before the code, so a guess beyond the limit learns nothing.
        state.tries.check(peer, now)?;

        state.codes.retain(|(_, expires)| *expires > now);
        let mut found = None;
        for (i, (code, _)) in state.codes.iter().enumerate() {
            if bool::from(code.ct_eq(&presented)) {
                found = Some(i);
            }
        }
        let Some(found) = found else {
            state.tries.failed(peer, now);
            tracing::warn!(?peer, "wrong pairing code");
            return Err(Failure::new(
                ErrorCode::Unauthorized,
                "That pairing code is wrong, expired or already used. Get a new one with `hush pair`.",
            ));
        };
        state.codes.remove(found);

        let failed = |e: io::Error| {
            Failure::new(
                ErrorCode::Failed,
                format!("Cannot remember this device: {e}"),
            )
        };
        let token = random_hex::<32>().map_err(failed)?;
        let id = random_hex::<8>().map_err(failed)?;
        state.file.devices.push(Stored {
            id: id.clone(),
            name: tidy(name),
            token_hash: hex(&hash(&token)),
            paired_at: Timestamp::now(),
            last_seen: Some(Timestamp::now()),
        });
        if let Err(e) = self.save(&state.file) {
            state.file.devices.pop();
            return Err(failed(e));
        }
        Ok((id, token))
    }

    /// Also ends all pairing codes.
    pub fn revoke(&self, device: &str) -> Result<(), Failure> {
        let mut state = lock(&self.state);
        let before = state.file.devices.len();
        state.file.devices.retain(|d| d.id != device);
        if state.file.devices.len() == before {
            return Err(Failure::new(
                ErrorCode::NotFound,
                "That device is not paired.",
            ));
        }
        // It may have asked for one to come back with.
        state.codes.clear();
        self.save(&state.file).map_err(|e| {
            Failure::new(
                ErrorCode::Failed,
                format!("The device is revoked only until the daemon restarts: {e}"),
            )
        })
    }

    /// Replaces the file in one step, so a crash leaves the old or the new one.
    fn save(&self, file: &File) -> io::Result<()> {
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".new");
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(&serde_json::to_vec_pretty(file)?)?;
        // Without this, a power cut could leave the new name on an empty file.
        out.sync_data()?;
        fs::rename(temporary, &self.path)
    }
}

/// People type codes in lower case, with or without the dash, and read 0 as O.
fn normalise(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect()
}

/// The name a device gave itself, made safe to list in a terminal.
fn tidy(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
    match name.trim() {
        "" => "Unnamed device".into(),
        name => name.into(),
    }
}

struct Allowance {
    burst: f64,
    refill: Duration,
}

impl Allowance {
    /// How much of `spent` is left at `now`.
    fn left(&self, (spent, at): (f64, Instant), now: Instant) -> f64 {
        let forgiven = now.duration_since(at).as_secs_f64() / self.refill.as_secs_f64();
        (spent - forgiven).max(0.0)
    }
}

/// Recent wrong codes, as a level that rises by one each and drains over time.
#[derive(Default)]
struct Tries {
    peers: HashMap<Option<IpAddr>, (f64, Instant)>,
    all: Option<(f64, Instant)>,
}

impl Tries {
    fn check(&self, peer: Option<IpAddr>, now: Instant) -> Result<(), Failure> {
        let over = |rule: &Allowance, spent: Option<&(f64, Instant)>| {
            spent.is_some_and(|s| rule.left(*s, now) > rule.burst - 1.0)
        };
        if over(&PEER_TRIES, self.peers.get(&peer.map(network)))
            || over(&ALL_TRIES, self.all.as_ref())
        {
            return Err(Failure::new(
                ErrorCode::Unauthorized,
                "Too many wrong pairing codes. Wait a minute and try again.",
            ));
        }
        Ok(())
    }

    fn failed(&mut self, peer: Option<IpAddr>, now: Instant) {
        self.peers
            .retain(|_, spent| PEER_TRIES.left(*spent, now) > 0.0);
        let add = |rule: &Allowance, spent: Option<(f64, Instant)>| {
            (spent.map_or(0.0, |s| rule.left(s, now)) + 1.0, now)
        };
        let key = peer.map(network);
        let spent = add(&PEER_TRIES, self.peers.get(&key).copied());
        self.peers.insert(key, spent);
        self.all = Some(add(&ALL_TRIES, self.all));
    }
}

/// Anyone with an IPv6 address has a whole /64 of them, so those count as one. On a
/// tailnet each machine has one address, and they share a /64.
pub fn network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) if Reach::of(ip) != Reach::Tailnet => {
            IpAddr::V6((u128::from(v6) >> 64 << 64).into())
        }
        ip => ip,
    }
}
