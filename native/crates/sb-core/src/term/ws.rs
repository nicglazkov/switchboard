//! One open terminal: a WebSocket to the hub on its own thread, so typing and output never wait on the UI or on
//! a refresh. The UI sends `ToHub` and awaits `FromHub` on async channels (any executor can await them).
//!
//! Protocol (spec v2 section 1, and the 2026-10-14 terminal pipeline): client -> hub binary = input bytes, text =
//! {"type":"resize"} (the size this viewer would like), {"type":"focus"} (this viewer sets the size now),
//! {"type":"redraw"} (send the screen again) and {"type":"ping"}; hub -> client binary = output, text = status, size
//! (the terminal's size: resize the grid here, in order with the output), owner, snapshot_begin and snapshot_end
//! (the screen as bytes for a fresh grid), exit, error, pong. Close 1000 after exit, 4401 bad or used ticket, 4403
//! bad origin, 4429 at the terminal limit.
//!
//! Output reaches the UI through a bounded channel: when the UI falls behind, this thread stops reading the socket,
//! and the hub, seeing this viewer fall behind, sends it the screen again once it catches up instead of every byte.
//! It goes on sending what is typed meanwhile: a busy screen never holds the keys back.
//!
//! A hub that stops answering shows within seconds, not at the next ping: typing into a silent link asks the hub
//! for a sign of life (`ASK_AFTER`), the UI hears `Quiet` if none comes (`QUIET_AFTER`), and the link counts as lost
//! after `GONE_AFTER`, so the tab comes back by itself. That goes for a paste too: what is sent waits in a queue
//! (`Outgoing`), so reading, these checks and a close never wait for it.

use std::cell::Cell;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, ready};
use std::thread;
use std::time::{Duration, Instant};

use async_tungstenite::tungstenite::client::IntoClientRequest;
use async_tungstenite::tungstenite::http::HeaderValue;
use async_tungstenite::tungstenite::protocol::CloseFrame;
use async_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use async_tungstenite::tungstenite::{Error as WsError, Message};
use futures_util::stream::FuturesUnordered;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde::Deserialize;
use smol::channel::{Receiver, Sender, bounded, unbounded};
use smol::io::{AsyncRead, AsyncWrite};
use smol::{Async, Timer};

use crate::keys::{HttpNode, NodeControl};

