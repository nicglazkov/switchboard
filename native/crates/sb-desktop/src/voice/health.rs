// Only uninterrupted input earns another set of retries. A process starting,
// the permission dialog and time spent backing off are not input.
#[derive(Default)]
pub(super) struct Input {
    attempts: usize,
    pub retry_at: f64,
    opened: f64,
    live: Option<f64>,
    last: Option<f64>,
}

impl Input {
    pub fn open(&mut self, now: f64) {
        self.opened = now;
        self.live = None;
        self.last = None;
    }

    pub fn buffer(&mut self, now: f64) {
        if self.last.is_some_and(|last| now - last >= 3.) {
            self.live = None;
        }
        self.live.get_or_insert(now);
        self.last = Some(now);
    }

    pub fn stalled(&self, now: f64) -> bool {
        let startup = if self.attempts == 0 { 30. } else { 5. };
        self.last.map_or(now - self.opened >= startup, |last| now - last >= 3.)
    }

    pub fn retry(&mut self, now: f64) -> bool {
        if let (Some(first), Some(last)) = (self.live.take(), self.last.take())
            && last - first >= 20.
        {
            self.attempts = 0;
        }
        let Some(&wait) = [0.15, 0.35, 0.7, 1., 1.5, 2.].get(self.attempts) else { return false };
        self.attempts += 1;
        self.retry_at = now + wait;
        true
    }
}

const LIMIT: u64 = 60_000;

fn line(event: &'static str, numbers: &str) -> String {
    let fields: Vec<i64> = numbers.split_whitespace().take(4).filter_map(|s| s.parse::<i64>().ok()).collect();
    format!("{} {} {event} {fields:?}\n", super::now(), std::env::consts::OS)
}

// Never queue device descriptions, text or framework error messages.
pub(super) fn log(event: &'static str, numbers: &str) {
    use std::sync::{OnceLock, mpsc};
    static WRITER: OnceLock<mpsc::SyncSender<String>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<String>(32);
        let _ = std::thread::Builder::new().name("voice-log".into()).spawn(move || {
            use std::io::Write;
            let Some(dir) = crate::logs::dir() else { return };
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            let path = dir.join("voice.log");
            for entry in rx {
                let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { continue };
                let Ok(info) = file.metadata() else { continue };
                if roll(info.len(), entry.len()) && file.set_len(0).is_err() {
                    continue;
                }
                let _ = file.write_all(entry.as_bytes());
            }
        });
        tx
    });
    let _ = writer.try_send(line(event, numbers));
}

#[test]
fn input_recovery_requires_a_healthy_run() {
    let mut h = Input::default();
    for n in 0..7 {
        let t = f64::from(n) * 9.;
        h.open(t);
        assert!(!h.stalled(t + 1.));
        h.buffer(t + 1.);
        assert!(h.stalled(t + 4.));
        assert_eq!(h.retry(t + 4.), n < 6);
        if n < 6 {
            assert!(h.retry_at > t + 4.);
        }
    }
    h.open(70.);
    assert!(h.stalled(85.));
    for i in 0..=20 {
        h.buffer(90. + f64::from(i));
    }
    assert!(h.retry(111.));
}

#[test]
fn diagnostics_take_only_four_numbers() {
    let text = line("input", "48000 2 -1 3 42 private words /path");
    assert!(text.ends_with("input [48000, 2, -1, 3]\n"));
}

pub(super) fn pulse(elapsed: f64) -> f64 {
    if elapsed < 30. { 2. } else { 10. }
}

#[test]
fn long_waits_get_quieter() {
    assert_eq!(pulse(2.), 2.);
    assert_eq!(pulse(30.), 10.);
}

fn roll(size: u64, extra: usize) -> bool {
    size.saturating_add(extra as u64) > LIMIT
}

#[test]
fn log_rolls_before_crossing_the_limit() {
    assert!(!roll(LIMIT - 4, 4));
    assert!(roll(LIMIT - 4, 5));
    assert!(roll(u64::MAX, 1));
}

#[test]
fn opening_and_sleep_are_not_healthy_audio() {
    let mut h = Input::default();
    h.open(1.);
    assert!(!h.stalled(30.));
    assert!(h.stalled(31.));
    assert!(h.retry(31.));
    h.open(32.);
    assert!(h.stalled(37.));
    h.buffer(38.);
    h.buffer(100.);
    assert!(h.retry(101.));
    assert_eq!(h.attempts, 2);
}

// Instant may stop during sleep. A long gap in the UI loop is not a
// measured pause in speech, even if a buffer is waiting on wake.
pub(super) fn interrupted(last: &mut std::time::SystemTime, now: std::time::SystemTime) -> bool {
    let previous = std::mem::replace(last, now);
    now.duration_since(previous).map_or(true, |gap| gap.as_secs() >= 3)
}

#[test]
fn resume_requires_a_click_after_sleep_or_clock_reset() {
    use std::time::{Duration, SystemTime};
    let start = SystemTime::UNIX_EPOCH;
    let mut last = start;
    assert!(!interrupted(&mut last, start + Duration::from_millis(80)));
    assert!(interrupted(&mut last, start + Duration::from_millis(3080)));
    assert!(interrupted(&mut last, start));
}
