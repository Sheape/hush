//! Commands that ask the running daemon.

use anyhow::{Context, bail};
use hush_core::{harness::AuthState, state::State};
use hush_net::{
    Endpoint,
    client::{Connection, Credential, Options, Status},
};
use hush_protocol::{Request, Response, harness_login_hint};
use std::time::Duration;

async fn connect() -> anyhow::Result<Connection> {
    let socket = hush_net::local::socket();
    let options = Options::new(
        Endpoint::Unix(socket),
        Credential::Local,
        "hush command line",
    );
    let connection = Connection::open(options);
    let mut status = connection.watch_status();
    let settled = status.wait_for(|s| !matches!(s, Status::Connecting));
    let settled = tokio::time::timeout(Duration::from_secs(10), settled).await;
    match settled.context("the daemon does not answer")??.clone() {
        Status::Online { .. } => {}
        _ => bail!("no hush daemon is running here; start it with `hush service install`"),
    }
    Ok(connection)
}

pub async fn pair() -> anyhow::Result<()> {
    let Response::PairingCode {
        code,
        url,
        expires_in_secs,
    } = connect().await?.call(Request::CreatePairingCode).await?
    else {
        bail!("the daemon gave an unexpected answer");
    };
    let qr = qrcode::QrCode::new(&url).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!(
        "{}",
        qr.render::<qrcode::render::unicode::Dense1x2>().build()
    );
    println!("Code  {code}\nLink  {url}\n");
    println!("Scan it in the hush app, or enter it there under Settings, Add machine.");
    println!("It works once, within {} minutes.", expires_in_secs / 60);
    Ok(())
}

pub async fn devices(revoke: Option<String>) -> anyhow::Result<()> {
    let connection = connect().await?;
    if let Some(device) = revoke {
        connection.call(Request::RevokeDevice { device }).await?;
        println!("Removed.");
        return Ok(());
    }
    let Response::Devices { devices } = connection.call(Request::ListDevices).await? else {
        bail!("the daemon gave an unexpected answer");
    };
    if devices.is_empty() {
        println!("No device is paired. Run `hush pair` to add one.");
    }
    for d in devices {
        println!(
            "{}  {}{}",
            d.id,
            d.name,
            if d.connected { "  (connected)" } else { "" }
        );
    }
    Ok(())
}

pub async fn status() -> anyhow::Result<()> {
    let connection = connect().await?;
    print!("{}", describe(&connection.view().state));
    Ok(())
}

fn describe(state: &State) -> String {
    let mut out = String::new();
    for machine in state.machines.values() {
        out += &format!("{}\n", machine.name);
        if let Some(info) = &machine.info {
            let gib = info.memory_bytes as f64 / f64::from(1 << 30);
            out += &format!(
                "  {} cores, {gib:.0} GiB, {}\n",
                info.cores.len(),
                info.cpu_model
            );
        }
        for h in machine.harnesses.iter().filter(|h| h.path.is_some()) {
            let state = match (&h.problem, &h.auth) {
                (Some(problem), _) => problem.clone(),
                (None, AuthState::SignedOut) => {
                    format!("signed out, run `{}`", harness_login_hint(h.kind))
                }
                (None, _) => "ready".into(),
            };
            let version = h.version.as_deref().unwrap_or("?");
            out += &format!("  {:<12} {version:<12} {state}\n", h.kind.label());
        }
    }
    let active: Vec<_> = state
        .agents
        .values()
        .filter(|a| a.status.is_active())
        .collect();
    out += &format!(
        "\n{} threads, {} agents running\n",
        state.threads.len(),
        active.len()
    );
    for a in active {
        let title = state.threads.get(&a.thread).map_or("", |t| &t.title);
        let doing = a.activity.as_deref().unwrap_or_default();
        out += &format!(
            "  {:<10} {:<12} {title}  {doing}\n",
            a.persona.name,
            a.spec.harness.label()
        );
    }
    // Titles come from agents, and a terminal obeys what is hidden in them.
    out.retain(|c| c == '\n' || !c.is_control());
    out
}