/// How often the client pings, and how long silence may last before the connection counts as lost.
pub const PING_EVERY: Duration = Duration::from_secs(20);
pub const SILENCE: Duration = Duration::from_secs(50);
const DIAL: Duration = Duration::from_secs(8);
/// With more than one address, the next is tried this long after the one before, without waiting for it to fail.
const NEXT_ADDR: Duration = Duration::from_millis(250);
/// The WebSocket handshake after the TCP connection is up (shorter in tests, which wait for it).
const HANDSHAKE: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_secs(10) };
/// Events waiting for the UI before this thread stops reading the socket.
pub const UI_BACKLOG: usize = 256;
/// Typing when the hub has said nothing for this long asks it for a sign of life (a ping).
const ASK_AFTER: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(1) };
/// Asked and still silent for this long: the UI is told (`Quiet`), so the tab can say the server is not answering.
pub const QUIET_AFTER: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(3) };
/// Asked and still silent for this long: the link is lost. A big paste into a slow program can keep the hub busy for
/// a while, so this is well past anything a working hub takes.
pub const GONE_AFTER: Duration = if cfg!(test) { Duration::from_millis(700) } else { Duration::from_secs(12) };
/// With all of it out, the hub gets at most this long to close its end.
const CLOSE_ANSWER: Duration = Duration::from_secs(12);
/// While the UI is behind, how often this thread looks for room again.
const ROOM_EVERY: Duration = Duration::from_millis(5);
/// Input goes out in frames of at most this much (the hub takes frames up to 1 MiB).
pub const INPUT_FRAME: usize = 64 * 1024;
/// In a big paste the hub is asked for a sign of life after this many frames. Its answers show it is still taking the
/// paste, however much of it the system holds.
const ASK_EVERY: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToHub {
    Input(Vec<u8>),
    /// Input too, and `Pasted` comes back once the hub has taken all of it.
    Paste(Vec<u8>),
    /// The size this viewer would like. The grid here changes only when the hub's `Size` comes back.
    Resize {
        cols: u16,
        rows: u16,
    },
    /// This viewer has focus: the terminal takes its size.
    Focus,
    /// Send the screen again (a snapshot).
    Redraw,
    /// Detach: close the socket. The session keeps running on its machine.
    Close,
    /// End the link now, without what hasn't gone out yet: a new one takes its place, and text from both would mix.
    Cut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromHub {
    /// The WebSocket is up; the hub's own status follows.
    Connected,
    /// The hub's status: "connecting" (ssh is starting) or "open".
    Status(String),
    Data(Vec<u8>),
    /// The hub has taken all of one `Paste` (one each, in order).
    Pasted,
    /// Ctrl+C threw away input that was still waiting to go in (a terminal on this computer only).
    CutOff,
    /// A local terminal write failed. A prefix may already have reached the shell.
    InputFailed,
    /// The terminal's size from here on: output after this is drawn at it.
    Size {
        cols: u16,
        rows: u16,
    },
    /// Whether this viewer sets the size (it had focus or typed last). Only the one that does answers the program's
    /// questions (cursor position, colors), so it never gets two answers.
    Owner(bool),
    /// The screen follows as output, for a fresh grid, until `SnapshotEnd`.
    SnapshotBegin,
    SnapshotEnd,
    /// `claude attach` ended (the user detached, or the session stopped).
    Exit {
        code: Option<i64>,
        note: Option<String>,
    },
    Error(String),
    /// The hub has not answered what was typed for `QUIET_AFTER` (true), or it answers again (false).
    Quiet(bool),
    /// Always last, exactly once.
    Closed(Closed),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// 1000: a normal close, after exit.
    Normal,
    /// The client closed it (Close).
    ByClient,
    /// 4401: the ticket was bad, used or expired.
    Ticket,
    /// 4403: the hub refused this origin.
    Origin,
    /// 4429: the hub is at its terminal limit.
    Limit,
    /// The connection dropped or went silent.
    Lost(String),
    /// It never connected.
    Failed(String),
}

impl Closed {
    pub fn from_code(code: u16, reason: &str) -> Closed {
        match code {
            1000 => Closed::Normal,
            4401 => Closed::Ticket,
            4403 => Closed::Origin,
            4429 => Closed::Limit,
            _ if reason.is_empty() => Closed::Lost(format!("The connection closed ({code}).")),
            _ => Closed::Lost(reason.to_string()),
        }
    }

    /// A sentence for the Detached card.
    pub fn message(&self) -> String {
        match self {
            Closed::Normal | Closed::ByClient => "Detached. The chat keeps running.".into(),
            Closed::Ticket => "The terminal ticket expired or was already used.".into(),
            Closed::Origin => "The terminal hub refused this app.".into(),
            Closed::Limit => "Too many terminals are open. Close one and try again.".into(),
            Closed::Lost(m) | Closed::Failed(m) => m.clone(),
        }
    }
}

/// The two ends the UI holds. Dropping `tx` closes the connection.
pub struct Conn {
    pub tx: Sender<ToHub>,
    pub rx: Receiver<FromHub>,
}

#[derive(Deserialize)]
struct Control {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    owner: Option<bool>,
}

/// A hub text frame as an event (None for pong and anything unknown).
pub fn parse_control(text: &str) -> Option<FromHub> {
    let c: Control = serde_json::from_str(text).ok()?;
    match c.kind.as_str() {
        "status" => Some(FromHub::Status(c.state.unwrap_or_default())),
        "exit" => Some(FromHub::Exit { code: c.code, note: c.note }),
        "error" => Some(FromHub::Error(c.error.unwrap_or_else(|| "The terminal hub reported an error.".into()))),
        "size" => match (c.cols, c.rows) {
            (Some(cols), Some(rows)) if cols > 0 && rows > 0 => Some(FromHub::Size { cols, rows }),
            _ => None,
        },
        "owner" => Some(FromHub::Owner(c.owner.unwrap_or(false))),
        "snapshot_begin" => Some(FromHub::SnapshotBegin),
        "snapshot_end" => Some(FromHub::SnapshotEnd),
        _ => None,
    }
}

pub fn resize_frame(cols: u16, rows: u16) -> String {
    format!(r#"{{"type":"resize","cols":{cols},"rows":{rows}}}"#)
}

pub const PING_FRAME: &str = r#"{"type":"ping"}"#;
pub const FOCUS_FRAME: &str = r#"{"type":"focus"}"#;
pub const REDRAW_FRAME: &str = r#"{"type":"redraw"}"#;

/// "ws://host:port/path" -> (host, port). Only plain ws: the hub is on the LAN or Tailscale.
pub fn host_port(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("ws://")?;
    let hostport = rest.split(['/', '?']).next()?;
    if let Some(v6) = hostport.strip_prefix('[') {
        let (h, tail) = v6.split_once(']')?;
        let port = tail.strip_prefix(':').map(|p| p.parse().ok()).unwrap_or(Some(80))?;
        return Some((h.to_string(), port));
    }
    match hostport.rsplit_once(':') {
        Some((h, p)) => Some((h.to_string(), p.parse().ok()?)),
        None => Some((hostport.to_string(), 80)),
    }
}

/// Opens the terminal at `url` (a ticket URL with cols and rows) on a new thread.
/// `private`: a tab opened to sign in, sign out, install or update, which is never recorded.
pub fn connect(url: String, user_agent: String, private: bool) -> Conn {
    let (to_tx, to_rx) = unbounded::<ToHub>();
    let (from_tx, from_rx) = bounded::<FromHub>(UI_BACKLOG);
    let spawned = thread::Builder::new().name("sb-term-ws".into()).spawn({
        let from_tx = from_tx.clone();
        move || {
            // (a test's own hub is on a port of its own too, and nobody there asks the node of the computer it runs on)
            let node = || HttpNode::local().status().ok();
            let url = if cfg!(test) { url } else { crate::keys::hub_here(url, node) };
            let mut rec = super::rec::Recorder::from_env("term", private);
            if let Some(r) = rec.as_mut() {
                // the size the hub was asked for, not the ticket
                let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
                let keep: Vec<&str> = q.split('&').filter(|p| !p.starts_with("t=")).collect();
                r.frame(super::rec::Kind::Note, format!("connect {}", keep.join("&")).as_bytes());
            }
            let end = smol::block_on(run(&url, &user_agent, to_rx, &from_tx, &mut rec));
            if let Some(r) = rec.as_mut() {
                r.frame(super::rec::Kind::Note, format!("closed {end:?}").as_bytes());
            }
            // always last: wait for room rather than lose it
            let _ = smol::block_on(from_tx.send(FromHub::Closed(end)));
        }
    });
    if let Err(e) = spawned {
        let _ = from_tx.try_send(FromHub::Closed(Closed::Failed(format!(
            "Couldn't start the terminal. {e} Check the connection and try again."
        ))));
    }
    Conn { tx: to_tx, rx: from_rx }
}

enum Ev {
    Out(Option<ToHub>),
    In(Option<Result<Message, WsError>>),
    Tick,
    /// The UI was behind: time to look for room again.
    Room,
    /// One message is out.
    Sent(Result<(), WsError>),
}

/// Asking a silent hub for a sign of life: when it was asked, how many answers are still to come, and whether the UI
/// has been told it is quiet.
#[derive(Default)]
struct Ask {
    since: Option<Instant>,
    owed: usize,
    told: bool,
}

/// The TCP connection, noting when it last took something to send.
struct Noted {
    tcp: Async<TcpStream>,
    took: Rc<Cell<Instant>>,
    /// Ending it throws away what the system still holds to send. Otherwise that would go out once the network is
    /// back, next to what the tab's new link sends.
    cut: Rc<Cell<bool>>,
}

impl Drop for Noted {
    fn drop(&mut self) {
        if self.cut.get() {
            let _ = socket2::SockRef::from(self.tcp.get_ref()).set_linger(Some(Duration::ZERO));
        }
    }
}

impl AsyncRead for Noted {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut [u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.tcp).poll_read(cx, buf)
    }
}

impl AsyncWrite for Noted {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let n = ready!(Pin::new(&mut self.tcp).poll_write(cx, buf))?;
        self.took.set(Instant::now());
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.tcp).poll_close(cx)
    }
}

/// What waits to be sent, in order.
struct Outgoing {
    queue: VecDeque<Message>,
    /// The front one is handed over and not all of it is out yet.
    flushing: bool,
    /// Something typed is among it.
    typed: bool,
    /// When the queue last went from empty to not.
    since: Instant,
}

impl Outgoing {
    fn push(&mut self, m: Message) {
        if self.is_empty() {
            self.since = Instant::now();
        }
        self.queue.push_back(m);
    }

    fn is_empty(&self) -> bool {
        self.queue.is_empty() && !self.flushing
    }

    /// Sends the next one. Dropped halfway, the next call goes on where it was. With nothing to send it never ends.
    async fn send_next<S: Sink<Message, Error = WsError> + Unpin>(&mut self, sink: &mut S) -> Result<(), WsError> {
        poll_fn(|cx| {
            if !self.flushing {
                if self.queue.is_empty() {
                    return Poll::Pending;
                }
                ready!(sink.poll_ready_unpin(cx))?;
                if let Some(m) = self.queue.pop_front() {
                    self.flushing = true;
                    sink.start_send_unpin(m)?;
                }
            }
            ready!(sink.poll_flush_unpin(cx))?;
            self.flushing = false;
            Poll::Ready(Ok(()))
        })
        .await
    }
}

