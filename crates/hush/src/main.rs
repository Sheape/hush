//! `hush`: the daemon, the helpers harnesses run, and a small command line.

mod client;
mod mcp;
mod service;

use anyhow::Context;
use clap::{Parser, Subcommand};
use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

/// Runs coding agents on this machine and lets your other devices follow along.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the daemon in the foreground.
    Daemon {
        /// Do not listen on the tailnet, only on this machine.
        #[arg(long)]
        local: bool,
        /// Port on the tailnet.
        #[arg(long, default_value_t = hush_protocol::PORT)]
        port: u16,
        /// Also listen on this address of a network you trust. Traffic there is not
        /// encrypted.
        #[arg(long, value_name = "IP:PORT")]
        listen: Vec<SocketAddr>,
    },
    /// Run the daemon in the background from now on, also after a restart.
    Service {
        #[command(subcommand)]
        action: service::Action,
    },
    /// Show a code that connects another device to this daemon.
    Pair,
    /// List paired devices, or remove one.
    Devices {
        #[arg(long, value_name = "ID")]
        revoke: Option<String>,
    },
    /// Show machines, harnesses and running agents.
    Status,
    /// Offer hush's tools to an agent. Started by harnesses.
    #[command(hide = true)]
    Mcp,
    /// Pass a hook's question to hush. Started by harnesses.
    #[command(hide = true)]
    Relay { socket: PathBuf },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Cmd::Relay { socket } => {
            hush_harness::relay::run(&socket, std::io::stdin(), std::io::stdout())?;
            Ok(())
        }
        Cmd::Daemon {
            local,
            port,
            listen,
        } => daemon((!local).then_some(port), listen),
        Cmd::Service { action } => service::run(action),
        Cmd::Pair => block_on(client::pair()),
        Cmd::Devices { revoke } => block_on(client::devices(revoke)),
        Cmd::Status => block_on(client::status()),
        Cmd::Mcp => block_on(mcp::serve()),
    }
}

fn block_on(work: impl Future<Output = anyhow::Result<()>>) -> anyhow::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(work)
}

#[expect(
    clippy::disallowed_methods,
    reason = "Install the login path before starting any threads"
)]
fn daemon(tailnet: Option<u16>, listen: Vec<SocketAddr>) -> anyhow::Result<()> {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_env("HUSH_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let color = std::io::IsTerminal::is_terminal(&std::io::stderr());
    fmt()
        .with_ansi(color)
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    // A service manager starts the daemon with a bare PATH, and harnesses inherit it.
    let path = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(hush_harness::process::login_path());
    // SAFETY: no other thread exists yet; the runtime above had none and is gone.
    unsafe { std::env::set_var("PATH", path) };

    let options = hush_daemon::service::Options {
        data_dir: hush_net::local::data_dir(),
        socket: hush_net::local::socket(),
        exe: std::env::current_exe().context("cannot find the hush program itself")?,
        config_dir: hush_net::local::config_dir(),
        tailnet,
        listen,
    };
    let harnesses = hush_harness::all().into_iter().map(Arc::from).collect();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let ended = runtime.block_on(hush_daemon::service::run(options, harnesses, stopped()));
    // Looking into a folder on a network drive that is gone can take forever.
    runtime.shutdown_timeout(Duration::from_secs(3));
    Ok(ended?)
}

/// Completes on the signals that ask a daemon to stop.
async fn stopped() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("signals can be handled");
    let mut int = signal(SignalKind::interrupt()).expect("signals can be handled");
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    tracing::info!("stopping");
}
