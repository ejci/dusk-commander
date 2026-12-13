use std::time::SystemTime;

use chrono::{DateTime, Local};

/// The time dates are shown against ("Today", "3 days ago"). UI snapshot runs fix it with
/// `DUSKC_FIXED_NOW` (RFC 3339), so pictures don't change as the days pass.
pub fn now() -> DateTime<Local> {
    static FIXED: std::sync::OnceLock<Option<DateTime<Local>>> = std::sync::OnceLock::new();
    let fixed = FIXED.get_or_init(|| {
        let text = std::env::var("DUSKC_FIXED_NOW").ok()?;
        DateTime::parse_from_rfc3339(&text).ok().map(|t| t.with_timezone(&Local))
    });
    fixed.unwrap_or_else(Local::now)
}

/// Decimal units, as Finder shows them.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 { format!("{value:.1} {}", UNITS[unit]) } else { format!("{value:.0} {}", UNITS[unit]) }
}

/// A date in the format chosen in `panes.date_format`.
pub fn date(time: SystemTime, now: DateTime<Local>, format: dusk_config::DateFormat) -> String {
    match format {
        dusk_config::DateFormat::Relative => modified(time, now),
        dusk_config::DateFormat::Iso => {
            let t: DateTime<Local> = time.into();
            t.format("%Y-%m-%d %H:%M").to_string()
        }
    }
}

/// "Today at 14:32", "Yesterday at 09:10", or "7 Dec 2026 at 18:20".
pub fn modified(time: SystemTime, now: DateTime<Local>) -> String {
    let t: DateTime<Local> = time.into();
    let day_diff = (now.date_naive() - t.date_naive()).num_days();
    match day_diff {
        0 => format!("Today at {}", t.format("%H:%M")),
        1 => format!("Yesterday at {}", t.format("%H:%M")),
        _ => t.format("%-d %b %Y at %H:%M").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 bytes");
        assert_eq!(size(999), "999 bytes");
        assert_eq!(size(1000), "1.0 KB");
        assert_eq!(size(20_300), "20 KB");
        assert_eq!(size(4_200_000), "4.2 MB");
        assert_eq!(size(999_999), "1.0 MB");
    }
}

/// Unix permissions as `ls -l` shows them: `drwxr-xr-x`.
pub fn permissions(mode: u32, dir: bool, link: bool) -> String {
    let mut out = String::with_capacity(10);
    out.push(if link {
        'l'
    } else if dir {
        'd'
    } else {
        '-'
    });
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        out.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    out
}

#[cfg(test)]
mod permission_tests {
    #[test]
    fn formats_like_ls() {
        assert_eq!(super::permissions(0o755, true, false), "drwxr-xr-x");
        assert_eq!(super::permissions(0o100644, false, false), "-rw-r--r--");
        assert_eq!(super::permissions(0o777, false, true), "lrwxrwxrwx");
    }
}

/// Token counts as the status line shows them: `850`, `5.1k`, `136k`, `1.2M`.
pub fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1e3),
        10_000..999_500 => format!("{:.0}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

#[cfg(test)]
mod token_tests {
    #[test]
    fn short_forms() {
        assert_eq!(super::tokens(850), "850");
        assert_eq!(super::tokens(5_100), "5.1k");
        assert_eq!(super::tokens(136_400), "136k");
        assert_eq!(super::tokens(1_200_000), "1.2M");
    }
}
