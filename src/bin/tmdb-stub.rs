//! Command tmdb-stub serves a stand-in for the TMDB API from a small built-in
//! catalogue, so a local moss can match titles and run online search without
//! the real API. Point moss at it with `KOWNIP_METADATA_TMDB_BASE_URL=<printed URL>/3` (as
//! with the real API, the base URL ends in `/3`) and any non-empty
//! `KOWNIP_METADATA_TMDB_API_KEY`.

use std::net::SocketAddr;
use std::process::ExitCode;

const DEFAULT_ADDR: &str = "127.0.0.1:18090";

/// Reads `-addr X`, `--addr X`, `-addr=X` or `--addr=X` (the Go flag syntax).
fn parse_addr(args: impl Iterator<Item = String>) -> Result<SocketAddr, String> {
    let mut addr = DEFAULT_ADDR.to_string();
    let mut args = args;
    while let Some(arg) = args.next() {
        let name = arg.trim_start_matches('-');
        if !arg.starts_with('-') {
            return Err(format!("unexpected argument {arg:?}"));
        }
        match name.split_once('=') {
            Some(("addr", value)) => addr = value.to_string(),
            None if name == "addr" => {
                addr = args.next().ok_or("flag needs an argument: -addr")?;
            }
            _ => {
                return Err(format!(
                    "unknown flag {arg:?}; usage: tmdb-stub [-addr host:port]"
                ))
            }
        }
    }
    addr.parse()
        .map_err(|e| format!("invalid -addr {addr:?}: {e}"))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let addr = match parse_addr(std::env::args().skip(1)) {
        Ok(addr) => addr,
        Err(message) => {
            eprintln!("tmdb-stub: {message}");
            return ExitCode::from(2);
        }
    };
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("tmdb-stub: listen on {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("tmdb-stub: serving on http://{addr}");
    println!("tmdb-stub: KOWNIP_METADATA_TMDB_BASE_URL=http://{addr}/3");
    match moss::mock::tmdb::serve(listener, Vec::new()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tmdb-stub: {e}");
            ExitCode::FAILURE
        }
    }
}
