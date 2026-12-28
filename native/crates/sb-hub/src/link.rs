//! Live node links: the `/node` WebSocket a paired machine keeps open to the hub. The server's RPCs go over it
//! (`/internal/rpc/<machine>`), and so do terminals, each on its own channel. A machine with a link needs no SSH.

use crate::link_proto::{self, FromNode, ToNode};
use crate::pty::TermIo;
use axum::extract::ws::Message;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc, oneshot};

/// Output chunks a terminal may have waiting for its viewer before the hub gives up on that viewer.
const CHAN_BACKLOG: usize = 1024;
/// ... and the most bytes: a node sends chunks of some tens of KB, but a message on a link may be 4 MiB, and 1024
/// of those from a node gone wrong would be 4 GiB held for one terminal.
const CHAN_BYTES: usize = 16 << 20;
/// Bytes one terminal may have waiting to go out on a link: a paste waits for room past this.
const LANE_BYTES: usize = 1 << 20;
/// ... and all the terminals of one computer together.
const INPUT_BYTES: usize = 32 << 20;
/// Requests waiting to go out on a link, in bytes: more of them wait for room, for as long as they may take.
const REQUEST_BYTES: usize = 16 << 20;

#[derive(Debug, Clone, Default)]
pub struct Info {
    pub version: String,
    pub os: String,
    pub label: String,
}

struct Chan {
    out: mpsc::Sender<Vec<u8>>,
    exit: Option<oneshot::Sender<Option<i64>>>,
    /// The sizes of the chunks still waiting in `out`, oldest first, and their sum.
    sizes: std::collections::VecDeque<usize>,
    waiting: usize,
}

impl Chan {
    /// Queues one chunk of output. False when the viewer is too far behind to take it: too many chunks waiting,
    /// or more than `max_bytes` with this one.
    fn push(&mut self, data: &[u8], max_bytes: usize) -> bool {
        // what the viewer has read since the last chunk no longer waits
        let queued = self.out.max_capacity() - self.out.capacity();
        while self.sizes.len() > queued {
            self.waiting -= self.sizes.pop_front().unwrap_or(0);
        }
        if self.waiting + data.len() > max_bytes {
            return false;
        }
        match self.out.try_send(data.to_vec()) {
            Ok(()) => {
                self.sizes.push_back(data.len());
                self.waiting += data.len();
                true
            }
            Err(mpsc::error::TrySendError::Full(_)) => false,
            Err(mpsc::error::TrySendError::Closed(_)) => true, // the viewer left; the terminal is on its way out
        }
    }
}

/// What one terminal has waiting to go out.
#[derive(Default)]
struct Lane {
    open: Option<Message>,
    /// The last size asked for. Older ones that had not gone out yet are of no use to anybody.
    size: Option<(u16, u16)>,
    input: VecDeque<Message>,
    bytes: usize,
    close: bool,
}

/// What waits to go out on a link. Requests and each terminal wait in lines of their own that take turns, so a
/// paste in one terminal holds up neither the others nor the requests.
#[derive(Default)]
struct Waiting {
    requests: VecDeque<(Option<u64>, tokio::time::Instant, tokio::time::Instant, Message)>,
    request_bytes: usize,
    lanes: HashMap<u32, Lane>,
    /// The terminals with something waiting, next one first.
    turns: VecDeque<u32>,
    input_bytes: usize,
    /// The last message sent was a request: a terminal is next, if one waits.
    request_was_last: bool,
    shut: bool,
}

/// A message's size on the link.
fn size_of(m: &Message) -> usize {
    match m {
        Message::Text(t) => t.len(),
        Message::Binary(b) => b.len(),
        _ => 0,
    }
}

