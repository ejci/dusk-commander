//! Help → Report a Bug (SPEC §2.10): gathers what helps with a bug report and builds a
//! prefilled "new issue" page on GitHub. Nothing is sent by Dusk Commander: the page opens in
//! the browser, where the user reads it, edits it and submits it themselves.
//!
//! What can be included, each shown in the dialog before anything opens:
//! - the Mac and app versions,
//! - recent warnings and errors from the log (off by default),
//! - a summary of the newest local crash report, if there is one from the last two weeks.
//!
//! The home folder is written as `~` everywhere. The log never holds secrets (SPEC §2.8).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Where new issues are filed.
pub const NEW_ISSUE_URL: &str = "https://github.com/ejci/dusk-commander/issues/new";
/// Browsers and GitHub cope with links up to about 8,000 characters; the body is cut to fit.
const MAX_URL: usize = 7_500;
/// Log lines offered (the newest warnings and errors).
const LOG_LINES: usize = 30;
/// A crash report older than this is not offered.
const CRASH_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);
/// Backtrace frames kept in the crash summary.
const CRASH_FRAMES: usize = 12;

/// What the dialog offers to include.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReportInfo {
    /// `label: value` lines: app version, macOS, Mac, memory.
    pub system: Vec<(String, String)>,
    /// The newest warnings and errors, oldest first.
    pub log: Vec<String>,
    pub crash: Option<Crash>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    /// The report's file, with the home folder as `~`.
    pub file: String,
    /// When it happened ("2026-12-13 10:42").
    pub when: String,
    /// The panic message and the frames in Dusk Commander's own code.
    pub summary: Vec<String>,
}

/// What the user ticked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Include {
    pub system: bool,
    pub log: bool,
    pub crash: bool,
}

/// Reads the versions, the log and crash reports. Blocking: call on the I/O runtime.
pub fn gather() -> ReportInfo {
    let home = home();
    let logs = crate::dirs::logs_dir();
    ReportInfo {
        system: system_info(),
        log: recent_problems(&logs.join("duskc.log"), &home),
        crash: newest_crash(&logs, &home, now()),
    }
}

/// UI snapshot runs fix "now" (`DUSKC_FIXED_NOW`, RFC 3339), like the dates in the panes.
fn now() -> SystemTime {
    std::env::var("DUSKC_FIXED_NOW")
        .ok()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
        .and_then(|t| u64::try_from(t.timestamp()).ok())
        .map_or_else(SystemTime::now, |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s))
}

/// The sections the reporter fills in on GitHub.
const TEMPLATE: &str = "### What happened\n\n\n### Steps to reproduce\n\n1. \n\n### What you expected\n\n";

/// The issue's text: the sections to fill in, then [`attachments`].
pub fn body(info: &ReportInfo, include: Include) -> String {
    format!("{TEMPLATE}{}", attachments(info, include))
}

