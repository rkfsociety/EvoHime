//! Standalone entry point for the `evohime-hive-city-map` script.
//!
//! Scans any repository with the same deterministic scanner the hive daemon
//! uses for the city map and prints the resulting island as JSON, so a map
//! for the hive visualization can be produced for any project without a
//! running daemon:
//!
//! ```text
//! evohime-hive-city-map C:\github\EvoHime > city-map.json
//! ```

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use evohime_hive::city_map::{
    satellite_id_for, scan_island, CityIslandRole, MAX_REPO_SCAN_DURATION,
};

const USAGE: &str = "usage: evohime-hive-city-map <repo-root>\n";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(raw_root) = args.first().filter(|arg| !arg.trim().is_empty()) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    if args.len() > 1 {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    }

    let root = PathBuf::from(raw_root);
    if !root.is_dir() {
        eprintln!("error: not a directory: {}", root.display());
        return ExitCode::from(2);
    }
    let canonical = match std::fs::canonicalize(&root) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: cannot resolve {}: {error}", root.display());
            return ExitCode::from(2);
        }
    };
    let display_name = canonical
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "repository".to_owned());

    let island = scan_island(
        &canonical,
        satellite_id_for(&canonical.to_string_lossy()),
        &display_name,
        CityIslandRole::Satellite,
        Some(Instant::now() + MAX_REPO_SCAN_DURATION),
    );
    let island = match island {
        Ok(island) => island,
        Err(reason) => {
            eprintln!("error: repository scan unavailable: {reason:?}");
            return ExitCode::from(1);
        }
    };

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let payload = match serde_json::to_vec_pretty(&island) {
        Ok(payload) => payload,
        Err(error) => {
            eprintln!("error: cannot serialize island: {error}");
            return ExitCode::from(1);
        }
    };
    if out
        .write_all(&payload)
        .and_then(|()| out.write_all(b"\n"))
        .is_err()
    {
        eprintln!("error: cannot write island JSON to stdout");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