// Keep the existing wire field for older nodes. The final three seconds
// belong to the reply, not to a fresh helper timeout.
fn remaining(m: Message, until: tokio::time::Instant) -> Message {
    let left = until.saturating_duration_since(tokio::time::Instant::now());
    let seconds = left.as_secs().saturating_sub(3) + u64::from(left.subsec_nanos() != 0);
    if let Message::Text(t) = &m
        && let Ok(ToNode::Rpc { id, req, timeout }) = serde_json::from_str(t.as_str())
        && seconds < timeout
    {
        return Message::Text(link_proto::encode(&ToNode::Rpc { id, req, timeout: seconds.max(1) }).into());
    }
    m
}

impl Waiting {
    /// Terminal `ch`'s line, with its turn taken.
    fn lane(&mut self, ch: u32) -> &mut Lane {
        if !self.turns.contains(&ch) {
            self.turns.push_back(ch);
        }
        self.lanes.entry(ch).or_default()
    }

    /// Queues a piece of input unless there is no room for it. (One piece always fits in an empty line.)
    fn input(&mut self, ch: u32, m: Message) -> Result<(), Message> {
        let (n, has) = (size_of(&m), self.lanes.get(&ch).map_or(0, |l| l.bytes));
        if (has > 0 && has + n > LANE_BYTES) || (self.input_bytes > 0 && self.input_bytes + n > INPUT_BYTES) {
            return Err(m);
        }
        self.input_bytes += n;
        let lane = self.lane(ch);
        lane.bytes += n;
        lane.input.push_back(m);
        Ok(())
    }

    fn request(
        &mut self,
        id: Option<u64>,
        began: tokio::time::Instant,
        until: tokio::time::Instant,
        m: Message,
    ) -> Result<(), Message> {
        if self.request_bytes > 0 && self.request_bytes + size_of(&m) > REQUEST_BYTES {
            return Err(m);
        }
        self.request_bytes += size_of(&m);
        self.requests.push_back((id, began, until, m));
        Ok(())
    }

    /// Terminal `ch` is over: nothing more goes out for it.
    fn forget(&mut self, ch: u32) {
        if let Some(l) = self.lanes.remove(&ch) {
            self.input_bytes -= l.bytes;
            self.turns.retain(|c| *c != ch);
        }
    }

    /// The next message to send.
    #[cfg(test)]
    fn next(&mut self) -> Option<Message> {
        self.next_live(|_| true)
    }

    fn next_live(&mut self, live_rpc: impl Fn(u64) -> bool) -> Option<Message> {
        if !self.request_was_last || self.turns.is_empty() {
            while let Some((id, began, until, m)) = self.requests.pop_front() {
                self.request_bytes -= size_of(&m);
                if let Some(id) = id
                    && !live_rpc(id)
                {
                    continue;
                }
                // A stalled link must not start an action once its helper budget is gone
                // (the final 3 seconds of `until` belong to the reply, not a fresh start).
                let now = tokio::time::Instant::now();
                let still_live = if id.is_some() { now + Duration::from_secs(3) < until } else { now < until };
                if still_live {
                    self.request_was_last = true;
                    return Some(if began.elapsed().as_secs() == 0 { m } else { remaining(m, until) });
                }
            }
        }
        self.request_was_last = false;
        let ch = self.turns.pop_front()?;
        let lane = self.lanes.get_mut(&ch)?;
        let text = |m: &ToNode| Message::Text(link_proto::encode(m).into());
        let m = if let Some(m) = lane.open.take() {
            m
        } else if let Some((cols, rows)) = lane.size.take() {
            text(&ToNode::TermResize { ch, cols, rows })
        } else if let Some(m) = lane.input.pop_front() {
            lane.bytes -= size_of(&m);
            self.input_bytes -= size_of(&m);
            m
        } else {
            lane.close = false;
            text(&ToNode::TermClose { ch })
        };
        if lane.size.is_some() || !lane.input.is_empty() || lane.close {
            self.turns.push_back(ch);
        } else {
            self.lanes.remove(&ch);
        }
        Some(m)
    }
}

