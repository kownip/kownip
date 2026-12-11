//! Command usenet-check STATs every segment of a release on the Usenet
//! provider of the moss database, or runs the `--bench` playback throughput
//! and seek-latency benchmark, and prints a JSON report. It never prints the
//! provider's host, user name or password.
//!
//! usenet-check (<nzb path> | --file <catalog file id>) --db <moss.db>
//!     [--connections N] [--all]
//! usenet-check --bench (--file <catalog file id> | --marker <path>) --db <moss.db>
//!     [--connections N] [--seeks N] [--bytes N] [--readers N]
//!     [--initial-ahead N] [--max-ahead N]
//!
//! It runs no migration and writes no rows. It reads the secret key from
//! `secret.key` next to the database, as moss keeps it in its data directory. Use a copy of a live database. `--all` counts every missing segment; without it the
//! check stops at the first.

use std::process::ExitCode;

use moss_acquisition::usenet_check::{execute, Command};

#[tokio::main]
async fn main() -> ExitCode {
    let cmd = match Command::parse(std::env::args().skip(1)) {
        Ok(cmd) => cmd,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if !std::path::Path::new(&cmd.db).is_file() {
        eprintln!("no database at {}", cmd.db);
        return ExitCode::FAILURE;
    }
    let db = match moss_platform::db::open_sqlite(&cmd.db).await {
        Ok(db) => db,
        Err(e) => {
            eprintln!("cannot open the database: {e}");
            return ExitCode::FAILURE;
        }
    };
    // The provider's password is sealed with the key file next to the
    // database (`<data dir>/secret.key`).
    let dir = std::path::Path::new(&cmd.db)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    match moss_platform::sealed::read_key(&moss_platform::sealed::key_path(dir)) {
        Ok(Some(key)) => db.set_sealing_key(key),
        Ok(None) => {}
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    }
    match execute(&cmd, &db).await {
        Ok(report) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).expect("a report is JSON")
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
