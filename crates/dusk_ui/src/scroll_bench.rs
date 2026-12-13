//! Scroll benchmark for the M1 exit criterion (SPEC §5): with `DUSKC_SCROLL_BENCH=1`, the first
//! pane to finish loading scrolls its list by itself every frame, logs frame-time statistics to
//! `duskc::perf`, and quits. Driven by `cargo xtask scroll`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, UniformListScrollHandle, WeakEntity, Window, point, px};

use crate::pane::Pane;

const WARMUP_FRAMES: usize = 30;
const FRAMES: usize = 1200;
/// Six rows a frame: a fast flick, so every frame shows rows that were not on screen before.
const STEP_PX: f32 = 6.0 * 22.0;

static CLAIMED: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Time spent in Dusk Commander's own render code since the last frame, while the bench runs.
static WORK_NS: AtomicU64 = AtomicU64::new(0);

/// Adds the time until it is dropped to the current frame's Dusk Commander render time.
pub struct WorkTimer(Option<Instant>);

impl WorkTimer {
    pub fn start() -> Self {
        Self(RUNNING.load(Ordering::Relaxed).then(Instant::now))
    }
}

impl Drop for WorkTimer {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            WORK_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }
}

pub struct ScrollBench {
    handle: UniformListScrollHandle,
    y: f32,
    down: bool,
    frames: Vec<Instant>,
    /// Dusk Commander render time attributed to the frame that ended at the same index in `frames`.
    work: Vec<Duration>,
    /// Main-thread CPU time at each frame.
    cpu: Vec<Duration>,
}

impl ScrollBench {
    /// Returns a bench if it is enabled and no other pane has taken it.
    pub fn claim(handle: UniformListScrollHandle) -> Option<Self> {
        if std::env::var_os("DUSKC_SCROLL_BENCH").is_none() || CLAIMED.swap(true, Ordering::SeqCst) {
            return None;
        }
        RUNNING.store(true, Ordering::Relaxed);
        Some(Self { handle, y: 0.0, down: true, frames: Vec::new(), work: Vec::new(), cpu: Vec::new() })
    }

    /// Records this frame and scrolls one step. Returns `false` once enough frames are in.
    fn frame(&mut self) -> bool {
        self.frames.push(Instant::now());
        self.cpu.push(dusk_core::metrics::thread_cpu_time());
        self.work.push(Duration::from_nanos(WORK_NS.swap(0, Ordering::Relaxed)));
        if self.frames.len() > WARMUP_FRAMES + FRAMES {
            return false;
        }
        let max = f32::from(self.handle.0.borrow().base_handle.max_offset().height);
        if self.down && self.y + STEP_PX > max {
            self.down = false;
        } else if !self.down && self.y < STEP_PX {
            self.down = true;
        }
        self.y = if self.down { self.y + STEP_PX } else { self.y - STEP_PX }.clamp(0.0, max.max(0.0));
        self.handle.0.borrow().base_handle.set_offset(point(px(0.), px(-self.y)));
        true
    }

    fn report(&self) {
        let mut intervals: Vec<Duration> = self.frames[WARMUP_FRAMES..].windows(2).map(|w| w[1] - w[0]).collect();
        let hz = dusk_core::metrics::display_refresh_hz().unwrap_or(60.0);
        let period = 1000.0 / hz;
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let slow: Vec<String> = intervals
            .iter()
            .enumerate()
            .filter(|(_, d)| ms(**d) > period * 1.5)
            .map(|(i, d)| {
                let j = WARMUP_FRAMES + i + 1;
                format!("{i}:{:.1}/duskc {:.1}/cpu {:.1}", ms(*d), ms(self.work[j]), ms(self.cpu[j] - self.cpu[j - 1]))
            })
            .collect();
        let dropped = slow.len();
        intervals.sort();
        let mut work = self.work[WARMUP_FRAMES + 1..].to_vec();
        work.sort();
        let work_p99 = ms(work[(work.len() - 1) * 99 / 100]);
        let work_max = ms(*work.last().unwrap_or(&Duration::ZERO));
        let mut cpu: Vec<Duration> = self.cpu[WARMUP_FRAMES..].windows(2).map(|w| w[1] - w[0]).collect();
        cpu.sort();
        let cpu_median = ms(cpu[cpu.len() / 2]);
        let cpu_p99 = ms(cpu[(cpu.len() - 1) * 99 / 100]);
        let pick = |q: f64| ms(intervals[((intervals.len() - 1) as f64 * q) as usize]);
        tracing::info!(
            target: "duskc::perf",
            frames = intervals.len(),
            hz,
            median_ms = pick(0.5),
            p99_ms = pick(0.99),
            max_ms = pick(1.0),
            dropped,
            work_p99_ms = work_p99,
            work_max_ms = work_max,
            cpu_median_ms = cpu_median,
            cpu_p99_ms = cpu_p99,
            slow = slow.join(","),
            "scroll bench"
        );
    }
}

/// Runs one benchmark frame and schedules the next.
pub fn run(pane: WeakEntity<Pane>, window: &mut Window, cx: &mut App) {
    let more = pane.update(cx, |pane, cx| {
        let Some(bench) = pane.scroll_bench.as_mut() else { return false };
        let more = bench.frame();
        if !more {
            bench.report();
            pane.scroll_bench = None;
            cx.quit();
        }
        cx.notify();
        more
    });
    if matches!(more, Ok(true)) {
        window.on_next_frame(move |window, cx| run(pane, window, cx));
    }
}