/// Reads what comes and shows each to `seen`, until the stream ends. It lets others run after each, so a hub that
/// never stops sending can't hold back a timer beside it.
async fn throw_away<S>(stream: &mut S, seen: impl Fn(&Message))
where
    S: Stream<Item = Result<Message, WsError>> + Unpin,
{
    while let Some(Ok(m)) = stream.next().await {
        seen(&m);
        smol::future::yield_now().await;
    }
}

async fn dial(host: &str, port: u16) -> Result<Async<TcpStream>, String> {
    let unreachable = || {
        format!(
            "Couldn't reach the terminal hub at {host}:{port}. Check your home computer's connection and try again."
        )
    };
    let addrs: Vec<SocketAddr> = smol::net::resolve((host, port)).await.map_err(|_| unreachable())?;
    let stream = dial_any(&addrs).await.ok_or_else(unreachable)?;
    let _ = stream.get_ref().set_nodelay(true);
    Ok(stream)
}

/// The addresses in the order to try them: IPv6 and IPv4 taking turns, starting with the family listed first, so an
/// unreachable IPv6 address listed first does not keep a working IPv4 one waiting.
fn dial_order(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    let Some(first) = addrs.first() else { return Vec::new() };
    let (same, other): (Vec<SocketAddr>, Vec<SocketAddr>) =
        addrs.iter().copied().partition(|a| a.is_ipv6() == first.is_ipv6());
    let mut out = Vec::with_capacity(addrs.len());
    let (mut a, mut b) = (same.into_iter(), other.into_iter());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return out,
            (x, y) => out.extend(x.into_iter().chain(y)),
        }
    }
}

/// Connects to the first address that answers, each tried `NEXT_ADDR` after the one before, within `DIAL`.
async fn dial_any(addrs: &[SocketAddr]) -> Option<Async<TcpStream>> {
    let mut tries: FuturesUnordered<_> = dial_order(addrs)
        .into_iter()
        .enumerate()
        .map(|(i, addr)| async move {
            Timer::after(NEXT_ADDR * i as u32).await;
            Async::<TcpStream>::connect(addr).await
        })
        .collect();
    let first = async {
        while let Some(res) = tries.next().await {
            if let Ok(stream) = res {
                return Some(stream);
            }
        }
        None
    };
    let timeout = async {
        Timer::after(DIAL).await;
        None
    };
    smol::future::or(first, timeout).await
}

