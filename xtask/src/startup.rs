//! `cargo xtask startup [runs]` checks the M1 cold-start criterion (SPEC §5): Dusk Commander's first frame
//! must come within 10% of a bare native AppKit app that opens one window, both launched the
//! same way (directly, release build) and timed from the kernel's process start.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const BUDGET: f64 = 1.10;
const TIMEOUT: Duration = Duration::from_secs(10);

pub fn run(runs: usize) -> Result<(), String> {
    crate::bundle::run(true, false)?;
    let floor = Path::new("target/release/startup-floor");
    let status = Command::new("xcrun")
        .args(["swiftc", "-O", "xtask/startup/floor.swift", "-o"])
        .arg(floor)
        .status()
        .map_err(|e| format!("swiftc: {e}"))?;
    if !status.success() {
        return Err("swiftc failed".into());
    }
    let duskc = Path::new("target/release/Dusk Commander Dev.app/Contents/MacOS/duskc");
    let root = std::env::current_dir().map_err(|e| e.to_string())?;

    // Interleaved, so drift in system load affects both equally. The first launch of each warms
    // the disk cache and is discarded.
    let mut dusk_ms = Vec::new();
    let mut floor_ms = Vec::new();
    for i in 0..=runs {
        let mut cmd = Command::new(duskc);
        cmd.arg(&root).arg(&root).env("DUSKC_LOG", "duskc::perf=info");
        crate::bench_profile(&mut cmd)?;
        let k = first_frame(&mut cmd)?;
        let f = first_frame(&mut Command::new(floor))?;
        if i > 0 {
            dusk_ms.push(k);
            floor_ms.push(f);
        }
    }
    let (k, f) = (median(&mut dusk_ms), median(&mut floor_ms));
    let limit = f * BUDGET;
    println!("first frame, median of {runs}: duskc {k:.0} ms, bare AppKit app {f:.0} ms, budget {limit:.0} ms");
    println!("  duskc  {}", list(&dusk_ms));
    println!("  floor {}", list(&floor_ms));
    if k <= limit { Ok(()) } else { Err(format!("duskc is {:.0}% slower than the bare app", (k / f - 1.0) * 100.0)) }
}

/// Launches `cmd`, waits for its `first frame ms=…` mark on stderr, then kills it.
fn first_frame(cmd: &mut Command) -> Result<f64, String> {
    let mut child = cmd.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let stderr = child.stderr.take().expect("piped stderr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(ms) = parse_first_frame(&line) {
                let _ = tx.send(ms);
                return;
            }
        }
    });
    let result = rx.recv_timeout(TIMEOUT).map_err(|_| "no first-frame mark within 10 s".to_string());
    let _ = child.kill();
    let _ = child.wait();
    std::thread::sleep(Duration::from_millis(300));
    result
}

fn parse_first_frame(line: &str) -> Option<f64> {
    let clean = strip_ansi(line);
    if !clean.contains("first frame") {
        return None;
    }
    let rest = &clean[clean.find("ms=")? + 3..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn list(v: &[f64]) -> String {
    v.iter().map(|x| format!("{x:.0}")).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_mark_formats() {
        assert_eq!(parse_first_frame("first frame ms=152.25"), Some(152.25));
        let duskc = "\u{1b}[2m2026-12-07T20:10:32Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m duskc::perf: first frame \u{1b}[3mms\u{1b}[0m\u{1b}[2m=\u{1b}[0m148.09";
        assert_eq!(parse_first_frame(duskc), Some(148.09));
        assert_eq!(parse_first_frame("app launched ms=90"), None);
    }
}
