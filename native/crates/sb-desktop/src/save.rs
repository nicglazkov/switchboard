//! Small files the window saves while it is used (the settings, the New session draft), written by a thread of their
//! own. Each write is forced to disk, and on a busy or slow disk that takes long enough to stop the window.
//!
//! Writes go out in the order they were asked for. A newer one takes the place of one for the same file only
//! if that is the last one waiting: text that moves between two files is in the new one before it leaves the old one. `finish` is called as the app quits: it waits for what is left, and every write after it is waited for
//! too, since the windows close (and save) after that. A crash waits for them in the same way (panics.rs).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use sb_core::durable;

/// A quit waits this long for the disk, then goes on without it.
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// One file to write.
#[derive(Debug, Clone, PartialEq)]
pub struct Write {
    pub path: PathBuf,
    /// What it will hold; None removes the file.
    pub bytes: Option<Vec<u8>>,
    /// Which copy to keep beside it.
    pub bak: durable::Bak,
    /// The person asked for it: also written over a file that was found damaged (durable.rs).
    pub force: bool,
}

/// Does one write, now. Report failures to callers that need a durable receipt.
fn to_disk(w: &Write) -> bool {
    let done = match &w.bytes {
        // (what was typed is in some of them)
        Some(b) => durable::Store::new(&w.path).private().bak(w.bak).put(b, w.force),
        None => match std::fs::remove_file(&w.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    };
    let name = w.path.file_name().unwrap_or_default().to_string_lossy();
    match &done {
        Err(e) if durable::is_refused(e) => log::debug!("{name} not saved: {e}"),
        Err(e) => log::warn!("could not save {name}: {e}"),
        Ok(()) => {}
    }
    done.is_ok()
}

#[derive(Default)]
struct State {
    revision: u64,
    waiting: VecDeque<(Write, Option<std::sync::mpsc::Sender<bool>>)>,
    /// The one being written now.
    writing: Option<Write>,
    /// The app is quitting: whoever saves waits until it is done.
    quitting: bool,
}

pub struct Saver {
    state: Mutex<State>,
    /// Something to write, or a write that ended.
    changed: Condvar,
}

impl Saver {
    /// A saver with its thread. `write` does one write (`to_disk`, or a stand-in in tests).
    fn start(write: impl Fn(&Write) -> bool + Send + 'static) -> std::io::Result<Arc<Saver>> {
        let s = Arc::new(Saver { state: Mutex::default(), changed: Condvar::new() });
        let me = s.clone();
        std::thread::Builder::new().name("sb-save".into()).spawn(move || {
            let mut g = me.lock();
            loop {
                let Some((next, receipt)) = g.waiting.pop_front() else {
                    g = me.changed.wait(g).unwrap_or_else(|e| e.into_inner());
                    continue;
                };
                g.writing = Some(next.clone());
                drop(g);
                let ok = write(&next);
                if let Some(tx) = receipt {
                    let _ = tx.send(ok);
                }
                g = me.lock();
                g.writing = None;
                me.changed.notify_all();
            }
        })?;
        Ok(s)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, mut w: Write) {
        let mut g = self.lock();
        g.revision = g.revision.wrapping_add(1);
        match g.waiting.back_mut() {
            Some((q, None)) if q.path == w.path => {
                w.force |= q.force;
                *q = w;
            }
            _ => g.waiting.push_back((w, None)),
        }
        let quitting = g.quitting;
        drop(g);
        self.changed.notify_all();
        if quitting {
            self.wait(QUIT_WAIT);
        }
    }

    // A later edit must never replace the snapshot a start is waiting for.
    fn tracked(&self, w: Write) -> Receipt {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut g = self.lock();
        g.revision = g.revision.wrapping_add(1);
        g.waiting.push_back((w, Some(tx)));
        self.changed.notify_all();
        Receipt(rx)
    }

    // A background draft read may overlap a keystroke. Only enqueue removal if
    // the snapshot is still current. Never hold the queue lock during the read.
    fn remove_if(&self, path: &Path, current: impl Fn() -> bool) {
        loop {
            let revision = self.lock().revision;
            if !current() {
                return;
            }
            let mut g = self.lock();
            if g.revision != revision {
                continue;
            }
            g.revision = g.revision.wrapping_add(1);
            let remove = Write { path: path.into(), bytes: None, bak: durable::Bak::None, force: false };
            g.waiting.push_back((remove, None));
            self.changed.notify_all();
            return;
        }
    }

    /// Waits until everything is written. False: the disk took longer than `limit`.
    fn wait(&self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        let mut g = self.lock();
        while !g.waiting.is_empty() || g.writing.is_some() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            g = self.changed.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    fn finish(&self) -> bool {
        self.lock().quitting = true;
        self.wait(QUIT_WAIT)
    }

    fn stay(&self) {
        self.lock().quitting = false;
    }

    /// What `path` will hold once its last write is done. The outer None: no write is under way, so the disk has it.
    fn unwritten(&self, path: &Path) -> Option<Option<Vec<u8>>> {
        let g = self.lock();
        g.waiting.iter().rev().map(|(w, _)| w).chain(&g.writing).find(|w| w.path == path).map(|w| w.bytes.clone())
    }
}

static SAVER: OnceLock<Option<Arc<Saver>>> = OnceLock::new();

/// Saves in the background. Without a thread (the system would not start one) it is written here and now.
pub fn save(w: Write) {
    let saver = SAVER.get_or_init(|| {
        Saver::start(to_disk).inspect_err(|e| log::warn!("no thread to save with, so the window waits: {e}")).ok()
    });
    match saver {
        Some(s) => s.save(w),
        None => {
            to_disk(&w);
        }
    }
}

pub struct Receipt(std::sync::mpsc::Receiver<bool>);

impl Receipt {
    pub fn failed() -> Self {
        Self(std::sync::mpsc::channel().1)
    }
}

/// Only the network worker waits. A timeout or failed write aborts delivery.
pub fn before_send(receipts: impl IntoIterator<Item = Receipt>) -> Result<(), sb_core::CoreError> {
    for receipt in receipts {
        if receipt.0.recv_timeout(QUIT_WAIT) != Ok(true) {
            // Use the same definite refusal as other failures before dispatch.
            return Err(sb_core::CoreError::Server {
                status: 409,
                message: "Couldn’t save the request. Nothing was sent.".into(),
            });
        }
    }
    Ok(())
}

pub fn tracked(w: Write) -> Receipt {
    match SAVER.get_or_init(|| Saver::start(to_disk).ok()) {
        Some(s) => s.tracked(w),
        None => Receipt::failed(),
    }
}

pub fn remove_if(path: &Path, current: impl Fn() -> bool) {
    if let Some(saver) = SAVER.get_or_init(|| Saver::start(to_disk).ok()) {
        saver.remove_if(path, current);
    }
}

/// Use the queued version first. Stream from disk so a malformed file need not fit in memory.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    match SAVER.get().and_then(Option::as_ref).and_then(|s| s.unwritten(path)) {
        Some(bytes) => serde_json::from_slice(&bytes?).ok(),
        None => serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(path).ok()?)).ok(),
    }
}