async fn run(
    url: &str,
    user_agent: &str,
    to_rx: Receiver<ToHub>,
    from_tx: &Sender<FromHub>,
    rec: &mut Option<super::rec::Recorder>,
) -> Closed {
    use super::rec::Kind;
    let mut note = |k: Kind, b: &[u8]| {
        if let Some(r) = rec.as_mut() {
            r.frame(k, b);
        }
    };
    let Some((host, port)) = host_port(url) else {
        return Closed::Failed(
            "Switchboard doesn't support this terminal address. Reopen the terminal from the board.".into(),
        );
    };
    let stream = match dial(&host, port).await {
        Ok(s) => s,
        Err(m) => return Closed::Failed(m),
    };
    let mut req = match url.into_client_request() {
        Ok(r) => r,
        Err(_) => {
            return Closed::Failed("The terminal address is invalid. Close this tab and open a new terminal.".into());
        }
    };
    if let Ok(v) = HeaderValue::from_str(user_agent) {
        req.headers_mut().insert("User-Agent", v);
    }
    // a proxy or a stuck hub can take the connection and never answer: give up rather than wait in Dial for good
    let took = Rc::new(Cell::new(Instant::now()));
    let cut = Rc::new(Cell::new(false));
    let stream = Noted { tcp: stream, took: took.clone(), cut: cut.clone() };
    let handshake = async { Some(async_tungstenite::client_async(req, stream).await) };
    let timeout = async {
        Timer::after(HANDSHAKE).await;
        None
    };
    let Some(answer) = smol::future::or(handshake, timeout).await else {
        return Closed::Failed(format!(
            "The terminal hub at {host}:{port} didn't respond. Check the home computer and try again."
        ));
    };
    let ws = match answer {
        Ok((ws, _)) => ws,
        Err(WsError::Http(r)) => {
            let status = r.status().as_u16();
            return match status {
                401 => Closed::Ticket,
                403 => Closed::Origin,
                429 => Closed::Limit,
                _ => Closed::Failed(format!("The terminal hub said no ({status}).")),
            };
        }
        Err(_) => {
            return Closed::Failed(format!(
                "The terminal hub at {host}:{port} didn't respond. Check the home computer and try again."
            ));
        }
    };
    let _ = from_tx.send(FromHub::Connected).await;
    let (mut sink, mut stream) = ws.split();
    let mut last_in = Instant::now();
    let mut next_ping = Instant::now() + PING_EVERY;
    let mut ask = Ask::default();
    let mut out = Outgoing { queue: VecDeque::new(), flushing: false, typed: false, since: Instant::now() };
    // The hub answers every ping, in order. A paste is all there once the ping sent behind it is answered.
    let (mut pings, mut pongs) = (0_u64, 0_u64);
    let mut pastes: VecDeque<u64> = VecDeque::new();
    // when the last of something typed went out: until then the hub had reason to say nothing
    let mut busy_until = last_in;
    // What the UI had no room for (one event, or `Quiet(false)` and the event that ended the silence). While it
    // waits, the socket is not read (the hub sees this viewer fall behind), but typing, pings and a close still go
    // out: nothing here waits on the UI.
    let mut held: VecDeque<FromHub> = VecDeque::new();
    let lost = || {
        cut.set(true);
        Closed::Lost("The connection to the terminal hub dropped.".into())
    };
    loop {
        // since when the hub has owed a sign of life: it takes nothing of what waits to be sent, or hasn't answered
        let silent_since = |ask: &Ask, out: &Outgoing, last_in: Instant| {
            if out.is_empty() { ask.since } else { Some(out.since.max(took.get()).max(last_in)) }
        };
        let look = if ask.told { GONE_AFTER } else { QUIET_AFTER };
        let wake = silent_since(&ask, &out, last_in).map_or(next_ping, |t| (t + look).min(next_ping));
        let waiting = !held.is_empty();
        // sending and reading take turns: neither holds the other back
        let traffic = smol::future::race(async { Ev::Sent(out.send_next(&mut sink).await) }, async {
            if waiting {
                Timer::after(ROOM_EVERY).await;
                Ev::Room
            } else {
                Ev::In(stream.next().await)
            }
        });
        let ev = smol::future::or(
            async { Ev::Out(to_rx.recv().await.ok()) },
            smol::future::or(traffic, async {
                Timer::at(wake).await;
                Ev::Tick
            }),
        )
        .await;
        match ev {
            Ev::Out(Some(ToHub::Cut)) => {
                cut.set(true);
                return Closed::ByClient;
            }
            Ev::Out(None) | Ev::Out(Some(ToHub::Close)) => {
                let frame = CloseFrame { code: CloseCode::Normal, reason: "detach".into() };
                let progress = Cell::new(Instant::now());
                let all_out = Cell::new(None::<Instant>);
                let send = async {
                    // what was typed or pasted just before still goes, however slowly the hub takes it
                    while !out.is_empty() {
                        if out.send_next(&mut sink).await.is_err() {
                            return;
                        }
                    }
                    if sink.close(Some(frame)).await.is_ok() {
                        progress.set(Instant::now());
                        all_out.set(Some(Instant::now()));
                        std::future::pending::<()>().await;
                    }
                };
                // Reading goes on until the hub closes: with output left unread, the system would drop the connection
                // and what it still holds of the paste.
                let read = throw_away(&mut stream, |m| {
                    // output alone doesn't show that the hub takes anything
                    if all_out.get().is_some() || is_pong(m) {
                        progress.set(Instant::now());
                    }
                });
                // As patient as an open tab: on a slow link the end of a paste and its Enter are still on their way, and
                // nobody waits for this thread.
                let stuck = async {
                    loop {
                        let until = progress.get().max(took.get()) + GONE_AFTER;
                        let now = Instant::now();
                        if now >= until || all_out.get().is_some_and(|t| now >= t + CLOSE_ANSWER) {
                            return;
                        }
                        Timer::at(until).await;
                    }
                };
                smol::future::or(send, smol::future::or(read, stuck)).await;
                return Closed::ByClient;
            }
            Ev::Out(Some(typed @ (ToHub::Input(_) | ToHub::Paste(_)))) => {
                let (bytes, paste) = match typed {
                    ToHub::Paste(b) => (b, true),
                    ToHub::Input(b) => (b, false),
                    _ => continue,
                };
                // a big paste goes in pieces; the hub takes each as fast as the machine reads it
                for (i, piece) in bytes.chunks(INPUT_FRAME).enumerate() {
                    note(Kind::Input, piece);
                    if i > 0 && i % ASK_EVERY == 0 {
                        out.push(Message::text(PING_FRAME));
                        pings += 1;
                        ask.owed += 1;
                    }
                    out.push(Message::binary(piece.to_vec()));
                }
                if paste {
                    out.push(Message::text(PING_FRAME));
                    pings += 1;
                    ask.owed += 1;
                    pastes.push_back(pings);
                }
                out.typed = true;
            }
            Ev::Sent(Err(_)) => return lost(),
            Ev::Sent(Ok(())) => {
                let now = Instant::now();
                if out.is_empty() {
                    // typed into a silent link: is the hub there? (Not while the UI is behind: its answer would wait
                    // unread, and the silence would be this side's.)
                    if out.typed && ask.owed == 0 && held.is_empty() && last_in.elapsed() > ASK_AFTER {
                        out.push(Message::text(PING_FRAME));
                        pings += 1;
                        ask.owed = 1;
                    } else if ask.owed > 0 && ask.since.is_none() && held.is_empty() {
                        ask.since = Some(now);
                    }
                    if std::mem::take(&mut out.typed) {
                        busy_until = now;
                    }
                }
                if ask.told && ask.since.is_none() {
                    ask.told = false; // it takes what is sent again
                    hand(from_tx, FromHub::Quiet(false), &mut held);
                }
            }
            Ev::Out(Some(control @ (ToHub::Resize { .. } | ToHub::Focus | ToHub::Redraw))) => {
                let text = match control {
                    ToHub::Resize { cols, rows } => resize_frame(cols, rows),
                    ToHub::Focus => FOCUS_FRAME.to_string(),
                    _ => REDRAW_FRAME.to_string(),
                };
                note(Kind::TextOut, text.as_bytes());
                out.push(Message::text(text));
            }
            Ev::Room => {
                room(from_tx, &mut held);
                if held.is_empty() {
                    // the silence was the UI's, not the hub's
                    last_in = Instant::now();
                }
            }
            Ev::Tick => {
                let now = Instant::now();
                if !held.is_empty() {
                    // not reading the socket: nothing to judge the hub by
                    ask = Ask::default();
                    out.since = now;
                    next_ping = now + PING_EVERY;
                    continue;
                }
                if let Some(since) = silent_since(&ask, &out, last_in) {
                    let silent = now.saturating_duration_since(since);
                    if silent >= GONE_AFTER {
                        cut.set(true);
                        return Closed::Lost("The terminal hub stopped answering.".into());
                    }
                    if silent >= QUIET_AFTER && !ask.told {
                        ask.told = true;
                        let _ = from_tx.try_send(FromHub::Quiet(true));
                    }
                }
                if now >= next_ping {
                    next_ping = now + PING_EVERY;
                    if out.is_empty() {
                        if last_in.max(busy_until).elapsed() > SILENCE {
                            cut.set(true);
                            return Closed::Lost("The terminal hub stopped answering.".into());
                        }
                        out.push(Message::text(PING_FRAME));
                        pings += 1;
                    }
                }
            }
            Ev::In(None) | Ev::In(Some(Err(_))) => return lost(),
            Ev::In(Some(Ok(msg))) => {
                last_in = Instant::now();
                let was = std::mem::take(&mut ask);
                if was.told {
                    hand(from_tx, FromHub::Quiet(false), &mut held);
                }
                if is_pong(&msg) {
                    pongs += 1;
                    while pastes.front().is_some_and(|n| *n <= pongs) {
                        pastes.pop_front();
                        hand(from_tx, FromHub::Pasted, &mut held);
                    }
                    if was.owed > 1 {
                        // it has more of the paste to take, and to answer for
                        ask.owed = was.owed - 1;
                        ask.since = out.is_empty().then_some(last_in);
                    }
                }
                let ev = match msg {
                    Message::Binary(b) => {
                        note(Kind::Out, &b);
                        Some(FromHub::Data(b.to_vec()))
                    }
                    Message::Text(t) => {
                        note(Kind::TextIn, t.as_bytes());
                        parse_control(t.as_str())
                    }
                    Message::Close(frame) => {
                        // what the UI had no room for comes first
                        for ev in held.drain(..) {
                            let _ = from_tx.send(ev).await;
                        }
                        return match frame {
                            Some(f) => Closed::from_code(u16::from(f.code), f.reason.as_str()),
                            None => Closed::Normal,
                        };
                    }
                    _ => None,
                };
                if let Some(ev) = ev {
                    hand(from_tx, ev, &mut held);
                }
            }
        }
    }
}

fn is_pong(m: &Message) -> bool {
    matches!(m, Message::Text(t) if serde_json::from_str::<Control>(t.as_str()).is_ok_and(|c| c.kind == "pong"))
}

