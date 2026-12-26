//! Stands in for the `hush` program in live tests: `relay relay <socket>`.

use std::{io, path::Path, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [command, socket] = args.as_slice() else {
        eprintln!("usage: relay relay <socket>");
        return ExitCode::FAILURE;
    };
    if command != "relay" {
        eprintln!("unknown command");
        return ExitCode::FAILURE;
    }
    match hush_harness::relay::run(Path::new(socket), io::stdin(), io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("relay: {error}");
            ExitCode::FAILURE
        }
    }
}
