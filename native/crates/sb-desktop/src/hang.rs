//! A watchdog for a stuck main thread. The window sometimes froze until the app was quit, with nothing in the log to
//! say where. The main thread beats once a second; a thread of its own watches the beat, and when it stops for
//! `HANG` it logs it and, on macOS, samples the app into the log folder (hang-<time>.txt, the newest few kept), so
//! the next freeze comes with the main thread's stack. When the beat comes back it logs how long the stall was.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A main thread silent this long is stuck: far past any frame, and past timer slack (App Nap delays timers seconds).
pub const HANG: Duration = Duration::from_secs(8);
/// At most one sample per this long: a long freeze is captured once.
const EVERY: Duration = Duration::from_secs(600);
/// The watchdog looks once a second: this long since its last look says it was paused itself.
const PAUSED: Duration = Duration::from_secs(4);
/// Samples kept in the log folder.
const KEEP: usize = 5;

static BEAT: AtomicU64 = AtomicU64::new(0);

/// Milliseconds since the first call, from the clock that never jumps when the time of day is set. On macOS and Linux
/// it stands still while the computer sleeps.
fn up_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The time of day, for file names.
fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What the watchdog does on one look.
#[derive(Debug, PartialEq)]
pub enum Step {
    Nothing,
    /// Stuck: log it, and sample when `sample` (not one too recently).
    Stuck {
        sample: bool,
    },
    /// The beat is back after a stall.
    Back,
}

/// The watchdog's memory between looks. Every time here is in milliseconds of one clock (`up_ms`): two clocks that
/// disagree about a sleep once made a healthy app look stuck for as long as the computer slept (#251).
#[derive(Default)]
pub struct Watch {
    last_look: Option<u64>,
    /// When the watchdog itself last came back from a pause (the computer slept): no silence counts from before it.
    woke: u64,
    /// The beat that was already too old at the last look: it takes two looks to call the main thread stuck.
    doubt: Option<u64>,
    stuck_since_beat: Option<u64>,
    last_sample: Option<u64>,
}

impl Watch {
    /// One look at `now`, when the last beat was at `beat`.
    pub fn look(&mut self, beat: u64, now: u64) -> Step {
        let paused = self.last_look.is_some_and(|t| now.saturating_sub(t) > PAUSED.as_millis() as u64);
        self.last_look = Some(now);
        if paused {
            self.woke = now;
            self.doubt = None;
            self.stuck_since_beat = None;
            return Step::Nothing;
        }
        if let Some(b) = self.stuck_since_beat {
            if beat == b {
                return Step::Nothing;
            }
            self.stuck_since_beat = None;
            return Step::Back;
        }
        if now.saturating_sub(beat.max(self.woke)) < HANG.as_millis() as u64 {
            self.doubt = None;
            return Step::Nothing;
        }
        if self.doubt != Some(beat) {
            self.doubt = Some(beat);
            return Step::Nothing;
        }
        self.stuck_since_beat = Some(beat);
        let sample = self.last_sample.is_none_or(|t| now.saturating_sub(t) >= EVERY.as_millis() as u64);
        if sample {
            self.last_sample = Some(now);
        }
        Step::Stuck { sample }
    }
}

/// Starts the beat on the main thread and the watchdog beside it.
pub fn start(cx: &mut gpui::App) {
    BEAT.store(up_ms(), Ordering::Relaxed);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            BEAT.store(up_ms(), Ordering::Relaxed);
        }
    })
    .detach();
    let spawned = std::thread::Builder::new().name("sb-hang".into()).spawn(|| {
        let mut w = Watch::default();
        let mut stuck_at = 0u64;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let beat = BEAT.load(Ordering::Relaxed);
            let now = up_ms();
            match w.look(beat, now) {
                Step::Nothing => {}
                Step::Stuck { sample } => {
                    stuck_at = beat;
                    log::warn!("main thread stuck for {}s", now.saturating_sub(beat.max(w.woke)) / 1000);
                    if sample {
                        capture("hang");
                    }
                }
                Step::Back => {
                    let secs = beat.saturating_sub(stuck_at) as f64 / 1000.;
                    log::warn!("main thread back after a {secs:.1}s stall");
                }
            }
        }
    });
    if let Err(e) = spawned {
        log::warn!("no hang watchdog: {e}");
    }
}