pub struct Link {
    pub name: String,
    pub since: u64,
    era: u64,
    info: Mutex<Info>,
    waiting: Mutex<Waiting>,
    /// Told when something waits to go out.
    ready: Notify,
    /// Told when something went out, so there is room again.
    room: Notify,
    rpcs: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    chans: Mutex<HashMap<u32, Chan>>,
    next: AtomicU64,
    /// Told when the hub ends the link itself (a newer link, or the machine was unpaired).
    pub closing: Notify,
    close_with: Mutex<Option<(u16, String)>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RpcError {
    /// The link closed before the answer came.
    Gone,
    Timeout,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// A disconnected HTTP client can drop the future even before the request has room to queue.
struct PendingRpc<'a>(&'a Link, u64);

impl Drop for PendingRpc<'_> {
    fn drop(&mut self) {
        lock(&self.0.rpcs).remove(&self.1);
    }
}

impl Link {
    pub fn new(name: &str, era: u64, since: u64) -> Link {
        Link {
            name: name.into(),
            since,
            era,
            info: Mutex::new(Info::default()),
            waiting: Mutex::new(Waiting::default()),
            ready: Notify::new(),
            room: Notify::new(),
            rpcs: Mutex::new(HashMap::new()),
            chans: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            closing: Notify::new(),
            close_with: Mutex::new(None),
        }
    }

    /// End the link from the hub's side with this close code and reason.
    pub fn close(&self, code: u16, reason: &str) {
        *lock(&self.close_with) = Some((code, reason.into()));
        self.closing.notify_one();
    }

    pub fn close_reason(&self) -> (u16, String) {
        lock(&self.close_with).clone().unwrap_or((1000, String::new()))
    }

    pub fn info(&self) -> Info {
        lock(&self.info).clone()
    }

    /// The next message to send on this link, once there is one. None when the link is over.
    pub async fn next_out(&self) -> Option<Message> {
        loop {
            {
                let mut w = lock(&self.waiting);
                if w.shut {
                    return None;
                }
                let before = w.request_bytes;
                let next = w.next_live(|id| lock(&self.rpcs).contains_key(&id));
                if next.is_some() || w.request_bytes < before {
                    self.room.notify_waiters();
                }
                if next.is_some() {
                    return next;
                }
            }
            // (one task sends, and a notice given while it is not waiting is kept for it)
            self.ready.notified().await;
        }
    }

    #[cfg(test)]
    pub fn try_next_out(&self) -> Option<Message> {
        lock(&self.waiting).next()
    }

    /// Changes what is waiting. False when the link is over, and nothing is queued then.
    fn queue(&self, f: impl FnOnce(&mut Waiting)) -> bool {
        let mut w = lock(&self.waiting);
        if w.shut {
            return false;
        }
        f(&mut w);
        drop(w);
        self.ready.notify_one();
        true
    }

    /// Queues `m` with `put`, waiting for as long as there is no room. False when the link, or what `m` is for, is
    /// over.
    async fn queue_when_room(
        &self,
        mut m: Message,
        put: impl Fn(&mut Waiting, Message) -> Result<(), Message>,
        wanted: impl Fn() -> bool,
    ) -> bool {
        loop {
            let room = self.room.notified();
            tokio::pin!(room);
            room.as_mut().enable(); // (before the look, so room made right after it is not missed)
            if !wanted() {
                return false;
            }
            let mut full = None;
            if !self.queue(|w| full = put(w, m).err()) {
                return false;
            }
            match full {
                None => return true,
                Some(back) => m = back,
            }
            room.await;
        }
    }