/// Waits at most `limit` for what was saved to reach the disk.
pub fn wait(limit: Duration) {
    if let Some(Some(s)) = SAVER.get()
        && !s.wait(limit)
    {
        log::warn!("the disk is slow: went on without the last save");
    }
}

/// The app is quitting, or another copy of it is about to start: everything saved so far is written before this
/// returns, and so is everything saved after it.
pub fn finish() -> bool {
    if let Some(Some(s)) = SAVER.get()
        && !s.finish()
    {
        log::warn!("the disk is slow: quitting without the last save");
        return false;
    }
    true
}

/// The restart `finish` was called for failed and the app stays open: saves are in the background again.
pub fn stay() {
    if let Some(Some(s)) = SAVER.get() {
        s.stay();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const LONG: Duration = Duration::from_secs(20);

    fn put(path: &str, text: &str, force: bool) -> Write {
        Write { path: path.into(), bytes: Some(text.into()), bak: durable::Bak::None, force }
    }

    /// A saver whose disk is stuck until told to go on: says what it starts to write, and waits.
    fn slow() -> (Arc<Saver>, mpsc::Receiver<Write>, mpsc::Sender<()>) {
        let (started_tx, started) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let s = Saver::start(move |w| {
            let _ = started_tx.send(w.clone());
            let _ = go_rx.recv();
            true
        })
        .unwrap();
        (s, started, go)
    }

    #[test]
    fn saving_does_not_wait_for_the_disk_and_the_last_one_wins() {
        let (s, started, go) = slow();
        s.save(put("a", "1", true));
        assert_eq!(started.recv_timeout(LONG).unwrap(), put("a", "1", true));
        // the disk is stuck in the first write; each of these returns at once
        s.save(put("a", "2", true));
        s.save(put("a", "3", false));
        s.save(put("b", "1", false));
        assert_eq!(s.unwritten(Path::new("a")), Some(Some(b"3".to_vec())), "read back as last saved");
        assert_eq!(s.unwritten(Path::new("c")), None);
        assert!(!s.wait(Duration::from_millis(20)), "not on disk yet");
        for _ in 0..3 {
            go.send(()).unwrap();
        }
        assert!(s.wait(LONG));
        // the middle one is skipped, and what the person asked for stays asked for
        assert_eq!(started.try_iter().collect::<Vec<_>>(), [put("a", "3", true), put("b", "1", false)]);
        assert_eq!(s.unwritten(Path::new("a")), None);
    }

    /// Asks for these writes while the disk is stuck: all of them go out, in this order.
    fn all_go_out(writes: [Write; 3]) {
        let (s, started, go) = slow();
        s.save(put("other", "", false));
        started.recv_timeout(LONG).unwrap();
        for w in &writes {
            s.save(w.clone());
        }
        let last = &writes[2];
        assert_eq!(s.unwritten(&last.path), Some(last.bytes.clone()), "read back as last saved");
        for _ in 0..4 {
            go.send(()).unwrap();
        }
        assert!(s.wait(LONG));
        assert_eq!(started.try_iter().collect::<Vec<_>>(), writes);
    }

    #[test]
    fn a_sent_message_is_in_the_settings_before_the_box_is_empty() {
        let set = |t| put("settings", t, false);
        all_go_out([set("the message"), put("typed", "", false), set("the message, and a new width")]);
    }

    #[test]
    fn a_refused_message_is_in_the_box_before_the_settings_drop_it() {
        let typed = |t| put("typed", t, false);
        all_go_out([typed("the message"), put("settings", "", false), typed("the message and more")]);
    }

    #[test]
    fn a_quit_waits_for_the_last_write_and_for_those_after_it() {
        let (s, started, go) = slow();
        s.save(put("a", "1", true));
        let (done_tx, done) = mpsc::channel();
        let s2 = s.clone();
        std::thread::spawn(move || {
            assert!(s2.finish());
            done_tx.send("finished").unwrap();
            s2.save(put("a", "closing", true)); // a window that saves as it closes
            done_tx.send("saved").unwrap();
        });
        started.recv_timeout(LONG).unwrap();
        assert!(done.recv_timeout(Duration::from_millis(50)).is_err(), "still writing");
        go.send(()).unwrap();
        assert_eq!(done.recv_timeout(LONG).unwrap(), "finished");
        started.recv_timeout(LONG).unwrap();
        assert!(done.recv_timeout(Duration::from_millis(50)).is_err(), "this one is waited for too");
        go.send(()).unwrap();
        assert_eq!(done.recv_timeout(LONG).unwrap(), "saved");
    }

    #[test]
    fn a_restart_that_failed_leaves_saving_in_the_background() {
        let (s, started, go) = slow();
        assert!(s.finish());
        s.stay();
        let (done_tx, done) = mpsc::channel();
        let s2 = s.clone();
        std::thread::spawn(move || {
            s2.save(put("a", "1", true));
            let _ = done_tx.send(());
        });
        started.recv_timeout(LONG).unwrap();
        // the disk is stuck in that write, and the window goes on
        let waited = done.recv_timeout(QUIT_WAIT / 2).is_err();
        go.send(()).unwrap();
        assert!(!waited, "the save waited for the disk");
        assert!(s.wait(LONG));
    }

    #[test]
    fn a_retry_cannot_erase_an_edit_during_the_read() {
        let (s, started, go) = slow();
        let calls = std::cell::Cell::new(0);
        s.remove_if(Path::new("draft"), || {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                s.save(put("draft", "new edit", false));
                return true;
            }
            false
        });
        assert_eq!(calls.get(), 2);
        assert_eq!(started.recv_timeout(LONG).unwrap(), put("draft", "new edit", false));
        go.send(()).unwrap();
        assert!(s.wait(LONG));
        assert!(started.try_recv().is_err());
    }

    #[test]
    fn files_are_written_and_removed() {
        let dir = crate::testdir::path("sb-save");
        let p = dir.join("x.json");
        let s = Saver::start(to_disk).unwrap();
        s.save(Write { path: p.clone(), bytes: Some(b"{}".to_vec()), bak: durable::Bak::Fresh, force: true });
        assert!(s.wait(LONG));
        assert_eq!(std::fs::read(&p).unwrap(), b"{}");
        assert_eq!(std::fs::read(dir.join("x.json.bak")).unwrap(), b"{}");
        s.save(Write { path: p.clone(), bytes: None, bak: durable::Bak::None, force: false });
        assert!(s.wait(LONG));
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tracked_save_returns_before_disk_and_reports_the_exact_write() {
        let (s, started, go) = slow();
        let receipt = s.tracked(put("receipt", "pending-id", true));
        started.recv_timeout(LONG).unwrap();
        s.save(put("receipt", "later", true));
        assert!(receipt.0.try_recv().is_err());
        go.send(()).unwrap();
        assert!(before_send([receipt]).is_ok());
        go.send(()).unwrap();
        let failed = Saver::start(|_| false).unwrap();
        let result = before_send([failed.tracked(put("receipt", "pending-id", true))]);
        assert!(matches!(sb_core::talk::outcome(&result), sb_core::talk::Outcome::Refused(_)));
    }
}
