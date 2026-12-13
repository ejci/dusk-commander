//! Timing marks for the milestone exit criteria (SPEC §5). Logged at `info` under the
//! `duskc::perf` target, e.g. `DUSKC_LOG=duskc::perf=info duskc …`.
//!
//! Times are measured from when the kernel started the process (before the dynamic loader and
//! `main`), so "cold start to first frame" includes everything the user waits for.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

static PROCESS_START: OnceLock<SystemTime> = OnceLock::new();

/// Call first thing in `main`. Reads the process start time from the kernel; falls back to now.
pub fn mark_process_start() {
    PROCESS_START.get_or_init(|| kernel_start_time().unwrap_or_else(SystemTime::now));
}

/// Time since the process started, or zero if [`mark_process_start`] was never called.
pub fn since_process_start() -> Duration {
    PROCESS_START.get().and_then(|t| t.elapsed().ok()).unwrap_or_default()
}

pub fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// The process start time recorded by the kernel (`proc_pidinfo` / `PROC_PIDTBSDINFO`).
fn kernel_start_time() -> Option<SystemTime> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a zeroed buffer of exactly `size` bytes for PROC_PIDTBSDINFO.
    let written = unsafe {
        libc::proc_pidinfo(std::process::id() as libc::c_int, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if written != size {
        return None;
    }
    // SAFETY: the kernel filled the whole struct.
    let info = unsafe { info.assume_init() };
    Some(SystemTime::UNIX_EPOCH + Duration::new(info.pbi_start_tvsec, info.pbi_start_tvusec as u32 * 1000))
}

/// The main display's maximum refresh rate in Hz; main thread only.
pub fn display_refresh_hz() -> Option<f64> {
    dusk_macos::display_refresh_hz()
}

/// CPU time the calling thread has used so far.
pub fn thread_cpu_time() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid out-pointer for the duration of the call.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[cfg(test)]
mod tests {
    #[test]
    fn kernel_start_time_is_in_the_recent_past() {
        let t = super::kernel_start_time().expect("sysctl failed");
        let age = t.elapsed().expect("start time is in the future");
        assert!(age < std::time::Duration::from_secs(600));
    }
}