    /// Run `sb.py rpc` on the machine and return its JSON answer.
    pub async fn rpc(&self, req: Value, timeout: Duration) -> Result<Value, RpcError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.rpcs).insert(id, tx);
        let _pending = PendingRpc(self, id);
        let m = Message::Text(link_proto::encode(&ToNode::Rpc { id, req, timeout: timeout.as_secs().max(1) }).into());
        let began = tokio::time::Instant::now();
        let until = began + timeout + Duration::from_secs(3);
        let answer = async {
            if !self.queue_when_room(m, |w, m| w.request(Some(id), began, until, m), || true).await {
                return None;
            }
            rx.await.ok()
        };
        // the node enforces the timeout on sb.py; a little more here covers the trip
        match tokio::time::timeout_at(until, answer).await {
            Ok(Some(v)) => Ok(v),
            Ok(None) => Err(RpcError::Gone),
            Err(_) => Err(RpcError::Timeout),
        }
    }

    /// A terminal on the machine: `claude attach <bg>` in a PTY there. Output and the exit code come back in the
    /// same shape a local PTY gives, so the relay does not care which kind it has.
    pub fn open_term(self: &Arc<Self>, bg: &str, cols: u16, rows: u16) -> (NodeTerm, TermIo) {
        let ch = (self.next.fetch_add(1, Ordering::Relaxed) & 0xffff_ffff) as u32;
        let (out_tx, out_rx) = mpsc::channel(CHAN_BACKLOG);
        let (exit_tx, exit_rx) = oneshot::channel();
        let chan = Chan { out: out_tx, exit: Some(exit_tx), sizes: Default::default(), waiting: 0 };
        lock(&self.chans).insert(ch, chan);
        let open = Message::Text(link_proto::encode(&ToNode::TermOpen { ch, bg: bg.into(), cols, rows }).into());
        if !self.queue(|w| w.lane(ch).open = Some(open)) {
            self.end_chan(ch, Some(255));
        }
        (NodeTerm { link: self.clone(), ch, cut: AtomicBool::new(false) }, TermIo { output: out_rx, exited: exit_rx })
    }

    fn end_chan(&self, ch: u32, code: Option<i64>) -> bool {
        let Some(mut c) = lock(&self.chans).remove(&ch) else { return false };
        if let Some(e) = c.exit.take() {
            let _ = e.send(code);
        }
        true // dropping `c.out` ends the viewer's output once it has read everything before it
    }

    pub fn on_text(&self, text: &str) {
        match serde_json::from_str::<FromNode>(text) {
            Ok(FromNode::Hello { version, os, label }) => {
                let clip = |s: String, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
                *lock(&self.info) = Info { version: clip(version, 32), os: clip(os, 16), label: clip(label, 40) };
            }
            Ok(FromNode::RpcResult { id, res }) => {
                if let Some(tx) = lock(&self.rpcs).remove(&id) {
                    let _ = tx.send(res);
                }
            }
            Ok(FromNode::TermExit { ch, code }) => {
                self.end_chan(ch, code);
                self.queue(|w| w.forget(ch));
                self.room.notify_waiters();
            }
            Err(_) => {} // a newer node's message
        }
    }

    pub fn on_binary(&self, b: &[u8]) {
        let Some((ch, data)) = link_proto::unframe(b) else { return };
        let full = lock(&self.chans).get_mut(&ch).is_some_and(|c| !c.push(data, CHAN_BYTES));
        if full {
            // the viewer stopped reading; never stall the whole link (and every other terminal) for one of them
            crate::server::log(format!("node {}: terminal {ch} fell behind, closing it", self.name));
            self.end_chan(ch, None);
            self.queue(|w| w.lane(ch).close = true);
            self.room.notify_waiters();
        }
    }

    /// The link is gone: every waiting RPC fails and every terminal on it ends.
    pub fn shut(&self) {
        *lock(&self.waiting) = Waiting { shut: true, ..Waiting::default() };
        lock(&self.rpcs).clear();
        let chans: Vec<u32> = lock(&self.chans).keys().copied().collect();
        for ch in chans {
            self.end_chan(ch, Some(255));
        }
        self.ready.notify_one();
        self.room.notify_waiters();
    }

    pub fn terminals(&self) -> usize {
        lock(&self.chans).len()
    }
}

/// One terminal carried on a link. Dropping it hangs up there (Claude Code detaches; the session keeps running).
pub struct NodeTerm {
    link: Arc<Link>,
    ch: u32,
    /// The hub ended this terminal itself (input fell behind or got stuck), so the node still has to be told.
    cut: AtomicBool,
}