/// Samples this process for three seconds into the log folder (macOS) as <kind>-<time>.txt, keeping the newest
/// `KEEP` of that kind: "hang" for a stuck main thread, "frames" for a window that stopped drawing with it alive.
pub fn capture(kind: &str) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let Some(dir) = crate::logs::dir() else { return };
    let stamp = chrono_stamp();
    let path = dir.join(format!("{kind}-{stamp}.txt"));
    let ok = std::process::Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg("3")
        .arg("-file")
        .arg(&path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        log::warn!("sampled the stuck app to {}", path.display());
    } else {
        log::warn!("could not sample the stuck app");
    }
    prune(&dir, kind);
}

fn prune(dir: &std::path::Path, kind: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let start = format!("{kind}-");
    let mut hangs: Vec<_> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&start) && n.ends_with(".txt"))
        })
        .collect();
    hangs.sort();
    let extra = hangs.len().saturating_sub(KEEP);
    for p in hangs.into_iter().take(extra) {
        let _ = std::fs::remove_file(p);
    }
}

/// "20261109-231502" in UTC, sortable.
fn chrono_stamp() -> String {
    let s = now_ms() / 1000;
    let (days, rem) = (s / 86400, s % 86400);
    let (y, m, d) = civil(days as i64);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Days since 1970-01-01 to (year, month, day) (Howard Hinnant's civil_from_days).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks once a second from `from` to `to` (in seconds) at a beat that stays at `beat`: what it did, and when.
    fn looks(w: &mut Watch, beat: u64, from: u64, to: u64) -> Vec<(u64, Step)> {
        (from..=to).map(|s| (s, w.look(beat * 1000, s * 1000))).filter(|(_, step)| *step != Step::Nothing).collect()
    }

    #[test]
    fn a_stall_past_the_limit_samples_once_and_logs_when_it_ends() {
        let mut w = Watch::default();
        assert_eq!(looks(&mut w, 1, 1, 8), []);
        // too old at 9 s, and still at the look after it; one stall, one capture
        assert_eq!(looks(&mut w, 1, 9, 30), [(10, Step::Stuck { sample: true })]);
        assert_eq!(looks(&mut w, 31, 31, 38), [(31, Step::Back)]);
        // Another stall soon after is logged but not sampled again.
        assert_eq!(looks(&mut w, 31, 39, 50), [(40, Step::Stuck { sample: false })]);
        for s in 51..=700 {
            assert_eq!(w.look(s * 1000, s * 1000), if s == 51 { Step::Back } else { Step::Nothing });
        }
        assert_eq!(looks(&mut w, 700, 701, 720), [(709, Step::Stuck { sample: true })]);
    }

    #[test]
    fn a_beat_that_comes_between_the_two_looks_is_no_stall() {
        let mut w = Watch::default();
        assert_eq!(looks(&mut w, 1, 1, 9), []);
        assert_eq!(looks(&mut w, 10, 10, 17), []);
    }

    #[test]
    fn a_stale_beat_after_the_computer_slept_is_not_a_hang() {
        // A clock that counts the sleep (Windows): the watchdog looks first, and the main thread needs a few seconds.
        let mut w = Watch::default();
        assert_eq!(looks(&mut w, 5, 1, 5), []);
        assert_eq!(looks(&mut w, 5, 3605, 3611), []);
        assert_eq!(looks(&mut w, 3612, 3612, 3619), []);
        // One that stops during the sleep (macOS, Linux): nothing jumps.
        let mut w = Watch::default();
        assert_eq!(looks(&mut w, 5, 1, 7), []);
        // Stuck since it woke: still found, counted from the wake.
        let mut w = Watch::default();
        assert_eq!(looks(&mut w, 5, 1, 5), []);
        assert_eq!(looks(&mut w, 5, 3605, 3620), [(3614, Step::Stuck { sample: true })]);
    }

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20766), (2026, 11, 9));
    }
}
