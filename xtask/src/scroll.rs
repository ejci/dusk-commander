//! `cargo xtask scroll [count]` checks the M1 scrolling criterion (SPEC §5): Dusk Commander scrolls a
//! folder of `count` entries (default 100,000) by itself for 1,200 frames and must drop none.
//! The folder lives on a RAM disk that is detached afterwards, so nothing touches the SSD.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);
/// 1 GiB in 512-byte sectors.
const RAM_DISK_SECTORS: u64 = 2 * 1024 * 1024;

use crate::ramdisk::RamDisk;

pub fn run(count: usize) -> Result<(), String> {
    crate::bundle::run(true, false)?;
    let disk = RamDisk::attach(RAM_DISK_SECTORS)?;
    let dir = disk.mount.join("bench");
    crate::fixture(&dir, count).map_err(|e| format!("fixture: {e}"))?;
    println!("created {count} entries on a RAM disk");

    let mut cmd = Command::new("target/release/Dusk Commander Dev.app/Contents/MacOS/duskc");
    crate::bench_profile(&mut cmd)?;
    let mut child = cmd
        .arg(&dir)
        .arg(&dir)
        .env("DUSKC_SCROLL_BENCH", "1")
        .env("DUSKC_LOG", "duskc::perf=info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stderr = child.stderr.take().expect("piped stderr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if line.contains("scroll bench") {
                let _ = tx.send(line);
                return;
            }
        }
    });
    let line = rx.recv_timeout(TIMEOUT);
    if let Ok(line) = &line {
        eprintln!("{}", strip_ansi(line));
    }
    let _ = child.kill();
    let _ = child.wait();
    drop(disk);
    let line = strip_ansi(&line.map_err(|_| "no scroll bench result within 120 s".to_string())?);

    let field = |name: &str| -> Option<f64> {
        let rest = &line[line.find(&format!(" {name}="))? + name.len() + 2..];
        rest.split_whitespace().next()?.parse().ok()
    };
    let (hz, median, p99, max, dropped) =
        (field("hz"), field("median_ms"), field("p99_ms"), field("max_ms"), field("dropped"));
    let (Some(hz), Some(median), Some(p99), Some(max), Some(dropped)) = (hz, median, p99, max, dropped) else {
        return Err(format!("could not read the result: {line}"));
    };
    println!(
        "scrolling {count} entries at {hz:.0} Hz: frame median {median:.2} ms, p99 {p99:.2} ms, max {max:.2} ms, dropped {dropped:.0}"
    );
    if dropped == 0.0 { Ok(()) } else { Err(format!("{dropped:.0} frames took longer than 1.5 refresh periods")) }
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
