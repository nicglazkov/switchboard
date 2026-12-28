//! How many of the hub's requests this computer works on at once. Each one starts `sb.py`, so hundreds at a time
//! would slow down everything else here. What is over the limit waits in a short line, and what does not fit there,
//! or has waited too long, is answered `node_busy`: it was not started, so the server can send it again.

use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Stopping a chat (`busy` is asked before a stop) and letting a held message through: a line of their own, so
/// nothing slow is ahead of them. Terminals, and the answers typed there, are no requests and never wait.
const QUICK: [&str; 7] = ["asks", "answer", "stop", "dismiss", "budget_stop", "busy", "pass"];
/// The longest a request waits its turn, whatever its own time allows.
const PATIENCE: Duration = Duration::from_secs(5);

/// Two for each processor, and from 8 to 32.
pub(crate) fn at_once() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_mul(2).clamp(8, 32)
}

struct Lane {
    slots: Arc<Semaphore>,
    waiting: AtomicUsize,
    line: usize,
}

impl Lane {
    fn new(at_once: usize) -> Lane {
        Lane { slots: Arc::new(Semaphore::new(at_once)), waiting: AtomicUsize::new(0), line: at_once * 4 }
    }

    async fn enter(&self, patience: Duration) -> Option<OwnedSemaphorePermit> {
        if let Ok(p) = self.slots.clone().try_acquire_owned() {
            return Some(p);
        }
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= self.line {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        let got = tokio::time::timeout(patience, self.slots.clone().acquire_owned()).await;
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        got.ok()?.ok()
    }
}

pub(crate) struct Lanes {
    quick: Lane,
    rest: Lane,
}

impl Lanes {
    pub(crate) fn here() -> Lanes {
        Lanes::new(at_once())
    }

    pub(crate) fn new(at_once: usize) -> Lanes {
        Lanes { quick: Lane::new(at_once), rest: Lane::new(at_once) }
    }

    /// Waits for this request's turn. Ok: keep the permit while it runs. Err: the answer that says it did not start.
    pub(crate) fn quick(req: &Value) -> bool {
        req["verb"].as_str().is_some_and(|v| QUICK.contains(&v))
    }

    pub(crate) async fn enter(&self, req: &Value, timeout: u64) -> Result<OwnedSemaphorePermit, Value> {
        let quick = Self::quick(req);
        let lane = if quick { &self.quick } else { &self.rest };
        lane.enter(PATIENCE.min(Duration::from_secs(timeout) / 2)).await.ok_or_else(|| {
            json!({"ok": false, "node_busy": true, "error": "This computer is busy with other requests. Try again in a moment."})
        })
    }

    /// The link ended: nothing still in line may start.
    pub(crate) fn close(&self) {
        self.quick.slots.close();
        self.rest.slots.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_line_is_short_and_a_stop_is_never_behind_it() {
        let lanes = Arc::new(Lanes::new(2));
        let list = json!({"verb": "list"});
        let mut held = vec![lanes.enter(&list, 40).await.unwrap(), lanes.enter(&list, 40).await.unwrap()];
        let line: Vec<_> = (0..8)
            .map(|_| {
                let (l, r) = (lanes.clone(), list.clone());
                tokio::spawn(async move { l.enter(&r, 40).await.is_ok() })
            })
            .collect();
        tokio::task::yield_now().await;
        let t = tokio::time::Instant::now();
        assert_eq!(lanes.enter(&list, 40).await.unwrap_err()["node_busy"], true, "the line is full");
        for verb in QUICK {
            assert!(lanes.enter(&json!({"verb": verb}), 40).await.is_ok(), "{verb}");
        }
        assert_eq!(t.elapsed(), Duration::ZERO, "neither waited");
        held.pop(); // one is done: those in line get their turn, one after the other
        for one in line {
            assert!(one.await.unwrap());
        }
        // (one slot is still held) a request waits no longer than half its own time, and 5 seconds at most
        held.push(lanes.enter(&list, 40).await.unwrap());
        for (timeout, waited) in [(4, 2), (40, 5)] {
            let t = tokio::time::Instant::now();
            assert!(lanes.enter(&list, timeout).await.is_err());
            assert_eq!(t.elapsed().as_secs(), waited);
        }
        lanes.close();
        drop(held);
        assert!(lanes.enter(&list, 40).await.is_err(), "nothing starts after the link ended");
    }
}
