//! Developer tasks. `cargo xtask fixture <dir> [count]` creates a benchmark folder with
//! `count` entries (default 1,000; pass 100000 for the M1 exit criteria, SPEC §5).
//! `cargo xtask bundle [--release] [--dist]` builds `Dusk Commander Dev.app` (`Dusk Commander.app` with `--dist`).
//! `cargo xtask startup [runs]` checks the M1 cold-start budget against a bare AppKit app.
//! `cargo xtask scroll [count]` checks that scrolling drops no frames (RAM disk, default 100,000).
//! `cargo xtask cancel` checks that cancelling a multi-GB copy stops within 200 ms (RAM disk).
//! `cargo xtask ui-snapshots [--update] [--no-build] [name…]` compares pictures of the real
//! app against `ui-snapshots/baselines/` (see `docs/testing.md`).

mod archive;
mod bundle;
mod cancel;
mod ramdisk;
mod scroll;
mod showcase;
mod snapshots;
mod startup;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("fixture") => {
            let Some(dir) = args.get(1).map(PathBuf::from) else {
                eprintln!("usage: cargo xtask fixture <dir> [count]");
                return ExitCode::from(2);
            };
            let count: usize = args.get(2).and_then(|c| c.parse().ok()).unwrap_or(1_000);
            if let Err(e) = fixture(&dir, count) {
                eprintln!("xtask: {e}");
                return ExitCode::FAILURE;
            }
            println!("created {count} entries in {}", dir.display());
            ExitCode::SUCCESS
        }
        Some("startup") => {
            let runs = args.get(1).and_then(|r| r.parse().ok()).unwrap_or(7);
            match startup::run(runs) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("xtask: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("scroll") => {
            let count = args.get(1).and_then(|c| c.parse().ok()).unwrap_or(100_000);
            match scroll::run(count) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("xtask: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("archive") => match archive::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("xtask: {e}");
                ExitCode::FAILURE
            }
        },
        Some("cancel") => match cancel::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("xtask: {e}");
                ExitCode::FAILURE
            }
        },
        Some("readme-shots") => match showcase::run(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("readme-shots: {e}");
                ExitCode::FAILURE
            }
        },
        Some("ui-snapshots") => match snapshots::run(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("xtask: {e}");
                ExitCode::FAILURE
            }
        },
        Some("bundle") => {
            match bundle::run(args.iter().any(|a| a == "--release"), args.iter().any(|a| a == "--dist")) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("xtask: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!(
                "usage: cargo xtask fixture <dir> [count] | bundle [--release] [--dist] | startup [runs] | scroll [count] | cancel | archive | ui-snapshots [--update] [--no-build] [name…] | readme-shots [--no-build] [name…]"
            );
            ExitCode::from(2)
        }
    }
}

pub(crate) fn fixture(dir: &std::path::Path, count: usize) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let dirs = count / 50;
    for i in 0..count {
        let name = format!("entry-{i:06}{}", if i < dirs { "" } else { ".txt" });
        let path = dir.join(name);
        if i < dirs {
            std::fs::create_dir_all(&path)?;
        } else if !path.exists() {
            std::fs::write(&path, (i % 4096).to_le_bytes())?;
        }
    }
    Ok(())
}

/// A throwaway configuration and support folder for benchmark launches, so they neither read
/// the user's settings and session nor write to them (and First Launch doesn't show).
pub(crate) fn bench_profile(cmd: &mut std::process::Command) -> Result<(), String> {
    let root = std::path::Path::new("target/xtask-profile");
    let config = root.join("config");
    let support = root.join("support");
    std::fs::create_dir_all(&config).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&support).map_err(|e| e.to_string())?;
    std::fs::write(config.join("config.toml"), "schema_version = 1\n").map_err(|e| e.to_string())?;
    let abs = |p: &std::path::Path| std::fs::canonicalize(p).map_err(|e| e.to_string());
    cmd.env("DUSKC_CONFIG_DIR", abs(&config)?).env("DUSKC_SUPPORT_DIR", abs(&support)?);
    Ok(())
}