impl NodeTerm {
    /// Writes, waiting while this terminal has enough waiting already (a big paste): each piece is queued once
    /// there is room. False if the terminal ended, or there was no room for `INPUT_PATIENCE` (then the terminal is
    /// ended).
    pub async fn write_all(&self, bytes: &[u8]) -> bool {
        for piece in bytes.chunks(crate::pty::INPUT_PIECE) {
            let m = Message::Binary(link_proto::frame(self.ch, piece).into());
            let open = || lock(&self.link.chans).contains_key(&self.ch);
            let sent = self.link.queue_when_room(m, |w, m| w.input(self.ch, m), open);
            match tokio::time::timeout(crate::pty::INPUT_PATIENCE, sent).await {
                Ok(true) => {}
                Ok(false) => return false,
                Err(_) => {
                    crate::server::log(format!(
                        "node {}: terminal {} input stuck, closing it",
                        self.link.name, self.ch
                    ));
                    self.cut();
                    return false;
                }
            }
        }
        true
    }

    fn cut(&self) {
        if self.link.end_chan(self.ch, None) {
            self.cut.store(true, Ordering::Relaxed);
            self.link.queue(|w| w.forget(self.ch)); // it took no more: what still waits is not sent either
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if lock(&self.link.chans).contains_key(&self.ch) {
            self.link.queue(|w| w.lane(self.ch).size = Some((cols, rows)));
        }
    }
}

impl Drop for NodeTerm {
    fn drop(&mut self) {
        // Tell the node unless it ended the terminal itself. That includes a terminal the hub already ended
        // (input fell behind or got stuck): otherwise the PTY there keeps `claude attach` running for nobody.
        if self.link.end_chan(self.ch, None) || self.cut.load(Ordering::Relaxed) {
            self.link.queue(|w| w.lane(self.ch).close = true);
        }
    }
}

/// Every live link, one per machine.
#[derive(Default)]
pub struct Links {
    map: Mutex<HashMap<String, Arc<Link>>>,
    era: AtomicU64,
}

impl Links {
    pub fn next_era(&self) -> u64 {
        self.era.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Make `link` the machine's link; the one it replaces (if any) is told to close.
    pub fn insert(&self, link: Arc<Link>) {
        if let Some(old) = lock(&self.map).insert(link.name.clone(), link) {
            old.close(link_proto::CLOSE_REPLACED, "A newer link for this computer took over.");
        }
    }

    /// Take `link` out, unless a newer one already took its place.
    pub fn remove(&self, link: &Link) {
        let mut m = lock(&self.map);
        if m.get(&link.name).is_some_and(|l| l.era == link.era) {
            m.remove(&link.name);
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<Link>> {
        lock(&self.map).get(name).cloned()
    }

    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(m: Message) -> ToNode {
        let Message::Text(t) = m else { panic!("not a message: {m:?}") };
        serde_json::from_str(t.as_str()).unwrap()
    }

    /// Everything that waits, in the order it goes out.
    async fn drain(link: &Link) -> Vec<Message> {
        let mut out = vec![];
        while let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(50), link.next_out()).await {
            out.push(m);
        }
        out
    }

    #[tokio::test]
    async fn queued_time_is_deducted_from_the_wire_timeout() {
        let rpc = ToNode::Rpc { id: 4, req: serde_json::json!({"job":"0123456789ab"}), timeout: 60 };
        let m = Message::Text(link_proto::encode(&rpc).into());
        let sent = remaining(m, tokio::time::Instant::now() + Duration::from_secs(10));
        let ToNode::Rpc { id, req, timeout } = text(sent) else { panic!() };
        assert_eq!((id, timeout), (4, 7));
        assert_eq!(req["job"], "0123456789ab");
    }

    #[tokio::test]
    async fn a_stalled_link_skips_expired_actions_and_keeps_the_next_request() {
        let mut w = Waiting::default();
        let now = tokio::time::Instant::now();
        w.request(None, now, now, Message::Text("expired".into())).unwrap();
        assert!(w.next().is_none());
        assert_eq!(w.request_bytes, 0);
        w.request(Some(1), now, now + Duration::from_secs(2), Message::Text("only-margin".into())).unwrap();
        assert!(w.next().is_none());
        assert_eq!(w.request_bytes, 0);
        w.request(None, now, now, Message::Text("expired".into())).unwrap();
        w.request(Some(2), now, now + Duration::from_secs(60), Message::Text("cancelled".into())).unwrap();
        w.request(Some(3), now, now + Duration::from_secs(60), Message::Text("live".into())).unwrap();
        assert!(matches!(w.next_live(|id| id == 3), Some(Message::Text(t)) if t.as_str() == "live"));
        assert_eq!(w.request_bytes, 0);
    }

    #[tokio::test]
    async fn cancelling_a_request_waiting_for_room_releases_its_reply_slot() {
        let link = Link::new("lab", 1, 0);
        lock(&link.waiting).request_bytes = REQUEST_BYTES;
        let mut call = Box::pin(link.rpc(serde_json::json!({}), Duration::from_secs(5)));
        tokio::select! {
            biased;
            _ = &mut call => panic!("no room to send"),
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(lock(&link.rpcs).len(), 1);
        drop(call);
        assert!(lock(&link.rpcs).is_empty());
    }

    #[tokio::test]
    async fn a_paste_holds_up_neither_sizes_nor_requests_nor_new_terminals() {
        let link = Arc::new(Link::new("lab", 1, 0));
        let (term, _io) = link.open_term("c03ef0d9", 80, 24);
        let term = Arc::new(term);
        assert!(matches!(text(link.next_out().await.unwrap()), ToNode::TermOpen { ch: 1, .. }));
        // the machine takes nothing while 5 MB are pasted: one terminal's share waits here, and no more
        let paste = tokio::spawn({
            let term = term.clone();
            async move { term.write_all(&vec![b'x'; 5_000_000]).await }
        });
        while lock(&link.waiting).input_bytes + crate::pty::INPUT_PIECE < LANE_BYTES {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(lock(&link.waiting).input_bytes <= LANE_BYTES);
        term.resize(100, 30);
        term.resize(120, 40);
        let ask = tokio::spawn({
            let link = link.clone();
            async move { link.rpc(serde_json::json!({"verb": "list"}), Duration::from_secs(5)).await }
        });
        while lock(&link.waiting).requests.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let (_other, _io2) = link.open_term("c03ef0da", 80, 24);
        assert_eq!(link.terminals(), 2, "the new one is open");
        let mut first = vec![];
        for _ in 0..4 {
            if let m @ Message::Text(_) = link.next_out().await.unwrap() {
                first.push(text(m));
            }
        }
        assert!(matches!(first[0], ToNode::Rpc { .. }), "{first:?}");
        assert_eq!(first[1], ToNode::TermResize { ch: 1, cols: 120, rows: 40 }, "only the last size");
        assert!(matches!(first[2], ToNode::TermOpen { .. }), "{first:?}");
        let ToNode::Rpc { id, .. } = first[0] else { unreachable!() };
        link.on_text(&link_proto::encode(&FromNode::RpcResult { id, res: serde_json::json!({"ok": true}) }));
        assert!(ask.await.unwrap().is_ok());
        // and the paste arrives whole
        let mut bytes = 0;
        while bytes < 5_000_000 - 2 * crate::pty::INPUT_PIECE {
            if let Message::Binary(b) = link.next_out().await.unwrap() {
                bytes += b.len() - 4;
            }
        }
        assert!(paste.await.unwrap());
        assert_eq!(link.terminals(), 2);
    }

    #[tokio::test]
    async fn what_waits_for_one_computer_has_a_limit() {
        let mut w = Waiting::default();
        let piece = || Message::Binary(vec![0u8; crate::pty::INPUT_PIECE].into());
        for ch in 0..100 {
            while w.input(ch, piece()).is_ok() {}
            assert!(w.lanes.get(&ch).is_none_or(|l| l.bytes <= LANE_BYTES));
        }
        assert!(w.input_bytes <= INPUT_BYTES && w.input_bytes + crate::pty::INPUT_PIECE > INPUT_BYTES);
        let big = || Message::Text("x".repeat(3 << 20).into());
        let until = tokio::time::Instant::now() + Duration::from_secs(60);
        while w.request(None, tokio::time::Instant::now(), until, big()).is_ok() {}
        assert!(w.request_bytes <= REQUEST_BYTES);
        // it is all counted out again
        while w.next().is_some() {}
        assert_eq!((w.input_bytes, w.request_bytes, w.lanes.len(), w.turns.len()), (0, 0, 0, 0));
    }

    #[tokio::test]
    async fn a_terminal_that_ends_leaves_nothing_waiting_but_its_hang_up() {
        let link = Arc::new(Link::new("lab", 1, 0));
        // closed by its viewer: what was typed before that still goes out, then the hang-up
        let (term, _io) = link.open_term("c03ef0d9", 80, 24);
        assert!(term.write_all(b"typed").await);
        drop(term);
        let out = drain(&link).await;
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(matches!(&out[1], Message::Binary(_)));
        assert_eq!(text(out[2].clone()), ToNode::TermClose { ch: 1 });
        // cut by the hub because it was stuck: only the hang-up
        let (term, _io) = link.open_term("c03ef0d9", 80, 24);
        assert!(term.write_all(b"typed").await);
        term.cut();
        assert_eq!(link.terminals(), 0);
        drop(term);
        let out = drain(&link).await;
        assert_eq!(out.into_iter().map(text).collect::<Vec<_>>(), [ToNode::TermClose { ch: 2 }]);
        // ended there: nothing at all, and a paste that waits stops waiting
        let (term, _io) = link.open_term("c03ef0d9", 80, 24);
        let paste = tokio::spawn(async move { term.write_all(&vec![b'x'; 3 << 20]).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        link.on_text(&link_proto::encode(&FromNode::TermExit { ch: 3, code: Some(0) }));
        assert!(!paste.await.unwrap());
        assert!(drain(&link).await.is_empty());
        // the link is over: so is everything on it
        let (term, _io) = link.open_term("c03ef0d9", 80, 24);
        link.shut();
        assert!(!term.write_all(b"x").await && link.next_out().await.is_none());
        let gone = link.rpc(serde_json::json!({}), Duration::from_secs(5)).await;
        assert_eq!(gone, Err(RpcError::Gone));
    }

    #[tokio::test]
    async fn output_waiting_for_a_viewer_is_limited_in_bytes_too() {
        let link = Arc::new(Link::new("lab", 1, 0));
        let (_term, mut io) = link.open_term("c03ef0d9", 80, 24);
        let ch = 1;
        // a node gone wrong: messages as large as a link takes, to a viewer that reads nothing
        let big = link_proto::frame(ch, &vec![b'x'; 4 << 20]);
        for _ in 0..3 {
            link.on_binary(&big);
        }
        assert_eq!(link.terminals(), 1, "12 MiB waiting is still under the limit");
        // the viewer reads one: there is room for one more, and no more than that
        assert_eq!(io.output.recv().await.map(|b| b.len()), Some(4 << 20));
        link.on_binary(&big);
        assert_eq!(link.terminals(), 1, "what was read no longer counts");
        link.on_binary(&link_proto::frame(ch, &vec![b'x'; 4 << 20]));
        link.on_binary(&link_proto::frame(ch, &[b'x'; 16]));
        assert_eq!(link.terminals(), 0, "past 16 MiB the terminal ends; the link and the hub's memory do not grow");
        // ordinary output, read as it comes, is never near it
        let (_term, mut io) = link.open_term("c03ef0d9", 80, 24);
        for _ in 0..2000 {
            link.on_binary(&link_proto::frame(2, &[b'y'; 32 << 10]));
            assert_eq!(io.output.recv().await.map(|b| b.len()), Some(32 << 10));
        }
        assert_eq!(link.terminals(), 1);
    }
}