/// What Dusk Commander adds below the reporter's text; `include` picks the parts of `info`.
pub fn attachments(info: &ReportInfo, include: Include) -> String {
    let mut out = String::new();
    if include.system && !info.system.is_empty() {
        out.push_str("\n### Mac and app\n\n");
        for (label, value) in &info.system {
            out.push_str(&format!("- {label}: {value}\n"));
        }
    }
    if include.crash
        && let Some(c) = &info.crash
    {
        out.push_str(&format!("\n### Crash on {}\n\n", c.when));
        out.push_str(&format!("Full report on my Mac: `{}`\n\n```\n", c.file));
        for line in &c.summary {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("```\n");
    }
    if include.log && !info.log.is_empty() {
        out.push_str("\n### Recent warnings and errors\n\n```\n");
        for line in &info.log {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("```\n");
    }
    out
}

/// The "new issue" link with `title` and `body` filled in, labelled `bug`. A body too long
/// for a link is cut at a line break, with a note saying so.
pub fn issue_url(title: &str, body: &str) -> String {
    let base = format!("{NEW_ISSUE_URL}?labels=bug&title={}&body=", encode(title.trim()));
    let full = format!("{base}{}", encode(body));
    if full.len() <= MAX_URL {
        return full;
    }
    let note = "\n… (cut to fit the link)\n```\n";
    let room = MAX_URL.saturating_sub(base.len() + encode(note).len());
    let mut kept = String::new();
    for line in body.split_inclusive('\n') {
        if encode(&kept).len() + encode(line).len() > room {
            break;
        }
        kept.push_str(line);
    }
    // Close an open code block so the cut doesn't swallow the rest of the page.
    let note = if kept.matches("```").count() % 2 == 1 { note } else { "\n… (cut to fit the link)\n" };
    format!("{base}{}", encode(&format!("{kept}{note}")))
}

/// Percent-encodes everything but unreserved characters (RFC 3986).
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Writes the home folder as `~`.
fn scrub(text: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    if home.len() > 1 { text.replace(home.as_ref(), "~") } else { text.to_string() }
}

fn system_info() -> Vec<(String, String)> {
    // UI snapshot runs show the same lines on every Mac.
    if let Ok(fixed) = std::env::var("DUSKC_FIXED_SYSTEM_INFO") {
        return fixed
            .split(';')
            .filter_map(|p| p.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .collect();
    }
    let mut out = vec![("Dusk Commander".to_string(), env!("CARGO_PKG_VERSION").to_string())];
    if let Some(macos) = macos_version() {
        out.push(("macOS".into(), macos));
    }
    let model = sysctl_string("hw.model").unwrap_or_else(|| "unknown".into());
    out.push(("Mac".into(), format!("{model} ({})", std::env::consts::ARCH)));
    if let Some(bytes) = sysctl_u64("hw.memsize") {
        out.push(("Memory".into(), format!("{} GB", bytes / (1 << 30))));
    }
    out
}

fn macos_version() -> Option<String> {
    let plist = plist::Value::from_file("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let dict = plist.as_dictionary()?;
    let version = dict.get("ProductVersion")?.as_string()?;
    let build = dict.get("ProductBuildVersion").and_then(|b| b.as_string()).unwrap_or("?");
    Some(format!("{version} ({build})"))
}

fn sysctl_string(name: &str) -> Option<String> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut len: libc::size_t = 0;
    // SAFETY: a size query, then a read into a buffer of that size.
    unsafe {
        if libc::sysctlbyname(name.as_ptr(), std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        let mut buf = vec![0u8; len];
        if libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        buf.truncate(len);
        let text = String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string();
        (!text.is_empty()).then_some(text)
    }
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut value: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: reads one u64 into `value`.
    let ok = unsafe {
        libc::sysctlbyname(name.as_ptr(), (&mut value as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0)
    };
    (ok == 0).then_some(value)
}

/// The newest `WARN` and `ERROR` lines of the log, oldest first.
fn recent_problems(log: &Path, home: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read(log) else { return Vec::new() };
    // The log is at most 5 MB; only its end matters.
    let tail = &text[text.len().saturating_sub(512 * 1024)..];
    let text = String::from_utf8_lossy(tail);
    let mut lines: Vec<String> =
        text.lines().filter(|l| l.contains(" WARN ") || l.contains(" ERROR ")).map(|l| scrub(l, home)).collect();
    lines = lines.split_off(lines.len().saturating_sub(LOG_LINES));
    lines
}

/// The newest `crash-<unix time>.log` from the last two weeks, summarised.
fn newest_crash(logs: &Path, home: &Path, now: SystemTime) -> Option<Crash> {
    let (secs, path) = std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let secs: u64 = name.strip_prefix("crash-")?.strip_suffix(".log")?.parse().ok()?;
            Some((secs, e.path()))
        })
        .max_by_key(|(secs, _)| *secs)?;
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    if now.duration_since(at).unwrap_or_default() > CRASH_MAX_AGE {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    Some(Crash {
        file: scrub(&path.to_string_lossy(), home),
        when: chrono::DateTime::<chrono::Local>::from(at).format("%Y-%m-%d %H:%M").to_string(),
        summary: summarize_crash(&text, home),
    })
}

/// The lines before the backtrace (version, thread, panic message), then the frames in
/// Dusk Commander's own crates with their source line.
fn summarize_crash(text: &str, home: &Path) -> Vec<String> {
    let (head, trace) = text.split_once("backtrace:").unwrap_or((text, ""));
    let mut out: Vec<String> = head.lines().filter(|l| !l.trim().is_empty()).map(|l| scrub(l, home)).collect();
    let lines: Vec<&str> = trace.lines().collect();
    let mut frames = 0;
    for (i, line) in lines.iter().enumerate() {
        let frame = line.trim();
        if frames < CRASH_FRAMES && frame.contains(": dusk") {
            out.push(scrub(frame, home));
            if let Some(at) = lines.get(i + 1).map(|l| l.trim()).filter(|l| l.starts_with("at ")) {
                out.push(format!("    {}", scrub(at, home)));
            }
            frames += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> ReportInfo {
        ReportInfo {
            system: vec![("Dusk Commander".into(), "0.13.0".into()), ("macOS".into(), "26.1 (25B78)".into())],
            log: vec!["2026-12-13T10:00:00Z  WARN duskc: slow listing".into()],
            crash: Some(Crash {
                file: "~/Library/Logs/Dusk Commander/crash-1.log".into(),
                when: "2026-12-13 10:42".into(),
                summary: vec!["Dusk Commander 0.13.0 crashed".into()],
            }),
        }
    }

    #[test]
    fn body_has_only_what_was_ticked() {
        let all = body(&info(), Include { system: true, log: true, crash: true });
        assert!(all.starts_with("### What happened"));
        assert!(all.contains("- macOS: 26.1 (25B78)") && all.contains("slow listing") && all.contains("crash-1.log"));
        let none = body(&info(), Include { system: false, log: false, crash: false });
        assert!(!none.contains("macOS") && !none.contains("slow listing") && !none.contains("Crash"));
    }

    #[test]
    fn url_is_encoded_and_labelled() {
        let url = issue_url("  Crash when renaming & moving  ", "a b\n#1");
        assert!(url.starts_with("https://github.com/ejci/dusk-commander/issues/new?labels=bug&title="));
        assert!(url.contains("title=Crash%20when%20renaming%20%26%20moving&"));
        assert!(url.ends_with("body=a%20b%0A%231"));
    }

    #[test]
    fn long_bodies_are_cut_at_a_line_and_close_their_code_block() {
        let body = format!("start\n```\n{}", "line of log text that goes on\n".repeat(600));
        let url = issue_url("t", &body);
        assert!(url.len() <= MAX_URL, "{}", url.len());
        assert!(url.ends_with(&encode("\n… (cut to fit the link)\n```\n")));
    }

    #[test]
    fn home_is_written_as_tilde() {
        let home = Path::new("/Users/someone");
        assert_eq!(scrub("open /Users/someone/x failed", home), "open ~/x failed");
    }

    #[test]
    fn reads_problems_and_the_newest_recent_crash() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let log = "2026-12-13T09:00:00Z  INFO duskc: started\n2026-12-13T09:01:00Z  WARN duskc: cannot read /HOME/a\n2026-12-13T09:02:00Z ERROR duskc: failed\n"
            .replace("/HOME", &home.to_string_lossy());
        std::fs::write(home.join("duskc.log"), log).unwrap();
        let problems = recent_problems(&home.join("duskc.log"), home);
        assert_eq!(problems.len(), 2);
        assert!(problems[0].ends_with("cannot read ~/a"));

        let crash = "Dusk Commander 0.13.0 crashed\nthread: main\npanicked at crates/dusk_ui/src/jump.rs:479:46:\nindex out of bounds\n\nbacktrace:\n   0: std::panicking::begin_panic\n   1: dusk_ui::jump::Jump::render\n             at ./crates/dusk_ui/src/jump.rs:479:46\n   2: gpui::window::Window::draw\n";
        std::fs::write(home.join("crash-1000.log"), "old").unwrap();
        std::fs::write(home.join("crash-2000.log"), crash).unwrap();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(2000 + 60);
        let c = newest_crash(home, home, now).unwrap();
        assert!(c.file.ends_with("crash-2000.log") && c.file.starts_with('~'));
        assert!(c.summary.contains(&"index out of bounds".to_string()));
        assert!(c.summary.iter().any(|l| l.contains("dusk_ui::jump::Jump::render")));
        assert!(c.summary.iter().any(|l| l.contains("jump.rs:479")));
        assert!(!c.summary.iter().any(|l| l.contains("gpui::window")));
        let much_later = now + CRASH_MAX_AGE + Duration::from_secs(1);
        assert!(newest_crash(home, home, much_later).is_none(), "old crashes aren't offered");
    }
}
