//! Facts about the machine the daemon runs on.

use hush_core::ids::MachineId;
use hush_fleet::ssh::{Host, SshError};
use std::time::Duration;
use uuid::Uuid;

/// The same for every daemon and probe that looks at this machine, whatever name or
/// address it is reached by. Hashed, since the system's own id is meant to stay
/// private. `fallback` stands in on a machine that has none.
pub fn id(fallback: &str) -> MachineId {
    hashed(&system_id().unwrap_or_else(|| fallback.into()))
}

fn hashed(system: &[u8]) -> MachineId {
    const HUSH: Uuid = Uuid::from_u128(0x6c1c_51e6_40a5_4f0e_9d0c_0b5e_3a77_21d4);
    Uuid::new_v5(&HUSH, system).into()
}

/// The id and name of a machine reached over ssh, which hush need not be on. The id is
/// the one a daemon there would give.
pub async fn identify(host: &Host) -> Result<(MachineId, String), SshError> {
    const ASK: &str = r#"
if [ "$(uname -s)" = Darwin ]; then
  echo "uuid $(ioreg -rd1 -c IOPlatformExpertDevice | sed -n 's/.*"IOPlatformUUID" = "\(.*\)"/\1/p')"
else
  echo "id $(cat /etc/machine-id 2>/dev/null || cat /var/lib/dbus/machine-id 2>/dev/null)"
fi
echo "name $(uname -n)"
"#;
    let out = host.run(ASK, b"", Duration::from_secs(30)).await?;
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |key: &str| {
        let mut lines = text.lines().filter_map(|l| l.split_once(' '));
        let value = lines.find(|(k, _)| *k == key).map(|(_, v)| v.trim());
        value.filter(|v| !v.is_empty())
    };
    let uuid = field("uuid").and_then(|v| Uuid::parse_str(v).ok());
    let system = uuid
        .map(|u| u.as_bytes().to_vec())
        .or_else(|| field("id").map(|v| v.as_bytes().to_vec()));
    let name = field("name").unwrap_or_default();
    let name = name.split('.').next().filter(|n| !n.is_empty());
    let destination = host.to_string();
    Ok((
        hashed(&system.unwrap_or_else(|| destination.clone().into())),
        name.map_or(destination, Into::into),
    ))
}

#[cfg(target_os = "macos")]
fn system_id() -> Option<Vec<u8>> {
    let mut id = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    // SAFETY: gethostuuid writes 16 bytes to the first argument.
    let failed = unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) };
    (failed == 0).then(|| id.to_vec())
}

#[cfg(target_os = "linux")]
fn system_id() -> Option<Vec<u8>> {
    let id = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .into_iter()
        .find_map(|p| std::fs::read_to_string(p).ok())?;
    let id = id.trim();
    (!id.is_empty()).then(|| id.as_bytes().to_vec())
}

/// The host name without its domain.
pub fn name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: gethostname writes at most the given length.
    let failed = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len() - 1) };
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(0);
    let full = String::from_utf8_lossy(&buffer[..end]);
    let name = full.split('.').next().unwrap_or_default().trim();
    if failed != 0 || name.is_empty() {
        "this machine".into()
    } else {
        name.into()
    }
}