/// Hands the UI an event, or keeps it in `held` (after what already waits there) when the UI has no room for it yet.
fn hand(from_tx: &Sender<FromHub>, ev: FromHub, held: &mut VecDeque<FromHub>) {
    if !held.is_empty() {
        held.push_back(ev);
    } else if let Err(smol::channel::TrySendError::Full(ev)) = from_tx.try_send(ev) {
        held.push_back(ev);
    }
}

/// Hands the UI what waits in `held`, in order, as far as it has room.
fn room(from_tx: &Sender<FromHub>, held: &mut VecDeque<FromHub>) {
    while let Some(ev) = held.pop_front() {
        match from_tx.try_send(ev) {
            Ok(()) => {}
            Err(smol::channel::TrySendError::Full(ev)) => {
                held.push_front(ev);
                return;
            }
            // the UI is gone: nothing to keep
            Err(smol::channel::TrySendError::Closed(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn connect(url: String, user_agent: String) -> Conn {
        super::connect(url, user_agent, false)
    }

    #[test]
    fn only_a_pong_acknowledges_a_paste() {
        assert!(is_pong(&Message::text(r#"{"type": "pong"}"#)));
        assert!(!is_pong(&Message::text(r#"{"type":"error","error":"pong"}"#)));
        assert!(!is_pong(&Message::text(r#"{"type":"pong""#)));
    }

    #[test]
    fn controls() {
        assert_eq!(parse_control(r#"{"type":"status","state":"open"}"#), Some(FromHub::Status("open".into())));
        assert_eq!(
            parse_control(r#"{"type":"exit","code":0,"note":"Detached. The chat keeps running."}"#),
            Some(FromHub::Exit { code: Some(0), note: Some("Detached. The chat keeps running.".into()) })
        );
        assert_eq!(
            parse_control(r#"{"type":"error","error":"ssh failed"}"#),
            Some(FromHub::Error("ssh failed".into()))
        );
        assert_eq!(parse_control(r#"{"type":"pong"}"#), None);
        assert_eq!(parse_control("nope"), None);
        assert_eq!(resize_frame(120, 36), r#"{"type":"resize","cols":120,"rows":36}"#);
        assert_eq!(
            parse_control(r#"{"type":"size","cols":100,"rows":30}"#),
            Some(FromHub::Size { cols: 100, rows: 30 })
        );
        assert_eq!(parse_control(r#"{"type":"size","cols":0,"rows":30}"#), None);
        assert_eq!(parse_control(r#"{"type":"size"}"#), None);
        assert_eq!(parse_control(r#"{"type":"owner","owner":true}"#), Some(FromHub::Owner(true)));
        assert_eq!(parse_control(r#"{"type":"snapshot_begin"}"#), Some(FromHub::SnapshotBegin));
        assert_eq!(parse_control(r#"{"type":"snapshot_end"}"#), Some(FromHub::SnapshotEnd));
        assert_eq!(Closed::from_code(4429, ""), Closed::Limit);
        assert_eq!(Closed::from_code(4401, "bad ticket"), Closed::Ticket);
        assert_eq!(Closed::from_code(1011, ""), Closed::Lost("The connection closed (1011).".into()));
    }

    #[test]
    fn addresses() {
        assert_eq!(host_port("ws://192.0.2.10:8132/term?t=x"), Some(("192.0.2.10".into(), 8132)));
        assert_eq!(host_port("ws://hub/term"), Some(("hub".into(), 80)));
        assert_eq!(host_port("ws://[fd7a::1]:8132/term"), Some(("fd7a::1".into(), 8132)));
        assert_eq!(host_port("wss://x:1/"), None);
    }

    /// A hub in a thread: sends status, echoes input as output, answers a resize with its size, then exits.
    fn fake_hub(close_code: Option<u16>) -> (String, thread::JoinHandle<Vec<String>>) {
        use async_tungstenite::tungstenite::accept;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ws = accept(s).unwrap();
            let mut seen = Vec::new();
            if let Some(code) = close_code {
                let _ = ws.close(Some(CloseFrame { code: CloseCode::from(code), reason: "".into() }));
                let _ = ws.flush();
                while ws.read().is_ok() {}
                return seen;
            }
            // A client that detaches at once may already be gone here.
            for state in ["connecting", "open"] {
                if ws.send(Message::text(format!(r#"{{"type":"status","state":"{state}"}}"#))).is_err() {
                    return seen;
                }
            }
            loop {
                match ws.read() {
                    Ok(Message::Binary(b)) => {
                        let s = String::from_utf8_lossy(&b).to_string();
                        seen.push(format!("in:{s}"));
                        ws.send(Message::binary(format!("echo:{s}").into_bytes())).unwrap();
                        if s == "q" {
                            ws.send(Message::text(
                                r#"{"type":"exit","code":0,"note":"Detached. The chat keeps running."}"#,
                            ))
                            .unwrap();
                            ws.close(Some(CloseFrame { code: CloseCode::Normal, reason: "".into() })).unwrap();
                        }
                    }
                    Ok(Message::Text(t)) => seen.push(format!("text:{t}")),
                    Ok(Message::Close(_)) => {
                        let _ = ws.flush();
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            seen
        });
        (format!("ws://127.0.0.1:{port}/term?t=abc&cols=80&rows=24"), h)
    }

    fn collect(rx: &Receiver<FromHub>) -> Vec<FromHub> {
        collect_wait(rx, Duration::from_secs(5))
    }

    fn collect_wait(rx: &Receiver<FromHub>, patience: Duration) -> Vec<FromHub> {
        let mut out = Vec::new();
        loop {
            match smol::block_on(async {
                smol::future::or(async { rx.recv().await.ok() }, async {
                    Timer::after(patience).await;
                    None
                })
                .await
            }) {
                Some(ev) => {
                    let end = matches!(ev, FromHub::Closed(_));
                    out.push(ev);
                    if end {
                        return out;
                    }
                }
                None => return out,
            }
        }
    }

    #[test]
    fn talks_the_protocol() {
        let (url, hub) = fake_hub(None);
        let c = connect(url, "SwitchboardDesktop/test".into());
        c.tx.try_send(ToHub::Resize { cols: 100, rows: 30 }).unwrap();
        c.tx.try_send(ToHub::Focus).unwrap();
        c.tx.try_send(ToHub::Redraw).unwrap();
        c.tx.try_send(ToHub::Input(b"ls\r".to_vec())).unwrap();
        c.tx.try_send(ToHub::Input(b"q".to_vec())).unwrap();
        let evs = collect(&c.rx);
        assert_eq!(evs.first(), Some(&FromHub::Connected));
        assert!(evs.contains(&FromHub::Status("open".into())), "{evs:?}");
        assert!(evs.contains(&FromHub::Data(b"echo:ls\r".to_vec())), "{evs:?}");
        assert!(
            evs.contains(&FromHub::Exit { code: Some(0), note: Some("Detached. The chat keeps running.".into()) }),
            "{evs:?}"
        );
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Normal)));
        let seen = hub.join().unwrap();
        assert_eq!(seen[0], r#"text:{"type":"resize","cols":100,"rows":30}"#);
        assert_eq!(seen[1], r#"text:{"type":"focus"}"#);
        assert_eq!(seen[2], r#"text:{"type":"redraw"}"#);
        assert_eq!(seen[3], "in:ls\r");
    }

    #[test]
    fn a_big_paste_goes_in_pieces_and_a_slow_ui_holds_the_socket() {
        let (url, hub) = fake_hub(None);
        let c = connect(url, "t".into());
        let paste = vec![b'p'; INPUT_FRAME * 2 + 10];
        c.tx.try_send(ToHub::Input(paste)).unwrap();
        c.tx.try_send(ToHub::Input(b"q".to_vec())).unwrap();
        // nobody reads for a while: the channel fills to its bound and the thread waits, losing nothing
        thread::sleep(Duration::from_millis(300));
        assert!(c.rx.len() <= UI_BACKLOG);
        let evs = collect(&c.rx);
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Normal)), "{evs:?}");
        let seen = hub.join().unwrap();
        let ins: Vec<usize> = seen.iter().filter(|s| s.starts_with("in:p")).map(|s| s.len() - 3).collect();
        assert_eq!(ins, vec![INPUT_FRAME, INPUT_FRAME, 10]);
    }

    /// More than the system holds for a connection, on both ends together.
    const HUGE: usize = 32 << 20;

    #[test]
    fn a_hub_that_stops_reading_during_a_paste_is_given_up() {
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let (url, hub) = hub_that(move |ws| {
            let _ = wait.recv();
            drop(ws);
        });
        let c = connect(url, "t".into());
        let start = Instant::now();
        c.tx.try_send(ToHub::Input(vec![b'p'; HUGE])).unwrap();
        let evs = collect(&c.rx);
        assert!(evs.contains(&FromHub::Quiet(true)), "{evs:?}");
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Lost("The terminal hub stopped answering.".into()))));
        let took = start.elapsed();
        assert!(took >= GONE_AFTER && took < GONE_AFTER * 4, "{took:?}");
        drop(stop);
        hub.join().unwrap();
    }

    #[test]
    fn a_tab_closes_and_goes_on_reading_during_a_stuck_paste() {
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let (url, hub) = hub_that(move |mut ws| {
            // says something now and then, so the link is alive, and takes nothing
            while wait.recv_timeout(QUIET_AFTER / 4).is_err_and(|e| e == std::sync::mpsc::RecvTimeoutError::Timeout) {
                if ws.send(Message::binary(b"tick".to_vec())).is_err() {
                    return;
                }
            }
        });
        let c = connect(url, "t".into());
        c.tx.try_send(ToHub::Input(vec![b'p'; HUGE])).unwrap();
        thread::sleep(GONE_AFTER * 2);
        let seen: Vec<FromHub> = std::iter::from_fn(|| c.rx.try_recv().ok()).collect();
        assert!(seen.iter().filter(|e| matches!(e, FromHub::Data(_))).count() > 5, "{seen:?}");
        assert!(!seen.iter().any(|e| matches!(e, FromHub::Closed(_))), "{seen:?}");
        let start = Instant::now();
        c.tx.try_send(ToHub::Close).unwrap();
        assert_eq!(collect(&c.rx).last(), Some(&FromHub::Closed(Closed::ByClient)));
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
        drop(stop);
        hub.join().unwrap();
    }

    #[test]
    fn a_tab_closed_during_a_paste_still_sends_all_of_it() {
        let (url, hub) = hub_that(|mut ws| {
            let mut got = 0;
            while let Ok(m) = ws.read() {
                if let Message::Binary(b) = m {
                    got += b.len();
                    thread::sleep(Duration::from_millis(8));
                    let _ = ws.send(Message::binary(b"output".to_vec()));
                }
            }
            got
        });
        let c = connect(url, "t".into());
        let start = Instant::now();
        c.tx.try_send(ToHub::Input(vec![b'p'; HUGE])).unwrap();
        c.tx.try_send(ToHub::Close).unwrap();
        assert_eq!(hub.join().unwrap(), HUGE);
        assert!(start.elapsed() > GONE_AFTER * 2, "not slow enough to say anything");
        assert_eq!(collect(&c.rx).last(), Some(&FromHub::Closed(Closed::ByClient)));
    }

    #[test]
    fn a_link_cut_for_a_new_one_sends_nothing_more() {
        let (url, hub) = hub_that(|mut ws| {
            let (mut got, mut last) = (0, Vec::new());
            while let Ok(m) = ws.read() {
                if let Message::Binary(b) = m {
                    got += b.len();
                    last = b.to_vec();
                    thread::sleep(Duration::from_millis(8));
                }
            }
            (got, last)
        });
        let c = connect(url, "t".into());
        c.tx.try_send(ToHub::Paste(vec![b'p'; HUGE])).unwrap();
        c.tx.try_send(ToHub::Input(b"\r".to_vec())).unwrap();
        thread::sleep(Duration::from_millis(100));
        let start = Instant::now();
        c.tx.try_send(ToHub::Cut).unwrap();
        assert_eq!(collect(&c.rx).last(), Some(&FromHub::Closed(Closed::ByClient)));
        assert!(start.elapsed() < GONE_AFTER, "{:?}", start.elapsed());
        let (got, last) = hub.join().unwrap();
        assert!(got < HUGE && last != b"\r", "the rest of the paste and the Enter still came: {got}");
    }

    /// Takes input and answers pings until it has had `take` bytes, then stops for good.
    fn hub_taking(take: usize) -> (String, thread::JoinHandle<()>) {
        hub_that(move |mut ws| {
            let mut got = 0;
            while let Ok(m) = ws.read() {
                match m {
                    Message::Binary(b) => got += b.len(),
                    Message::Text(t) if t.as_str() == PING_FRAME => {
                        let _ = ws.send(Message::text(r#"{"type":"pong"}"#));
                    }
                    _ => {}
                }
                if got >= take {
                    return; // the link is gone
                }
            }
        })
    }

    fn pasted(evs: &[FromHub]) -> usize {
        evs.iter().filter(|e| **e == FromHub::Pasted).count()
    }

    #[test]
    fn a_link_lost_in_the_middle_of_a_paste_leaves_it_open() {
        let (url, hub) = hub_taking(3 << 20);
        let c = connect(url, "t".into());
        c.tx.try_send(ToHub::Paste(b"a short one".to_vec())).unwrap();
        c.tx.try_send(ToHub::Paste(vec![b'p'; HUGE])).unwrap();
        let evs = collect(&c.rx);
        assert!(matches!(evs.last(), Some(FromHub::Closed(Closed::Lost(_)))), "{evs:?}");
        assert_eq!(pasted(&evs), 1, "only the short one arrived");
        hub.join().unwrap();
    }

    #[test]
    fn a_paste_that_all_arrived_is_said_to_have() {
        let (url, hub) = hub_taking(usize::MAX);
        let c = connect(url, "t".into());
        c.tx.try_send(ToHub::Input(b"typed".to_vec())).unwrap();
        for n in [5, INPUT_FRAME * (ASK_EVERY * 2 + 1)] {
            c.tx.try_send(ToHub::Paste(vec![b'p'; n])).unwrap();
        }
        let start = Instant::now();
        let mut evs = Vec::new();
        while pasted(&evs) < 2 && start.elapsed() < Duration::from_secs(5) {
            evs.extend(c.rx.try_recv());
            thread::sleep(Duration::from_millis(1));
        }
        c.tx.try_send(ToHub::Close).unwrap();
        evs.extend(collect(&c.rx));
        assert_eq!(pasted(&evs), 2, "{evs:?}");
        hub.join().unwrap();
    }

    #[test]
    fn a_hub_that_never_stops_sending_leaves_time_for_others() {
        let mut endless = futures_util::stream::repeat_with(|| Ok(Message::binary(b"output".to_vec())));
        let start = Instant::now();
        // (the count ends it when it never lets go)
        let read = Cell::new(0_u64);
        let count = |_: &Message| {
            read.set(read.get() + 1);
            assert!(start.elapsed() < Duration::from_secs(5), "it never let go");
        };
        smol::block_on(smol::future::or(throw_away(&mut endless, count), async {
            Timer::after(Duration::from_millis(50)).await;
        }));
        assert!(read.get() > 0);
    }

    #[test]
    fn a_slow_hub_gets_the_whole_paste() {
        let size = 12 << 20;
        let (url, hub) = hub_that(move |mut ws| {
            let mut got = 0;
            while let Ok(m) = ws.read() {
                match m {
                    Message::Binary(b) => {
                        got += b.len();
                        thread::sleep(Duration::from_millis(15));
                        if got == size {
                            let _ = ws.close(Some(CloseFrame { code: CloseCode::Normal, reason: "".into() }));
                        }
                    }
                    Message::Text(t) if t.as_str() == PING_FRAME && got < size => {
                        let _ = ws.send(Message::text(r#"{"type":"pong"}"#));
                    }
                    _ => {}
                }
            }
            got
        });
        let c = connect(url, "t".into());
        c.tx.try_send(ToHub::Input(vec![b'p'; size])).unwrap();
        let evs = collect_wait(&c.rx, Duration::from_secs(60));
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Normal)), "{evs:?}");
        assert_eq!(hub.join().unwrap(), size);
    }

    #[test]
    fn close_codes_and_refusals() {
        let (url, hub) = fake_hub(Some(4429));
        let c = connect(url, "t".into());
        let evs = collect(&c.rx);
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Limit)), "{evs:?}");
        hub.join().unwrap();

        // Nothing listening: a clear failure, fast.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let c = connect(format!("ws://127.0.0.1:{port}/term?t=x"), "t".into());
        let evs = collect(&c.rx);
        assert_eq!(
            evs,
            vec![FromHub::Closed(Closed::Failed(format!(
                "Couldn't reach the terminal hub at 127.0.0.1:{port}. Check your home computer's connection and try again."
            )))]
        );
    }

    #[test]
    fn every_address_is_tried() {
        let v6 = |p: u16| SocketAddr::from(([0xfd7a_u16, 0, 0, 0, 0, 0, 0, 1], p));
        let v4 = |p: u16| SocketAddr::from(([192_u8, 0, 2, 1], p));
        assert_eq!(dial_order(&[v6(1), v6(2), v4(3), v4(4)]), vec![v6(1), v4(3), v6(2), v4(4)]);
        assert_eq!(dial_order(&[v4(3), v6(1)]), vec![v4(3), v6(1)]);
        assert!(dial_order(&[]).is_empty());

        // the first address goes nowhere, the second refuses: the third, which works, is reached
        let good = TcpListener::bind("127.0.0.1:0").unwrap();
        // Reserve the port without listening so a parallel test cannot claim it.
        let closed = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        closed.bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into()).unwrap();
        let refused = closed.local_addr().unwrap().as_socket().unwrap();
        let start = Instant::now();
        let got = smol::block_on(dial_any(&[v4(9), refused, good.local_addr().unwrap()]));
        let got = got.expect("the working address connects");
        assert_eq!(got.get_ref().peer_addr().unwrap(), good.local_addr().unwrap());
        assert!(start.elapsed() < DIAL, "{:?}", start.elapsed());
    }

    #[test]
    fn a_hub_that_never_answers_the_handshake_fails() {
        // takes the connection and says nothing
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            thread::sleep(HANDSHAKE * 3);
            drop(s);
        });
        let start = Instant::now();
        let c = connect(format!("ws://127.0.0.1:{port}/term?t=x"), "t".into());
        let evs = collect(&c.rx);
        assert_eq!(
            evs,
            vec![FromHub::Closed(Closed::Failed(format!(
                "The terminal hub at 127.0.0.1:{port} didn't respond. Check the home computer and try again."
            )))]
        );
        assert!(start.elapsed() < HANDSHAKE * 2, "{:?}", start.elapsed());
        h.join().unwrap();
    }

    /// A hub that opens the terminal, then does `then` with the socket.
    fn hub_that<T: Send + 'static>(
        then: impl FnOnce(async_tungstenite::tungstenite::WebSocket<std::net::TcpStream>) -> T + Send + 'static,
    ) -> (String, thread::JoinHandle<T>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            // a busy Mac can lose the reset of a link that was cut, and then nothing ever ends a read
            s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
            let mut ws = async_tungstenite::tungstenite::accept(s).unwrap();
            ws.send(Message::text(r#"{"type":"status","state":"open"}"#)).unwrap();
            then(ws)
        });
        (format!("ws://127.0.0.1:{port}/term?t=abc&cols=80&rows=24"), h)
    }

    #[test]
    fn typing_into_a_silent_hub_says_so_then_gives_the_link_up() {
        // takes what is typed and never says a word again
        let (url, hub) = hub_that(|mut ws| while ws.read().is_ok() {});
        let c = connect(url, "t".into());
        thread::sleep(ASK_AFTER * 3);
        let start = Instant::now();
        c.tx.try_send(ToHub::Input(b"hello".to_vec())).unwrap();
        let evs = collect(&c.rx);
        assert!(evs.contains(&FromHub::Quiet(true)), "{evs:?}");
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Lost("The terminal hub stopped answering.".into()))));
        let took = start.elapsed();
        assert!(took >= GONE_AFTER && took < GONE_AFTER * 3, "{took:?}");
        drop(c);
        hub.join().unwrap();
    }

    #[test]
    fn a_hub_that_answers_late_is_quiet_then_back() {
        // answers what is typed only after a while (a stall), then goes on as before
        let (url, hub) = hub_that(|mut ws| {
            let (mut pings, mut closing) = (0, false);
            loop {
                match ws.read() {
                    Ok(Message::Binary(b)) if b.as_ref() == b"q" => {
                        closing = true;
                        let _ = ws.close(Some(CloseFrame { code: CloseCode::Normal, reason: "".into() }));
                        let _ = ws.flush();
                    }
                    Ok(Message::Binary(_)) => {}
                    Ok(Message::Text(t)) if t.as_str() == PING_FRAME && !closing => {
                        pings += 1;
                        thread::sleep(QUIET_AFTER + QUIET_AFTER / 2);
                        ws.send(Message::text(r#"{"type":"pong"}"#)).unwrap();
                    }
                    Ok(_) => {}
                    Err(_) => return pings,
                }
            }
        });
        let c = connect(url, "t".into());
        thread::sleep(ASK_AFTER * 3);
        c.tx.try_send(ToHub::Input(b"a".to_vec())).unwrap();
        // typed again while it waits: one question is enough
        c.tx.try_send(ToHub::Input(b"b".to_vec())).unwrap();
        thread::sleep(QUIET_AFTER * 2);
        c.tx.try_send(ToHub::Input(b"q".to_vec())).unwrap();
        let evs = collect(&c.rx);
        let quiet: Vec<&FromHub> = evs.iter().filter(|e| matches!(e, FromHub::Quiet(_))).collect();
        assert_eq!(quiet, [&FromHub::Quiet(true), &FromHub::Quiet(false)], "{evs:?}");
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Normal)), "{evs:?}");
        assert_eq!(hub.join().unwrap(), 1, "asked once");
    }

    #[test]
    fn a_hub_that_echoes_is_never_quiet() {
        let (url, hub) = fake_hub(None);
        let c = connect(url, "t".into());
        for _ in 0..6 {
            thread::sleep(ASK_AFTER * 2);
            c.tx.try_send(ToHub::Input(b"k".to_vec())).unwrap();
        }
        thread::sleep(QUIET_AFTER * 2);
        c.tx.try_send(ToHub::Input(b"q".to_vec())).unwrap();
        let evs = collect(&c.rx);
        assert!(!evs.iter().any(|e| matches!(e, FromHub::Quiet(_))), "{evs:?}");
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::Normal)), "{evs:?}");
        hub.join().unwrap();
    }

    #[test]
    fn typing_goes_out_while_the_ui_is_behind() {
        // floods more than the UI's backlog, then reports what it was sent
        let (url, hub) = hub_that(|mut ws| {
            for i in 0..UI_BACKLOG * 2 {
                ws.send(Message::binary(format!("line {i}\r\n").into_bytes())).unwrap();
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let t = thread::spawn(move || {
                while let Ok(m) = ws.read() {
                    if let Message::Binary(b) = m {
                        let _ = tx.send(String::from_utf8_lossy(&b).to_string());
                    }
                }
            });
            (rx, t)
        });
        let c = connect(url, "t".into());
        // nobody reads: the channel fills and stays full
        let start = Instant::now();
        while c.rx.len() < UI_BACKLOG && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(c.rx.len(), UI_BACKLOG);
        c.tx.try_send(ToHub::Input(b"typed".to_vec())).unwrap();
        let (seen, reader) = hub.join().unwrap();
        assert_eq!(seen.recv_timeout(Duration::from_secs(2)).as_deref(), Ok("typed"), "held back by the full UI queue");
        // and a silent hub is not blamed for this side's backlog
        thread::sleep(GONE_AFTER * 2);
        assert_eq!(c.rx.len(), UI_BACKLOG);
        // once the UI reads again, everything arrives in order and the detach still works
        c.tx.try_send(ToHub::Close).unwrap();
        let evs = collect(&c.rx);
        let lines: Vec<String> = evs
            .iter()
            .filter_map(|e| if let FromHub::Data(b) = e { Some(String::from_utf8_lossy(b).to_string()) } else { None })
            .collect();
        assert!(lines.len() >= UI_BACKLOG - 2, "{}", lines.len());
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(l, &format!("line {i}\r\n"));
        }
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::ByClient)), "{evs:?}");
        reader.join().unwrap();
    }

    #[test]
    fn typing_goes_out_when_a_quiet_hub_answers_into_a_full_ui_queue() {
        // fills the UI's queue exactly, goes silent on the first key, answers late, then reports what it is sent
        let (url, hub) = hub_that(|mut ws| {
            // `Connected` and the status are the first two events
            for i in 0..UI_BACKLOG - 2 {
                ws.send(Message::binary(format!("line {i}\r\n").into_bytes())).unwrap();
            }
            while !matches!(ws.read(), Ok(Message::Binary(_))) {}
            thread::sleep(QUIET_AFTER + QUIET_AFTER / 2);
            ws.send(Message::binary(b"late".to_vec())).unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            let t = thread::spawn(move || {
                while let Ok(m) = ws.read() {
                    if let Message::Binary(b) = m {
                        let _ = tx.send(String::from_utf8_lossy(&b).to_string());
                    }
                }
            });
            (rx, t)
        });
        let c = connect(url, "t".into());
        let start = Instant::now();
        while c.rx.len() < UI_BACKLOG && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(c.rx.len(), UI_BACKLOG);
        thread::sleep(ASK_AFTER * 3);
        c.tx.try_send(ToHub::Input(b"a".to_vec())).unwrap();
        let (seen, reader) = hub.join().unwrap();
        // "late" is in: the news that the hub is back and the output both wait for room, and typing still goes out
        thread::sleep(QUIET_AFTER / 2);
        c.tx.try_send(ToHub::Input(b"b".to_vec())).unwrap();
        assert_eq!(seen.recv_timeout(Duration::from_secs(2)).as_deref(), Ok("b"), "typing waited on the UI");
        // once the UI reads again, both arrive, in order
        let evs: Vec<FromHub> = (0..UI_BACKLOG + 2).map(|_| c.rx.recv_blocking().unwrap()).collect();
        assert_eq!(evs[UI_BACKLOG..], [FromHub::Quiet(false), FromHub::Data(b"late".to_vec())]);
        c.tx.try_send(ToHub::Close).unwrap();
        assert_eq!(collect(&c.rx).last(), Some(&FromHub::Closed(Closed::ByClient)));
        reader.join().unwrap();
    }

    #[test]
    fn detach_closes_cleanly() {
        let (url, hub) = fake_hub(None);
        let c = connect(url, "t".into());
        c.tx.try_send(ToHub::Close).unwrap();
        let evs = collect(&c.rx);
        assert_eq!(evs.last(), Some(&FromHub::Closed(Closed::ByClient)), "{evs:?}");
        hub.join().unwrap();
    }
}
