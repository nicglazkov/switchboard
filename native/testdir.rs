//! Temp folders for the tests of every crate here. Each crate takes this file in with `#[path]`, for its tests only.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The folders one test asked for. A test runs on a thread of its own, and this goes when that thread ends: also after
/// a failed test, and after the test's tokio runtime has stopped. (A guard in the test itself would go before the
/// runtime, and a task that still runs could make the folder again.)
struct Mine(RefCell<Vec<PathBuf>>);

thread_local! {
    static MINE: Mine = const { Mine(RefCell::new(Vec::new())) };
}

impl Drop for Mine {
    fn drop(&mut self) {
        for p in self.0.borrow().iter() {
            remove(p);
        }
    }
}

/// Tries for a moment: a program the test started may still write there, and Windows keeps a file that is open.
/// A folder that stays is no reason to fail a test.
fn remove(p: &Path) {
    for _ in 0..40 {
        let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        if !p.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A path in the temp folder that nothing has yet. What the test puts there is deleted when the test ends. Call it on
/// the test's own thread.
pub fn path(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("{tag}-{}-{n}", std::process::id()));
    remove(&p); // (a killed run with the same process id)
    MINE.with(|m| m.0.borrow_mut().push(p.clone()));
    p
}
