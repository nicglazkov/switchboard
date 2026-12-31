//! A chat's own terminal, in a tab next to the board (spec section 1): `claude attach` on the chat's machine, through
//! the server's terminal hub. alacritty_terminal keeps the screen and parses what arrives; grid.rs draws it with the
//! app's colors. Closing the tab only detaches: the chat keeps running on its machine.
//!
//! The flow: ask the server for a ticket (POST /api/term), dial the hub's WebSocket with it, then bytes both ways.
//! A chat that is asleep opens as a page to read, with the question whether to start it (asleep.rs). Started, its
//! job comes first, then a ticket for its new background id.
//!
//! Every window showing a chat shares one terminal on the hub (spec 2026-10-14, terminal pipeline). The hub sends
//! the screen as a snapshot on connecting, and the terminal's size as a frame in the output: the grid here changes
//! size only then, so output is always parsed at the size it was written for. The view asks for the size it has
//! room for; the window that last had focus or typed gets it. A dropped link comes back by itself (reconnect.rs)
//! with the screen kept.

pub mod asleep;
pub mod colors;
pub mod exitline;
pub(crate) mod finder;
pub mod grid;
pub mod links;
pub mod local;
pub mod pace;
pub mod park;
pub mod revive;
pub mod settle;
pub mod stale;
pub mod typeahead;
pub mod upload;

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEv, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use gpui::{
    AnyElement, App, Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, Hsla, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, NoAction, ParentElement, Pixels, Render, ScrollWheelEvent,
    StatefulInteractiveElement, Styled, Subscription, UTF16Selection, Window, actions, canvas, div, point, prelude::*,
    px, size,
};
use sb_core::asleep::Way;
use sb_core::names;
use sb_core::term::keys::{self, Mods};
use sb_core::term::reconnect::{self, Backoff};
use sb_core::term::shells::Profile;
use sb_core::term::ws::{Closed, FromHub, ToHub};
use sb_core::term::{Need, TermError, TermRequest, TermTicket};
use smol::channel::{Receiver, Sender};

use crate::chatpage::ChatPage;
use crate::state::{AppEvent, AppState};
use crate::theme::{Theme, mix};
use crate::ui::{self, MAC};
use grid::Metrics;

actions!(terminal, [TermCopy, TermPaste, TermPageUp, TermPageDown, TermBigger, TermSmaller, TermSizeReset, TermRedraw]);

/// Keys inside a terminal. Registered after the app's own, so these win: Enter, Esc and Tab go to the program, and on
/// Windows and Linux so do the Ctrl keys a shell needs (Ctrl+W deletes a word there); the app takes Ctrl+Shift instead.
pub fn bind_keys(cx: &mut App) {
    let t = Some("Terminal");
    let mut b = vec![
        KeyBinding::new("ctrl-f6", crate::view::FocusNext, t),
        KeyBinding::new("ctrl-shift-f6", crate::view::FocusPrev, t),
        KeyBinding::new("enter", NoAction, t),
        KeyBinding::new("escape", NoAction, t),
        KeyBinding::new("tab", NoAction, t),
        KeyBinding::new("shift-tab", NoAction, t),
        KeyBinding::new("shift-pageup", TermPageUp, t),
        KeyBinding::new("shift-pagedown", TermPageDown, t),
        // Redraw: the hub sends the screen again (a screen that looks wrong comes right).
        KeyBinding::new("secondary-shift-r", TermRedraw, t),
    ];
    // Text size: Cmd+Plus, Cmd+Minus and Cmd+0 (Ctrl on Windows and Linux), as in every terminal.
    for (k, big) in [
        ("secondary-=", Some(true)),
        ("secondary-+", Some(true)),
        ("secondary-shift-=", Some(true)),
        ("secondary--", Some(false)),
        ("secondary-0", None),
    ] {
        b.push(match big {
            Some(true) => KeyBinding::new(k, TermBigger, t),
            Some(false) => KeyBinding::new(k, TermSmaller, t),
            None => KeyBinding::new(k, TermSizeReset, t),
        });
    }
    // Copy and paste. Ctrl+C copies too when text is selected (`on_key`); with nothing selected it goes to the program.
    if MAC {
        b.push(KeyBinding::new("cmd-c", TermCopy, t));
        b.push(KeyBinding::new("cmd-v", TermPaste, t));
    } else {
        b.push(KeyBinding::new("ctrl-v", TermPaste, t));
        b.push(KeyBinding::new("ctrl-shift-c", TermCopy, t));
        b.push(KeyBinding::new("ctrl-shift-v", TermPaste, t));
        b.push(KeyBinding::new("ctrl-insert", TermCopy, t));
        b.push(KeyBinding::new("shift-insert", TermPaste, t));
        for k in ["ctrl-n", "ctrl-k", "ctrl-enter", "ctrl-q", "ctrl-w", "ctrl-t", "ctrl-o", "ctrl-b", "ctrl-c"] {
            b.push(KeyBinding::new(k, NoAction, t));
        }
    }
    cx.bind_keys(b);
    asleep::bind_keys(cx);
    // From the keys in a terminal and from the Terminal menu, whichever window is in front.
    cx.on_action(|_: &TermBigger, cx: &mut App| step_size(Some(true), cx));
    cx.on_action(|_: &TermSmaller, cx: &mut App| step_size(Some(false), cx));
    cx.on_action(|_: &TermSizeReset, cx: &mut App| step_size(None, cx));
}

/// Collects what the terminal asks for while parsing (replies to queries, the bell, clipboard writes).
#[derive(Clone, Default)]
pub struct Listener(Rc<RefCell<Vec<TermEv>>>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEv) {
        self.0.borrow_mut().push(event);
    }
}

#[derive(Clone, Copy)]
struct GridSize {
    cols: usize,
    rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Parsing per slice of the UI thread: a flood of output is parsed this much at a time, with frames drawn between.
const PARSE_BUDGET: Duration = Duration::from_millis(4);
/// Output is parsed in pieces of at most this much, so one big chunk cannot overrun the budget by much.
const PARSE_PIECE: usize = 16 * 1024;

/// What a view that changed size does with its grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SizeStep {
    /// Resize the grid now and tell the hub (nobody is drawing into it yet).
    Now,
    /// Resize the grid once the window stops moving, and tell the hub (an older hub that sends no sizes).
    Settled,
    /// Only ask the hub, once the window stops moving: the grid follows the hub's size frame, in order with the
    /// output, so nothing is parsed at the wrong size.
    Ask,
}

fn size_step(hub_sizes: bool, open: bool, first: bool) -> SizeStep {
    match (hub_sizes && open, first || !open) {
        (true, _) => SizeStep::Ask,
        (false, true) => SizeStep::Now,
        (false, false) => SizeStep::Settled,
    }
}

/// Coming back by itself after the link dropped.
#[derive(Debug, Default)]
pub struct Reconnect {
    /// Bumped per wait, so "Reconnect now" and a new wait cancel the old timer.
    wait_id: u64,
}

/// How soon after Ctrl-D or Ctrl-Z the attach must end for the end to count as the person leaving. A key a program
/// kept for itself (Ctrl-D in an editor) does not make an end minutes later look asked for.
const QUIT_WINDOW: Duration = Duration::from_secs(5);

fn quit_asked(at: Option<Instant>, now: Instant) -> bool {
    at.is_some_and(|t| now.saturating_duration_since(t) <= QUIT_WINDOW)
}

/// The attach ended because the person asked: they left with `exit` (and typed nothing since, however long the end
/// took to come), or pressed Ctrl-D or Ctrl-Z just before.
fn end_asked(leaving: bool, quit_key: Option<Instant>, now: Instant) -> bool {
    leaving || quit_asked(quit_key, now)
}

/// Commands being typed one by one go on only into the connection they started on (its `epoch`), while it is open.
fn same_link(started: u64, epoch: u64, open: bool) -> bool {
    started == epoch && open
}

/// A program's clipboard write (OSC 52) is taken only from the tab that has the focus in the active window: the one
/// on screen and typed in.
fn clipboard_ok(focused: bool) -> bool {
    focused
}

fn quick_chat_key(key: &str, m: Mods, mac: bool) -> bool {
    key == "j" && m.shift && !m.alt && m.platform == mac && m.ctrl != mac
}

/// Enter waits with the keys typed before it only while the link is away and coming back by itself (a dropped
/// link, or a stopped chat being brought back). On a Failed or "Not running" screen it is always the card's button.
fn enter_waits(link_away: bool, held: typeahead::Held) -> bool {
    link_away && held == typeahead::Held::Waiting
}

/// A stopped chat is being brought back: the card's one calm line, with what becomes of keys typed meanwhile.
const REVIVING: &str = "Waking this chat up…";

/// A card's words, with a line about keys that waited for a resume that did not bring the chat back.
fn with_unsent(body: String, unsent: bool) -> String {
    if unsent { format!("{} What you typed wasn't sent.", body.trim_end()) } else { body }
}

fn reviving_text(held: typeahead::Held, step: &str) -> String {
    match held {
        typeahead::Held::Nothing => format!("{}. It opens here as soon as it's running.", step.trim_end_matches('.')),
        typeahead::Held::Waiting => "What you typed is sent when it's awake.".into(),
        typeahead::Held::Dropped => {
            "The connection timed out. Your text wasn't sent. Reconnect before typing again.".into()
        }
    }
}

/// A chat that was just brought back can be typed into once it has taken input for this long: Claude Code draws its
/// prompt a moment after it starts to. What was typed or pasted meanwhile goes in then, and keys typed until then go
/// in behind it, in order.
const REVIVE_SETTLE: Duration = Duration::from_millis(1200);
/// How often a chat that was just brought back is looked at.
const REVIVE_LOOK: Duration = Duration::from_millis(300);
/// A chat that shows no sign of taking input for this long isn't waited for any more.
const REVIVE_LIMIT: Duration = Duration::from_secs(15);

/// How long something that waits for a tab to attach (a reply from the answer card, a paste, typed commands) waits,
/// in half-second looks: long enough for a stopped chat's resume (about 20 s, at worst a little over a minute) and
/// the attach after it.
pub(crate) const OPEN_WAIT_TICKS: u32 = 300;

/// The bar while a tab that let go of its connection gets it back: never "Reconnecting", nothing dropped.
fn waking_text(held: typeahead::Held) -> &'static str {
    match held {
        typeahead::Held::Nothing => "Connecting…",
        typeahead::Held::Waiting => "Connecting… what you typed is sent when it's open",
        typeahead::Held::Dropped => "Connecting. Your text wasn't sent.",
    }
}

/// The reconnecting bar's words, with what becomes of keys typed meanwhile.
fn reconnecting_text(held: typeahead::Held) -> &'static str {
    match held {
        typeahead::Held::Nothing => "Reconnecting…",
        typeahead::Held::Waiting => "Reconnecting… what you typed is sent when it's back",
        typeahead::Held::Dropped => "Reconnecting. Your text wasn't sent.",
    }
}

/// A job's tab asks by background id only when the job reported one: one that did not leaves an ordinary chat.
fn prefer_bg_after(bg: Option<&str>) -> bool {
    bg.is_some()
}

/// What to ask /api/term for: the background id right after a job that reported one, else the chat.
fn term_request(machine: &str, bg: Option<&str>, sid: Option<&str>, prefer_bg: bool) -> Option<TermRequest> {
    match (bg, sid) {
        (Some(bg), _) if prefer_bg => Some(TermRequest::bg(machine, bg)),
        (_, Some(sid)) => Some(TermRequest::chat(machine, sid)),
        (Some(bg), None) => Some(TermRequest::bg(machine, bg)),
        (None, None) => None,
    }
}

fn new_term(cols: u16, rows: u16, events: &Listener) -> Term<Listener> {
    let config = Config { scrolling_history: 5000, ..Config::default() };
    Term::new(config, &GridSize { cols: cols as usize, rows: rows as usize }, events.clone())
}

/// Where a tab is.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Asking the server for a ticket.
    Ticket,
    /// Waiting on a job (Resume and open, or New session) before asking.
    Job(String),
    /// Dialing the hub.
    Dial,
    /// Connected; the hub is starting `claude attach` on the machine.
    Hub,
    Open,
    /// The connection closed: why, and whether Reconnect can help. `code`: what `claude attach` exited with, when it
    /// ended with an error (a clean exit closes the tab instead, like a real terminal).
    Ended {
        note: String,
        retry: bool,
        code: Option<i64>,
    },
    /// The server would not open it (not running, interactive, offline).
    Need {
        need: Need,
        message: String,
    },
    Failed(String),
    /// The tab was off screen for a while and let go of its connection (park.rs). The screen, the scrollback and
    /// the title stay; shown again it connects at once.
    Parked,
}

impl Phase {
    pub fn connecting(&self) -> bool {
        matches!(self, Phase::Ticket | Phase::Job(_) | Phase::Dial | Phase::Hub)
    }

    pub fn color(&self, t: &Theme) -> Hsla {
        match self {
            Phase::Open => t.run,
            Phase::Ticket | Phase::Job(_) | Phase::Dial | Phase::Hub => t.cold,
            Phase::Ended { .. } => t.stall,
            Phase::Need { need: Need::Resume, .. } => t.stall,
            Phase::Need { .. } => t.need,
            Phase::Failed(_) => t.bad,
            Phase::Parked => t.faint,
        }
    }

    pub fn word(&self) -> &'static str {
        match self {
            Phase::Open => "Attached",
            Phase::Ticket | Phase::Dial | Phase::Hub => "Connecting",
            Phase::Job(_) => "Starting",
            Phase::Ended { code: Some(_), .. } => "Exited",
            Phase::Ended { .. } => "Detached",
            Phase::Need { need: Need::Resume, .. } => "Asleep",
            Phase::Need { need: Need::Terminal, .. } => "Open on its computer",
            Phase::Need { need: Need::Offline, .. } => "Offline",
            Phase::Failed(_) => "Not connected",
            // seen for a frame at most: a parked tab that shows connects at once
            Phase::Parked => "Connecting",
        }
    }
}

/// How a tab begins.
pub enum Start {
    /// A running background chat, by board key.
    Chat(String),
    /// Running worker omitted from the board. Attach by exact session ID.
    Worker { machine: String, sid: String, label: String, title: String },
    /// A sleeping chat: its conversation, and the question whether to start it (asleep.rs).
    Stopped(String),
    /// A job already started (New session with "Open its terminal").
    Job { id: String, machine: String, label: String, title: String },
    /// An Antigravity or OpenCode chat the board doesn't have (from History): its page.
    Talk { agent: sb_core::accounts::Agent, machine: String, sid: String, label: String, title: String },
    /// The same for a chat the board doesn't have.
    Asleep(crate::state::Asleep),
    /// A shell on this computer (local.rs): no chat, no server, never on the board.
    Local(Profile),
    /// An account's own sign-in or sign-out (Accounts window): the agent's login runs on its machine in this tab,
    /// from a one-use ticket. It never reconnects; when it ends, the account is read again.
    Login { ticket: TermTicket, title: String, account: String, attempt: u64, far: bool },
}

/// What a local terminal's tab shows where a chat's shows its machine.
pub const LOCAL_LABEL: &str = local_label(MAC, cfg!(target_os = "windows"));

/// "This PC" is what Windows calls it; a Linux computer is not one.
const fn local_label(mac: bool, windows: bool) -> &'static str {
    if mac {
        "This Mac"
    } else if windows {
        "This PC"
    } else {
        "This computer"
    }
}

/// A local shell's tab name from the title its terminal reports: the title, unless there is none or it is only
/// the program's own path. A Windows console starts out titled with the path of the program it runs
/// ("C:\Program Files\PowerShell\7\pwsh.exe", in whatever capitals Windows has it), which says less than the
/// profile's name ("PowerShell") and does not fit a tab.
fn local_title(reported: &str, name: &str, program: &str) -> String {
    let s = reported.trim();
    let bare = s.strip_prefix("Administrator: ").unwrap_or(s);
    let file = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_ascii_lowercase();
    let path = bare.contains(['/', '\\']);
    if s.is_empty()
        || bare.eq_ignore_ascii_case(program)
        || (path && !program.is_empty() && file(bare) == file(program))
    {
        name.to_string()
    } else {
        s.to_string()
    }
}

/// The message of a tab whose chat is asleep on the list's word, not by the server's answer to this tab.
pub const STOPPED_AUTO: &str = "stopped-auto";

/// A terminal with key `tab_key` and background id `tab_bg` holds the chat at `key` (background id `bg`).
pub fn same_chat(tab_key: Option<&str>, tab_bg: Option<&str>, key: &str, bg: Option<&str>) -> bool {
    tab_key == Some(key) || (bg.is_some() && tab_bg == bg)
}

/// The program in a sign-in tab ended by itself. 255 is a link that dropped on the way to its computer, and no code
/// at all means the hub cut it off.
fn login_ended(exit: Option<Option<i64>>) -> bool {
    matches!(exit, Some(Some(c)) if c != 255)
}

/// What a sign-in or installer tab says when its program ended with an error, or by Ctrl+C.
const LOGIN_STOPPED: &str = "It stopped before it was done. What it said is above.";

/// What a sign-in tab says when its link went before the program was done. `said`: the hub's own error.
fn login_lost(said: Option<String>, closed: &Closed) -> String {
    match (said, closed) {
        (Some(e), _) => e,
        (None, Closed::Normal | Closed::ByClient) => "The connection dropped before this was done.".into(),
        (None, c) => c.message(),
    }
}

/// A clean exit (code 0: Ctrl-D) closes the tab. An error, a lost connection (ssh's 255) or no code keeps it open
/// with the last output.
pub fn exit_closes_tab(exit: Option<Option<i64>>) -> bool {
    exit == Some(Some(0))
}

/// The machine's agent ends the terminal with this code when the person left the chat (`exit`, `/exit`, the left
/// arrow), where Claude Code would open its agent list instead (sb.py TERM_LEFT). The tab closes, asked for or not.
pub const TERM_LEFT: i64 = 100;

pub fn left_chat(exit: Option<Option<i64>>) -> bool {
    exit == Some(Some(TERM_LEFT))
}

pub enum TermEvent {
    /// The title, state or bell changed: the tab strip redraws.
    Changed,
    /// The bar's flags button: open the flags drawer for this chat.
    Flags(String),
    /// Close this tab (detaches).
    Close,
}

pub struct TermTab {
    chat_home: String,
    app: Entity<AppState>,
    /// The board key ("machine:sid") once known.
    pub key: Option<String>,
    pub machine: String,
    pub label: String,
    pub sid: Option<String>,
    pub bg: Option<String>,
    pub title: String,
    /// The url to open the chat in Claude (for an interactive chat that cannot open here).
    url: Option<String>,
    /// After a job, ask by background id (spec: when the job reports bg_id, ask with {machine, bg}).
    prefer_bg: bool,
    /// A sign-in tab (Start::Login): the account it signs in, and the sign-in try that opened it.
    login: Option<(String, u64)>,
    /// Install & sign in (agents_win.rs) holds it and says how it goes: no card over the text.
    far: bool,
    /// An Antigravity (#95) or OpenCode (#715) chat: it has no terminal, so this tab shows its page and none of the rest
    /// runs.
    talk: Option<sb_core::accounts::Agent>,
    page: Option<Entity<ChatPage>>,
    // A live terminal stays attached while its conversation is visible.
    conversation: Option<Entity<ChatPage>>,
    view_choice: Option<(String, bool)>,
    /// The model it runs on, at the strip's right end, and what can be done from there.
    pub switch: Entity<crate::modelswitch::ModelSwitch>,
    /// What its agent needs from the person (#652), and the line for it under the bar.
    foryou: Entity<crate::foryou::ForYou>,
    foryou_line: Entity<crate::foryou::Line>,
    /// The line with its branch, code changes and pull request.
    changes: Entity<crate::changes::Line>,
    /// The code changes, over the chat while they're read.
    /// They were just opened or closed: the keyboard goes along.
    back: bool,
    viewing: Option<(Entity<crate::changes_view::View>, Subscription)>,
    /// Try again was clicked in a sign-in tab: the new try's tab takes its place when it opens.
    login_retry: bool,
    /// The program a test says runs here.
    #[cfg(test)]
    pub test_busy: Option<String>,
    pub phase: Phase,
    pub focus: FocusHandle,
    pub(crate) term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    events: Listener,
    conn: Option<Sender<ToHub>>,
    /// Bumped on every connection, so late events from an old one are dropped.
    epoch: u64,
    /// The grid now, and what the view has room for.
    size: (u16, u16),
    want: Option<(u16, u16)>,
    resize_gen: u64,
    retry_resize: bool,
    retry_focus: bool,
    sync_armed: bool,
    geom: Option<(Metrics, Bounds<Pixels>)>,
    /// Text an input method is composing, shown at the cursor.
    pub(crate) marked: Option<String>,
    selecting: bool,
    /// The link under the mouse (its viewport row and cells), underlined, with a tip saying what a click does.
    pub(crate) hover: Option<(usize, links::Found)>,
    /// A plain click that started on a link: it opens on release unless the mouse dragged a selection.
    link_press: Option<(usize, usize)>,
    /// The button a program is being told about (mouse reporting), and the last cell reported.
    mouse_held: Option<u8>,
    last_cell: Option<(usize, usize)>,
    scroll_px: f32,
    pub bell: bool,
    pub(crate) focused: bool,
    exit_note: Option<String>,
    /// What the hub said `claude attach` exited with, until the connection closes.
    exit_code: Option<Option<i64>>,
    /// A new connection: the next output starts on a clean screen.
    fresh: bool,
    /// This connection's hub sends size frames: the grid changes size only when one arrives.
    hub_sizes: bool,
    /// This view sets the terminal's size (it had focus or typed last). Only it answers the program's questions
    /// (cursor position, colors) and reports focus, so the program never gets two answers.
    owner: bool,
    /// Inside a snapshot: the screen being redrawn, not new output.
    in_snapshot: bool,
    /// Events from the hub waiting for the next slice of parsing.
    pending: std::collections::VecDeque<FromHub>,
    /// The link dropped and it is coming back by itself: the screen stays, the bar says so.
    pub(crate) reconnect: Option<Reconnect>,
    /// The hub has not answered what was typed for a few seconds: the bar says so. The link is given up and comes
    /// back by itself if the silence lasts (sb-core term/ws.rs).
    pub(crate) quiet: bool,
    /// Pastes sent that the hub has not said it has all of.
    pasting: usize,
    /// The link went during one of them: said once it is back.
    paste_cut: bool,
    /// Output parsed so far (a count), against the count the grid view last drew (stale.rs).
    content: u64,
    stale: stale::Stale,
    /// When the hub last sent output, and how many times the view had to be drawn again because it missed some.
    last_in: Option<Instant>,
    healed: u32,
    /// Reopened at launch before the server had answered: a first failure to connect (the server or the hub away)
    /// is tried again like a dropped link, instead of ending on a card.
    patient: bool,
    /// The waits between tries at coming back. A link that opens and drops again at once does not start them over.
    backoff: Backoff,
    has_output: bool,
    /// When the terminal last showed output of Claude's own (not an echo of typing, a redraw after a resize, or the
    /// screen sent on connecting): the live state's hint that it is working, and where its warm countdown starts.
    pub last_out: Option<f64>,
    /// Output before this is not counted (just connected, just resized).
    quiet_until: f64,
    /// The last keystroke or paste sent; output within a moment of it is the echo.
    last_key: std::cell::Cell<f64>,
    /// What was typed since the last Enter, for "exit" (exitline.rs), and a leave sent that the attach's end closes.
    line: exitline::ExitLine,
    leaving: bool,
    /// When the last key typed was Ctrl-D or Ctrl-Z: a clean end soon after it is the user leaving, so the tab goes.
    quit_key: Option<Instant>,
    /// When this terminal saw the current stretch of work start ("Working for 2m 10s").
    work_since: Option<f64>,
    /// Screenshots only: a live state to show without a connection.
    pub fake_live: Option<sb_core::live::Live>,
    /// The grid, drawn as its own cached view (GridView), and the strip's breathing dots, each a view of its own (Anim).
    grid_view: Entity<GridView>,
    /// The cursor's settle on a Windows terminal (settle.rs), and the wake for when it settles.
    settle: settle::CursorSettle,
    settle_wake: Option<gpui::Task<()>>,
    /// Repaints for output, one a frame at most (pace.rs).
    pace: pace::Pace,
    /// Keys typed while the link is coming back, sent when it is (typeahead.rs).
    ahead: typeahead::Typeahead,
    /// The page and the question of a sleeping chat (asleep.rs).
    pub(crate) asleep: asleep::Asleep,
    /// The chat this one was started from a summary of.
    pub(crate) earlier: Option<crate::state::Asleep>,
    /// What was left in the box of a sleeping chat's page, on its way into the terminal (asleep.rs).
    hand: Option<asleep::Hand>,
    /// The chat the server was told has something typed here and not sent.
    drafted: Option<String>,
    /// A resume is on its way (its job, then the attach): what is typed waits for it, as for a dropped link.
    reviving: bool,
    /// The connection (its `epoch`) a resumed chat just opened on, until the chat is ready to take input.
    settling: Option<u64>,
    /// Keys waited for a resume that did not bring the chat back: the card says they were not sent.
    unsent: bool,
    /// Replies from the answer card on their way into this chat (upload.rs). While there is one, typed keys are
    /// not held: the reply goes in alone.
    pub(crate) replies: u32,
    /// Reopened at launch from the list saved at the last quit, and the window has not yet looked at it again
    /// with the server's list (`checked`): it resumes nothing by itself.
    unchecked: bool,
    live_anim: Entity<Anim>,
    reconnect_anim: Entity<Anim>,
    /// A local terminal's profile, and its PTY while the shell runs. The tab's title is the shell's own (OSC 0 or 2)
    /// when it sets one, else the profile's name.
    pub local: Option<Profile>,
    pty: Option<local::Pty>,
    /// The color scheme popover above the bottom bar is open.
    colors_open: bool,
    /// What the chat runs with, in a few words ("Opus · High · Asks first"), read once it is attached.
    flags_sum: Option<String>,
    flags_asked: bool,
    /// The bar that finds text, and what it needs of the terminal (finder.rs).
    pub find: Entity<crate::find::FindBar>,
    pub(crate) finding: finder::Finding,
    /// Files on their way to the chat's machine (upload.rs).
    pub(crate) uploads: Vec<upload::Upload>,
    pub(crate) up_seq: u64,
    /// Only uploads begun during this job may follow its result to a new chat ID.
    upload_job: Option<(u64, String)>,
    /// The cursor's blink: showing now, and the timer that flips it while this tab has focus.
    blink_on: bool,
    blink_task: Option<gpui::Task<()>>,
    blink_visibility: Option<Subscription>,
    /// Since when the tab has not been on screen, and the timer that has it let go of its connection (park.rs).
    hidden_since: Option<Instant>,
    park_task: Option<gpui::Task<()>>,
    /// A parked tab is shown again and is connecting: the screen stays, the bar says Connecting, keys wait.
    waking: bool,
    /// When the hub said the process under this tab ended, while the list had not yet said why (park.rs `ending`).
    ended_at: Option<Instant>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<TermEvent> for TermTab {}

impl Focusable for TermTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A made-up terminal's address in tests: nothing connects to it.
#[cfg(test)]
pub const TEST_WS: &str = "ws://127.0.0.1:1/term?t=fixture";

// Bound paste memory independently of the input channel so a key or Ctrl-C can still go through.
const PASTE_SLOTS: usize = 4;
const PASTE_BYTES: usize = 4 * 1024 * 1024;
const PASTE_BUSY: &str = "The paste is too large or the terminal is busy. Wait or paste a smaller part.";

impl TermTab {
    pub fn new(start: Start, cx: &mut Context<Self>) -> TermTab {
        let app = crate::state::app(cx);
        let events = Listener::default();
        let term = new_term(120, 36, &events);
        let sub = cx.subscribe(&app, |this, _, ev: &AppEvent, cx| this.on_app(ev, cx));
        // A tab whose chat is not running looks again when the list changes: the chat may be up by now.
        let list = cx.observe(&app, |this, _, cx| this.on_list(cx));
        let foryou = cx.new(|cx| crate::foryou::ForYou::new(app.clone(), cx));
        let foryou_line = cx.new(|cx| crate::foryou::Line::new(&foryou, cx));
        let changes = cx.new(|cx| crate::changes::Line::new(app.clone(), cx));
        let opens = cx.subscribe(&changes, |this, _, _: &crate::changes::OpenChanges, cx| this.view_changes(cx));
        let says = cx.subscribe(&changes, |this, _, ev: &crate::changes::AskChat, cx| {
            this.close_changes(false, cx);
            this.paste_when_open(ev.0.clone(), cx);
        });
        let find = cx.new(|cx| crate::find::FindBar::new(app.clone(), cx));
        let finds = cx.subscribe(&find, |this, bar, ev, cx| this.on_find(&bar, ev, cx));
        let found = cx.observe(&find, |_, _, cx| cx.notify());
        let mut tab = TermTab {
            chat_home: app.read(cx).chat_home(),
            app: app.clone(),
            key: None,
            machine: String::new(),
            label: String::new(),
            sid: None,
            bg: None,
            title: String::new(),
            url: None,
            prefer_bg: false,
            login: None,
            far: false,
            talk: None,
            page: None,
            conversation: None,
            view_choice: None,
            switch: cx.new(|cx| crate::modelswitch::ModelSwitch::new(app.clone(), cx)),
            foryou,
            foryou_line,
            changes,
            viewing: None,
            back: false,
            login_retry: false,
            #[cfg(test)]
            test_busy: None,
            phase: Phase::Ticket,
            focus: cx.focus_handle(),
            term,
            parser: Processor::new(),
            events,
            conn: None,
            epoch: 0,
            size: (120, 36),
            want: None,
            resize_gen: 0,
            retry_resize: false,
            retry_focus: false,
            sync_armed: false,
            geom: None,
            marked: None,
            selecting: false,
            hover: None,
            link_press: None,
            mouse_held: None,
            last_cell: None,
            scroll_px: 0.,
            bell: false,
            focused: false,
            exit_note: None,
            exit_code: None,
            fresh: true,
            hub_sizes: false,
            owner: true,
            in_snapshot: false,
            pending: Default::default(),
            reconnect: None,
            quiet: false,
            pasting: 0,
            paste_cut: false,
            patient: false,
            content: 0,
            stale: Default::default(),
            last_in: None,
            healed: 0,
            backoff: Backoff::default(),
            has_output: false,
            last_out: None,
            quiet_until: 0.0,
            last_key: std::cell::Cell::new(0.0),
            line: Default::default(),
            leaving: false,
            quit_key: None,
            work_since: None,
            fake_live: None,
            grid_view: {
                let me = cx.entity();
                cx.new(|cx| GridView::new(me, cx))
            },
            settle: Default::default(),
            settle_wake: None,
            pace: Default::default(),
            ahead: Default::default(),
            asleep: Default::default(),
            earlier: None,
            hand: None,
            drafted: None,
            reviving: false,
            settling: None,
            unsent: false,
            replies: 0,
            unchecked: false,
            live_anim: cx.new(|_| Anim(None)),
            reconnect_anim: cx.new(|_| Anim(None)),
            local: None,
            pty: None,
            colors_open: false,
            flags_sum: None,
            flags_asked: false,
            find,
            finding: Default::default(),
            uploads: Vec::new(),
            up_seq: 0,
            upload_job: None,
            blink_on: true,
            blink_task: None,
            blink_visibility: None,
            hidden_since: None,
            park_task: None,
            waking: false,
            ended_at: None,
            _subs: vec![sub, list, opens, says, finds, found],
        };
        match start {
            Start::Chat(key) | Start::Stopped(key) if app.read(cx).snap.session(&key).is_none() => {
                tab.key = Some(key);
                tab.phase = Phase::Failed("This chat is no longer on the board. Look for it in History.".into());
            }
            Start::Chat(key) => {
                tab.fill(&key, cx);
                tab.connect(cx);
            }
            Start::Stopped(key) => {
                tab.fill(&key, cx);
                // (its own page: nothing starts there until a message does)
                if tab.talk.is_some() { tab.connect(cx) } else { tab.rest(true, cx) }
            }
            Start::Worker { machine, sid, label, title } => {
                tab.key = Some(format!("{machine}:{sid}"));
                (tab.machine, tab.sid, tab.label, tab.title) = (machine, Some(sid), label, title);
                tab.connect(cx);
            }
            Start::Asleep(c) => {
                tab.key = Some(format!("{}:{}", c.machine, c.sid));
                tab.asleep.agent = sb_core::accounts::Agent::known(c.agent.as_deref());
                (tab.machine, tab.sid, tab.label, tab.title) = (c.machine, Some(c.sid), c.label, c.title);
                tab.rest(true, cx);
            }
            Start::Job { id, machine, label, title } => {
                tab.machine = machine;
                tab.label = label;
                tab.title = if title.is_empty() { "New chat".into() } else { title };
                tab.talk = app.read(cx).talk_job(&id);
                tab.phase = Phase::Job(id);
            }
            Start::Talk { agent, machine, sid, label, title } => {
                tab.key = Some(format!("{machine}:{sid}"));
                (tab.machine, tab.sid, tab.label, tab.title) = (machine, Some(sid), label, title);
                tab.talk = Some(agent);
                tab.connect(cx);
            }
            Start::Login { ticket, title, account, attempt, far } => {
                tab.far = far;
                tab.machine = ticket.machine.clone();
                tab.label = ticket.label.clone().unwrap_or_default();
                tab.title = title;
                let m = tab.machine.clone();
                tab.app.update(cx, |s, _| s.login_opened(&m, &account));
                tab.login = Some((account, attempt));
                tab.dial(&ticket, cx);
            }
            Start::Local(p) => {
                tab.title = p.name.clone();
                tab.label = LOCAL_LABEL.into();
                tab.local = Some(p);
                tab.connect(cx);
            }
        }
        tab
    }

    fn fill(&mut self, key: &str, cx: &App) {
        if let Some(s) = self.app.read(cx).snap.session(key) {
            self.key = Some(key.to_string());
            self.machine = s.machine.clone();
            self.label = s.machine_label.clone();
            self.sid = Some(s.sid.clone());
            self.bg = s.bg_id.clone();
            self.title = s.topic.clone();
            self.url = s.url.clone();
            self.talk = s.acp();
        }
    }

    /// The chat's page in place of a terminal. Nothing starts there: the agent itself starts with a message.
    fn open_page(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.reviving = false;
        match (&self.page, self.sid.clone()) {
            (Some(_), _) => self.phase = Phase::Open,
            (None, Some(sid)) => {
                let (app, machine) = (self.app.clone(), self.machine.clone());
                let page = cx.new(|cx| ChatPage::new(app, machine, sid, cx));
                if let Some(agent) = self.talk {
                    page.update(cx, |p, _| p.agent = agent);
                }
                if self.foryou.read(cx).opens_soon() {
                    page.read(cx).foryou.clone().update(cx, |l, cx| l.open_soon(cx));
                }
                self.page = Some(page);
                self.phase = Phase::Open;
            }
            (None, None) => {
                self.phase = Phase::Failed(
                    "Switchboard couldn't identify this chat. Open it again from the board or History.".into(),
                )
            }
        }
        self.changed(cx);
    }

    /// The chat's live state (Working, Warm with its countdown, Cold), from the board's numbers and this terminal's
    /// own output. None until the tab knows its chat, or while the chat is not running here.
    pub fn live_state(&self, cx: &App) -> Option<sb_core::live::Live> {
        if let Some(l) = &self.fake_live {
            return Some(l.clone());
        }
        let app = self.app.read(cx);
        let s = self.chat(cx)?;
        if !s.alive && self.phase != Phase::Open {
            return None;
        }
        Some(app.live_of(s, AppState::now(), self.last_out))
    }

    /// The chat this tab shows, found the one way the tab's dot and the strip both use (Snapshot::chat_for): after
    /// /clear the background id still leads to it.
    fn chat<'a>(&self, cx: &'a App) -> Option<&'a sb_core::Session> {
        self.app.read(cx).snap.chat_for(&self.machine, self.bg.as_deref(), self.key.as_deref())
    }

    /// It shows a Codex chat (false until the tab knows its chat).
    fn is_codex(&self, cx: &App) -> bool {
        self.chat(cx).is_some_and(|s| s.is_codex())
    }

    /// The chat this tab shows, for Rename: its board key and its name as the server has it.
    pub fn chat_name(&self, cx: &App) -> Option<(String, String)> {
        self.chat(cx).map(|s| (s.key.clone(), s.raw_title.clone()))
    }

    /// The tab's title follows its chat's name (a rename here or on another device, the next part after /clear).
    pub fn sync_title(&mut self, cx: &App) -> bool {
        match self.chat(cx).map(|s| s.topic.clone()).filter(|t| !t.trim().is_empty()) {
            Some(t) if t != self.title => {
                self.title = t;
                true
            }
            _ => false,
        }
    }

    /// This terminal holds the chat at `key` (background id `bg`): by its key, or by the background id while the key
    /// has not caught up with a /clear yet.
    /// The tab waits for this job (a resume, a new chat) and opens its chat when it is done.
    pub fn follows_job(&self, id: &str) -> bool {
        matches!(&self.phase, Phase::Job(j) if j == id)
    }

    pub fn shows(&self, key: &str, bg: Option<&str>) -> bool {
        same_chat(self.key.as_deref(), self.bg.as_deref(), key, bg)
    }

    /// After /clear the chat goes on under a new session id with the same background id: the tab's key follows it, so
    /// the tab is saved, closed and shown as the chat it holds now. True when it changed.
    pub fn sync_key(&mut self, cx: &App) -> bool {
        if self.local.is_some() || matches!(self.phase, Phase::Job(_)) {
            return false;
        }
        let snap = &self.app.read(cx).snap;
        let Some(s) = self.bg.as_deref().and_then(|b| snap.session_by_bg(&self.machine, b)) else { return false };
        if self.key.as_deref() == Some(s.key.as_str()) {
            return false;
        }
        self.key = Some(s.key.clone());
        self.sid = Some(s.sid.clone());
        true
    }

    /// Covering the window pauses painting and transcript reads without parking the terminal.
    pub(crate) fn window_visibility(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible {
            if let Some(page) = self.visible_page() {
                page.update(cx, |_, cx| cx.notify());
            }
            cx.notify();
        } else {
            self.unfocused();
            self.stop_blink();
            self.grid_view.update(cx, |g, _| g.hidden = true);
            if let Some(page) = self.visible_page() {
                page.update(cx, |p, _| p.hide());
            }
        }
    }

    /// The tab is no longer on screen (another tab shows, or it closed): it stops counting as focused, so its bell
    /// shows on the tab again. Hidden, it gets no frame to notice by itself.
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.blink_visibility = None;
        self.stop_blink();
        self.grid_view.update(cx, |g, _| g.hidden = true);
        self.close_colors(cx);
        self.find.update(cx, |b, cx| b.set_hidden(true, cx));
        self.changes.update(cx, |c, _| c.hide());
        if let Some(p) = &self.page {
            self.focused = false;
            return p.update(cx, |p, _| p.hide());
        }
        if let Some(p) = &self.conversation {
            p.update(cx, |p, _| p.hide());
        }
        self.asleep_hidden(cx);
        if self.local.is_none() && self.hidden_since.is_none() {
            // off screen from now: after a while it lets go of its connection (park.rs)
            self.park_watch(cx);
        }
        self.unfocused();
    }

    /// The program is told that the keyboard went elsewhere.
    fn unfocused(&mut self) {
        if !std::mem::take(&mut self.focused) {
            return;
        }
        if self.phase == Phase::Open && self.owner && self.term.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.send(b"\x1b[O".to_vec());
        }
    }

    pub fn view_changes(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.chat(cx).map(|s| s.key.clone()).filter(|_| self.viewing.is_none()) else { return };
        let (app, line) = (self.app.clone(), self.changes.clone());
        let v = cx.new(|cx| crate::changes_view::View::new(app, line, key, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &crate::changes_view::ChangesEvent, cx| match ev {
            crate::changes_view::ChangesEvent::Close { esc } => this.close_changes(*esc, cx),
        });
        // (the keyboard moves there when it's drawn)
        self.back = true;
        self.viewing = Some((v, sub));
        cx.notify();
    }

    fn close_changes(&mut self, esc: bool, cx: &mut Context<Self>) {
        self.viewing = None;
        if esc {
            self.finding.esc = Some(Instant::now()); // (the rest of it isn't for the program)
        }
        self.back = true;
        self.pause_keys(cx);
        cx.notify();
    }

    /// The code changes, instead of the chat. The chat isn't drawn, so nothing pressed here is for its program.
    fn changes_over(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let back = std::mem::take(&mut self.back);
        let Some((v, _)) = &self.viewing else {
            if back {
                window.focus(&self.focus, cx);
            }
            return None;
        };
        let (v, focus) = (v.clone(), v.read(cx).focus.clone());
        if back || self.focus.is_focused(window) {
            window.focus(&focus, cx);
        }
        self.unfocused();
        self.blink_visibility = None;
        self.stop_blink();
        self.show_changes(None, cx);
        if let Some(key) = self.chat(cx).map(|s| s.key.clone()) {
            v.update(cx, |v, cx| v.follow(&key, cx));
        }
        Some(div().id("term-tab").track_focus(&self.focus).size_full().child(v).into_any_element())
    }

    /// The tab is being drawn: its line is about the chat it has now. `t`: the terminal's own colors.
    fn show_changes(&self, t: Option<Theme>, cx: &mut Context<Self>) {
        let key = self.chat(cx).map(|s| s.key.clone());
        self.changes.update(cx, |c, cx| c.show(key, t, cx));
    }

    /// What the server asks about a chat this one wants to start, above the page.
    fn question(&self, t: &Theme, cx: &App) -> Option<AnyElement> {
        crate::startask::start_card(t, &self.app, self.app.read(cx), self.chat(cx)?, crate::startask::At::Page)
    }

    /// The model button this tab shows: its page's own, when it has a page.
    pub fn switcher(&self, cx: &App) -> Entity<crate::modelswitch::ModelSwitch> {
        self.visible_page().map_or_else(|| self.switch.clone(), |p| p.read(cx).switch.clone())
    }

    /// The list of what this tab's agent needs: its page's own, when it has a page.
    pub fn for_you(&self, cx: &App) -> Entity<crate::foryou::ForYou> {
        self.visible_page().map_or_else(|| self.foryou.clone(), |p| p.read(cx).foryou.clone())
    }

    /// Screenshots: show the strip in a state (run, warm, warmend, cold, wait, parked) with no connection.
    pub fn shot_live(&mut self, kind: &str, cx: &mut Context<Self>) {
        use sb_core::live::{CacheTag, Live, LiveKind as K, clock};
        let now = AppState::now();
        let mk = |kind, word, detail: String, left: u64| Live {
            kind,
            word,
            detail,
            pill: None,
            pill_kind: kind,
            left,
            urgent: left > 0 && left <= 60,
            expensive: None,
            stale: None,
            hint: false,
            failed: false,
            cache: match kind {
                K::Warm => {
                    Some(CacheTag { kind: K::Warm, word: "Warm", detail: clock(left), urgent: left > 0 && left <= 60 })
                }
                K::Cold => {
                    Some(CacheTag { kind: K::Cold, word: "Cold", detail: "re-reads 312k".into(), urgent: false })
                }
                K::Wait => Some(CacheTag { kind: K::Warm, word: "Warm", detail: clock(190), urgent: false }),
                K::Run => Some(CacheTag { kind: K::Warm, word: "Warm", detail: String::new(), urgent: false }),
                _ => Some(CacheTag { kind: K::Cold, word: "Cold", detail: "re-reads 98k".into(), urgent: false }),
            },
        };
        let l = match kind {
            "run" => {
                self.work_since = Some(now - 130.);
                mk(K::Run, "Working", String::new(), 0)
            }
            "warm" => mk(K::Warm, "Warm", format!("cache good for {}", clock(252)), 252),
            "warmend" => mk(K::Warm, "Warm", format!("cache good for {}", clock(41)), 41),
            "wait" => mk(K::Wait, "Needs you", "waiting for your answer".into(), 0),
            "parked" => mk(K::Parked, "Parked", "waiting 2d".into(), 0),
            "stalled" => mk(K::Stall, "Stalled", "no word for 7h".into(), 0),
            "stale" => Live { stale: Some("as of 2m ago".into()), ..mk(K::Warm, "Warm", "as of 2m ago".into(), 0) },
            _ => Live {
                expensive: Some("re-reads 312k".into()),
                ..mk(K::Cold, "Cold", "next message re-reads 312k".into(), 0)
            },
        };
        self.fake_live = Some(l);
        self.phase = Phase::Open;
        self.has_output = true;
        cx.notify();
    }

    /// Counts the tab as off screen from now and starts the looks that let go of its connection (park.rs). Any
    /// earlier count is replaced: its loop ended when the tab parked.
    fn park_watch(&mut self, cx: &mut Context<Self>) {
        self.hidden_since = Some(Instant::now());
        self.park_task = Some(cx.spawn(async move |this, cx| {
            let mut wait = park::PARK_AFTER;
            loop {
                cx.background_executor().timer(wait).await;
                if !matches!(this.update(cx, |t, cx| t.park_look(cx)), Ok(true)) {
                    break;
                }
                wait = park::PARK_LOOK;
            }
        }));
    }

    /// A hidden tab looks at whether it lets go of its connection now. True while it should look again later.
    fn park_look(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(since) = self.hidden_since else { return false };
        let h = park::Hidden {
            hidden_for: Some(since.elapsed()),
            local: self.local.is_some(),
            attached: self.phase == Phase::Open || (self.reconnect.is_some() && !self.reviving),
            working: self.live_state(cx).is_some_and(|l| l.working()),
            busy: self.replies > 0
                || self.settling.is_some()
                || self.reviving
                || self.leaving
                || self.fake_live.is_some()
                // a sign-in's program ends with its connection, and there is no chat to come back to
                || self.login.is_some()
                || self
                    .uploads
                    .iter()
                    .any(|u| matches!(u.state, upload::UpState::Sending | upload::UpState::WaitingForTerminal)),
        };
        if park::parks(&h) {
            self.park(cx);
        }
        self.local.is_none() && self.phase != Phase::Parked
    }

    /// Lets go of the connection, keeping all the tab shows. The hub then no longer counts the chat as in use.
    fn park(&mut self, cx: &mut Context<Self>) {
        log::info!("terminal {}: off screen for a while, letting go of its connection", self.log_name());
        self.epoch += 1;
        self.stop_reconnect();
        self.drop_conn();
        self.pending.clear();
        self.backoff = Backoff::default();
        self.patient = false;
        self.quiet = false;
        self.mouse_held = None;
        self.in_snapshot = false;
        self.exit_note = None;
        self.exit_code = None;
        self.ended_at = None;
        self.work_since = None;
        self.phase = Phase::Parked;
        self.changed(cx);
    }

    /// The tab let go of its connection while it was off screen.
    pub fn parked(&self) -> bool {
        self.phase == Phase::Parked
    }

    /// A parked tab is on screen again (or asked for): it connects at once, the screen kept, and what is typed
    /// meanwhile is sent when it is open, as after a dropped link. A chat the list has as stopped meanwhile goes
    /// straight to the page of a sleeping one (asleep.rs).
    pub fn unpark(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Parked {
            return;
        }
        if park::watches_again(self.hidden_since.is_some(), self.local.is_some()) {
            // connected again while still off screen (a reply from its card): it lets go again in a while
            self.park_watch(cx);
        }
        if let Some(phase) = self.parked_stop(cx) {
            self.phase = phase;
            return self.changed(cx);
        }
        self.backoff = Backoff::default();
        self.reconnect = Some(Reconnect::default());
        self.waking = true;
        self.dial_again(cx);
    }

    /// The chat as the server's own list has it: (running, who stopped it). None without live data or when it is
    /// not listed.
    fn listed(&self, cx: &App) -> Option<(bool, Option<String>)> {
        if !self.app.read(cx).live {
            return None;
        }
        self.chat(cx).map(|s| (s.alive, s.reaped.as_ref().and_then(|r| r.by.clone())))
    }

    /// The person stopped this tab's chat from this app a moment ago.
    fn stopped_here(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        self.chat(cx).is_some_and(|s| app.stopped_here(&s.key))
            || self.key.as_deref().is_some_and(|k| app.stopped_here(k))
    }

    /// What a parked tab becomes when the list says its chat is not running anymore: the stopped tab when
    /// Switchboard stopped it by itself, else (a Stop pressed here) the card a detached tab always had.
    fn parked_stop(&self, cx: &App) -> Option<Phase> {
        let (alive, by) = self.listed(cx)?;
        if alive {
            return None;
        }
        Some(if park::stopped_by_itself(alive, by.as_deref(), self.stopped_here(cx)) {
            Phase::Need { need: Need::Resume, message: STOPPED_AUTO.into() }
        } else {
            Phase::Ended { note: "This chat was stopped. Reconnect to start it again.".into(), retry: true, code: None }
        })
    }

    /// What the tab makes of its process having ended, on the list as it is now (park.rs `ending`).
    fn ending(&self, cx: &App) -> park::Ending {
        let listed = self.listed(cx);
        let waited = self.ended_at.is_none_or(|t| t.elapsed() >= park::ENDING_WAIT);
        park::ending(
            self.app.read(cx).live,
            listed.as_ref().map(|(alive, by)| (*alive, by.as_deref())),
            self.stopped_here(cx),
            waited,
        )
    }

    /// The process under this tab ended and the list has not yet said why: no card for a moment.
    fn ending_waits(&self, cx: &App) -> bool {
        self.local.is_none()
            && self.ended_at.is_some()
            && matches!(self.phase, Phase::Ended { .. })
            && self.ending(cx) == park::Ending::Wait
    }

    /// The chat under this tab was put to sleep: the tab shows it asleep. Nobody clicked, so nothing is asked while
    /// it is the tab in front.
    fn stopped_under(&mut self, cx: &mut Context<Self>) {
        log::info!("terminal {}: its chat is asleep; the tab stays", self.log_name());
        self.ended_at = None;
        self.exit_note = None;
        self.rest(self.hidden_since.is_some(), cx);
        self.changed(cx);
    }

    /// The server's list changed.
    fn on_list(&mut self, cx: &mut Context<Self>) {
        if self.login_retry
            && let Some((account, attempt)) = &self.login
            && let Some(no) = self.app.read(cx).login_refused(&self.machine, account, *attempt)
        {
            self.login_retry = false;
            self.phase = Phase::Ended { note: no.why, retry: no.again, code: None };
            return self.changed(cx);
        }
        if self.local.is_some() || self.page.is_some() {
            return;
        }
        match &self.phase {
            Phase::Ended { .. } if self.ended_at.is_some() => match self.ending(cx) {
                park::Ending::Stopped => return self.stopped_under(cx),
                park::Ending::Wait => {}
                park::Ending::Ended => {
                    self.ended_at = None;
                    cx.notify();
                }
            },
            Phase::Parked => {
                if let Some(phase) = self.parked_stop(cx) {
                    self.phase = phase;
                    return self.changed(cx);
                }
            }
            _ => {}
        }
        self.tell_unsettled(cx);
        self.asleep_list(cx);
    }

    /// "<title> - <machine>", as the tab shows it.
    pub fn ended(&self) -> bool {
        !matches!(self.phase, Phase::Open) && !self.phase.connecting()
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TermEvent::Changed);
        cx.notify();
    }

    // ---------- connecting ----------

    /// Asks for a ticket, then dials. Also Reconnect and Try again.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if self.login.is_some() {
            return self.login_again(cx);
        }
        if self.talk.is_some() {
            return self.open_page(cx);
        }
        self.patient = false;
        self.reviving = false;
        self.unsent = false;
        self.stop_reconnect();
        self.backoff = Backoff::default();
        if self.local.is_some() {
            return self.start_local(cx);
        }
        self.dial_again(cx);
    }

    /// Try again in a sign-in or sign-out tab: its ticket is used up, so the whole thing starts over in a new tab,
    /// and this one goes when that opens (`on_app`).
    fn login_again(&mut self, cx: &mut Context<Self>) {
        let Some((account, attempt)) = self.login.clone() else { return };
        self.epoch += 1;
        self.quiet = false;
        self.cut_conn();
        self.pending.clear();
        self.login_retry = true;
        self.phase = Phase::Ticket;
        let machine = self.machine.clone();
        if !self.app.update(cx, |s, cx| s.login_again(machine, &account, attempt, cx)) {
            // another tab is already on it
            cx.emit(TermEvent::Close);
        }
        self.changed(cx);
    }

    /// A local terminal: the shell starts in its PTY, and its events are read as the hub's are. Restart comes here
    /// too, with a clean screen.
    fn start_local(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.local.clone() else { return };
        self.epoch += 1;
        self.drop_conn();
        self.pty = None;
        self.pending.clear();
        self.exit_note = None;
        self.exit_code = None;
        self.hub_sizes = false;
        self.owner = true;
        self.in_snapshot = false;
        self.apply_size(false);
        let (cols, rows) = self.size;
        match local::spawn(&p, cols, rows) {
            Ok((conn, pty)) => {
                self.conn = Some(conn.tx);
                self.pty = Some(pty);
                self.fresh = true;
                self.phase = Phase::Dial;
                self.read(conn.rx, self.epoch, cx);
            }
            Err(e) => {
                log::warn!("local terminal: {} wouldn't start: {e}", p.name);
                self.phase = Phase::Failed(format!("{} wouldn't start: {e}", p.program));
            }
        }
        self.changed(cx);
    }

    /// A local terminal running something other than its shell (a build, an editor): its name, so closing the tab
    /// asks first.
    pub fn busy(&self) -> Option<String> {
        #[cfg(test)]
        if let Some(what) = &self.test_busy {
            return Some(what.clone());
        }
        self.pty.as_ref().filter(|_| self.phase == Phase::Open).and_then(|p| p.busy())
    }

    /// A tab reopened at launch before the server has answered: if the server or the hub is away, it keeps trying as
    /// a dropped link does (the bar says Reconnecting) instead of stopping at the first failure.
    pub fn keep_trying(&mut self) {
        self.patient = self.local.is_none() && self.phase.connecting();
        self.unchecked = self.local.is_none();
    }

    /// A tab reopened at launch as stopped, on the saved list's word: it waits for `checked` too.
    pub fn await_check(&mut self) {
        self.unchecked = self.local.is_none();
    }

    /// The server has answered and this tab, reopened at launch, stays: from now on it asks about a sleeping chat.
    /// `alive`: the server's list has the chat as running; a tab that was reopened as stopped attaches instead.
    pub fn checked(&mut self, alive: bool, cx: &mut Context<Self>) {
        self.unchecked = false;
        if !self.phase.connecting() && self.reconnect.is_none() {
            self.patient = false;
        }
        let on_list = matches!(&self.phase, Phase::Need { need: Need::Resume, message } if message == STOPPED_AUTO);
        if alive && on_list {
            return self.connect(cx);
        }
        cx.notify();
    }

    /// A resume did not bring the chat back (its job failed, or the server still says "not running"): keys that
    /// waited for it are dropped, and the card says so.
    fn revive_failed(&mut self) {
        if std::mem::take(&mut self.reviving) {
            self.unsent = self.ahead.state(Instant::now()) != typeahead::Held::Nothing;
        }
        self.ahead.clear();
    }

    /// The server has gone quiet and the person does not want to wait for the link to be given up: a new one now.
    fn reconnect_quiet(&mut self, cx: &mut Context<Self>) {
        log::warn!("terminal {}: reconnecting at the person's ask, the hub was not answering", self.log_name());
        if let Some((account, attempt)) = self.login.clone() {
            // the try on the silent connection is over, so a new one may start
            let machine = self.machine.clone();
            self.app.update(cx, |s, cx| s.login_closed(&machine, &account, attempt, cx));
            return self.login_again(cx);
        }
        self.reconnect.get_or_insert_with(Reconnect::default).wait_id += 1;
        self.paste_cut |= self.pasting > 0;
        self.dial_again(cx);
    }

    /// One line for the log about where this terminal stands: what a "frozen" tab was doing when the app was quit.
    pub fn state_line(&self, cx: &App) -> String {
        let ago =
            |t: Option<Instant>| t.map_or("never".to_string(), |t| format!("{:.0}s ago", t.elapsed().as_secs_f32()));
        let key = self.last_key.get();
        let typed = if key > 0.0 { format!("{:.0}s ago", (AppState::now() - key).max(0.0)) } else { "never".into() };
        format!(
            "{}: {:?}{}{}, output {}, typed {}, {} waiting, drawn {} of {}, redrawn late {}",
            self.log_name(),
            self.phase,
            if self.quiet { ", hub quiet" } else { "" },
            if self.reconnect.is_some() { ", reconnecting" } else { "" },
            ago(self.last_in),
            typed,
            self.pending.len(),
            self.grid_view.read(cx).drawn,
            self.content,
            self.healed
        )
    }

    /// The chat for the log: its machine and background id, never its title.
    fn log_name(&self) -> String {
        let bg: String = self.bg.as_deref().unwrap_or("-").chars().take(8).collect();
        format!("{} {bg}", self.machine)
    }

    fn dial_again(&mut self, cx: &mut Context<Self>) {
        if !self.same_home(cx) {
            return;
        }
        self.epoch += 1;
        let epoch = self.epoch;
        self.quiet = false;
        self.cut_conn();
        self.pending.clear();
        self.phase = Phase::Ticket;
        self.exit_note = None;
        self.exit_code = None;
        self.ended_at = None;
        let Some(req) = term_request(&self.machine, self.bg.as_deref(), self.sid.as_deref(), self.prefer_bg) else {
            self.phase = Phase::Failed(
                "Switchboard couldn't identify this chat. Open it again from the board or History.".into(),
            );
            return self.changed(cx);
        };
        let app = self.app.read(cx);
        let core = app.page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.term_ticket(&req) }).await;
            let _ = this.update(cx, |t, cx| t.took_ticket(epoch, res, cx));
        })
        .detach();
        self.changed(cx);
    }

    fn took_ticket(&mut self, epoch: u64, res: Result<TermTicket, TermError>, cx: &mut Context<Self>) {
        if epoch != self.epoch || !self.same_home(cx) {
            return;
        }
        match res {
            Ok(ticket) => {
                if let Some(bg) = ticket.bg.clone().filter(|b| !b.is_empty()) {
                    self.bg = Some(bg);
                }
                if let Some(title) = ticket.title.as_deref().filter(|s| !s.trim().is_empty()) {
                    self.title = names::split(title).0;
                }
                if let Some(l) = ticket.label.clone().filter(|s| !s.is_empty()) {
                    self.label = l;
                }
                self.dial(&ticket, cx);
            }
            Err(e) if (self.reconnect.is_some() || self.patient) && reconnect::ticket_retry(&e) => {
                // the server or the machine is away for a moment: wait and try again
                if !self.retry_later(cx) {
                    self.revive_failed();
                    self.phase = match e {
                        TermError::Need { need, message } => Phase::Need { need, message },
                        TermError::Core(e) => Phase::Failed(e.to_string()),
                    };
                }
            }
            Err(e) => {
                // a plain answer (not running, open on its machine): nothing to wait out, and what waited for a
                // resume was not sent
                self.patient = false;
                self.revive_failed();
                self.stop_reconnect();
                self.phase = match e {
                    TermError::Need { need, message } => Phase::Need { need, message },
                    TermError::Core(e) => Phase::Failed(e.to_string()),
                };
                if self.stopped() {
                    self.asleep_again();
                }
            }
        }
        self.changed(cx);
    }

    /// The next try at coming back, after the backoff's wait. False once it has tried for long enough.
    fn retry_later(&mut self, cx: &mut Context<Self>) -> bool {
        self.backoff.dropped(Instant::now());
        let Some(wait) = self.backoff.wait() else {
            self.stop_reconnect();
            return false;
        };
        let r = self.reconnect.get_or_insert_with(Reconnect::default);
        r.wait_id += 1;
        let g = r.wait_id;
        self.epoch += 1;
        let epoch = self.epoch;
        self.cut_conn();
        self.phase = Phase::Ticket;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |t, cx| {
                if t.epoch == epoch && t.reconnect.as_ref().is_some_and(|r| r.wait_id == g) {
                    t.dial_again(cx);
                }
            });
        })
        .detach();
        true
    }

    /// The automatic reconnect is over (given up, or another attach takes its place): keys that waited for it are
    /// dropped with it, never sent into whatever is attached next.
    fn stop_reconnect(&mut self) {
        self.reconnect = None;
        self.waking = false;
        self.ahead.clear();
    }

    /// "Reconnect now" while it is coming back by itself: skip the rest of the wait.
    fn reconnect_now(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.reconnect.as_mut() {
            r.wait_id += 1;
            self.dial_again(cx);
        }
    }

    fn dial(&mut self, ticket: &TermTicket, cx: &mut Context<Self>) {
        let (cols, rows) = self.want.unwrap_or(self.size);
        self.hub_sizes = false;
        self.owner = true;
        self.in_snapshot = false;
        self.apply_size(false);
        // coming back with a screen: keep this view's own scrollback, the hub sends only the screen
        #[cfg(test)]
        if ticket.ws == TEST_WS {
            self.phase = Phase::Dial;
            return; // (a real connection's thread would wake the test's own scheduler)
        }
        let conn = self.app.read(cx).core.term_connect(ticket, cols, rows, !self.has_output, self.login.is_some());
        self.conn = Some(conn.tx);
        self.fresh = true;
        self.phase = Phase::Dial;
        self.read(conn.rx, self.epoch, cx);
    }

    /// Reads the hub's events in batches and parses them a slice at a time (`PARSE_BUDGET`), drawing frames in between;
    /// it reads no more until what it has is parsed, so a flood waits in the bounded channel, then the hub.
    fn read(&mut self, rx: Receiver<FromHub>, epoch: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while batch.len() < 512 {
                    match rx.try_recv() {
                        Ok(more) => batch.push(more),
                        Err(_) => break,
                    }
                }
                let last = matches!(batch.last(), Some(FromHub::Closed(_)));
                let mut more = match this.update(cx, |t, cx| t.on_hub(epoch, batch, cx)) {
                    Ok(m) => m,
                    Err(_) => break,
                };
                while more {
                    cx.background_executor().timer(PARSE_BUDGET).await;
                    more = match this.update(cx, |t, cx| t.work(epoch, cx)) {
                        Ok(m) => m,
                        Err(_) => return,
                    };
                }
                if last {
                    break;
                }
            }
        })
        .detach();
    }

    /// Queues the hub's events and parses what fits in this slice. True if some are left for the next.
    fn on_hub(&mut self, epoch: u64, batch: Vec<FromHub>, cx: &mut Context<Self>) -> bool {
        if epoch != self.epoch {
            return false;
        }
        if let Some(notice) = self.pty.as_ref().and_then(local::Pty::take_interrupt_notice) {
            self.pending.push_back(notice);
        }
        for ev in batch {
            match ev {
                FromHub::Data(b) if b.len() > PARSE_PIECE => {
                    self.pending.extend(b.chunks(PARSE_PIECE).map(|p| FromHub::Data(p.to_vec())));
                }
                ev => self.pending.push_back(ev),
            }
        }
        self.work(epoch, cx)
    }

    /// Parses queued events for up to `PARSE_BUDGET`. True if some are left.
    fn work(&mut self, epoch: u64, cx: &mut Context<Self>) -> bool {
        if epoch != self.epoch {
            // an old connection's leftovers (a new one cleared them, and may have queued its own)
            return false;
        }
        let start = Instant::now();
        let before = self.phase.clone();
        let mut seen = 0;
        while start.elapsed() < PARSE_BUDGET {
            let Some(ev) = self.pending.pop_front() else { break };
            seen += 1;
            match ev {
                FromHub::Connected => {
                    if self.phase == Phase::Dial {
                        self.phase = Phase::Hub;
                    }
                }
                FromHub::Status(s) => {
                    if s == "open" {
                        self.opened(cx);
                    } else if self.phase == Phase::Dial {
                        self.phase = Phase::Hub;
                    }
                }
                FromHub::Size { cols, rows } => {
                    // the terminal's size from here on in the stream: what follows was written for it
                    self.hub_sizes = true;
                    self.resize_grid(cols, rows);
                }
                FromHub::Owner(o) => self.owner = o,
                FromHub::Pasted => {
                    self.pasting = self.pasting.saturating_sub(1);
                    self.box_taken(cx);
                    if self.conversation.is_some() {
                        cx.notify();
                    }
                }
                FromHub::CutOff => self.paste_stopped_note(cx),
                FromHub::InputFailed => self.note(
                    "Some input did not reach the terminal",
                    "Check what the shell received before typing it again.",
                    cx,
                ),
                FromHub::SnapshotBegin => {
                    // the screen follows, for a clean grid: this view's scrollback stays above it
                    self.rebuild();
                    crate::perf::term(|t| t.snapshots += 1);
                    self.in_snapshot = true;
                    self.quiet_until = self.quiet_until.max(AppState::now() + 1.0);
                }
                FromHub::SnapshotEnd => self.in_snapshot = false,
                FromHub::Data(bytes) => {
                    if self.fresh {
                        // A new connection redraws everything: start from a clean screen, the scrollback kept.
                        self.rebuild();
                    }
                    if self.phase != Phase::Open {
                        self.opened(cx);
                    }
                    let now = AppState::now();
                    if !self.in_snapshot && now >= self.quiet_until && now - self.last_key.get() > 0.6 {
                        self.last_out = Some(now);
                    }
                    self.last_in = Some(Instant::now());
                    crate::perf::bytes(bytes.len());
                    crate::perf::term(|t| {
                        t.chunks += 1;
                        t.bytes += bytes.len();
                    });
                    crate::perf::time(crate::perf::Kind::Hub, || self.parser.advance(&mut self.term, &bytes));
                    self.has_output = true;
                }
                FromHub::Exit { code, note } if self.local.is_some() => {
                    self.exit_code = Some(code);
                    self.exit_note = note;
                }
                FromHub::Exit { code, note } => {
                    let what = if self.is_codex(cx) { "The Codex terminal" } else { "claude attach" };
                    self.exit_code = Some(code);
                    self.exit_note = Some(note.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| match code {
                        Some(c) if c != 0 => format!(
                            "{what} ended with code {c}. Check the board to see whether the chat is still running."
                        ),
                        _ => format!("{what} ended. Reconnect to attach again."),
                    }));
                }
                FromHub::Error(e) => self.exit_note = Some(e),
                FromHub::Quiet(q) => {
                    if q != self.quiet {
                        log::warn!(
                            "terminal {}: the hub {}",
                            self.log_name(),
                            if q { "has not answered what was typed" } else { "answers again" }
                        );
                    }
                    self.quiet = q;
                }
                FromHub::Closed(c) => {
                    if !matches!(c, Closed::Normal | Closed::ByClient) {
                        log::warn!("terminal {}: link closed: {}", self.log_name(), c.message());
                    }
                    self.quiet = false;
                    let cut = std::mem::take(&mut self.pasting) > 0;
                    self.paste_cut |= cut && matches!(c, Closed::Lost(_));
                    self.conn = None;
                    self.mouse_held = None;
                    self.pending.clear();
                    let exit = self.exit_code.take();
                    if self.local.is_some() {
                        // A shell that exits cleanly (exit, Ctrl-D) takes its tab with it; an error keeps the last
                        // output with Restart.
                        self.pty = None;
                        self.leaving = false;
                        self.quit_key = None;
                        let note = self.exit_note.take();
                        if exit_closes_tab(exit) {
                            self.phase = Phase::Ended { note: String::new(), retry: true, code: None };
                            cx.emit(TermEvent::Close);
                            continue;
                        }
                        let code = exit.flatten().unwrap_or(1);
                        let note = note
                            .unwrap_or_else(|| format!("The shell exited with code {code}. The last output is above."));
                        self.phase = Phase::Ended { note, retry: true, code: Some(code) };
                        continue;
                    }
                    if let Some((account, attempt)) = self.login.clone() {
                        // A sign-in is done when its program is: no reconnect, the account is read again. When
                        // the link went first, the program went with it, so it says so and offers another try.
                        let said = self.exit_note.take().filter(|_| exit.is_none());
                        self.phase = if login_ended(exit) {
                            // (Ctrl+C ends it with a code too)
                            let failed = exit != Some(Some(0));
                            let note = if failed { LOGIN_STOPPED } else { "Done. You can close this tab." };
                            Phase::Ended { note: note.into(), retry: failed, code: None }
                        } else {
                            Phase::Ended { note: login_lost(said, &c), retry: true, code: None }
                        };
                        let machine = self.machine.clone();
                        self.app.update(cx, |s, cx| s.login_closed(&machine, &account, attempt, cx));
                        continue;
                    }
                    let asked = end_asked(std::mem::take(&mut self.leaving), self.quit_key.take(), Instant::now());
                    let attached = self.has_output || self.reconnect.is_some() || self.patient;
                    if !asked && reconnect::after_close(&c, exit, attached) && self.retry_later(cx) {
                        // the link dropped: back by itself, the screen kept
                        self.exit_note = None;
                        continue;
                    }
                    if (exit_closes_tab(exit) && asked) || left_chat(exit) {
                        // `exit`, `/exit` or Ctrl-D: the process is done, so the tab goes, as in a real terminal. A
                        // clean end nobody asked for (attached elsewhere, a restart) keeps the tab, with Reconnect.
                        self.exit_note = None;
                        self.phase = Phase::Ended { note: String::new(), retry: true, code: None };
                        cx.emit(TermEvent::Close);
                        continue;
                    }
                    let code = exit.flatten().filter(|c| *c != 0 && *c != 255);
                    let note = match code {
                        Some(c) => format!("Process exited (code {c}). The last output is above."),
                        None => self.exit_note.take().unwrap_or_else(|| c.message()),
                    };
                    self.exit_note = None;
                    self.phase = Phase::Ended { note, retry: !matches!(c, Closed::Origin), code };
                    // Switchboard may have stopped the chat by itself: then this is no "Process exited" and no
                    // "Detached", the tab becomes a stopped one (park.rs `ending`). The hub is often ahead of
                    // the list, so the list is asked again and given a moment before any card shows.
                    self.ended_at = Some(Instant::now());
                    match self.ending(cx) {
                        park::Ending::Stopped => self.stopped_under(cx),
                        park::Ending::Ended => self.ended_at = None,
                        park::Ending::Wait => self.await_ending(cx),
                    }
                }
            }
        }
        self.drain(cx);
        self.arm_sync(cx);
        crate::perf::term(|t| t.slices += 1);
        if self.conpty() {
            // every slice, not only every frame drawn: a hide between two frames counts (settle.rs)
            let shown = self.term.mode().contains(TermMode::SHOW_CURSOR);
            self.settle.see(shown, Instant::now());
        }
        if self.phase != before {
            // the bars change with it: at once
            cx.emit(TermEvent::Changed);
            cx.notify();
        }
        if seen > 0 {
            self.content += 1;
            self.repaint(cx);
        }
        !self.pending.is_empty()
    }

    /// Output changed the screen: a repaint now, or with the others of this frame (pace.rs).
    fn repaint(&mut self, cx: &mut Context<Self>) {
        match self.pace.changed(Instant::now()) {
            pace::Step::Now => {
                crate::perf::term(|t| t.notifies += 1);
                cx.notify();
            }
            pace::Step::Later(wait) => {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |t, cx| {
                        t.pace.fire(Instant::now());
                        crate::perf::term(|t| t.notifies += 1);
                        cx.notify();
                    });
                })
                .detach();
            }
            pace::Step::Waiting => crate::perf::term(|t| t.shared += 1),
        }
    }

    /// A clean grid at the current size for a new screen, with this view's scrollback above it. The scrollback
    /// stays where it is (writing all of it into a new grid held the window up for as long as it took); only a
    /// grid of another size than the one coming is built anew.
    fn rebuild(&mut self) {
        let start = Instant::now();
        let same = (self.term.columns(), self.term.screen_lines()) == (self.size.0 as usize, self.size.1 as usize);
        if self.has_output && same {
            sb_core::term::screen::keep_history(&mut self.term);
        } else {
            let mut fresh = new_term(self.size.0, self.size.1, &self.events);
            if self.has_output {
                sb_core::term::screen::carry_history(&mut self.term, &mut fresh);
            }
            self.term = fresh;
        }
        self.parser = Processor::new();
        self.fresh = false;
        crate::perf::term(|t| t.rebuild += start.elapsed());
    }

    /// The grid takes the size the hub says the terminal has now.
    fn resize_grid(&mut self, cols: u16, rows: u16) {
        if (cols, rows) == self.size || cols == 0 || rows == 0 {
            return;
        }
        self.size = (cols, rows);
        self.quiet_until = self.quiet_until.max(AppState::now() + 1.0);
        self.term.resize(GridSize { cols: cols as usize, rows: rows as usize });
    }

    /// The process ended and the list still has the chat as running: the list is asked for now and twice more, and
    /// the tab looks again when the moment it gives the list is over (the card shows then, if nothing else did).
    fn await_ending(&mut self, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        self.app.update(cx, |s, cx| {
            for ms in [700, 3000, 7000] {
                s.refresh_in(Duration::from_millis(ms), cx);
            }
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(park::ENDING_WAIT + Duration::from_millis(100)).await;
            let _ = this.update(cx, |t, cx| {
                if t.epoch == epoch && t.ended_at.is_some() {
                    t.on_list(cx);
                    t.changed(cx);
                }
            });
        })
        .detach();
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Open;
        self.patient = false;
        self.reconnect = None;
        self.waking = false;
        self.backoff.opened(Instant::now());
        self.quiet_until = AppState::now() + 2.0;
        self.flags_asked = false;
        // The view may have changed size while connecting, and a resize sent before the hub opened may be lost:
        // say the size once more now (to a hub that sends sizes, as what this view would like).
        if !self.hub_sizes {
            self.apply_size(false);
        }
        if let Some(tx) = &self.conn {
            let (cols, rows) = if self.hub_sizes { self.want.unwrap_or(self.size) } else { self.size };
            self.retry_resize = tx.try_send(ToHub::Resize { cols, rows }).is_err();
            if self.focused {
                self.retry_focus = self.retry_resize || tx.try_send(ToHub::Focus).is_err();
            }
        }
        self.unsent = false;
        self.asleep_opened(cx);
        // Typed before this app was closed, and still in the terminal's box.
        if !self.line.draft() && self.key.as_ref().is_some_and(|k| self.app.read(cx).settings.drafts.contains(k)) {
            self.line.pasted();
            if self.key.as_ref().is_some_and(|k| self.app.read(cx).settings.drafts_maybe.contains_key(k)) {
                self.line.doubt();
            }
        }
        if std::mem::take(&mut self.paste_cut) {
            self.paste_cut_note(cx);
        }
        // (the link may have dropped before a resumed chat was ready: the wait for that starts over)
        let revived = std::mem::take(&mut self.reviving) || self.settling.is_some();
        let step = revive::flush(revived, self.replies > 0);
        if step == revive::Flush::Discard {
            // a reply from the answer card is on its way in: it goes in alone
            self.ahead.clear();
            self.settling = None;
            return;
        }
        if step == revive::Flush::Settle {
            // A stopped chat is back: what was typed meanwhile goes in once Claude Code has drawn its prompt, and
            // keys typed until then go in behind it. A file's path waits for that too, with nothing typed.
            self.settle_in(cx);
            return;
        }
        // what was typed while the link was away, if that was a moment ago (typeahead.rs)
        self.send_held(cx);
    }

    /// Waits until the chat that was just brought back is ready for input, then sends what waited for it.
    fn settle_in(&mut self, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        self.settling = Some(epoch);
        cx.spawn(async move |this, cx| {
            let (mut waited, mut ready) = (Duration::ZERO, Duration::ZERO);
            loop {
                cx.background_executor().timer(REVIVE_LOOK).await;
                waited += REVIVE_LOOK;
                let on = this.update(cx, |t, cx| {
                    if !t.settling() || t.settling != Some(epoch) {
                        return false;
                    }
                    ready = if t.takes_input() { ready + REVIVE_LOOK } else { Duration::ZERO };
                    if ready < REVIVE_SETTLE && waited < REVIVE_LIMIT {
                        return true;
                    }
                    t.settling = None;
                    t.send_held(cx);
                    cx.notify();
                    false
                });
                if !matches!(on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The program on this connection reads what is typed: it asked for bracketed pastes, as Claude Code and Codex do
    /// when they start to, and its screen has come.
    fn takes_input(&self) -> bool {
        let grid = self.term.grid();
        !self.fresh
            && !self.in_snapshot
            && self.term.mode().contains(TermMode::BRACKETED_PASTE)
            && (0..grid.screen_lines() as i32).any(|l| (&grid[Line(l)]).into_iter().any(|c| c.c != ' '))
    }

    /// Redraw (Cmd+Shift+R, the Terminal menu): the hub sends the screen again, and this view draws it on a clean
    /// grid. A screen that looks wrong (leftover letters in the status line) comes right.
    pub fn redraw(&mut self, cx: &mut Context<Self>) {
        let Some(tx) = self.conn.as_ref().filter(|_| self.phase == Phase::Open) else { return };
        let _ = tx.try_send(ToHub::Redraw);
        self.quiet_until = self.quiet_until.max(AppState::now() + 1.0);
        cx.notify();
    }

    /// This view has focus (or was clicked): the shared terminal takes its size, and it answers the program.
    fn take_size(&mut self) {
        if !self.hub_sizes || self.owner {
            return;
        }
        if let Some(tx) = self.conn.as_ref().filter(|_| self.phase == Phase::Open) {
            self.retry_focus = self.retry_resize || tx.try_send(ToHub::Focus).is_err();
            if self.retry_focus {
                return;
            }
            // the hub makes this view the owner for this; say so here at once, so the focus report goes out
            self.owner = true;
        }
    }

    /// The tab lets go of its link. What was typed or pasted just before still goes out.
    fn drop_conn(&mut self) {
        self.end_conn(ToHub::Close);
    }

    /// A new link takes this one's place: nothing more goes out on the old one, or its text would mix with the new.
    fn cut_conn(&mut self) {
        self.end_conn(ToHub::Cut);
    }

    fn end_conn(&mut self, how: ToHub) {
        self.retry_resize = false;
        self.retry_focus = false;
        self.pasting = 0;
        if let Some(tx) = self.conn.take() {
            let _ = tx.try_send(how);
        }
    }

    /// The color picker goes away under the pointer: the scheme it rested on was only shown.
    fn close_colors(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.colors_open) {
            colors::set_preview(None, cx);
        }
    }

    /// The tab, sheet or window that held this terminal is gone: detach, and a sign-in that was still open in it is
    /// over, so Sign in works again right away.
    pub fn closed(&mut self, cx: &mut Context<Self>) {
        let unfinished = !matches!(self.phase, Phase::Ended { .. }) && !self.login_retry;
        if let Some((account, attempt)) = self.login.clone().filter(|_| unfinished) {
            let machine = self.machine.clone();
            self.app.update(cx, |s, cx| s.login_closed(&machine, &account, attempt, cx));
        }
        self.close_colors(cx);
        self.detach();
    }

    /// All the text so far, a line the terminal wrapped as one line. For reading a sign-in's link and code: never
    /// log or keep it. (ConPTY doesn't always say that a line went on, so there a full one counts as wrapped.)
    pub(crate) fn said(&self) -> Vec<String> {
        let grid = self.term.grid();
        let (cols, full) = (self.term.columns(), self.conpty());
        let mut out = vec![String::new()];
        for l in -(grid.history_size() as i32)..self.term.screen_lines() as i32 {
            let row = &grid[Line(l)];
            let last = &row[Column(cols - 1)];
            let wraps = last.flags.contains(Flags::WRAPLINE) || full && last.c != ' ';
            let line = out.last_mut().unwrap();
            line.extend(
                (0..cols).map(|c| &row[Column(c)]).filter(|c| !c.flags.contains(Flags::WIDE_CHAR_SPACER)).map(|c| c.c),
            );
            if !wraps {
                line.truncate(line.trim_end().len());
                out.push(String::new());
            }
        }
        out
    }

    /// Made-up output, as if it came from the hub.
    #[cfg(any(test, feature = "shots"))]
    pub(crate) fn hear(&mut self, last: Vec<FromHub>, cx: &mut Context<Self>) {
        let mut more = self.on_hub(self.epoch, last, cx);
        while more {
            more = self.work(self.epoch, cx); // all of it, as `read` does: one slice can end before the last event
        }
    }

    /// Detach: close the connection. The chat keeps running on its machine.
    pub fn detach(&mut self) {
        self.epoch += 1;
        self.stop_reconnect();
        self.drop_conn();
    }

    /// Starts the sleeping chat, whole or from a summary: its job first; `on_app` asks for the ticket when it ends.
    /// Only a chat that is asleep, or didn't start: a second click finds the first one's start on its way.
    pub(crate) fn start_way(&mut self, way: Way, cx: &mut Context<Self>) {
        let (Some(sid), true) = (self.sid.clone(), self.can_start()) else { return };
        let chat = crate::state::Asleep {
            machine: self.machine.clone(),
            sid,
            title: self.chat(cx).map_or_else(|| self.title.clone(), |s| s.title.clone()),
            label: self.label.clone(),
            agent: self
                .chat(cx)
                .and_then(|s| s.agent.clone())
                .or_else(|| self.asleep.agent.map(|a| a.key().to_string())),
        };
        self.epoch += 1;
        self.stop_reconnect();
        self.ended_at = None;
        self.drop_conn();
        self.reviving = true;
        self.unsent = false;
        self.settling = None;
        self.ahead.wait_up_to(typeahead::REVIVE_KEEP);
        self.upload_job = None;
        self.phase = Phase::Job(String::new());
        let told = self.starting(way);
        let epoch = self.epoch;
        let weak = cx.entity().downgrade();
        self.app.update(cx, |s, cx| {
            s.start_asleep(
                chat,
                way,
                told,
                move |res, cx| {
                    let _ = weak.update(cx, |t, cx| {
                        if t.epoch != epoch {
                            return;
                        }
                        t.start_result(res, cx);
                    });
                },
                cx,
            )
        });
        self.changed(cx);
    }

    fn start_result(&mut self, res: Result<Option<String>, String>, cx: &mut Context<Self>) {
        match res {
            Ok(Some(jid)) => self.phase = Phase::Job(jid),
            Ok(None) => return self.attach_after_start(cx), // it is up already
            Err(e) => {
                self.revive_failed();
                self.phase = Phase::Failed(e);
            }
        }
        self.changed(cx);
    }

    /// The server said this chat is not running, and the tab knows which chat it is.
    fn stopped(&self) -> bool {
        self.key.is_some() && matches!(self.phase, Phase::Need { need: Need::Resume, .. })
    }

    /// A stopped chat is on its way back (its resume job, or the attach after it).
    pub fn coming_back(&self) -> bool {
        self.reviving && self.phase.connecting()
    }

    /// A relaunch of this chat started: wait for its job, then attach to the chat's new background session.
    pub fn follow_job(&mut self, job: String, cx: &mut Context<Self>) {
        if self.talk.is_some() {
            return; // (this one keeps running: another model counts from its next message)
        }
        self.epoch += 1;
        self.reviving = false;
        self.ended_at = None;
        self.stop_reconnect();
        self.drop_conn();
        self.upload_job = None;
        self.phase = Phase::Job(job);
        self.changed(cx);
    }

    /// Reads what the chat runs with, for the bar's flags summary.
    pub fn load_flags(&mut self, cx: &mut Context<Self>) {
        if !self.same_home(cx) {
            return;
        }
        let (Some(sid), m) = (self.sid.clone(), self.machine.clone()) else { return };
        let app = self.app.read(cx);
        let core = app.page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.flags_view(&m, &sid) }).await;
            if let Ok(v) = res {
                let _ = this.update(cx, |t, cx| {
                    t.flags_sum = Some(v.summary).filter(|s| !s.is_empty());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Attached.
    pub fn live(&self) -> bool {
        self.phase == Phase::Open
    }

    /// Attached and ready to type into: a chat that was just brought back has drawn its prompt.
    pub(crate) fn ready(&self) -> bool {
        self.live() && !self.settling()
    }

    /// Types slash commands into the chat one at a time, as if from the keyboard (the flags drawer's live changes).
    /// They go to the connection that is open now: after a reconnect (or a restart onto another session) the rest
    /// are not typed into whatever is attached then.
    pub fn type_cmds(&mut self, cmds: Vec<String>, cx: &mut Context<Self>) {
        let link = self.epoch;
        cx.spawn(async move |this, cx| {
            for c in cmds {
                for (bytes, pause) in [(c.into_bytes(), 160), (b"\r".to_vec(), 900)] {
                    let sent = this.update(cx, |t, cx| same_link(link, t.epoch, t.live()) && t.send_keys(bytes, cx));
                    if !matches!(sent, Ok(true)) {
                        return;
                    }
                    cx.background_executor().timer(Duration::from_millis(pause)).await;
                }
            }
        })
        .detach();
    }

    /// Pastes `text`, a path (a bracketed paste, no Enter), once the chat is ready for it. A tab that doesn't open in
    /// a couple of minutes gets nothing, and a notice says so with the path.
    pub fn paste_when_open(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(p) = self.visible_page().or_else(|| self.sleeping().then(|| self.asleep_page(cx))) {
            return p.update(cx, |p, cx| p.add_text(&text, cx));
        }
        let target = self.key.clone();
        cx.spawn(async move |this, cx| {
            for ticks in 0.. {
                let step = this.update(cx, |t, cx| {
                    // A path can wait through reconnect. Never type it into a
                    // replacement chat or into a terminal hidden by Chat.
                    let step = if target != t.key || t.chat(cx).is_some_and(|s| Some(&s.key) != target.as_ref()) {
                        upload::ReplyStep::GiveUp
                    } else if let Some(page) = t.visible_page() {
                        page.update(cx, |p, cx| p.add_text(&text, cx));
                        return upload::ReplyStep::Type;
                    } else {
                        // An answer card sends its text and Return separately.
                        // Never insert a path between them.
                        upload::paste_step(t.path_step() == upload::ReplyStep::Type, ticks)
                    };
                    match step {
                        upload::ReplyStep::Type => {
                            let bracketed = t.term.mode().contains(TermMode::BRACKETED_PASTE);
                            let before = t.pasting;
                            t.pasted(&text, bracketed, cx);
                            if t.local.is_none() && t.pasting == before {
                                let (title, sub) = upload::not_pasted(&text);
                                t.app.update(cx, |s, cx| s.toast(title, Some(sub), true, cx));
                            }
                        }
                        upload::ReplyStep::GiveUp => {
                            let (title, sub) = upload::not_pasted(&text);
                            t.app.update(cx, |s, cx| s.toast(title, Some(sub), true, cx));
                        }
                        _ => {}
                    }
                    step
                });
                if !matches!(step, Ok(upload::ReplyStep::Wait)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
        })
        .detach();
    }

    // Keep input typed during a resume, including when the server found the chat awake already.
    fn attach_after_start(&mut self, cx: &mut Context<Self>) {
        let (ahead, reviving) = (std::mem::take(&mut self.ahead), self.reviving);
        self.connect(cx);
        self.ahead = ahead;
        self.reviving = reviving;
    }

    fn on_app(&mut self, ev: &AppEvent, cx: &mut Context<Self>) {
        if let (true, AppEvent::OpenLogin { account, ticket, .. }) = (self.login_retry, ev)
            && ticket.machine == self.machine
            && self.login.as_ref().is_some_and(|(a, _)| a == account)
        {
            return cx.emit(TermEvent::Close);
        }
        let Phase::Job(id) = &self.phase else { return };
        match ev {
            AppEvent::JobDone { id: done, machine, sid, bg } if done == id => {
                self.asleep_started(sid.as_deref());
                if let Some(m) = machine {
                    self.machine = m.clone();
                }
                if sid.is_some() {
                    self.sid = sid.clone();
                }
                // A job that reported no background id leaves an ordinary chat: an older one is not asked for again.
                self.prefer_bg = prefer_bg_after(bg.as_deref());
                if bg.is_some() {
                    self.bg = bg.clone();
                }
                if let Some(s) = &self.sid {
                    self.key = Some(format!("{}:{}", self.machine, s));
                }
                self.upload_job = self.key.clone().map(|key| (self.epoch, key));
                if self.label.is_empty() {
                    self.label = self.app.read(cx).snap.label_of(&self.machine).unwrap_or_else(|| self.machine.clone());
                }
                self.attach_after_start(cx);
            }
            AppEvent::JobFailed { id: failed, error } if failed == id => {
                self.revive_failed();
                self.phase = Phase::Failed(error.clone());
                self.changed(cx);
            }
            _ => {}
        }
    }

    /// The question that keeps this Install or Update tab from trying again: that agent's chats run there.
    fn setup_question(&self, cx: &App) -> Option<crate::state::SetupAsk> {
        let (account, attempt) = self.login.as_ref()?;
        let ended = matches!(self.phase, Phase::Ended { retry: true, .. });
        self.app.read(cx).setup_asks_tab(&self.machine, account, *attempt).filter(|_| ended).cloned()
    }

    #[cfg(test)]
    pub fn is_try(&self, n: u64) -> bool {
        self.login.as_ref().is_some_and(|l| l.1 == n)
    }

    #[cfg(test)]
    pub fn press_enter(&mut self, cx: &mut Context<Self>) {
        self.primary(cx)
    }

    /// What Enter (or the card's main button) does when the terminal is not attached.
    fn primary(&mut self, cx: &mut Context<Self>) {
        if self.far {
            return; // (its window has the buttons, and a new try from here would open on the board)
        }
        if self.reconnect.is_some() {
            return self.reconnect_now(cx);
        }
        if let Some(ask) = self.setup_question(cx) {
            // read on this very card, so it goes on
            self.login_retry = true;
            self.phase = Phase::Ticket;
            self.app.update(cx, |s, cx| s.setup_run(ask.machine, ask.agent, ask.op, true, cx));
            return self.changed(cx);
        }
        match &self.phase {
            Phase::Ended { .. } if self.sign_in_took(cx) == Some(Some(true)) => {} // (its card says Finished)
            Phase::Ended { retry: true, .. } | Phase::Failed(_) | Phase::Need { need: Need::Offline, .. } => {
                self.connect(cx)
            }
            Phase::Need { need: Need::Resume, .. } => self.start_way(Way::Whole, cx),
            Phase::Need { need: Need::Terminal, .. } => {
                if let Some(u) = self.url.clone() {
                    crate::state::open_link(cx, &u);
                }
            }
            Phase::Parked => self.unpark(cx),
            _ => {}
        }
    }

    // ---------- size ----------

    /// From the canvas, before each frame: the cell metrics and the room there is.
    fn layout(&mut self, m: Metrics, b: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.geom = Some((m, b));
        let (c, r) = m.grid_for(b);
        let want = (c.min(1000) as u16, r.min(500) as u16);
        if self.want == Some(want) {
            return;
        }
        let first = self.want.is_none();
        self.want = Some(want);
        match size_step(self.hub_sizes, self.phase == Phase::Open, first) {
            SizeStep::Now => {
                self.apply_size(true);
                if self.retry_resize {
                    cx.notify();
                }
            }
            step => {
                // Only once the window stops moving, so a drag does not reflow the program on every frame.
                self.resize_gen += 1;
                let g = self.resize_gen;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(120)).await;
                    let _ = this.update(cx, |t, cx| {
                        if t.resize_gen != g {
                            return;
                        }
                        if step == SizeStep::Ask {
                            if let (Some((cols, rows)), Some(tx)) = (t.want, t.conn.as_ref()) {
                                t.retry_resize = tx.try_send(ToHub::Resize { cols, rows }).is_err();
                                if t.retry_resize {
                                    cx.notify();
                                }
                            }
                        } else {
                            t.apply_size(true);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    // Coalesce backpressure to the latest dimensions. Focus follows resize
    // so the hub never gives the new owner the previous window's size.
    fn retry_size(&mut self) -> bool {
        let Some(tx) = self.conn.as_ref().filter(|tx| !tx.is_closed() && self.phase == Phase::Open) else {
            return false;
        };
        if self.retry_resize {
            let (cols, rows) = self.want.unwrap_or(self.size);
            self.retry_resize = tx.try_send(ToHub::Resize { cols, rows }).is_err();
        }
        if self.retry_focus && !self.retry_resize {
            self.retry_focus = self.focused && tx.try_send(ToHub::Focus).is_err();
            if self.focused && !self.retry_focus {
                self.owner = true;
            }
        }
        self.retry_resize || self.retry_focus
    }

    fn apply_size(&mut self, send: bool) {
        let Some((c, r)) = self.want else { return };
        if (c, r) == self.size {
            return;
        }
        self.size = (c, r);
        self.quiet_until = self.quiet_until.max(AppState::now() + 1.0);
        self.term.resize(GridSize { cols: c as usize, rows: r as usize });
        if send && let Some(tx) = &self.conn {
            self.retry_resize = tx.try_send(ToHub::Resize { cols: c, rows: r }).is_err();
        }
    }

    // ---------- output side ----------

    /// Handles what the terminal asked for while parsing.
    fn drain(&mut self, cx: &mut Context<Self>) {
        let evs: Vec<TermEv> = std::mem::take(&mut *self.events.0.borrow_mut());
        for e in evs {
            // Another window sets the size and answers for the shared terminal; two answers would reach the program.
            let answers = self.owner;
            match e {
                TermEv::PtyWrite(_) | TermEv::ColorRequest(..) | TermEv::TextAreaSizeRequest(_) if !answers => {}
                TermEv::PtyWrite(s) => self.send(s.into_bytes()),
                TermEv::ColorRequest(i, f) => {
                    let pal = colors::current(cx);
                    let c = colors::to_rgb(pal.index(i, self.term.colors()));
                    self.send(f(c).into_bytes());
                }
                TermEv::TextAreaSizeRequest(f) => {
                    let (cw, lh) = self.geom.map(|(m, _)| (m.cell_w, m.line_h)).unwrap_or((8., 18.));
                    let ws = WindowSize {
                        num_lines: self.size.1,
                        num_cols: self.size.0,
                        cell_width: cw as u16,
                        cell_height: lh as u16,
                    };
                    self.send(f(ws).into_bytes());
                }
                // A program may set the clipboard (OSC 52) only in the tab one is looking at and typing in: output in
                // a tab in the background must not replace what was copied, unseen.
                TermEv::ClipboardStore(_, text) if clipboard_ok(self.focused) => crate::state::copy_text(cx, text),
                TermEv::ClipboardStore(..) => {
                    log::info!(
                        "terminal {}: a program set the clipboard while its tab was not in use; ignored",
                        self.log_name()
                    );
                }
                // A local shell names its tab (the folder, the program running); a chat's tab keeps the chat's name.
                TermEv::Title(s) if self.local.is_some() => {
                    let next = match &self.local {
                        Some(p) => local_title(&s, &p.name, &p.program),
                        None => s.trim().to_string(),
                    };
                    if next != self.title {
                        self.title = next;
                        cx.emit(TermEvent::Changed);
                    }
                }
                TermEv::ResetTitle if self.local.is_some() => {
                    if let Some(p) = &self.local
                        && p.name != self.title
                    {
                        self.title = p.name.clone();
                        cx.emit(TermEvent::Changed);
                    }
                }
                TermEv::Bell if !self.focused && !self.bell => {
                    self.bell = true;
                    cx.emit(TermEvent::Changed);
                }
                _ => {}
            }
        }
    }

    /// A program in a synchronized update (Claude Code draws in them) that never ends one: flush at the timeout.
    fn arm_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync_armed {
            return;
        }
        let Some(at) = self.parser.sync_timeout().sync_timeout() else { return };
        self.sync_armed = true;
        cx.spawn(async move |this, cx| {
            let mut at = at;
            loop {
                cx.background_executor().timer(at.saturating_duration_since(Instant::now())).await;
                let next = this.update(cx, |t, cx| match t.parser.sync_timeout().sync_timeout() {
                    Some(a) if a > Instant::now() => Some(a),
                    Some(_) => {
                        t.parser.stop_sync(&mut t.term);
                        t.drain(cx);
                        t.sync_armed = false;
                        t.content += 1;
                        cx.notify();
                        None
                    }
                    None => {
                        t.sync_armed = false;
                        None
                    }
                });
                match next {
                    Ok(Some(a)) => at = a,
                    _ => break,
                }
            }
        })
        .detach();
    }

    // ---------- input side ----------

    fn send(&self, bytes: Vec<u8>) {
        self.last_key.set(AppState::now());
        if let Some(tx) = &self.conn {
            let _ = tx.try_send(ToHub::Input(bytes));
        }
    }

    /// As `send`, and the hub says when it has all of it (a shell on this computer has no link to lose).
    fn send_paste(&mut self, bytes: Vec<u8>) -> bool {
        if bytes.len() > PASTE_BYTES || self.pasting >= PASTE_SLOTS {
            return false;
        }
        self.last_key.set(AppState::now());
        let Some(tx) = &self.conn else { return false };
        if self.local.is_some() {
            return self.pty.as_ref().is_some_and(|pty| pty.paste(tx, bytes));
        }
        if tx.try_send(ToHub::Paste(bytes)).is_err() {
            return false;
        }
        self.pasting += 1;
        true
    }

    /// Typing: back to the bottom, selection gone, bytes out.
    pub(crate) fn typed(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.typing(cx);
        self.send_keys(bytes, cx);
    }

    fn send_keys(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) -> bool {
        self.last_key.set(AppState::now());
        if !self.same_home(cx) || self.conn.as_ref().is_none_or(|tx| tx.try_send(ToHub::Input(bytes)).is_err()) {
            self.note("Keys weren’t sent", "Check the connection and type them again.", cx);
            return false;
        }
        true
    }

    fn pasted(&mut self, text: &str, bracketed: bool, cx: &mut Context<Self>) {
        if !self.same_home(cx) || text.len() > PASTE_BYTES || !self.send_paste(keys::paste(text, bracketed)) {
            return self.not_pasted_note(PASTE_BUSY, cx);
        }
        self.line.pasted();
        self.typing(cx);
    }

    fn typing(&mut self, cx: &mut Context<Self>) {
        // Typing shows the cursor at once, then the blink carries on.
        self.blink_on = true;
        self.settle.typed(Instant::now());
        if self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
        }
        self.term.selection = None;
        self.tell_draft(cx);
        cx.notify();
    }

    /// The server hears when this chat has something typed and not sent, and when it no longer has: a chat with a
    /// draft isn't put to sleep.
    fn tell_draft(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.key.clone().filter(|_| self.local.is_none() && self.login.is_none()) else { return };
        let (on, maybe) = (self.line.draft(), self.line.maybe());
        let was = std::mem::replace(&mut self.drafted, on.then(|| key.clone())).filter(|k| *k != key);
        self.app.update(cx, |s, cx| {
            // (after /clear the tab holds the chat under a new key)
            if let Some(k) = was {
                s.draft(&k, false, false, cx);
            }
            s.draft(&key, on, maybe, cx);
        });
    }

    /// A chat's link dropped and is coming back by itself, or a stopped chat is being brought back: what is typed
    /// now waits for it.
    fn link_away(&self) -> bool {
        self.local.is_none() && self.phase != Phase::Open && (self.reconnect.is_some() || self.coming_back())
    }

    /// A resumed chat has just attached and is not ready for input yet: what is typed or pasted waits.
    fn settling(&self) -> bool {
        self.phase == Phase::Open && self.settling == Some(self.epoch)
    }

    /// Something typed or pasted waits for the chat already.
    fn waits_behind(&self) -> bool {
        self.ahead.state(Instant::now()) != typeahead::Held::Nothing
    }

    /// Keeps a key typed while the link is away, and has the bar say what becomes of it.
    fn hold(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.hold_as(bytes, false, cx);
    }

    /// Keeps pasted text while the link is away, behind the keys that wait already, or says that it can't.
    fn hold_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        // A paste of several lines waits as a bracketed paste, which is how Claude Code takes one.
        let lines = text.contains(['\n', '\r']);
        if self.replies > 0 {
            self.not_pasted_note("A reply is on its way into this chat. Paste again once it's in.", cx);
            return;
        }
        let bytes = keys::paste(text, lines);
        let fits = self.ahead.paste_fits(bytes.len());
        if !self.hold_as(&bytes, true, cx) {
            let why = if !fits {
                "It's too long to keep until the terminal is back. Paste it again then."
            } else {
                "The terminal took too long to come back. Paste it again once it's back."
            };
            self.not_pasted_note(why, cx);
        }
    }

    /// `hold` for a key or a paste. False when it is not kept.
    fn hold_as(&mut self, bytes: &[u8], paste: bool, cx: &mut Context<Self>) -> bool {
        if self.replies > 0 {
            // a reply from the answer card is on its way into this chat: it goes in alone (revive.rs `flush`)
            return false;
        }
        let now = Instant::now();
        let first = self.ahead.state(now) == typeahead::Held::Nothing;
        // "exit" typed across a drop is not followed: it goes out as typed
        self.line.unknown();
        let keep = self.ahead.keep();
        let had_paste = self.ahead.has_paste();
        let kept = if paste { self.ahead.paste(bytes, now) } else { self.ahead.key(bytes, now) };
        if had_paste && !self.ahead.has_paste() {
            // too much was typed after it, and everything that waited is gone
            self.not_pasted_note("Too much was waiting for the terminal. Paste it again once it's back.", cx);
        }
        if kept && first {
            // when the wait is up the bar says the keys were not sent
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(keep + Duration::from_millis(50)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        cx.notify();
        kept
    }

    /// The link is back: sends what waited for it, or says that a paste waited too long.
    fn send_held(&mut self, cx: &mut Context<Self>) {
        let paste = self.ahead.has_paste();
        if let Some(bytes) = self.ahead.open(Instant::now()) {
            if bytes.ends_with(b"\r") {
                self.line.enter();
            } else {
                self.line.pasted();
            }
            if paste {
                if !self.send_paste(bytes) {
                    self.not_pasted_note(PASTE_BUSY, cx);
                }
            } else {
                self.send_keys(bytes, cx);
            }
            self.tell_draft(cx);
        } else if paste {
            self.not_pasted_note("The terminal took too long to come back. Paste it again.", cx);
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        // The window owns this key. Never forward it to the agent or hold it for reconnect.
        let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift, platform: m.platform };
        if quick_chat_key(&k.key, mods, MAC) {
            return;
        }
        if !m.modified() && k.key == crate::voice::shortcut(self.app.read(cx).settings.voice_key.as_deref()).1 {
            return;
        }
        if self.colors_open && k.key == "escape" {
            // the scheme under the pointer was only shown: put back the chosen one
            colors::set_preview(None, cx);
            self.colors_open = false;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        // A key pressed on a button of the bar or in one of its panels is not for the program: Enter there would say
        // yes to whatever it asks.
        if !self.focus.is_focused(window) {
            return;
        }
        if k.key == "escape" && self.rest_of_escape(ev.is_held) {
            cx.stop_propagation();
            return;
        }
        (self.finding.esc, self.finding.hold) = (None, false);
        // Ctrl+C with text selected copies it, as in Windows Terminal; the selection goes, so the next one interrupts.
        if m.control && !m.shift && !m.alt && !m.platform && k.key == "c" && self.copy_selection(true, cx) {
            cx.stop_propagation();
            return;
        }
        if self.phase != Phase::Open {
            let holding = enter_waits(self.link_away(), self.ahead.state(Instant::now()));
            if k.key == "enter" && !m.modified() && !holding {
                self.primary(cx);
                cx.stop_propagation();
            } else if !MAC && m.control && !m.shift && !m.alt && k.key == "w" {
                cx.emit(TermEvent::Close);
                cx.stop_propagation();
            } else if self.link_away() && self.marked.is_none() && !m.platform && !ev.prefer_character_input {
                // The link is coming back: the key waits for it (typeahead.rs). Enter too, once something is typed;
                // with nothing typed it is still "Reconnect now". A control key, Escape or an arrow is not replayed
                // into a chat that starts (revive.rs).
                let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift, platform: false };
                let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
                if let Some(bytes) = keys::encode(&k.key, mods, app_cursor) {
                    let held = revive::is_held(&bytes, m.control, m.alt);
                    if park::holds_key(self.reconnect.is_some(), self.waking, held) {
                        // a dropped link holds every key as before; a chat being brought back, and a tab that let
                        // go and is connecting again (its chat may turn out stopped), only a message
                        self.hold(&bytes, cx);
                        cx.stop_propagation();
                    }
                }
            }
            return;
        }
        if self.marked.is_some() {
            return;
        }
        if self.settling() && !m.platform && !ev.prefer_character_input {
            // just back from a resume: this key goes in behind the ones that waited for it
            let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift, platform: false };
            let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
            // (with nothing waiting, Escape, an arrow or Ctrl+C means something on the screen it is pressed at)
            if let Some(bytes) = keys::encode(&k.key, mods, app_cursor)
                && (self.waits_behind() || revive::is_held(&bytes, m.control, m.alt))
            {
                self.hold(&bytes, cx);
                cx.stop_propagation();
                return;
            }
        }
        // Native text-editing keys first (Cmd+Left to the line start, Option+Backspace a word, Cmd+Up to the top).
        let all = Mods { ctrl: m.control, alt: m.alt, shift: m.shift, platform: m.platform };
        let alt_screen = self.term.mode().contains(TermMode::ALT_SCREEN);
        let windows_shell = self.local.as_ref().is_some_and(Profile::is_windows_shell);
        if let Some(e) = keys::edit_key(&k.key, all, MAC, alt_screen, windows_shell) {
            if let keys::Edit::Send(bytes) = &e {
                self.line.key(bytes); // (Cmd+Backspace is Ctrl+U)
            }
            self.line.unknown();
            match e {
                keys::Edit::Send(bytes) if self.settling() && self.waits_behind() => self.hold(&bytes, cx),
                keys::Edit::Send(bytes) => self.typed(bytes, cx),
                keys::Edit::ScrollTop => {
                    self.term.scroll_display(Scroll::Top);
                    cx.notify();
                }
                keys::Edit::ScrollBottom => {
                    self.term.scroll_display(Scroll::Bottom);
                    cx.notify();
                }
            }
            cx.stop_propagation();
            return;
        }
        // Cmd is the app's; AltGr and an input method composing want the character, not a key.
        if m.platform || ev.prefer_character_input {
            return;
        }
        let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift, platform: false };
        let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::encode(&k.key, mods, app_cursor) {
            if self.local.is_some() {
                // A shell's own exit ends it; nothing to leave.
            } else if bytes == b"\r" && !m.modified() {
                // "exit" (or /exit, quit, /quit) and Enter: leave instead (clear the box, then Ctrl+Z).
                if let Some(n) = self.line.enter() {
                    self.leaving = true;
                    self.typed(exitline::leave_bytes(n), cx);
                    cx.stop_propagation();
                    return;
                }
            } else {
                self.line.key(&bytes);
            }
            // A leave that was sent and then typed over did not happen.
            self.leaving = false;
            self.quit_key = (bytes == [0x04] || bytes == [0x1a]).then(Instant::now);
            self.typed(bytes, cx);
            cx.stop_propagation();
        }
    }

    fn on_copy(&mut self, _: &TermCopy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(false, cx);
    }

    /// Puts the selected text on the clipboard, and with `clear` lets go of the selection. False if none is selected.
    fn copy_selection(&mut self, clear: bool, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.term.selection_to_string().filter(|s| !s.is_empty()) else { return false };
        crate::state::copy_text(cx, s);
        if clear {
            self.term.selection = None;
            cx.notify();
        }
        true
    }

    fn on_paste(&mut self, _: &TermPaste, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) {
            self.paste(cx);
        } else {
            cx.propagate();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(feature = "shots"))]
        self.paste_from(|cx| cx.read_from_clipboard(), cx);
        #[cfg(feature = "shots")]
        self.paste_from(
            |_| {
                std::env::var("SB_TEST_CLIPBOARD").ok().map(|s| gpui::ClipboardItem::new_string(s.replace("\\n", "\n")))
            },
            cx,
        );
    }

    fn paste_from(
        &mut self,
        read: impl FnOnce(&mut Context<Self>) -> Option<gpui::ClipboardItem>,
        cx: &mut Context<Self>,
    ) {
        let item = read(cx);
        let files = self.local.is_none()
            && item.as_ref().is_some_and(|c| {
                let file = |e: &_| matches!(e, gpui::ClipboardEntry::Image(_) | gpui::ClipboardEntry::ExternalPaths(_));
                c.entries().iter().any(file)
            });
        let wait = self.link_away() || self.settling();
        let file_wait = files && (self.phase.connecting() || self.sleeping());
        let disconnected = self.phase != Phase::Open && !wait && !file_wait;
        // An image or files on the clipboard are sent to the chat's machine, then their path is pasted.
        if files
            && !disconnected
            && let Some(item) = &item
        {
            for e in item.entries() {
                match e {
                    gpui::ClipboardEntry::Image(img) => {
                        let ext = format!("{:?}", img.format).to_lowercase();
                        let name = format!("pasted-image.{}", if ext == "jpeg" { "jpg" } else { ext.as_str() });
                        return self.send_bytes(name, img.bytes.clone(), cx);
                    }
                    gpui::ClipboardEntry::ExternalPaths(p) => return self.send_files(p.paths().to_vec(), cx),
                    _ => {}
                }
            }
        }
        let text = item.and_then(|c| c.text());
        let text = text.filter(|t| !t.is_empty());
        if disconnected {
            if self.local.is_some() && text.is_some() {
                self.not_pasted_note("The local terminal isn't running. Paste again in a running terminal.", cx);
            } else if files || text.is_some() {
                self.not_pasted_note("The terminal is disconnected. Reconnect, then paste again.", cx);
            }
            return;
        }
        if let Some(text) = text {
            if wait {
                return self.hold_paste(&text, cx);
            }
            let bracketed = self.term.mode().contains(TermMode::BRACKETED_PASTE);
            self.pasted(&text, bracketed, cx);
        }
    }

    fn page(&mut self, up: bool, cx: &mut Context<Self>) {
        self.finding.hold = false;
        self.term.scroll_display(if up { Scroll::PageUp } else { Scroll::PageDown });
        cx.notify();
    }

    // ---------- mouse ----------

    /// The cell under `pos` (viewport line, column) and which half of it.
    fn cell_at(&self, pos: gpui::Point<Pixels>) -> Option<(usize, usize, Side)> {
        let (m, b) = self.geom?;
        let o = m.origin(b);
        let x = f32::from(pos.x - o.x);
        let y = f32::from(pos.y - o.y);
        let cols = self.term.columns();
        let rows = self.term.screen_lines();
        let fx = (x / m.cell_w).max(0.);
        let col = (fx.floor() as usize).min(cols - 1);
        let side = if (fx.floor() as usize) >= cols || fx.fract() > 0.5 { Side::Right } else { Side::Left };
        let line = (((y / m.line_h).max(0.)).floor() as usize).min(rows - 1);
        Some((line, col, side))
    }

    fn reporting(&self, mods: &Modifiers) -> bool {
        self.phase == Phase::Open && self.term.mode().intersects(TermMode::MOUSE_MODE) && !mods.shift
    }

    /// Mouse reporting, SGR when the program asked for it, the classic encoding otherwise.
    fn report(&self, button: u8, line: usize, col: usize, press: bool, motion: bool, mods: &Modifiers) {
        if let Some(bytes) = self.encode_mouse(button, line, col, press, motion, mods) {
            self.send(bytes);
        }
    }

    fn encode_mouse(
        &self,
        button: u8,
        line: usize,
        col: usize,
        press: bool,
        motion: bool,
        mods: &Modifiers,
    ) -> Option<Vec<u8>> {
        let mut b = button;
        if mods.shift {
            b += 4;
        }
        if mods.alt {
            b += 8;
        }
        if mods.control {
            b += 16;
        }
        if motion {
            b += 32;
        }
        let (x, y) = (col + 1, line + 1);
        let bytes = if self.term.mode().contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{b};{x};{y}{}", if press { 'M' } else { 'm' }).into_bytes()
        } else {
            if x > 222 || y > 222 {
                return None;
            }
            let b = if press { b } else { (b & !3) | 3 };
            vec![0x1b, b'[', b'M', 32 + b, 32 + x as u8, 32 + y as u8]
        };
        Some(bytes)
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.take_size();
        self.line.unknown();
        let Some((line, col, side)) = self.cell_at(ev.position) else { return };
        self.link_press = None;
        if ev.button == MouseButton::Left
            && let Some(f) = self
                .hover
                .as_ref()
                .filter(|(l, f)| *l == line && (f.start..f.end).contains(&col))
                .map(|(_, f)| f.clone())
        {
            let cmd = if MAC { ev.modifiers.platform } else { ev.modifiers.control };
            if cmd {
                self.open_target(f.target, cx);
                return;
            }
            if !self.reporting(&ev.modifiers) && ev.click_count <= 1 {
                self.link_press = Some((line, col));
            }
        }
        if self.reporting(&ev.modifiers) {
            let b = match ev.button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            self.report(b, line, col, true, false, &ev.modifiers);
            self.mouse_held = Some(b);
            self.last_cell = Some((line, col));
            return;
        }
        // Right-click copies the selection, or pastes when nothing is selected (as in Windows Terminal and PuTTY).
        if ev.button == MouseButton::Right {
            if !self.copy_selection(true, cx) {
                self.paste(cx);
            }
            return;
        }
        if ev.button != MouseButton::Left {
            return;
        }
        let ty = match ev.click_count {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        let p = viewport_to_point(self.term.grid().display_offset(), GridPoint::new(line, Column(col)));
        self.term.selection = Some(Selection::new(ty, p, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((line, col, side)) = self.cell_at(ev.position) else {
            if self.hover.take().is_some() {
                cx.notify();
            }
            return;
        };
        let hover = if ev.pressed_button.is_none() && !self.selecting && self.mouse_held.is_none() {
            self.link_at(line, col).map(|f| (line, f))
        } else {
            None
        };
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
        if let Some(b) = self.mouse_held {
            if self.term.mode().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
                && self.last_cell != Some((line, col))
            {
                self.report(b, line, col, true, true, &ev.modifiers);
                self.last_cell = Some((line, col));
            }
            return;
        }
        if self.selecting && ev.pressed_button == Some(MouseButton::Left) {
            let p = viewport_to_point(self.term.grid().display_offset(), GridPoint::new(line, Column(col)));
            if let Some(s) = self.term.selection.as_mut() {
                s.update(p, side);
            }
            cx.notify();
        } else if ev.pressed_button.is_none()
            && self.reporting(&ev.modifiers)
            && self.term.mode().contains(TermMode::MOUSE_MOTION)
            && self.last_cell != Some((line, col))
        {
            self.report(3, line, col, true, true, &ev.modifiers);
            self.last_cell = Some((line, col));
        }
    }

    fn mouse_up(&mut self, pos: gpui::Point<Pixels>, mods: &Modifiers, cx: &mut Context<Self>) {
        if let Some(b) = self.mouse_held.take() {
            if let Some((line, col, _)) = self.cell_at(pos) {
                self.report(b, line, col, false, false, mods);
            }
            return;
        }
        let press = self.link_press.take();
        if self.selecting {
            self.selecting = false;
            if self.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                self.term.selection = None;
                // a click, not a drag, on a link: open it
                let here = self.cell_at(pos).map(|(l, c, _)| (l, c));
                if let (Some(p), Some((l, f))) = (press, self.hover.clone())
                    && here == Some(p)
                    && l == p.0
                    && (f.start..f.end).contains(&p.1)
                {
                    self.open_target(f.target, cx);
                }
            } else {
                // Selecting copies: the text is on the clipboard as soon as the mouse lets go.
                self.copy_selection(false, cx);
            }
            cx.notify();
        }
    }

    /// The link at a cell: one the program set (OSC 8), else a web address or file path in the row's text.
    fn link_at(&self, line: usize, col: usize) -> Option<links::Found> {
        let grid = self.term.grid();
        let off = grid.display_offset();
        let cols = self.term.columns();
        if line >= self.term.screen_lines() || col >= cols {
            return None;
        }
        let at = |c: usize| &grid[viewport_to_point(off, GridPoint::new(line, Column(c)))];
        if let Some(h) = at(col).hyperlink() {
            let same = |c: usize| at(c).hyperlink().as_ref() == Some(&h);
            let mut s = col;
            while s > 0 && same(s - 1) {
                s -= 1;
            }
            let mut e = col + 1;
            while e < cols && same(e) {
                e += 1;
            }
            return Some(links::Found { start: s, end: e, target: links::Target::Url(h.uri().to_string()) });
        }
        let cells: Vec<char> = (0..cols)
            .map(|c| {
                let cell = at(c);
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    '\0'
                } else {
                    cell.c
                }
            })
            .collect();
        links::find(&cells, col)
    }

    /// Web links open in the browser. Paths live on the chat's machine and other kinds of link could start any app,
    /// so those are copied instead.
    fn open_target(&mut self, target: links::Target, cx: &mut Context<Self>) {
        let on = if self.label.is_empty() { self.machine.clone() } else { self.label.clone() };
        let (title, sub, text) = match target {
            links::Target::Url(u) if web(&u) => {
                crate::state::open_link(cx, &u);
                return;
            }
            links::Target::Url(u) => ("Link copied", "It's not a web page, so it was copied instead.".to_string(), u),
            links::Target::Path(p) => ("Path copied", format!("The file is on {on}."), p),
        };
        crate::state::copy_text(cx, text);
        self.app.update(cx, |s, cx| s.toast(title, Some(sub), false, cx));
    }

    /// The tip under a hovered link: what a click does, and where it goes.
    fn link_tip(&self, t: &Theme, mouse_mode: bool) -> Option<AnyElement> {
        let (line, f) = self.hover.as_ref()?;
        let (m, b) = self.geom?;
        let o = m.origin(b);
        let x = f32::from(o.x - b.origin.x) + f.start as f32 * m.cell_w;
        let below = (*line + 2) as f32 * m.line_h + 30. < f32::from(b.size.height);
        let y = f32::from(o.y - b.origin.y)
            + if below { (*line + 1) as f32 * m.line_h + 4. } else { *line as f32 * m.line_h - 26. };
        let click = if mouse_mode { if MAC { "⌘-click" } else { "Ctrl-click" } } else { "Click" };
        let (verb, what) = match &f.target {
            links::Target::Url(u) if web(u) => ("to open", u.clone()),
            links::Target::Url(u) => ("to copy", u.clone()),
            links::Target::Path(p) => ("to copy the path", p.clone()),
        };
        let what =
            if what.chars().count() > 72 { format!("{}…", what.chars().take(71).collect::<String>()) } else { what };
        Some(
            div()
                .absolute()
                .left(px(x.max(4.)))
                .top(px(y.max(2.)))
                .max_w(px((f32::from(b.size.width) - x - 12.).max(220.)))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(ui::R_ITEM))
                .bg(t.bg)
                .border_1()
                .border_color(t.line)
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::black().opacity(if t.dark { 0.4 } else { 0.12 }),
                    offset: gpui::point(px(0.), px(2.)),
                    blur_radius: px(8.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(crate::ui::font(11.5))
                .child(
                    div()
                        .flex_none()
                        .text_color(t.ink)
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(format!("{click} {verb}")),
                )
                .child(
                    div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(t.dim).child(what),
                )
                .into_any_element(),
        )
    }

    fn wheel(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        crate::perf::wheel();
        let lh = self.geom.map(|(m, _)| m.line_h).unwrap_or(18.);
        let dy = f32::from(ev.delta.pixel_delta(px(lh)).y);
        self.scroll_px += dy;
        let lines = (self.scroll_px / lh).trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_px -= lines as f32 * lh;
        self.hover = None;
        self.finding.hold = false;
        let mode = *self.term.mode();
        let up = lines > 0;
        let n = lines.unsigned_abs().min(50);
        if self.reporting(&ev.modifiers) {
            // one message for the whole flick, not one per line: each is a trip through the hub to the program
            if let Some((line, col, _)) = self.cell_at(ev.position)
                && let Some(one) = self.encode_mouse(if up { 64 } else { 65 }, line, col, true, false, &ev.modifiers)
            {
                self.send(one.repeat(n as usize));
            }
        } else if self.phase == Phase::Open
            && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && !ev.modifiers.shift
        {
            // A full-screen program without mouse reporting (less, man): the wheel is the arrow keys.
            let one: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.send(one.repeat(n as usize));
        } else {
            self.term.scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    // ---------- drawing ----------

    /// Shown while scrolled back into the history: how far, and a way down (typing also returns).
    fn back_pill(&self, t: &Theme, back: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = if back == 1 { "1 line up".to_string() } else { format!("{back} lines up") };
        div().absolute().right(px(18.)).bottom(px(12.)).child(
            ui::focusable(div().id("term-back"), t)
                .role(gpui::Role::Button)
                .aria_label("Back to latest output")
                .h(crate::ui::font(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(ui::R_SHEET))
                .border_1()
                .border_color(t.line2)
                .bg(t.panel2)
                .shadow(t.drop())
                .cursor_pointer()
                .hover(|d| d.border_color(t.accent))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.finding.hold = false;
                    this.term.scroll_display(Scroll::Bottom);
                    cx.notify();
                }))
                .child(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(lines))
                .child(div().size(px(3.)).rounded_full().bg(t.faint))
                .child(div().text_size(crate::ui::font(12.)).text_color(t.accent).child("Back to the bottom"))
                .child(ui::icon("down", 12., t.accent)),
        )
    }

    /// For a sign-in tab, whether somebody is signed in there now, if that's known. None: not a sign-in.
    fn sign_in_took(&self, cx: &App) -> Option<Option<bool>> {
        let (account, attempt) = self.login.as_ref()?;
        let agy = account == sb_core::talk::ANTIGRAVITY;
        if *attempt == 0 || account.contains(':') || (agy && *attempt != 1) {
            return None; // a sign-out, an installer
        }
        Some(self.app.read(cx).sign_in_took(&self.machine, account, *attempt))
    }

    /// The card of a sign-in or installer tab that ended.
    fn login_card(&self, note: &str, retry: bool, cx: &App) -> (String, String, Option<&'static str>) {
        let took = self.sign_in_took(cx);
        let (title, body) = match took {
            // (however its program ended: Ctrl+C is a way to leave it, too)
            Some(Some(true)) => return ("Finished".into(), "You're signed in. You can close this tab.".into(), None),
            _ if retry => {
                let title = if took.is_some() { "Sign-in didn't finish" } else { "Installation didn't finish" };
                return (title.into(), ensure_stop(note), Some("Try again"));
            }
            Some(Some(false)) => {
                ("Sign-in didn't finish", "The account is still signed out. Start sign-in again from Accounts.")
            }
            Some(None) => {
                ("Sign-in ended", "Switchboard couldn't confirm the result. Check the account before signing in again.")
            }
            None => ("Finished", note),
        };
        (title.into(), body.into(), None)
    }

    fn card(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.far {
            return None;
        }
        let label = if self.label.is_empty() { self.machine.clone() } else { self.label.clone() };
        if self.reconnect.is_some() {
            // coming back by itself: the screen stays in view, the bar says what is happening
            return None;
        }
        if self.ending_waits(cx) {
            // the process ended and the list has not said why yet: no "Detached" for a chat Switchboard stopped
            return None;
        }
        let asked = self.setup_question(cx).map(|a| {
            (format!("{} {} on {label}?", a.op.label(), a.agent.name()), ensure_stop(&a.why), Some(a.op.anyway()))
        });
        let (title, body, main): (String, String, Option<&str>) = match &self.phase {
            // a parked tab connects the moment it shows: nothing to say or to ask
            Phase::Open | Phase::Parked => return None,
            Phase::Ticket | Phase::Dial | Phase::Hub if self.local.is_some() => {
                (format!("Starting {}", self.title), "Opening a shell on this computer.".into(), None)
            }
            Phase::Ended { note, retry, code: Some(_) } if self.local.is_some() => {
                ("The shell exited".into(), note.clone(), retry.then_some("Restart"))
            }
            Phase::Failed(m) if self.local.is_some() => (
                "Couldn't start the shell. Check the error below and try again.".into(),
                ensure_stop(m),
                Some("Try again"),
            ),
            Phase::Ticket | Phase::Dial | Phase::Hub => {
                let step = match self.phase {
                    Phase::Ticket => "Asking Switchboard for a terminal.",
                    Phase::Dial => "Reaching the terminal hub.",
                    _ if self.is_codex(cx) => "Opening Codex on its computer.",
                    _ => "Starting claude attach on its computer.",
                };
                let held = self.ahead.state(Instant::now());
                if self.reviving && held != typeahead::Held::Nothing {
                    // the same line as while its resume ran, so what was typed is still accounted for
                    (REVIVING.into(), reviving_text(held, step), None)
                } else {
                    (format!("Connecting to {label}"), step.into(), None)
                }
            }
            Phase::Job(id) => {
                let app = self.app.read(cx);
                let job = app.jobs.iter().find(|j| !id.is_empty() && j.id == *id);
                // The same step words as the progress toast.
                let step = job.map(|j| j.detail(AppState::now())).unwrap_or_else(|| "Waiting for the server".into());
                let title = match job.map(|j| (j.kind, j.label.as_str())) {
                    Some((sb_core::JobKind::Start, _)) => format!("Starting the chat on {label}"),
                    // v2, Auto: Claude picks the machine first, then it starts there.
                    Some((sb_core::JobKind::Auto, l)) if l != sb_core::jobs::AUTO => {
                        format!("Starting the chat on {l}")
                    }
                    Some((sb_core::JobKind::Auto, _)) => "Auto is choosing a computer".into(),
                    _ => REVIVING.into(),
                };
                let body = if self.reviving {
                    reviving_text(self.ahead.state(Instant::now()), &step)
                } else {
                    let what = if self.talk.is_some() { "chat" } else { "terminal" };
                    format!("{}. The {what} opens as soon as it's running.", step.trim_end_matches('.'))
                };
                (title, body, None)
            }
            Phase::Ended { .. } if asked.is_some() => asked.unwrap_or_default(),
            Phase::Ended { note, retry, .. } if self.login.is_some() => self.login_card(note, *retry, cx),
            Phase::Ended { note, retry, code: Some(_) } => {
                ("Process exited".into(), note.clone(), retry.then_some("Restart"))
            }
            Phase::Ended { note, retry, .. } => ("Detached".into(), note.clone(), retry.then_some("Reconnect")),
            // (a sleeping chat has its own view, asleep.rs; this is one the tab doesn't know)
            Phase::Need { need: Need::Resume, message } => (sb_core::asleep::TITLE.into(), ensure_stop(message), None),
            Phase::Need { need: Need::Terminal, .. } => (
                format!("This chat is open in a terminal on {label}"),
                if self.url.is_some() {
                    "Reply there, or open it in Claude. Only background chats can open here.".to_string()
                } else {
                    "Reply there. Only background chats can open here.".to_string()
                },
                self.url.is_some().then_some("Open in Claude"),
            ),
            Phase::Need { need: Need::Offline, .. } => (
                format!("{label} is offline"),
                "Check its connection, then choose Try again.".to_string(),
                Some("Try again"),
            ),
            // (there is no chat to open: only New chat can try that again)
            Phase::Failed(m) if self.talk.is_some() && self.sid.is_none() => (
                "Couldn't start the chat. Check the error below, then open New chat to try again.".into(),
                ensure_stop(m),
                None,
            ),
            Phase::Failed(m) => ("Couldn't open the terminal".into(), ensure_stop(m), Some("Try again")),
        };
        // keys that waited for a resume that did not bring the chat back: said here, never dropped in silence
        let stuck = matches!(self.phase, Phase::Need { .. } | Phase::Failed(_));
        let body = with_unsent(body, self.unsent && stuck);
        let color = self.phase.color(t);
        let connecting = self.phase.connecting();
        let close = ui::line_btn(t, "tc-close", 30.)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TermEvent::Close)))
            .child("Close tab");
        let next = match (&self.login, &self.phase) {
            (Some((id, 2)), Phase::Ended { retry: false, .. }) if main.is_none() => match id.as_str() {
                "setup:claude" => Some(sb_core::accounts::Agent::Claude),
                "setup:codex" => Some(sb_core::accounts::Agent::Codex),
                _ => None,
            },
            _ => None,
        };
        let main_btn = main.map(|m| {
            ui::primary_btn(t, "tc-main", 30.)
                .on_click(cx.listener(|this, _, _, cx| this.primary(cx)))
                .child(m.to_string())
                .child(ui::kbd_in("↵", t.on_accent, mix(t.on_accent, t.accent, 0.55)))
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("term-card")
                        .w(px(420.))
                        .p(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .rounded(px(ui::R_SHEET))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.panel2)
                        .shadow(vec![gpui::BoxShadow {
                            color: t.shadow.opacity(0.55),
                            offset: gpui::point(px(0.), px(8.)),
                            blur_radius: px(28.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            div().flex().items_center().gap(px(10.)).child(ui::icon("term", 16., color)).child(
                                div()
                                    .text_size(crate::ui::font(14.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(t.ink)
                                    .child(title),
                            ),
                        )
                        .child(
                            div()
                                .pl(px(26.))
                                .text_size(crate::ui::font(12.5))
                                .line_height(crate::ui::font(18.))
                                .text_color(t.dim)
                                .child(body),
                        )
                        .when(!connecting, |d| {
                            d.child(
                                div()
                                    .pl(px(26.))
                                    .pt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .when_some(main_btn, |d, b| d.child(b))
                                    .when_some(next, |d, agent| {
                                        d.child(ui::primary_btn(t, "tc-sign", 30.).child("Sign in").on_click(
                                            cx.listener(move |v, _, _, cx| {
                                                let machine = v.machine.clone();
                                                cx.defer(move |cx| {
                                                    crate::agents_win::open(Some(agent), Some(machine), cx)
                                                });
                                            }),
                                        ))
                                    })
                                    .child(close),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    /// Spec section 5: moving the chat to another machine (Continue) stays one click away from its terminal.
    fn continue_keys(&self, t: &Theme, wide: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let key = self.key.clone()?;
        let app = self.app.read(cx);
        let s = app.snap.session(&key)?;
        let can = sb_core::actions::for_session(s, &app.snap, AppState::now())
            .into_iter()
            .any(|a| a.id == sb_core::actions::ActionId::Continue && !a.disabled);
        let to: Vec<(String, String)> = app
            .snap
            .other_machines(&s.machine)
            .into_iter()
            .filter(|m| !m.is_offline())
            .map(|m| (m.name.clone(), m.label.clone()))
            .collect();
        if !can || to.is_empty() {
            return None;
        }
        let busy = app.busy.contains(&format!("{key}:continue"));
        let mut row = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(10.))
            .border_l_1()
            .border_color(t.rule)
            .when(wide, |d| d.child(div().mr(px(2.)).child("Continue on")));
        if busy {
            return Some(row.child(div().text_color(t.ink2).child("Writing the handoff")).into_any_element());
        }
        for (name, label) in to {
            let (hover, k) = (t.hover, key.clone());
            row = row.child(
                ui::focusable(div().id(gpui::SharedString::from(format!("tcont-{name}"))), t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Continue on {label}"))
                    .h(px(18.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(ui::R_CHIP))
                    .text_color(t.ink2)
                    .cursor_pointer()
                    .hover(move |st| st.bg(hover))
                    .child(ui::machine_icon(&name, 12., t.dim))
                    .child(if wide { label } else { format!("Continue on {label}") })
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        let (k, to) = (k.clone(), name.clone());
                        this.app.update(cx, |s, cx| s.continue_on(&k, &to, cx));
                    })),
            );
        }
        Some(row.into_any_element())
    }

    /// The bottom bar's look button: the scheme's own swatch, so it reads as "colors" before it is clicked.
    fn colors_btn(&self, t: &Theme, pal: &colors::Palette, wide: bool, cx: &Context<Self>) -> impl IntoElement {
        let hover = t.hover;
        let name = colors::name_of(&colors::chosen(cx));
        ui::focusable(div().id("term-colors"), t)
            .role(gpui::Role::Button)
            .aria_label("Terminal appearance")
            .aria_expanded(self.colors_open)
            .flex_none()
            .h(crate::ui::font(24.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(ui::R_ITEM))
            .text_color(t.ink2)
            .cursor_pointer()
            .when(self.colors_open, |d| d.bg(t.press))
            .hover(move |st| st.bg(hover))
            .child(swatch(t, pal, 30., 16.))
            .child(if wide { name } else { "Look".to_string() })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                this.colors_open = !this.colors_open;
                cx.notify();
            }))
    }

    /// The look in one place: the app's theme, then the terminal's scheme (shown on hover), text size, cursor and
    /// blink. The terminal keeps its own scheme because Claude Code paints for a dark terminal whatever the app looks
    /// like. Everything here is synced to every device.
    fn colors_pop(&self, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let look = colors::look(cx);
        let chosen = look.scheme.clone();
        let mode = crate::theme::Mode::parse(self.app.read(cx).settings.theme.as_deref());
        let head = |text: &str| {
            div()
                .px(px(12.))
                .pt(px(10.))
                .pb(px(6.))
                .text_size(crate::ui::font(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.dim)
                .child(text.to_string())
        };
        let mut modes = ui::seg_box(t).mx(px(10.)).mb(px(4.));
        for (i, (m, label)) in [
            (crate::theme::Mode::Light, "Light"),
            (crate::theme::Mode::System, "System"),
            (crate::theme::Mode::Dark, "Dark"),
        ]
        .into_iter()
        .enumerate()
        {
            modes = modes.child(
                ui::seg_btn(t, ("term-mode", i), mode == m, false).flex_1().justify_center().child(label).on_click(
                    cx.listener(move |_, _: &gpui::ClickEvent, window, cx| crate::theme::set_mode(m, window, cx)),
                ),
            );
        }
        let hover = t.hover;
        let row = |id: String, name: String, pal: colors::Palette, on: bool| {
            let pick = id.clone();
            let peek = id.clone();
            ui::focusable(div().id(gpui::SharedString::from(format!("scheme-{id}"))), t)
                .role(gpui::Role::RadioButton)
                .aria_label(name.clone())
                .aria_selected(on)
                .h(crate::ui::font(34.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_CTRL))
                .cursor_pointer()
                .when(on, |d| d.bg(t.sel))
                .when(!on, |d| d.hover(move |st| st.bg(hover)))
                .child(swatch(t, &pal, 52., 24.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui::font(13.))
                        .text_color(if on { t.ink } else { t.ink2 })
                        .when(on, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                        .child(name),
                )
                .when(on, |d| d.child(ui::icon("check", 14., t.accent)))
                .on_hover(cx.listener(move |_, h: &bool, _, cx| {
                    if *h {
                        colors::set_preview(Some(peek.clone()), cx);
                    }
                }))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    colors::set_preview(None, cx);
                    crate::theme::set_term_colors(&pick, cx);
                    this.colors_open = false;
                    cx.notify();
                }))
        };
        let shown_light = match colors::shown(cx).as_str() {
            colors::MATCH => !t.dark,
            id => colors::scheme::by_id(id).map(|s| !s.dark).unwrap_or(false),
        };
        // Two columns of schemes, dark ones first (the default is dark), then Match the app on its own row.
        let all = colors::scheme::all();
        let mut dark = div().flex_1().min_w_0().flex().flex_col().gap(px(1.));
        let mut light = div().flex_1().min_w_0().flex().flex_col().gap(px(1.));
        for s in all {
            let r = row(s.id.clone(), s.name.clone(), colors::palette_of(s), chosen == s.id);
            if s.dark { dark = dark.child(r) } else { light = light.child(r) }
        }
        let schemes = div().id("schemes").px(px(6.)).flex().gap(px(6.)).child(dark).child(light).on_hover(cx.listener(
            |_, h: &bool, _, cx| {
                if !*h {
                    colors::set_preview(None, cx);
                }
            },
        ));
        let matching = div().px(px(6.)).pt(px(2.)).child(row(
            colors::MATCH.to_string(),
            "Match the app".into(),
            colors::palette(t),
            chosen == colors::MATCH,
        ));
        let size = look.size.unwrap_or(sb_core::term::scheme::SIZE_DEFAULT);
        let step = |id: &'static str, ic: &'static str, up: bool| {
            ui::icon_btn(t, id, ic, 26.)
                .aria_label(if up { "Increase terminal text size" } else { "Decrease terminal text size" })
                .shadow(vec![Theme::ring(t.line2)])
                .on_click(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| step_size(Some(up), cx)))
        };
        let mut cursors = ui::seg_box(t);
        for (i, (v, label)) in [("block", "Block"), ("bar", "Bar"), ("underline", "Underline")].into_iter().enumerate()
        {
            cursors = cursors.child(ui::seg_btn(t, ("term-cursor", i), look.cursor == v, false).child(label).on_click(
                cx.listener(move |_, _: &gpui::ClickEvent, _, cx| {
                    crate::theme::save_look(cx, |s| s.term_cursor = Some(v.to_string()))
                }),
            ));
        }
        let blink = look.blink;
        let line = |label: &str, ctl: AnyElement| {
            div()
                .h(crate::ui::font(36.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_1().text_size(crate::ui::font(13.)).text_color(t.ink2).child(label.to_string()))
                .child(ctl)
        };
        let close = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            colors::set_preview(None, cx);
            this.colors_open = false;
            cx.notify();
        });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, close)
            .child(
                div()
                    .id("term-colors-pop")
                    .absolute()
                    .right(px(10.))
                    .bottom(ui::font(ui::FOOTER + 6.))
                    .w(px(440.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .rounded(px(ui::R_POP))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.panel2)
                    .shadow(t.drop())
                    .font_family(crate::theme::UI)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(head("App"))
                    .child(modes)
                    .child(div().mx(px(12.)).my(px(6.)).h(px(1.)).bg(t.rule))
                    .child(head("Terminal colors"))
                    .child(schemes)
                    .child(matching)
                    .when(shown_light, |d| {
                        d.child(
                            div()
                                .mx(px(12.))
                                .mt(px(6.))
                                .text_size(crate::ui::font(12.))
                                .line_height(crate::ui::font(17.))
                                .text_color(t.dim)
                                .child("Claude Code draws for a dark terminal. With a light scheme, run /theme in Claude and pick a light theme too."),
                        )
                    })
                    .child(div().mx(px(12.)).my(px(6.)).h(px(1.)).bg(t.rule))
                    .child(line(
                        "Text size",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(step("term-smaller", "zoomout", false))
                            .child(div().w(px(30.)).flex().justify_center().text_size(crate::ui::font(13.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.ink).child(size.to_string()))
                            .child(step("term-bigger", "zoomin", true))
                            .child(div().text_size(crate::ui::font(11.5)).text_color(t.faint).child(format!("{} {}", ui::mod_cap("+"), ui::mod_cap("-"))))
                            .into_any_element(),
                    ))
                    .child(line("Cursor", cursors.into_any_element()))
                    .child(line(
                        "Blink",
                        ui::seg_box(t)
                            .child(ui::seg_btn(t, "blink-on", blink, false).aria_label("On").child("On").on_click(cx.listener(|_, _: &gpui::ClickEvent, _, cx| {
                                crate::theme::save_look(cx, |s| s.term_blink = Some(true))
                            })))
                            .child(ui::seg_btn(t, "blink-off", !blink, false).aria_label("Off").child("Off").on_click(cx.listener(|_, _: &gpui::ClickEvent, _, cx| {
                                crate::theme::save_look(cx, |s| s.term_blink = Some(false))
                            })))
                            .into_any_element(),
                    )),
            )
    }

    /// The bar's flags button: what the chat runs with, and the way into the flags drawer.
    fn flags_btn(&self, t: &Theme, wide: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let key = self.key.clone()?;
        let hover = t.hover;
        let sum = self.flags_sum.clone().filter(|_| wide).unwrap_or_else(|| "Flags".into());
        Some(
            ui::focusable(div().id("term-flags"), t)
                .role(gpui::Role::Button)
                .aria_label("Change flags")
                .flex_none()
                .h(crate::ui::font(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(ui::R_ITEM))
                .text_color(t.ink2)
                .cursor_pointer()
                .hover(move |st| st.bg(hover))
                .child(ui::icon("flag", 13., t.dim))
                .child(sum)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _: &gpui::ClickEvent, _, cx| cx.emit(TermEvent::Flags(key.clone()))))
                .into_any_element(),
        )
    }

    fn attach_btn(&self, t: &Theme, wide: bool, cx: &Context<Self>) -> AnyElement {
        let hover = t.hover;
        ui::focusable(div().id("term-attach"), t)
            .role(gpui::Role::Button)
            .aria_label("Attach files")
            .flex_none()
            .h(crate::ui::font(24.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(ui::R_ITEM))
            .text_color(t.ink2)
            .cursor_pointer()
            .hover(move |st| st.bg(hover))
            .child(ui::icon("attach", 13., t.dim))
            .when(wide, |d| d.child("Attach"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| this.attach(cx)))
            .into_any_element()
    }

    /// The bar while the link is coming back: a breathing amber dot, "Reconnecting…", and a way to skip the wait.
    fn reconnecting(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        // Open but silent: what is typed is not getting through. Said here, so it does not look like a frozen app.
        let quiet = self.reconnect.is_none() && self.quiet && self.phase == Phase::Open;
        if self.reconnect.is_none() && !quiet {
            return None;
        }
        let hover = t.hover;
        let dot = self.reconnect_anim.clone();
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(dot)
                .child(div().flex_none().text_color(t.ink2).child(if quiet {
                    "Waiting for your home computer to respond"
                } else if self.waking {
                    waking_text(self.ahead.state(Instant::now()))
                } else {
                    reconnecting_text(self.ahead.state(Instant::now()))
                }))
                .when(!self.waking, |d| {
                    d.child(
                        ui::focusable(div().id("term-reconnect-now"), t)
                            .role(gpui::Role::Button)
                            .aria_label("Reconnect now")
                            .flex_none()
                            .h(crate::ui::font(22.))
                            .px(px(7.))
                            .flex()
                            .items_center()
                            .rounded(px(ui::R_ITEM))
                            .text_color(t.dim)
                            .cursor_pointer()
                            .hover(move |st| st.bg(hover))
                            .child("Reconnect now")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                                if quiet { this.reconnect_quiet(cx) } else { this.reconnect_now(cx) }
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    /// The terminal is shared with another window that set a different size: say so, and a click takes it here.
    fn size_chip(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let want = self.want?;
        if !self.hub_sizes || self.owner || self.phase != Phase::Open || want == self.size {
            return None;
        }
        let hover = t.hover;
        Some(
            ui::focusable(div().id("term-size-chip"), t)
                .role(gpui::Role::Button)
                .aria_label("Fit terminal to this window")
                .flex_none()
                .h(crate::ui::font(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(ui::R_ITEM))
                .text_color(t.dim)
                .cursor_pointer()
                .hover(move |st| st.bg(hover))
                .child(ui::icon("fit", 13., t.dim))
                .child(ui::num(format!("{}×{} from another window", self.size.0, self.size.1), 12., t.dim))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                    this.take_size();
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    fn strip(
        &self,
        t: &Theme,
        wide: bool,
        cont: Option<AnyElement>,
        colors_btn: AnyElement,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let label = if self.label.is_empty() { self.machine.clone() } else { self.label.clone() };
        let attached = self.phase == Phase::Open || self.has_output;
        let hint = |keys: Vec<String>, text: &str| {
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .children(keys.iter().map(|k| ui::kbd(t, k)))
                .child(div().ml(px(4.)).child(text.to_string()))
        };
        // A calm bar on the footer grid: where it runs, how to move it, and the one key that leaves. Copy, paste and
        // the grid size are what every terminal does; the menus and the shortcut sheet list them.
        let close: Vec<String> =
            if MAC { vec!["⌘W".into()] } else { vec!["Ctrl".into(), "Shift".into(), "W".into()] };
        let local = self.local.is_some();
        let word = if local && self.phase == Phase::Open {
            "Running"
        } else if self.ending_waits(cx) {
            "Ended"
        } else if self.can_start() {
            "Asleep"
        } else {
            self.phase.word()
        };
        div()
            .flex_none()
            .h(ui::font(ui::FOOTER))
            .flex()
            .items_center()
            .gap(px(12.))
            .pl(px(ui::lead()))
            .pr(px(10.))
            .bg(t.bg2)
            .border_t_1()
            .border_color(t.rule)
            .text_size(crate::ui::font(12.5))
            .text_color(t.faint)
            .map(|d| match self.reconnecting(t, cx) {
                Some(r) => d.child(r),
                None => d
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(self.phase.color(t)))
                    .child(div().flex_none().text_color(t.ink2).child(word)),
            })
            .map(|d| match &self.local {
                // A local shell: this computer, and the program it runs.
                Some(p) => d
                    .child(ui::icon("term", 14., t.dim))
                    .child(ui::line(label).max_w(gpui::relative(0.22)).text_color(t.dim))
                    .child(ui::num(p.program.clone(), 12., t.faint).flex_shrink(1.).min_w_0().truncate()),
                None => d
                    .child(ui::machine_icon(&self.machine, 14., t.dim))
                    .child(ui::line(label).max_w(gpui::relative(0.22)).text_color(t.dim)),
            })
            // The attach command and the grid size only mean something once it has been attached.
            .when(attached, |d| {
                // (a Codex chat is attached through Switchboard's own tmux: there is no short command to show)
                let codex = self.is_codex(cx);
                d.when(codex, |d| d.child(ui::num("codex".to_string(), 12., t.faint))).when_some(
                    self.bg.clone().filter(|_| !codex),
                    |d, b| {
                        d.child(
                            ui::num(format!("claude attach {b}"), 12., t.faint).flex_shrink(1.).min_w_0().truncate(),
                        )
                    },
                )
            })
            .child(ui::spacer())
            .children(self.size_chip(t, cx))
            .children(self.earlier_btn(t, cx))
            .children(self.flags_btn(t, wide, cx))
            .when(!local, |d| d.child(self.attach_btn(t, wide, cx)))
            .child(colors_btn)
            .children(cont)
            .when(wide, |d| d.child(hint(close, if local { "close" } else { "detach" })))
    }
}

/// A scheme in miniature: its background with a text bar and red, green, yellow and blue.
pub(crate) fn swatch(t: &Theme, pal: &colors::Palette, w: f32, h: f32) -> gpui::Div {
    let dot = (h * 0.27).round();
    div()
        .flex_none()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .gap(px((dot * 0.5).round()))
        .rounded(px((h * 0.25).round()))
        .bg(pal.bg)
        .border_1()
        .border_color(t.line)
        .when(w >= 32., |d| d.child(div().flex_none().w(px(dot * 1.6)).h(px(2.)).rounded_full().bg(pal.fg)))
        // Red, green, (yellow,) blue: the small one has room for three.
        .children(
            [1usize, 2, 3, 4]
                .into_iter()
                .filter(|&i| w >= 32. || i != 3)
                .map(|i| div().flex_none().size(px(dot)).rounded_full().bg(pal.ansi[i])),
        )
}

/// Links a click may open in the browser. Anything else is copied.
fn web(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://")
}

/// A server message as the first sentence of a card.
pub(crate) fn ensure_stop(s: &str) -> String {
    let s = s.trim();
    if s.ends_with(['.', '!', '?']) { s.to_string() } else { format!("{s}.") }
}

impl TermTab {
    fn same_home(&self, cx: &App) -> bool {
        self.local.is_some() || self.chat_home == self.app.read(cx).chat_home()
    }

    pub(crate) fn add_reviewed_note(&self, key: &str, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.same_home(cx) || self.key.as_deref() != Some(key) {
            return false;
        }
        let Some(page) = self.visible_page() else { return false };
        page.update(cx, |p, cx| {
            if p.chat() != key || !p.can_send(cx) || !p.typed().is_empty() {
                return false;
            }
            p.add_text(text, cx);
            true
        })
    }

    pub(crate) fn typing_message(&self, window: &Window, cx: &App) -> bool {
        self.visible_page().or_else(|| self.asleep.shown_page()).is_some_and(|page| page.read(cx).at_box(window, cx))
    }

    fn visible_page(&self) -> Option<Entity<ChatPage>> {
        self.page.clone().or_else(|| {
            let (key, chat) = self.view_choice.as_ref()?;
            if !*chat || Some(key) != self.key.as_ref() || self.sleeping() {
                return None;
            }
            self.conversation.clone()
        })
    }

    fn supports_conversation(&self, key: &str, cx: &App) -> bool {
        let Some(s) = self.chat(cx).filter(|s| s.key == key) else { return false };
        let Some(m) = self.app.read(cx).snap.machine(&s.machine) else { return false };
        let agent = s.agent.as_deref().unwrap_or("claude");
        let runtime = if agent == "silk" { "claude" } else { agent };
        matches!(runtime, "claude" | "codex")
            && (m.agent_features.is_empty()
                || m.agent_features
                    .get(agent)
                    .or_else(|| m.agent_features.get(runtime))
                    .is_some_and(|row| row.iter().any(|v| v == "transcript") && row.iter().any(|v| v == "terminal")))
    }

    fn sync_conversation(&mut self, cx: &mut Context<Self>) {
        if self.local.is_some() || self.login.is_some() || self.talk.is_some() || self.page.is_some() {
            return;
        }
        let Some(key) = self.key.clone() else { return };
        let Some((machine, sid)) = key.split_once(':') else { return };
        // A partial snapshot must not move typing into Terminal. chat_input
        // still requires the exact session to return before it will send.
        if self.chat(cx).is_none()
            && self.view_choice.as_ref().is_some_and(|(k, _)| k == &key)
            && self.conversation.is_some()
            && !self.sleeping()
        {
            return;
        }
        // A background process can have moved to another session after /clear.
        // Keep the existing terminal until the board identifies this exact chat.
        if !self.supports_conversation(&key, cx) {
            self.view_choice = None;
            self.conversation = None;
            return;
        }
        if self.view_choice.as_ref().is_none_or(|(was, _)| was != &key) {
            self.conversation = None;
            let chat = self.app.read(cx).settings.chat_views.contains(&key);
            self.view_choice = Some((key.clone(), chat));
        }
        if self.sleeping() {
            self.conversation = None;
            return;
        }
        if matches!(self.view_choice, Some((_, true))) && self.conversation.is_none() {
            let app = self.app.clone();
            let tab = cx.weak_entity();
            let agent =
                if self.is_codex(cx) { sb_core::accounts::Agent::Codex } else { sb_core::accounts::Agent::Claude };
            self.conversation = Some(cx.new(|cx| {
                let mut page = ChatPage::new(app, machine.into(), sid.into(), cx);
                page.terminal = Some(tab);
                page.agent = agent;
                page
            }));
        }
    }

    pub(crate) fn choose_view(&mut self, key: &str, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.key.as_deref() != Some(key) || self.view_choice.as_ref().is_none_or(|(k, _)| k != key) {
            return;
        }
        self.close_colors(cx);
        if let Some(page) = &self.conversation {
            page.update(cx, |p, _| p.hide());
        }
        self.view_choice = Some((key.to_owned(), show));
        self.app.update(cx, |a, _| {
            if show {
                a.settings.chat_views.insert(key.to_owned());
            } else {
                a.settings.chat_views.remove(key);
            }
            a.save_settings();
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn view_buttons(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let (key, chat) = self.view_choice.as_ref()?;
        if Some(key) != self.key.as_ref() || self.page.is_some() {
            return None;
        }
        let button = |label: &'static str, show: bool| {
            let selected = show == *chat;
            let key = key.clone();
            ui::ghost(t, label, Some(label), None)
                .role(gpui::Role::Tab)
                .aria_label(label)
                .aria_selected(selected)
                .when(selected, |d| d.bg(t.hover).text_color(t.ink))
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
                    if this.key.as_ref() != Some(&key) || selected {
                        return;
                    }
                    this.choose_view(&key, show, window, cx);
                }))
        };
        Some(
            div()
                .id("chat-view-tabs")
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(12.))
                .py(px(4.))
                .bg(t.bg)
                .role(gpui::Role::TabList)
                .aria_label("Chat view")
                .child(button("Chat", true))
                .child(button("Terminal", false))
                .into_any_element(),
        )
    }

    fn chat_wait(&self) -> Option<&'static str> {
        if !self.ready() {
            Some("Waiting for the connection. Open Terminal to check it.")
        } else if self.line.draft() {
            Some("There's text in Terminal. Send or clear it there first.")
        } else if self.waits_behind() || self.pasting > 0 || self.replies > 0 || self.hand.is_some() {
            Some("Waiting for earlier input in Terminal.")
        } else {
            None
        }
    }

    pub(crate) fn owns_input(&self, owner: (gpui::EntityId, Option<u64>, sb_core::accounts::Agent), cx: &App) -> bool {
        let (page, epoch, agent) = owner;
        epoch == Some(self.epoch)
            && self.visible_page().is_some_and(|p| p.entity_id() == page)
            && self.is_codex(cx) == (agent == sb_core::accounts::Agent::Codex)
    }

    /// Recheck identity, input ownership and the actual screen after the asynchronous question check.
    /// One channel write keeps Return with its paste. Neither part is queued for a reconnect.
    pub(crate) fn chat_input(&mut self, key: &str, epoch: u64, text: &str, cx: &App) -> bool {
        if !self.same_home(cx)
            || self.epoch != epoch
            || !self.supports_conversation(key, cx)
            || self.chat_wait().is_some()
            || self.visible_page().is_none()
            || self.key.as_deref() != Some(key)
            || self
                .chat(cx)
                .is_none_or(|s| s.key != key || s.status.as_deref() == Some("waiting") || !s.requests.is_empty())
            || !self.at_box(cx)
        {
            return false;
        }
        let Some(bytes) = keys::chat_input(text, self.is_codex(cx)) else { return false };
        self.take_size();
        self.send_paste(bytes)
    }

    pub(crate) fn chat_check(&self, key: &str, cx: &App) -> (u64, gpui::Task<Option<bool>>) {
        (self.epoch, self.asks_now(key, cx))
    }
}

impl Render for TermTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.same_home(cx) {
            if let Some(page) = self.visible_page() {
                page.update(cx, |p, _| p.hide());
            }
            return div().p(px(16.)).child("The home changed. Close this tab and reopen the chat.").into_any_element();
        }
        // Screenshots: a faked live state stands for an open terminal, whatever the (fixture) connection did.
        if self.fake_live.is_some() {
            self.phase = Phase::Open;
        }
        // A tab that draws is on screen: it is not let go of, and one that was connects again at once (park.rs).
        if self.hidden_since.take().is_some() {
            self.park_task = None;
        }
        if self.phase == Phase::Parked {
            let me = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = me.update(cx, |t, cx| t.unpark(cx));
            });
        }
        if let Some(v) = self.changes_over(window, cx) {
            self.grid_view.update(cx, |g, _| g.hidden = true);
            return v;
        }
        self.sync_conversation(cx);
        if let Some(page) = self.visible_page() {
            // The view choice can change during render, after the tab observer.
            self.grid_view.update(cx, |g, _| g.hidden = true);
            if self.conversation.is_some() {
                self.asleep_left(window, cx);
            }
            self.unfocused();
            self.blink_visibility = None;
            self.stop_blink();
            if self.focus.is_focused(window) {
                page.update(cx, |p, cx| p.focus(window, cx));
            }
            let question = self.question(&Theme::get(cx), cx);
            let source = self.find_source(cx);
            self.show_changes(None, cx);
            let wait = self.conversation.as_ref().and_then(|_| {
                let codex = page.read(cx).agent == sb_core::accounts::Agent::Codex;
                if self.chat(cx).is_some_and(|s| s.is_codex() != codex) {
                    Some("The agent changed. Reopen the chat before sending.")
                } else {
                    self.chat_wait()
                }
            });
            page.update(cx, |p, _| {
                p.terminal_epoch = Some(self.epoch);
                p.terminal_wait = wait;
                p.find = Some((self.find.clone(), source, 0.));
                p.changes = Some(self.changes.clone());
            });
            return div()
                .id("term-tab")
                .track_focus(&self.focus)
                .size_full()
                .flex()
                .flex_col()
                .children(self.view_buttons(&Theme::get(cx), cx))
                .children(question)
                .child(div().flex_1().min_h_0().child(page))
                .into_any_element();
        }
        if self.sleeping() {
            self.grid_view.update(cx, |g, _| g.hidden = true);
            return self.asleep_view(window, cx);
        }
        self.asleep_left(window, cx);
        let t = Theme::get(cx);
        let pal = colors::current(cx);
        // Focus reporting (Claude Code dims its prompt when the terminal loses focus) and the bell clearing.
        // Test builds run on displays with no window manager, where no window is ever active.
        let focused = self.focus.is_focused(window)
            && (cfg!(feature = "shots") || (window.is_window_active() && crate::wake::drawing(window)));
        if focused != self.focused {
            self.focused = focused;
            if focused && self.bell {
                self.bell = false;
                cx.emit(TermEvent::Changed);
            }
            if focused {
                self.take_size();
            }
            if self.phase == Phase::Open && self.owner && self.term.mode().contains(TermMode::FOCUS_IN_OUT) {
                self.send(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
            }
        }
        if self.retry_size() {
            window.request_animation_frame();
        }
        let wide =
            f32::from(window.viewport_size().width) >= 1100. * ui::text_scale(self.app.read(cx).settings.ui_text_scale);
        let mouse_mode = self.phase == Phase::Open && self.term.mode().intersects(TermMode::MOUSE_MODE);
        if let Some((l, f)) = &self.hover
            && self.link_at(*l, f.start).as_ref() != Some(f)
        {
            self.hover = None;
        }
        let tip = self.link_tip(&t, mouse_mode);
        let on_link = tip.is_some();
        // A light scheme gets light chrome around it (and a dark one dark chrome), so the bar matches the terminal.
        let ct = if pal.dark == t.dark {
            t
        } else if pal.dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        // The card sits on the terminal's surface, so it is drawn in the same chrome: a white card on a dark
        // terminal (a light app with a dark scheme) was stark.
        let card = self.card(&ct, cx);
        let cont = self.continue_keys(&ct, wide, cx);
        let colors_btn = self.colors_btn(&ct, &pal, wide, cx).into_any_element();
        let pop = self.colors_open.then(|| self.colors_pop(&ct, cx).into_any_element());
        let dim = card.is_some() && self.has_output;
        // The live state on a strip at the top, read as one line: the state, what goes with it, and the context
        // on the right. It moves with the terminal, not the server's polls.
        // (kept while a parked tab connects again: nothing about the tab should look like it went away)
        let live = self.live_state(cx).filter(|_| self.phase == Phase::Open || self.waking || self.parked());
        let now = AppState::now();
        match &live {
            Some(l) if l.working() => {
                if self.work_since.is_none() {
                    self.work_since = Some(now);
                }
            }
            _ => self.work_since = None,
        }
        let strip_w = f32::from(window.viewport_size().width);
        if let Some(l) = &live {
            let dot = crate::chrome::live_dot(&ct, l, "term-live", 8.);
            self.live_anim.update(cx, |a, _| a.0 = Some(dot));
        }
        if self.reconnect.is_some() || self.quiet {
            let dot = reconnect_dot(&ct);
            self.reconnect_anim.update(cx, |a, _| a.0 = Some(dot));
        }
        self.show_changes(Some(ct), cx);
        let key = self.chat(cx).map(|s| s.key.clone());
        self.switch.update(cx, |s, cx| s.set(key.as_deref(), Some(ct), strip_w < 1000., cx));
        self.foryou.update(cx, |f, _| {
            f.set(key.map(crate::foryou::Scope::Chat), Some(ct));
            (f.asleep, f.hushed) = (false, false);
            f.home = Some(self.focus.clone());
        });
        let strip = live.map(|l| {
            use sb_core::live::LiveKind as K;
            // The same chat the tab's dot reads (after /clear too), so the strip and the dot never disagree.
            let snap_s = self.chat(cx).cloned();
            let ctx_k = snap_s.as_ref().map(|s| s.ctx).unwrap_or(0);
            // Two things, each in its own place: on the left what the chat is doing (Needs you, Working, Idle...),
            // on the right its cache (Warm 4:12, Cold). A chat that needs you still says whether its cache is warm.
            let quiet = matches!(l.kind, K::Warm | K::Cold | K::Idle) && !l.working() && !l.failed;
            let word = if quiet { "Idle" } else { l.word };
            // Working says for how long: since its turn began when the server knows that, else since this terminal
            // first showed it working. Everything else is the shared detail.
            let turn = snap_s.as_ref().map(|s| s.working_since).filter(|t| *t > 0. && *t <= now);
            let detail = match turn.or(self.work_since) {
                Some(t) if l.working() && l.stale.is_none() => {
                    format!("for {}", sb_core::live::span((now - t).max(0.) as u64))
                }
                _ if quiet && l.stale.is_none() => match &snap_s {
                    Some(s) if s.active > 0. => match sb_core::fmt::sago(s.active, now).as_str() {
                        "now" => "last reply just now".to_string(),
                        a => format!("last reply {a} ago"),
                    },
                    _ => String::new(),
                },
                _ => l.detail.clone(),
            };
            let c = if quiet && l.stale.is_none() { ct.ink2 } else { crate::chrome::live_color(&ct, &l) };
            let big = ctx_k >= sb_core::model::GUARD;
            let fresh_key = snap_s
                .as_ref()
                .filter(|s| {
                    self.app.read(cx).snap.can_start_fresh(s)
                        && s.ctx > 0
                        && !l.working()
                        && !s.works_on()
                        && !matches!(l.kind, K::Stall)
                        && self.local.is_none()
                })
                .map(|s| s.key.clone());
            // The detail goes first as room runs out (an ellipsis), then the context label shortens, then the meter.
            let ctx_short = strip_w < 700.;
            let meter = strip_w >= 520.;
            // against where this chat compacts (300k when its computer does not say)
            let ctx_max = snap_s.as_ref().map_or(sb_core::model::COMPACT, |s| s.limit());
            let frac = (ctx_k as f32 / ctx_max as f32).clamp(0., 1.);
            // Colored as the inspector's context meter: heavy is amber, over is red.
            let fill = match &snap_s {
                Some(s) if s.over() => ct.bad,
                Some(s) if s.heavy() => ct.cold,
                _ => ct.fill,
            };
            let detail_c = if l.stale.is_some() { ct.faint } else { ct.dim };
            let no_detail = detail.is_empty();
            div()
                .flex_none()
                .h(crate::ui::font(36.))
                .pl(px(14.))
                .pr(px(14.))
                .flex()
                .items_center()
                .gap(px(9.))
                .border_b_1()
                .border_color(ct.line)
                .bg(crate::theme::mix(ct.panel, c, if ct.dark { 0.07 } else { 0.05 }))
                .map(|d| {
                    if quiet {
                        d.child(div().flex_none().size(px(8.)).rounded_full().border_1().border_color(ct.faint))
                    } else {
                        d.child(self.live_anim.clone())
                    }
                })
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(crate::ui::font(14.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c)
                        .child(word),
                )
                .when(!no_detail, |d| {
                    d.child(div().flex_none().size(px(3.)).rounded_full().bg(ct.faint)).child(
                        ui::line(detail)
                            .flex_1()
                            .text_size(crate::ui::font(13.))
                            .text_color(detail_c)
                            .font_features(ui::tnum()),
                    )
                })
                .when(no_detail, |d| d.child(div().flex_1()))
                .when_some(l.cache.clone(), |d, tag| {
                    d.child(crate::chrome::cache_chip(&ct, &tag, big, l.stale.is_some()).id("term-cache"))
                })
                // Start fresh, one click, beside the cache: a summary of this chat, then this tab opens the new chat.
                // Not while the chat works (Start fresh would stop it), and not before there is anything to summarize.
                .when_some(fresh_key.clone(), |d, k| {
                    let busy = self.app.read(cx).busy.contains(&format!("{k}:fresh"));
                    let hover = ct.hover;
                    d.child(
                        div()
                            .id("term-fresh")
                            .role(gpui::Role::Button)
                            .aria_label("Start fresh")
                            .flex_none()
                            .h(crate::ui::font(22.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .rounded(px(11.))
                            .border_1()
                            .border_color(ct.line)
                            .text_size(crate::ui::font(12.5))
                            .whitespace_nowrap()
                            .text_color(if busy { ct.faint } else { ct.ink2 })
                            .child(ui::icon("fresh", 12., if busy { ct.faint } else { ct.dim }))
                            .child(if busy { "Starting fresh" } else { "Start fresh" })
                            .when(!busy, |d| {
                                d.cursor_pointer().hover(move |st| st.bg(hover)).on_click(cx.listener(
                                    move |this, _: &gpui::ClickEvent, _, cx| {
                                        let k = k.clone();
                                        this.app.update(cx, |s, cx| s.ask_fresh_in_tab(&k, cx));
                                    },
                                ))
                            }),
                    )
                })
                // "re-reads 312k" is already on the cold chip; "expensive" still says a warm big chat costs a lot.
                .when_some(l.expensive.clone().filter(|e| !e.starts_with("re-reads")), |d, e| {
                    d.child(crate::chrome::cost_badge(&ct, &e, l.stale.is_some()))
                })
                .when(ctx_k > 0, |d| {
                    d.when(meter, |d| d.child(div().flex_none().w(px(80.)).child(ui::meter(&ct, frac, fill, None, 4.))))
                        .child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(crate::ui::font(13.))
                                .text_color(ct.dim)
                                .font_features(ui::tnum())
                                .child(sb_core::live::ctx_label(ctx_k, ctx_max, ctx_short)),
                        )
                })
                .child(self.foryou.clone())
                .child(self.switch.clone())
        });
        let barred = strip.is_some();
        self.find_sync(ct, cx);
        let question = self.question(&ct, cx);
        let back = self.term.grid().display_offset();
        if self.phase == Phase::Open && !self.flags_asked {
            self.flags_asked = true;
            self.load_flags(cx);
        }
        let look = colors::look(cx);
        let settled = self.cursor_settled(window, cx);
        let blink = look.blink
            && focused
            && self.phase == Phase::Open
            && cursor_can_blink(self.term.mode().contains(TermMode::SHOW_CURSOR), settled);
        self.run_blink(blink, window, cx);
        let cursor_look = grid::CursorLook {
            shape: match look.cursor.as_str() {
                "bar" => alacritty_terminal::vte::ansi::CursorShape::Beam,
                "underline" => alacritty_terminal::vte::ansi::CursorShape::Underline,
                _ => alacritty_terminal::vte::ansi::CursorShape::Block,
            },
            visible: !look.blink || self.blink_on,
            settled: settled.drawn(),
            held: settled == settle::Draw::Held,
        };
        let font = colors::font_size(cx);
        self.grid_view.update(cx, |g, cx| g.set(pal, cursor_look, font, cx));
        // The view has output it never drew (stale.rs): draw it, and say so, since it should not happen.
        let drawn = self.grid_view.read(cx).drawn;
        if self.stale.check(self.content, drawn, Instant::now()) {
            self.healed += 1;
            if self.healed <= 20 || self.healed.is_multiple_of(100) {
                log::warn!(
                    "terminal {}: the screen was behind its output ({} drawn of {}); drawn again ({} so far)",
                    self.log_name(),
                    drawn,
                    self.content,
                    self.healed
                );
            }
            self.grid_view.update(cx, |_, cx| cx.notify());
            window.refresh();
        }
        let grid =
            self.grid_view.clone().cached(gpui::StyleRefinement::default().absolute().top_0().left_0().size_full());
        div()
            .id("term-tab")
            .key_context("Terminal")
            .on_action(|_: &crate::view::FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &crate::view::FocusPrev, window, cx| window.focus_prev(cx))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, _| {
                if ev.keystroke.key == "escape" {
                    this.finding.esc = None;
                }
            }))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_paste))
            // The Mac's Edit menu sends the text fields' Copy and Paste: they mean the same here.
            .on_action(cx.listener(|this, _: &gpui_base::input::Copy, _, cx| {
                this.copy_selection(false, cx);
            }))
            .on_action(cx.listener(|this, _: &gpui_base::input::Paste, window, cx| {
                this.on_paste(&TermPaste, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TermPageUp, _, cx| this.page(true, cx)))
            .on_action(cx.listener(|this, _: &TermRedraw, _, cx| this.redraw(cx)))
            .on_action(cx.listener(|this, _: &TermPageDown, _, cx| this.page(false, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(pal.bg)
            .children(self.view_buttons(&ct, cx))
            .when_some(strip, |d, s| d.child(s).child(self.foryou_line.clone()))
            .child(self.changes.clone())
            .children(question)
            .child(
                div()
                    .id("term-grid")
                    .role(gpui::Role::Group)
                    .aria_label("Terminal")
                    .group("term-drop")
                    .relative()
                    .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                        this.send_files(paths.paths().to_vec(), cx)
                    }))
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .when(on_link, |d| d.cursor_pointer())
                    .when(mouse_mode && !on_link, |d| d.cursor_default())
                    .when(!mouse_mode && !on_link, |d| d.cursor_text())
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseUpEvent, _, cx| this.mouse_up(ev.position, &ev.modifiers, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(|this, ev: &MouseUpEvent, _, cx| this.mouse_up(ev.position, &ev.modifiers, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(|this, ev: &MouseUpEvent, _, cx| this.mouse_up(ev.position, &ev.modifiers, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseUpEvent, _, cx| this.mouse_up(ev.position, &ev.modifiers, cx)),
                    )
                    .on_scroll_wheel(cx.listener(Self::wheel))
                    .child(grid)
                    .when(dim, |d| {
                        d.child(div().absolute().inset_0().bg(if pal.dark {
                            mix(pal.bg, t.scrim, 0.5).opacity(0.72)
                        } else {
                            pal.bg.opacity(0.78)
                        }))
                    })
                    .when(back > 0 && card.is_none(), |d| d.child(self.back_pill(&t, back, cx)))
                    .when_some(tip.filter(|_| card.is_none()), |d, c| d.child(c))
                    .when_some(card, |d, c| d.child(c))
                    .children(self.uploads_el(&t, cx))
                    .children(self.find_over(cx))
                    .child(self.drop_hint(&t)),
            )
            // (a chat that isn't running has no bar at the top, and can still need something)
            .when(!barred, |d| {
                let line = if self.changes.read(cx).shows(cx) { crate::changes::H } else { 0. };
                d.child(div().absolute().top(px(line + 8.)).right(px(14.)).child(self.foryou.clone()))
            })
            .when(!self.far, |d| d.child(self.strip(&ct, wide, cont, colors_btn, cx)))
            .children(pop)
            .into_any_element()
    }
}

/// Cmd+Plus (Some(true)), Cmd+Minus (Some(false)) or Cmd+0 (None): the text size for every terminal on this computer.
pub(crate) fn step_size(up: Option<bool>, cx: &mut App) {
    let cur = colors::look(cx).size;
    let next = up.map(|u| sb_core::term::scheme::step_size(cur, u));
    crate::theme::save_look_here(cx, |s| s.term_size = next);
}

/// The reconnecting bar's breathing amber dot.
fn reconnect_dot(t: &Theme) -> AnyElement {
    use gpui::AnimationExt;
    let dot = div().flex_none().size(px(8.)).rounded_full().bg(t.cold);
    if crate::acct_ui::reduce_motion() {
        return dot.into_any_element();
    }
    dot.with_animation(
        "term-reconnect-dot",
        gpui::Animation::new(Duration::from_millis(1400))
            .repeat()
            .with_max_fps(crate::ui::PULSE_FPS)
            .with_easing(gpui::pulsating_between(0.35, 1.0)),
        |d, a| d.opacity(a),
    )
    .into_any_element()
}

/// One animated element (a breathing dot) as a view of its own. An animation asks its view for the next frame; as part
/// of the tab, each of those frames notified the whole tab and rebuilt its grid. The tab puts the element in on render.
pub struct Anim(Option<AnyElement>);

impl Render for Anim {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.take().unwrap_or_else(|| div().into_any_element())
    }
}

/// The grid alone, as a cached view. The board's pulsing dots, the strip's and the second tick re-render the tab many
/// times a second, and rebuilding and repainting every row each time was most of the app's CPU with a chat open. The
/// grid now re-renders only when the tab itself notifies (output, scrolling, selection, blink, keys, resizes), when the
/// palette, cursor or text size it paints with change, or when the window refreshes (focus, activation, theme).
pub struct GridView {
    tab: gpui::WeakEntity<TermTab>,
    look: Option<(colors::Palette, grid::CursorLook, f32)>,
    /// The tab's output count (`TermTab::content`) this view last drew.
    drawn: u64,
    hidden: bool,
    _sub: Subscription,
}

impl GridView {
    fn new(tab: Entity<TermTab>, cx: &mut Context<Self>) -> GridView {
        let _sub = cx.observe(&tab, |grid, tab, cx| {
            if tab.read(cx).visible_page().is_some() {
                grid.hidden = true;
            }
            if !grid.hidden {
                cx.notify();
            }
        });
        GridView { tab: tab.downgrade(), look: None, drawn: 0, hidden: false, _sub }
    }

    /// What the grid paints with; a change re-renders it.
    fn set(&mut self, pal: colors::Palette, cursor: grid::CursorLook, font: f32, cx: &mut Context<Self>) {
        let look = Some((pal, cursor, font));
        if std::mem::take(&mut self.hidden) || self.look != look {
            self.look = look;
            cx.notify();
        }
    }
}

// Each tick invalidates the whole grid. Match the visibility rules in grid::build.
fn cursor_can_blink(shown: bool, draw: settle::Draw) -> bool {
    draw.drawn() && (shown || draw == settle::Draw::Held)
}

impl Render for GridView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(this), Some((pal, cursor_look, _))) = (self.tab.upgrade(), self.look) else {
            return div().into_any_element();
        };
        let focus = this.read(cx).focus.clone();
        self.drawn = this.read(cx).content;
        canvas(
            {
                let this = this.clone();
                move |bounds, window, cx| {
                    let m = Metrics::new(window, colors::font_size(cx));
                    this.update(cx, |tab, cx| tab.layout(m, bounds, cx));
                    crate::perf::time(crate::perf::Kind::Build, || {
                        grid::build(this.read(cx), &m, &pal, cursor_look, bounds, window)
                    })
                }
            },
            move |bounds, frame, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, this), cx);
                crate::perf::time(crate::perf::Kind::Paint, || grid::paint(frame, window, cx));
            },
        )
        .size_full()
        .into_any_element()
    }
}

impl TermTab {
    /// The terminal runs through ConPTY: a chat on a Windows machine, or a local shell in the Windows app.
    fn conpty(&self) -> bool {
        settle::on(self.local.is_some(), &ui::machine_os(&self.machine))
    }

    /// Whether the cursor may be drawn as far as ConPTY's repaint flicker goes (settle.rs); elsewhere always. Not yet
    /// settled, it looks again when it would be.
    fn cursor_settled(&mut self, window: &mut Window, cx: &mut Context<Self>) -> settle::Draw {
        if !self.conpty() {
            return settle::Draw::Yes;
        }
        let shown = self.term.mode().contains(TermMode::SHOW_CURSOR);
        let (draw, wake) = self.settle.see(shown, Instant::now());
        match wake {
            Some(d) if self.settle_wake.is_none() => {
                self.settle_wake = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(d).await;
                    let _ = this.update(cx, |t, cx| {
                        t.settle_wake = None;
                        cx.notify();
                    });
                }));
            }
            Some(_) => {}
            None => self.settle_wake = None,
        }
        draw
    }

    fn stop_blink(&mut self) {
        self.blink_task = None;
        self.blink_on = true;
    }

    /// Starts or stops the cursor's blink (530 ms, like most terminals). Only the focused tab blinks.
    fn run_blink(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !on {
            self.blink_visibility = None;
            self.stop_blink();
            return;
        }
        if self.blink_visibility.is_none() {
            self.blink_visibility = Some(cx.observe_window_visibility(window, |tab, visibility, _, cx| {
                if visibility.is_visible() {
                    cx.notify();
                } else {
                    tab.stop_blink();
                }
            }));
        }
        if !crate::wake::drawing(window) {
            self.stop_blink();
            return;
        }
        if self.blink_task.is_some() {
            return;
        }
        self.blink_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                if this
                    .update(cx, |t, cx| {
                        t.blink_on = !t.blink_on;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

impl EntityInputHandler for TermTab {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        if self.settling() && !text.is_empty() {
            // just back from a resume: behind what waited for it, as a key is
            self.hold(text.as_bytes(), cx);
        } else if self.phase == Phase::Open && !text.is_empty() {
            self.line.text(text);
            self.typed(text.as_bytes().to_vec(), cx);
        } else if self.link_away() && !text.is_empty() {
            self.hold(text.as_bytes(), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // The input method's window goes under the cursor cell.
        let (m, b) = self.geom?;
        let o = m.origin(b);
        let c = self.term.grid().cursor.point;
        let line = c.line.0.max(0) as f32;
        Some(Bounds::new(
            point(o.x + px(c.column.0 as f32 * m.cell_w), o.y + px(line * m.line_h)),
            size(px(m.cell_w), px(m.line_h)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.phase == Phase::Open || self.link_away()
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn quick_chat_does_not_send_a_line_feed() {
        for mac in [false, true] {
            let m = Mods { ctrl: !mac, alt: false, shift: true, platform: mac };
            assert!(quick_chat_key("j", m, mac));
            assert!(!quick_chat_key("j", Mods { shift: false, ..m }, mac));
            assert!(!quick_chat_key("j", Mods { alt: true, ..m }, mac));
            assert!(!quick_chat_key("k", m, mac));
        }
    }

    #[test]
    fn hidden_cursor_does_not_redraw_the_grid_on_a_timer() {
        use settle::Draw;
        assert!(!cursor_can_blink(false, Draw::Yes));
        assert!(!cursor_can_blink(true, Draw::No));
        assert!(cursor_can_blink(false, Draw::Held));
        assert!(cursor_can_blink(true, Draw::Yes));
    }

    #[test]
    fn commands_stop_when_the_connection_they_started_on_is_gone() {
        assert!(same_link(4, 4, true));
        assert!(!same_link(4, 5, true), "reconnected: the rest is not typed into the new attach");
        assert!(!same_link(4, 4, false), "dropped and not back yet");
    }

    #[test]
    fn only_the_tab_in_use_sets_the_clipboard() {
        assert!(clipboard_ok(true));
        assert!(!clipboard_ok(false), "a tab in the background, or the app behind another");
    }

    #[test]
    fn the_bar_says_what_becomes_of_keys_typed_while_reconnecting() {
        use typeahead::{Held, KEEP, Typeahead};
        let mut ahead = Typeahead::default();
        let t0 = Instant::now();
        assert_eq!(reconnecting_text(ahead.state(t0)), "Reconnecting…");
        ahead.key(b"y\r", t0);
        assert_eq!(reconnecting_text(ahead.state(t0)), "Reconnecting… what you typed is sent when it's back");
        assert_eq!(reconnecting_text(ahead.state(t0 + KEEP)), "Reconnecting. Your text wasn't sent.");
        assert_eq!(ahead.state(t0 + KEEP), Held::Dropped);
    }

    #[test]
    fn the_card_says_what_becomes_of_keys_typed_while_a_chat_comes_back() {
        use typeahead::{Held, REVIVE_KEEP, Typeahead};
        let mut ahead = Typeahead::default();
        ahead.wait_up_to(REVIVE_KEEP);
        let t0 = Instant::now();
        assert_eq!(
            reviving_text(ahead.state(t0), "Starting it on its computer."),
            "Starting it on its computer. It opens here as soon as it's running."
        );
        ahead.key(b"go on\r", t0);
        let later = t0 + Duration::from_secs(60);
        assert_eq!(reviving_text(ahead.state(later), "x"), "What you typed is sent when it's awake.");
        assert_eq!(ahead.state(t0 + REVIVE_KEEP), Held::Dropped);
        assert!(reviving_text(Held::Dropped, "x").contains("wasn't sent."));
        // plain words, no dashes
        for s in [REVIVING.to_string(), reviving_text(Held::Waiting, "x"), reviving_text(Held::Dropped, "x")] {
            assert!(!s.contains('\u{2014}') && !s.contains('\u{2013}'), "{s}");
        }
    }

    #[test]
    fn the_card_says_keys_that_waited_for_a_failed_resume_were_not_sent() {
        let body = "It didn't start.".to_string();
        assert_eq!(with_unsent(body.clone(), false), body);
        assert_eq!(with_unsent(body.clone(), true), format!("{body} What you typed wasn't sent."));
    }

    #[test]
    fn enter_is_the_cards_button_once_the_reconnect_is_over() {
        use typeahead::Held;
        assert!(enter_waits(true, Held::Waiting), "coming back, something typed: Enter waits with it");
        assert!(!enter_waits(true, Held::Nothing), "nothing typed: Reconnect now");
        assert!(!enter_waits(true, Held::Dropped));
        assert!(!enter_waits(false, Held::Waiting), "gave up: Enter is Try again, never swallowed");
    }
}

#[cfg(test)]
mod size_tests {
    use super::{SizeStep, size_step};

    #[test]
    fn with_a_hub_that_sends_sizes_the_grid_waits_for_the_frame() {
        assert_eq!(size_step(true, true, false), SizeStep::Ask);
        assert_eq!(size_step(true, true, true), SizeStep::Ask, "even the first size, once attached");
        assert_eq!(size_step(true, false, false), SizeStep::Now, "not attached: nothing is drawing into it");
        assert_eq!(size_step(false, true, false), SizeStep::Settled, "an older hub: as before");
        assert_eq!(size_step(false, true, true), SizeStep::Now);
    }
}

#[cfg(test)]
mod chat_tests {
    use super::same_chat;

    #[test]
    fn a_terminal_holds_its_chat_by_key_or_by_background_id() {
        assert!(same_chat(Some("studio:a"), None, "studio:a", None));
        assert!(same_chat(Some("studio:a"), Some("bg-1"), "studio:b", Some("bg-1")), "after /clear, key not moved yet");
        assert!(!same_chat(Some("studio:a"), Some("bg-1"), "studio:b", Some("bg-2")));
        assert!(!same_chat(None, None, "studio:b", None), "no background id on either side is no match");
    }
}

#[cfg(test)]
mod request_tests {
    use super::term_request;
    use sb_core::term::TermRequest;

    #[test]
    fn the_background_id_wins_only_right_after_a_job_that_gave_one() {
        let bg = Some("bg-1");
        let sid = Some("s1");
        assert_eq!(term_request("studio", bg, sid, true), Some(TermRequest::bg("studio", "bg-1")));
        let chat = Some(TermRequest::chat("studio", "s1"));
        assert_eq!(term_request("studio", bg, sid, false), chat, "after a job without one");
        assert_eq!(term_request("studio", bg, None, false), Some(TermRequest::bg("studio", "bg-1")));
        assert_eq!(term_request("studio", None, None, true), None);
    }

    #[test]
    fn a_job_without_a_background_id_stops_asking_by_one() {
        assert!(super::prefer_bg_after(Some("bg-1")));
        assert!(!super::prefer_bg_after(None), "an older background id is not asked for again");
    }
}

#[cfg(test)]
mod exit_tests {
    use super::exit_closes_tab;

    #[test]
    fn only_a_clean_exit_closes_the_tab() {
        assert!(exit_closes_tab(Some(Some(0))));
        assert!(!exit_closes_tab(Some(Some(1))), "an error keeps the last output");
        assert!(!exit_closes_tab(Some(Some(255))), "a lost connection reconnects");
        assert!(!exit_closes_tab(Some(None)));
        assert!(!exit_closes_tab(None), "a dropped socket is not an exit");
        assert!(super::left_chat(Some(Some(super::TERM_LEFT))), "exit typed in the chat closes the tab");
        assert!(!super::left_chat(Some(Some(0))), "a clean end nobody asked for keeps the tab");
    }

    #[test]
    fn a_quit_key_counts_only_just_before_the_end() {
        use super::{QUIT_WINDOW, quit_asked};
        use std::time::{Duration, Instant};
        let t = Instant::now();
        assert!(quit_asked(Some(t), t + Duration::from_secs(1)));
        assert!(quit_asked(Some(t), t + QUIT_WINDOW));
        assert!(!quit_asked(Some(t), t + Duration::from_secs(10)), "Ctrl-D kept by a program, the end much later");
        assert!(!quit_asked(None, t));
    }

    #[test]
    fn a_leave_counts_however_long_the_end_takes() {
        use super::end_asked;
        use std::time::{Duration, Instant};
        let t = Instant::now();
        assert!(end_asked(true, None, t + Duration::from_secs(6)), "exit, then a slow link");
        assert!(!end_asked(false, None, t), "typed over: nothing was asked");
        assert!(!end_asked(false, Some(t), t + Duration::from_secs(10)));
    }
}

#[cfg(test)]
mod park_tests {
    use super::*;

    #[test]
    fn a_tab_that_let_go_never_says_detached() {
        assert_eq!(Phase::Parked.word(), "Connecting");
        assert!(!Phase::Parked.connecting(), "nothing is on its way until it shows");
        for held in [typeahead::Held::Nothing, typeahead::Held::Waiting, typeahead::Held::Dropped] {
            assert!(waking_text(held).starts_with("Connecting"), "not Reconnecting: nothing dropped");
        }
        assert!(waking_text(typeahead::Held::Waiting).contains("is sent when it's open"));
    }
}

#[cfg(test)]
mod local_tests {
    use super::{local_label, local_title};

    #[test]
    fn this_computer_is_named_as_its_system_names_it() {
        assert_eq!(local_label(true, false), "This Mac");
        assert_eq!(local_label(false, true), "This PC");
        assert_eq!(local_label(false, false), "This computer");
    }

    #[test]
    fn a_console_titled_with_its_own_program_keeps_the_profile_name() {
        let pwsh = "C:\\Program Files\\PowerShell\\7\\pwsh.exe";
        // What a Windows console reports first: the program's path, sometimes in other capitals.
        assert_eq!(local_title(pwsh, "PowerShell", pwsh), "PowerShell");
        assert_eq!(
            local_title("C:\\WINDOWS\\system32\\cmd.exe", "Command Prompt", "C:\\WINDOWS\\System32\\cmd.exe"),
            "Command Prompt"
        );
        assert_eq!(
            local_title("Administrator: C:\\WINDOWS\\system32\\cmd.exe", "Command Prompt", "cmd.exe"),
            "Command Prompt"
        );
        // The same program reached by another path (a link, a short name).
        assert_eq!(local_title("C:\\PROGRA~1\\PowerShell\\7\\pwsh.exe", "PowerShell", pwsh), "PowerShell");
        assert_eq!(local_title("", "zsh", "/bin/zsh"), "zsh");
        assert_eq!(local_title("  ", "zsh", "/bin/zsh"), "zsh");
        // A title the shell or a program set is shown as it is.
        assert_eq!(local_title("~/src/app", "zsh", "/bin/zsh"), "~/src/app");
        assert_eq!(local_title("you@studio: ~/code", "bash", "/bin/bash"), "you@studio: ~/code");
        assert_eq!(local_title("vim notes.txt", "zsh", "/bin/zsh"), "vim notes.txt");
        assert_eq!(local_title("C:\\Users\\you\\code", "PowerShell", pwsh), "C:\\Users\\you\\code");
        assert_eq!(local_title(" npm run dev ", "PowerShell", pwsh), "npm run dev");
        // Another program's path is a title like any other.
        assert_eq!(local_title("C:\\Tools\\other.exe", "PowerShell", pwsh), "C:\\Tools\\other.exe");
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use crate::state::{SetupAsk, SignIn, SignInState, init_for_test};
    use gpui::TestAppContext;
    use sb_core::accounts::Agent;
    use sb_core::setup::Op;

    /// Try 7 of signing "work" in waits, and its tab is open.
    fn signing_in(cx: &mut TestAppContext) -> (Entity<AppState>, Entity<TermTab>) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, _| {
            s.sign_ins.push(SignIn {
                account: "work".into(),
                machine: "studio".into(),
                name: "Work".into(),
                agent: sb_core::accounts::Agent::Claude,
                method: None,
                state: SignInState::Waiting,
                attempt: 7,
                over: false,
            })
        });
        let tab = cx.update(|cx| {
            cx.new(|cx| {
                let start =
                    Start::Job { id: "j".into(), machine: "studio".into(), label: "Studio".into(), title: "".into() };
                let mut t = TermTab::new(start, cx);
                t.machine = "studio".into();
                t.login = Some(("work".into(), 7));
                t.phase = Phase::Open;
                t
            })
        });
        (app, tab)
    }

    fn end(tab: &Entity<TermTab>, last: Vec<FromHub>, cx: &mut TestAppContext) -> Phase {
        tab.update(cx, |t, cx| {
            t.on_hub(t.epoch, last, cx);
            t.phase.clone()
        })
    }

    #[gpui::test]
    fn closing_the_tab_ends_the_wait_at_once(cx: &mut TestAppContext) {
        let (app, tab) = signing_in(cx);
        assert!(app.read_with(cx, |s, _| s.sign_in_waiting("studio", "work")));
        tab.update(cx, |t, cx| t.closed(cx));
        assert!(!app.read_with(cx, |s, _| s.sign_in_waiting("studio", "work")), "Sign in works again right away");
        cx.run_until_parked();
        let state = app.read_with(cx, |s, _| s.sign_ins[0].state.clone());
        assert!(matches!(state, SignInState::Failed(_)), "{state:?}");
    }

    #[gpui::test]
    fn done_is_said_only_when_the_program_ended_by_itself(cx: &mut TestAppContext) {
        let (_, tab) = signing_in(cx);
        let exit = |code| FromHub::Exit { code, note: Some("The chat keeps running.".into()) };
        let got = end(&tab, vec![exit(Some(0)), FromHub::Closed(Closed::Normal)], cx);
        assert_eq!(got, Phase::Ended { note: "Done. You can close this tab.".into(), retry: false, code: None });

        for (last, note) in [
            (
                vec![FromHub::Closed(Closed::Failed("Couldn't reach the terminal hub.".into()))],
                "Couldn't reach the terminal hub.",
            ),
            (vec![exit(Some(255)), FromHub::Closed(Closed::Normal)], "The connection dropped before this was done."),
            (vec![exit(None), FromHub::Closed(Closed::Normal)], "The connection dropped before this was done."),
        ] {
            let (_, tab) = signing_in(cx);
            assert_eq!(end(&tab, last, cx), Phase::Ended { note: note.into(), retry: true, code: None });
        }
    }

    #[gpui::test]
    fn a_cancelled_sign_in_or_a_failed_install_never_says_done(cx: &mut TestAppContext) {
        for login in [("work", 7), (sb_core::talk::ANTIGRAVITY, 1), ("setup:codex", 2)] {
            let (_, tab) = signing_in(cx);
            tab.update(cx, |t, _| t.login = Some((login.0.into(), login.1)));
            let last = vec![FromHub::Exit { code: Some(130), note: None }, FromHub::Closed(Closed::Normal)];
            assert_eq!(end(&tab, last, cx), Phase::Ended { note: LOGIN_STOPPED.into(), retry: true, code: None });
        }
        // a program that ends well without a sign-in: the account decides
        let (app, tab) = signing_in(cx);
        end(&tab, vec![FromHub::Exit { code: Some(0), note: None }, FromHub::Closed(Closed::Normal)], cx);
        let title = |retry, cx: &mut TestAppContext| tab.read_with(cx, |t, cx| t.login_card("x", retry, cx).0);
        assert_eq!(title(false, cx), "Sign-in ended", "not known yet");
        app.update(cx, |s, _| s.sign_ins[0].state = SignInState::Failed("Sign-in didn't finish.".into()));
        assert_eq!(title(false, cx), "Sign-in didn't finish");
        assert_eq!(title(true, cx), "Sign-in didn't finish");
        app.update(cx, |s, _| s.sign_ins[0].state = SignInState::Done);
        assert_eq!(title(false, cx), "Finished");
        assert_eq!(title(true, cx), "Finished", "signed in, then left with Ctrl+C");
        tab.update(cx, |t, cx| t.primary(cx));
        assert_eq!(app.read_with(cx, |s, _| s.sign_ins[0].attempt), 7, "Enter starts no second one");
    }

    #[gpui::test]
    fn antigravitys_sign_in_opens_one_tab(cx: &mut TestAppContext) {
        const AGY: sb_core::accounts::Agent = sb_core::accounts::Agent::Antigravity;
        let (app, tab) = signing_in(cx);
        let agy = |s: &mut AppState, cx: &mut Context<AppState>| {
            s.acp_open("studio".into(), AGY, sb_core::talk::AgyRun::SignIn, cx);
            s.setup_opening("studio", AGY)
        };
        tab.update(cx, |t, _| t.login = Some((sb_core::talk::ANTIGRAVITY.into(), 1)));
        app.update(cx, |s, cx| {
            s.login_opened("studio", sb_core::talk::ANTIGRAVITY);
            assert!(!agy(s, cx) && s.acp_signing("studio", AGY) && !s.acp_signing("laptop", AGY));
        });
        tab.update(cx, |t, cx| t.closed(cx));
        app.update(cx, |s, cx| assert!(!s.acp_signing("studio", AGY) && agy(s, cx), "and again once that tab is over"));

        // an installer, the same
        let run = |s: &mut AppState, cx: &mut Context<AppState>| {
            s.setup_run("studio".into(), sb_core::accounts::Agent::Codex, sb_core::setup::Op::Update, false, cx);
            s.test_setup.len()
        };
        app.update(cx, |s, cx| {
            s.login_opened("studio", "setup:codex");
            let before = s.test_setup.len();
            assert_eq!(run(s, cx), before);
            s.login_closed("studio", "setup:codex", 3, cx);
            assert_eq!(run(s, cx), before + 1);
        });
    }

    #[gpui::test]
    fn an_old_failure_goes_once_the_account_is_signed_in(cx: &mut TestAppContext) {
        let (app, _) = signing_in(cx);
        app.update(cx, |s, _| {
            s.sign_ins[0].state = SignInState::Failed("Sign-in didn't finish".into());
            let mut list = |on: bool| {
                let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [],
                    "accounts": [{"id": "work", "name": "Work", "signed_in": on}]}]});
                s.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), AppState::now());
                s.settle_sign_ins();
                s.sign_in_error("studio", "work").is_some()
            };
            assert!(list(false), "still signed out: the reason stays");
            assert!(!list(true));
            assert!(!list(false), "and doesn't come back when it's signed out later");
        });
    }

    #[gpui::test]
    fn try_again_after_a_lost_link_starts_a_new_sign_in(cx: &mut TestAppContext) {
        let (app, tab) = signing_in(cx);
        end(&tab, vec![FromHub::Closed(Closed::Lost("The terminal hub stopped answering.".into()))], cx);
        tab.update(cx, |t, cx| t.primary(cx));
        assert!(app.read_with(cx, |s, _| s.sign_in_waiting("studio", "work") && s.sign_ins[0].attempt != 7));
        // there is no server in a test: the new try can't start, and the tab says so and offers another
        cx.run_until_parked();
        let phase = tab.read_with(cx, |t, _| t.phase.clone());
        assert!(matches!(phase, Phase::Ended { retry: true, .. }), "{phase:?}");
    }

    #[gpui::test]
    fn the_same_account_signs_in_on_several_computers_at_once(cx: &mut TestAppContext) {
        let (app, tab) = signing_in(cx);
        let a = crate::accounts::blank("work");
        app.update(cx, |s, cx| {
            s.start_sign_in("studio".into(), &a, None, cx);
            assert_eq!((s.sign_ins.len(), s.sign_ins[0].attempt), (1, 7), "the one that waits there stays");
            s.start_sign_in("laptop".into(), &a, None, cx);
            assert!(s.sign_in_waiting("laptop", "work") && s.sign_in_waiting("studio", "work"));
        });
        // the laptop's is refused (no server in a test), and Studio's goes on
        cx.run_until_parked();
        app.read_with(cx, |s, _| {
            assert!(s.sign_in_error("laptop", "work").is_some());
            assert!(s.sign_in_waiting("studio", "work") && s.sign_in_error("studio", "work").is_none());
        });
        tab.update(cx, |t, cx| t.closed(cx));
        assert!(!app.read_with(cx, |s, _| s.sign_in_waiting("studio", "work")));
    }

    /// An Update tab of Claude Code on Studio whose link dropped.
    fn update_dropped(cx: &mut TestAppContext) -> (Entity<AppState>, Entity<TermTab>) {
        let (app, tab) = signing_in(cx);
        tab.update(cx, |t, _| t.login = Some(("setup:claude".into(), 3)));
        end(&tab, vec![FromHub::Closed(Closed::Lost("The terminal hub stopped answering.".into()))], cx);
        (app, tab)
    }

    #[gpui::test]
    fn try_again_on_an_update_looks_before_it_starts_one(cx: &mut TestAppContext) {
        let (app, tab) = update_dropped(cx);
        tab.update(cx, |t, cx| t.primary(cx));
        cx.run_until_parked();
        assert!(app.read_with(cx, |s, _| s.test_setup.is_empty()), "that computer couldn't be asked: nothing starts");
        assert!(matches!(tab.read_with(cx, |t, _| t.phase.clone()), Phase::Ended { retry: true, .. }));

        // it ran to its end: said, and no second one
        app.update(cx, |s, cx| {
            s.setup_from.insert("studio:claude".into(), Some("2.1.4".into()));
            s.setup_looked("studio".into(), Agent::Claude, Op::Update, Some("2.1.5".into()), false, cx);
            assert!(s.test_setup.is_empty());
            let said = s.login_refused("studio", "setup:claude", 3).unwrap();
            assert!(!said.again && said.why.contains("2.1.5"), "{said:?}");
            assert!(s.login_refused("laptop", "setup:claude", 3).is_none());
            // the version it had, or none to go by: Update again, with the server's question first
            for now in [Some("2.1.4".to_string()), None] {
                s.test_setup.clear();
                s.agy_busy.clear();
                s.setup_looked("studio".into(), Agent::Claude, Op::Update, now, false, cx);
                assert!(s.test_setup.len() == 1 && s.test_setup[0].get("anyway").is_none());
            }
        });
    }

    #[gpui::test]
    fn the_question_in_an_update_tab_can_be_answered_there(cx: &mut TestAppContext) {
        let (app, tab) = update_dropped(cx);
        tab.update(cx, |t, _| t.login_retry = true);
        app.update(cx, |s, cx| {
            let why = "2 chats are running on Studio.".to_string();
            s.setup_question(SetupAsk { machine: "studio".into(), agent: Agent::Claude, op: Op::Update, why });
            cx.notify();
        });
        cx.run_until_parked();
        tab.read_with(cx, |t, cx| assert!(t.setup_question(cx).is_some() && !t.login_retry));
        tab.update(cx, |t, cx| t.primary(cx));
        app.read_with(cx, |s, _| assert!(s.test_setup.len() == 1 && s.test_setup[0]["anyway"] == true));
        // it was refused: said, and Try again looks again instead of going on by itself
        cx.run_until_parked();
        tab.read_with(cx, |t, cx| assert!(t.setup_question(cx).is_none()));
        tab.update(cx, |t, cx| t.primary(cx));
        cx.run_until_parked();
        assert_eq!(app.read_with(cx, |s, _| s.test_setup.len()), 1);
    }

    #[gpui::test]
    fn a_sign_in_tab_is_never_parked(cx: &mut TestAppContext) {
        let (_, tab) = signing_in(cx);
        tab.update(cx, |t, cx| {
            t.hidden_since = Instant::now().checked_sub(park::PARK_AFTER * 2);
            assert!(t.hidden_since.is_some());
            assert!(t.park_look(cx));
            assert_eq!(t.phase, Phase::Open);
            // an ordinary chat's tab lets go here
            t.login = None;
            t.park_look(cx);
            assert_eq!(t.phase, Phase::Parked);
        });
    }
}

#[cfg(test)]
mod held_paste_tests {
    use super::*;
    use crate::state::init_for_test;
    use gpui::{ClipboardItem, TestAppContext};

    /// An attached chat's tab, and what it sends to the hub.
    pub(super) fn attached(cx: &mut TestAppContext) -> (Entity<TermTab>, Receiver<ToHub>) {
        cx.update(init_for_test);
        let (tx, rx) = smol::channel::unbounded();
        let tab = cx.update(|cx| {
            cx.new(|cx| {
                let start =
                    Start::Job { id: "j".into(), machine: "studio".into(), label: "Studio".into(), title: "".into() };
                let mut t = TermTab::new(start, cx);
                t.conn = Some(tx);
                t.phase = Phase::Open;
                t
            })
        });
        (tab, rx)
    }

    pub(super) fn sent(rx: &Receiver<ToHub>) -> String {
        let mut out = vec![];
        while let Ok(m) = rx.try_recv() {
            if let ToHub::Input(b) | ToHub::Paste(b) = m {
                out.extend(b);
            }
        }
        String::from_utf8(out).unwrap()
    }

    fn paste(t: &mut TermTab, text: &str, cx: &mut Context<TermTab>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        t.paste(cx);
    }

    /// Claude Code asks for bracketed pastes and draws its prompt.
    fn prompt(t: &mut TermTab, cx: &mut Context<TermTab>) {
        t.on_hub(t.epoch, vec![FromHub::Data(b"\x1b[?2004h> ".to_vec())], cx);
    }

    fn notes(t: &TermTab) -> usize {
        t.uploads.iter().filter(|u| matches!(u.state, upload::UpState::Note(..))).count()
    }

    /// `attached`, on a chat with everything that has buttons, and the app's own keys.
    pub(super) fn attached_chat(cx: &mut TestAppContext) -> (Entity<TermTab>, Receiver<ToHub>) {
        let (tab, rx) = attached(cx);
        cx.update(crate::view::bind_keys);
        let ask = serde_json::json!({"id": "q-1", "by": "switchboard", "asked": 100.0, "kind": "question",
            "hint": "Wants to start a Codex chat.",
            "about": {"do": "start", "agent": "codex", "on": "Tower", "folder": "work/site", "task": "Review it.",
                "yes": "Start it", "no": "Don't start", "why": [{"text": "Codex won't follow these:", "items": ["Read(.env)"]}]}});
        let raw = serde_json::json!({"features": ["sub_chats"], "machines": [{"name": "studio", "label": "Studio",
            "online": true, "features": ["codex", "handover", "rename", "sub_chats"],
            "sessions": [{"sid": "a1", "title": "Fix the search", "model": "claude-opus-5-5", "folder": "code/site",
                "status": "idle", "asks": [ask]}],
            "accounts": [{"id": "codex", "name": "Codex", "agent": "codex", "signed_in": true, "default": true}]}]});
        tab.update(cx, |t, cx| {
            t.key = Some("studio:a1".into());
            t.app.update(cx, |a, _| {
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
            });
        });
        (tab, rx)
    }

    #[gpui::test]
    fn a_saved_chat_view_obeys_the_current_helpers_controls(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            for (controls, available) in [
                (vec![], false),
                (vec!["terminal"], false),
                (vec!["transcript"], false),
                (vec!["terminal", "transcript"], true),
                (vec![], false),
            ] {
                t.app.update(cx, |app, _| {
                    app.settings.chat_views.insert(key.clone());
                    app.snap.machines[0]
                        .agent_features
                        .insert("claude".into(), controls.into_iter().map(String::from).collect());
                });
                t.sync_conversation(cx);
                assert_eq!(t.visible_page().is_some(), available);
                assert_eq!(t.view_choice.is_some(), available);
            }
            t.closed(cx);
        });
        assert_eq!(rx.try_recv().unwrap(), ToHub::Close);
        assert!(rx.try_recv().is_err());
    }

    #[gpui::test]
    fn another_agents_controls_never_enable_chat_input(cx: &mut TestAppContext) {
        let (tab, _) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.view_choice = Some((key.clone(), true));
            t.sync_conversation(cx);
            assert!(t.visible_page().is_some());
            t.app.update(cx, |app, _| {
                let rows = &mut app.snap.machines[0].agent_features;
                rows.clear();
                rows.insert("codex".into(), vec!["terminal".into(), "transcript".into()]);
            });
            assert!(!t.supports_conversation(&key, cx));
            assert!(!t.chat_input(&key, t.epoch, "late", cx));
            t.sync_conversation(cx);
            assert!(t.visible_page().is_none());
        });
    }

    #[gpui::test]
    fn codex_uses_its_own_capabilities_and_transcript(cx: &mut TestAppContext) {
        let (tab, _) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.app.update(cx, |app, _| {
                app.settings.chat_views.insert(key);
                let m = &mut app.snap.machines[0];
                m.sessions[0].agent = Some("codex".into());
                m.agent_features.insert("claude".into(), vec![]);
                m.agent_features.insert("codex".into(), vec!["terminal".into(), "transcript".into()]);
            });
            t.sync_conversation(cx);
            assert_eq!(t.visible_page().unwrap().read(cx).agent, sb_core::accounts::Agent::Codex);
        });
    }

    #[gpui::test]
    fn missing_board_row_keeps_the_draft_but_blocks_input(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.view_choice = Some((key.clone(), true));
            t.sync_conversation(cx);
            t.visible_page().unwrap().update(cx, |page, cx| page.add_text("draft", cx));
            t.app.update(cx, |app, _| app.snap.machines[0].sessions.clear());
            t.sync_conversation(cx);
            assert_eq!(t.visible_page().unwrap().read(cx).typed(), "draft");
            assert!(!t.chat_input(&key, t.epoch, "draft", cx));
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn reviewed_note_requires_the_same_empty_chat_and_never_types_into_terminal(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            assert!(!t.add_reviewed_note(&key, "reference", cx));
            t.view_choice = Some((key.clone(), true));
            t.sync_conversation(cx);
            assert!(!t.add_reviewed_note("other:2", "wrong", cx));
            assert!(t.add_reviewed_note(&key, "reference", cx));
            assert!(!t.add_reviewed_note(&key, "second", cx));
            assert_eq!(t.visible_page().unwrap().read(cx).typed(), "reference");
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn an_upload_finishes_in_the_visible_box_or_keeps_its_path(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.view_choice = Some((key.clone(), true));
            t.sync_conversation(cx);
            let machine = t.machine.clone();
            t.replies = 1;
            assert_eq!(t.path_step(), upload::ReplyStep::Wait);
            assert!(!t.upload_waits_for_terminal(), "the visible draft needs no terminal");
            assert!(!t.deliver_upload("elsewhere", Some(&key), "wrong.txt", cx));
            assert!(t.deliver_upload(&machine, Some(&key), "notes.txt", cx));
            assert_eq!(t.visible_page().unwrap().read(cx).typed(), "notes.txt");
            t.view_choice = None;
            t.key = Some("other:2".into());
            assert!(!t.deliver_upload(&machine, Some(&key), "second.txt", cx));
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn files_paste_waits_for_the_answer_cards_return(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            t.replies = 1;
            t.paste_when_open("notes.txt".into(), cx);
        });
        cx.run_until_parked();
        assert!(sent(&rx).is_empty());
        tab.update(cx, |t, _| t.replies = 0);
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        assert_eq!(sent(&rx), "notes.txt");
    }

    #[gpui::test]
    fn a_files_path_waiting_for_terminal_follows_the_same_chat_only(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.paste_when_open("notes.txt".into(), cx);
            t.view_choice = Some((key, true));
            t.sync_conversation(cx);
        });
        cx.run_until_parked();
        tab.update(cx, |t, cx| {
            assert_eq!(t.visible_page().unwrap().read(cx).typed(), "notes.txt");
            t.view_choice = None;
            t.paste_when_open("second.txt".into(), cx);
            t.key = Some("other:2".into());
        });
        cx.run_until_parked();
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn paging_and_switching_keep_one_grid_question_and_draft(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        let shown = tab.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
        let (key, grid, epoch, page) = tab.update_in(cx, |t, window, cx| {
            let key = t.key.clone().unwrap();
            t.sync_conversation(cx);
            t.choose_view(&key, true, window, cx);
            t.sync_conversation(cx);
            (key, t.grid_view.entity_id(), t.epoch, t.visible_page().unwrap())
        });
        let read = |start, end, more, items: serde_json::Value| {
            serde_json::from_value(serde_json::json!({
                "ok":true, "start":start, "end":end, "more":more, "reset":false, "items":items
            }))
            .unwrap()
        };
        page.update(cx, |p, cx| {
            p.add_text("/review @src/main.rs", cx);
            let transcript = p.transcript_for_test();
            transcript.take(
                None,
                read(
                    500,
                    900,
                    true,
                    serde_json::json!([
                        {"k":"tool","id":"t","verb":"Ran","cmd":"ls","o":500},
                        {"k":"result","id":"t","out":"src","o":600}
                    ]),
                ),
            );
            assert_eq!(transcript.before(), Some(500));
            transcript.take_older(
                500,
                read(
                    0,
                    500,
                    false,
                    serde_json::json!([
                        {"k":"user","text":"Check the files","o":10}
                    ]),
                ),
            );
            cx.notify();
        });
        cx.run_until_parked();
        sent(&rx);
        for (chat, width) in [(false, 720.), (true, 720.), (false, 1440.), (true, 1440.)] {
            cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.)));
            tab.update_in(cx, |t, window, cx| t.choose_view(&key, chat, window, cx));
            cx.run_until_parked();
            tab.read_with(cx, |t, cx| {
                assert!(t.question(&crate::theme::Theme::get(cx), cx).is_some());
                assert_eq!((t.grid_view.entity_id(), t.epoch), (grid, epoch));
                assert_eq!(t.visible_page().map(|p| p.entity_id()), chat.then(|| page.entity_id()));
            });
        }
        page.update(cx, |p, _| {
            assert_eq!(p.typed(), "/review @src/main.rs");
            p.transcript_for_test()
                .take_older(500, read(0, 500, false, serde_json::json!([{"k":"user","text":"Late page","o":1}])));
            p.transcript_for_test().take(
                Some(500),
                read(500, 1000, false, serde_json::json!([{"k":"user","text":"Wrong cursor","o":950}])),
            );
            assert_eq!(p.transcript_for_test().span(), (0, 900, 3));
            assert_eq!(p.transcript_for_test().rows().len(), 2);
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn chat_owns_the_keyboard_until_terminal_is_selected(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        let shown = tab.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        let key = tab.read_with(cx, |t, _| t.key.clone().unwrap());
        cx.update(|window, cx| {
            tab.update(cx, |t, cx| {
                t.sync_conversation(cx);
                t.choose_view(&key, true, window, cx);
            })
        });
        cx.run_until_parked();
        sent(&rx);
        cx.simulate_keystrokes("a");
        cx.run_until_parked();
        assert!(sent(&rx).is_empty());
        cx.update(|window, cx| {
            tab.update(cx, |t, cx| {
                let page = t.visible_page().unwrap();
                assert!(page.read(cx).at_box(window, cx));
                assert_eq!(page.read(cx).typed(), "a");
                assert!(t.grid_view.read(cx).hidden);
                t.choose_view(&key, false, window, cx);
            })
        });
        cx.run_until_parked();
        tab.read_with(cx, |t, cx| {
            let grid = t.grid_view.read(cx);
            assert!(!grid.hidden);
            assert_eq!(grid.drawn, t.content);
        });
        sent(&rx);
        cx.simulate_keystrokes("b");
        assert_eq!(sent(&rx), "b");
    }

    #[gpui::test]
    fn a_saved_send_belongs_to_the_original_page_provider_and_link(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            t.view_choice = Some((t.key.clone().unwrap(), true));
            t.sync_conversation(cx);
            let page = t.visible_page().unwrap();
            let owner = (page.entity_id(), Some(t.epoch), page.read(cx).agent);
            assert!(t.owns_input(owner, cx));
            t.conversation = None;
            t.sync_conversation(cx);
            assert!(!t.owns_input(owner, cx));
            t.conversation = Some(page);
            t.app.update(cx, |a, _| a.snap.machines[0].sessions[0].agent = Some("codex".into()));
            assert!(!t.owns_input(owner, cx));
            t.app.update(cx, |a, _| a.snap.machines[0].sessions[0].agent = None);
            t.detach();
            assert!(!t.owns_input(owner, cx));
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn a_message_from_the_chat_page_settles_once_the_chat_has_it(cx: &mut TestAppContext) {
        use crate::chatpage::tests::READS;
        use sb_core::talk::SendState;
        type Later = std::rc::Rc<std::cell::RefCell<serde_json::Value>>;
        const BOX: &str = "\x1b[?2004h\x1b[2J\x1b[H* Done.\r\n────────────\r\n❯ \r\n────────────\r\n  ? for shortcuts";
        let (tab, rx) = attached_chat(cx);
        // the chat's file: its end now, and what comes after the message was typed
        let file: Later = std::rc::Rc::new(std::cell::RefCell::new(serde_json::json!({"end": 40, "items": []})));
        let reads = file.clone();
        READS.set(Some(Box::new(move |_| Ok(serde_json::from_value(reads.borrow().clone()).unwrap()))));
        let page = tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.app.update(cx, |a, _| {
                a.settings.chat_views.insert(key.clone());
                a.snap.machines[0].sessions[0].requests.clear();
            });
            t.on_hub(t.epoch, vec![FromHub::Data(BOX.into())], cx);
            t.view_choice = None;
            t.sync_conversation(cx);
            let page = t.visible_page().unwrap();
            page.update(cx, |p, _| p.terminal_epoch = Some(t.epoch));
            page
        });
        let app = tab.read_with(cx, |t, _| t.app.clone());
        let send = |text: &str, cx: &mut TestAppContext| {
            page.update(cx, |p, cx| {
                p.add_text(text, cx);
                p.send_now(cx);
            });
            crate::save::wait(std::time::Duration::from_secs(20));
            cx.run_until_parked();
        };
        let state = |cx: &mut TestAppContext| page.read_with(cx, |p, _| p.out_now());
        let pass = |s: u64, cx: &mut TestAppContext| {
            cx.executor().advance_clock(std::time::Duration::from_secs(s));
            cx.run_until_parked();
        };
        send("go on", cx);
        assert_eq!(sent(&rx), "\x1b[200~go on\x1b[201~\r");
        tab.update(cx, |t, cx| t.on_hub(t.epoch, vec![FromHub::Pasted], cx));
        assert_eq!(state(cx), [SendState::Going]);
        *file.borrow_mut() =
            serde_json::json!({"end": 60, "items": [{"k": "user", "id": "u", "o": 40, "text": "go on"}]});
        pass(2, cx);
        assert!(!state(cx).contains(&SendState::Unsure) && !state(cx).contains(&SendState::Going));
        assert!(app.read_with(cx, |a, _| a.settings.unsent.is_empty() && a.delivering.is_empty()));
        assert!(page.read_with(cx, |p, cx| p.can_send(cx)), "the next message can go");
        // this one never shows up: it stays in doubt, holds up the next one, and is typed once
        *file.borrow_mut() = serde_json::json!({"end": 60, "items": []});
        send("and now", cx);
        assert_eq!(sent(&rx), "\x1b[200~and now\x1b[201~\r");
        tab.update(cx, |t, cx| t.on_hub(t.epoch, vec![FromHub::Pasted], cx));
        pass(60, cx);
        assert_eq!(state(cx).last(), Some(&SendState::Unsure));
        assert_eq!(app.read_with(cx, |a, _| a.settings.unsent[0].from), Some(60));
        send("more", cx);
        assert_eq!(sent(&rx), "");
        // the tab was closed and is opened again, and by now the chat has it
        *file.borrow_mut() =
            serde_json::json!({"end": 80, "items": [{"k": "user", "id": "v", "o": 61, "text": "and now"}]});
        let again = cx.new(|cx| crate::chatpage::ChatPage::new(app.clone(), "studio".into(), "a1".into(), cx));
        pass(2, cx);
        assert!(!again.read_with(cx, |p, _| p.out_now()).contains(&SendState::Unsure));
        assert!(app.read_with(cx, |a, _| a.settings.unsent.is_empty()));
        assert_eq!(sent(&rx), "");
        READS.set(None);
    }

    #[gpui::test]
    fn switching_views_keeps_the_link_grid_and_draft(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            t.sync_conversation(cx);
            assert!(t.visible_page().is_none());
            let key = t.key.clone().unwrap();
            let (epoch, size) = (t.epoch, t.size);
            t.app.update(cx, |app, _| {
                app.settings.chat_views.insert(key.clone());
            });
            t.view_choice = None;
            t.sync_conversation(cx);
            let page = t.visible_page().unwrap();
            page.update(cx, |p, cx| p.add_text("draft", cx));
            t.term.selection =
                Some(Selection::new(SelectionType::Lines, GridPoint::new(Line(0), Column(0)), Side::Left));
            t.pasting = 1;
            t.view_choice = Some((key.clone(), false));
            t.sync_conversation(cx);
            assert!(t.visible_page().is_none());
            assert!(t.app.read(cx).in_chat(&key));
            t.view_choice = Some((key.clone(), true));
            t.sync_conversation(cx);
            assert_eq!(t.visible_page().unwrap().read(cx).typed(), "draft");
            assert_eq!((t.epoch, t.size), (epoch, size));
            assert!(t.term.selection.is_some());
            assert_eq!(t.pasting, 1);
            assert!(t.chat_wait().is_some());
            t.pasting = 0;
            assert!(!t.chat_input(&key, epoch + 1, "message", cx));
            assert!(!t.chat_input("other:1", epoch, "message", cx));
            t.line.pasted();
            assert!(t.chat_wait().is_some());
            assert!(!t.chat_input(&key, epoch, "message", cx));
            assert!(t.line.draft());
            assert!(sent(&rx).is_empty());
            t.detach();
            assert!(t.conn.is_none());
            assert_ne!(t.epoch, epoch);
            assert!(!t.chat_input(&key, epoch, "late", cx));
            assert_eq!(page.read(cx).typed(), "draft");
            assert!(matches!(rx.try_recv(), Ok(ToHub::Close)));
        });
    }

    #[gpui::test]
    fn no_key_reaches_the_program_while_its_code_changes_are_read(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        cx.update(crate::view::bind_keys);
        let shown = tab.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        let own = tab.read_with(cx, |t, _| t.focus.clone());
        cx.update(|window, cx| own.focus(window, cx));
        cx.run_until_parked();
        sent(&rx); // (what the program was told of the focus)
        cx.simulate_keystrokes("a");
        assert_eq!(sent(&rx), "a");
        tab.update(cx, |t, cx| t.changes.update(cx, |_, cx| cx.emit(crate::changes::OpenChanges)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("changes-view").is_some() && cx.debug_bounds("changes-line").is_none());
        sent(&rx);
        // the tab is given the keyboard again when it's come back to: the changes have it then
        cx.update(|window, cx| own.focus(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("b enter space down tab c");
        assert_eq!(sent(&rx), "");
        let escape = |cx: &mut gpui::VisualTestContext, is_held| {
            let keystroke = gpui::Keystroke::parse("escape").unwrap();
            cx.simulate_event(gpui::KeyDownEvent { keystroke, is_held, prefer_character_input: false });
            cx.run_until_parked();
        };
        escape(cx, false);
        assert!(cx.debug_bounds("changes-view").is_none());
        sent(&rx);
        // Escape is still down, and then pressed again at once: it would stop the agent's work
        escape(cx, true);
        escape(cx, false);
        assert_eq!(sent(&rx), "");
        cx.simulate_keystrokes("d");
        assert_eq!(sent(&rx), "d");
        // Asking for a push puts the words in the chat's box. The person sends them.
        tab.update(cx, |t, cx| t.view_changes(cx));
        cx.run_until_parked();
        let ask = crate::changes::AskChat("Push the branch fix to GitHub.".into());
        tab.update(cx, |t, cx| t.changes.update(cx, |_, cx| cx.emit(ask)));
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert!(cx.debug_bounds("changes-view").is_none());
        let put = sent(&rx);
        assert!(put.contains("Push the branch fix to GitHub.") && !put.contains(['\r', '\n']), "{put:?}");
    }

    #[cfg(not(feature = "shots"))]
    #[gpui::test]
    fn paste_requires_the_grid_focus(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        let shown = tab.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        cx.run_until_parked();
        tab.update_in(cx, |t, window, cx| {
            let button = cx.focus_handle();
            button.focus(window, cx);
            cx.write_to_clipboard(ClipboardItem::new_string("private draft".into()));
            sent(&rx);
            t.on_paste(&TermPaste, window, cx);
            assert_eq!(sent(&rx), "");
            t.focus.focus(window, cx);
            t.on_paste(&TermPaste, window, cx);
            assert_eq!(sent(&rx), "private draft");
        });
    }

    /// Walks every button there is on and over the terminal, so a new one is in here by itself.
    #[gpui::test]
    fn a_key_on_a_button_never_reaches_the_program(cx: &mut TestAppContext) {
        type Set = fn(&mut TermTab, &mut Window, &mut Context<TermTab>);
        // what is up, and the fewest buttons it has
        let up: [(&str, usize, Set); 6] = [
            ("the bar", 1, |_, _, _| {}),
            ("the model panel", 3, |t, window, cx| t.switch.update(cx, |s, cx| s.show(window, cx))),
            ("the colors", 3, |t, _, _| t.colors_open = true),
            ("the find bar", 5, |t, window, cx| t.find_in(window, cx)),
            ("a file that wasn't sent", 2, |t, _, cx| t.send_bytes("notes.txt".into(), vec![], cx)),
            ("the card over it", 2, |t, _, _| t.phase = Phase::Failed("No answer.".into())),
        ];
        let (tab, rx) = attached_chat(cx);
        let shown = tab.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        let own = tab.read_with(cx, |t, _| t.focus.clone());
        for (what, least, set) in up {
            tab.update_in(cx, |t, window, cx| {
                t.phase = Phase::Open;
                t.colors_open = false;
                t.uploads.clear();
                own.focus(window, cx);
                set(t, window, cx);
                cx.notify();
            });
            cx.run_until_parked();
            let mut stops: Vec<FocusHandle> = vec![];
            loop {
                let at = cx.update(|window, cx| {
                    window.focus_next(cx);
                    window.focused(cx)
                });
                cx.run_until_parked();
                let Some(at) = at.filter(|f| !stops.contains(f)) else { break };
                stops.push(at);
            }
            assert!(stops.len() >= least, "{what}: {} buttons", stops.len());
            sent(&rx); // (what the program was told of the focus)
            for (i, f) in stops.iter().enumerate() {
                for key in ["enter", "space", "shift-enter", "alt-space"] {
                    cx.update(|window, cx| f.focus(window, cx));
                    cx.simulate_keystrokes(key);
                    assert_eq!(sent(&rx), "", "{what}, button {i}: {key}");
                }
            }
            if what == "the card over it" {
                let still = tab.read_with(cx, |t, _| matches!(t.phase, Phase::Failed(_)));
                assert!(still, "Enter on a button is not the card's own Enter too");
            }
        }
        // and on the terminal itself they are the program's
        tab.update_in(cx, |t, window, cx| {
            t.phase = Phase::Open;
            own.focus(window, cx);
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("enter space");
        assert_eq!(sent(&rx), "\r ");
    }

    struct Shown(Entity<TermTab>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    /// A question that comes up by itself while the keyboard is in a terminal, in a tab or in the floating sheet.
    #[gpui::test]
    fn enter_answers_the_question_in_front_and_not_the_program(cx: &mut TestAppContext) {
        use crate::view::BoardView;
        let (tab, rx) = attached_chat(cx);
        let app = tab.read_with(cx, |t, _| t.app.clone());
        let (v, cx) = cx.add_window_view(|window, cx| BoardView::new(None, window, cx));
        let ask = |cx: &mut gpui::VisualTestContext| {
            app.update(cx, |a, cx| {
                a.busy_ask = Some(crate::state::BusyAsk {
                    what: "Stop",
                    message: "It works.".into(),
                    busy: vec![],
                    retry: crate::state::BusyRetry::Relaunch { key: "none".into(), body: Default::default() },
                });
                cx.notify();
            });
            cx.run_until_parked();
        };
        let asked = |cx: &gpui::VisualTestContext| app.read_with(cx, |a, _| a.busy_ask.is_some());
        for float in [false, true] {
            v.update(cx, |v, cx| {
                (v.tabs, v.tab, v.float) = (vec![], 0, None);
                if float {
                    v.place(tab.clone(), crate::place::Place::Float, cx);
                } else {
                    v.tabs.push(tab.clone());
                    v.tab = 1;
                    v.focus_tab = true;
                }
                cx.notify();
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            assert_eq!(sent(&rx), "\r", "the keyboard is in the terminal (sheet: {float})");

            ask(cx);
            cx.simulate_keystrokes("enter space");
            assert_eq!((sent(&rx).as_str(), asked(cx)), ("", true), "this Enter was still for the program");
            v.update(cx, |v, _| v.asked_over = v.asked_over.map(|at| at - Duration::from_secs(1)));
            cx.simulate_keystrokes("enter");
            assert_eq!((sent(&rx).as_str(), asked(cx)), ("", false));

            cx.simulate_keystrokes("enter");
            assert_eq!(sent(&rx), "\r", "and the terminal has the keyboard again");

            ask(cx);
            let dialog = cx.update(|window, cx| window.focused(cx));
            cx.simulate_keystrokes("tab");
            let first = cx.update(|window, cx| window.focused(cx));
            assert_ne!(first, dialog);
            cx.simulate_keystrokes("tab tab tab");
            assert_eq!(cx.update(|window, cx| window.focused(cx)), first);
            cx.simulate_keystrokes("escape");
            assert!(!asked(cx));
            cx.simulate_keystrokes("enter");
            assert_eq!(sent(&rx), "\r", "also when Tab moved it on (sheet: {float})");

            // what had the keyboard in the model panel has it again, a button and a field
            let switch = tab.read_with(cx, |t, _| t.switch.clone());
            for field in [false, true] {
                switch.update_in(cx, |s, window, cx| {
                    s.show(window, cx);
                    if field {
                        s.start_sub(window, cx);
                    }
                });
                cx.run_until_parked();
                if !field {
                    cx.update(|window, cx| window.focus_next(cx));
                    cx.run_until_parked();
                }
                sent(&rx); // (what the program was told of the focus)
                let had = cx.update(|window, cx| window.focused(cx));
                ask(cx);
                assert_ne!(cx.update(|window, cx| window.focused(cx)), had);
                cx.simulate_keystrokes("escape");
                assert!(!asked(cx));
                assert_eq!(cx.update(|window, cx| window.focused(cx)), had, "field: {field}, sheet: {float}");
                cx.simulate_keystrokes("x");
                assert_eq!(sent(&rx), "", "field: {field}, sheet: {float}");
                switch.update_in(cx, |s, window, cx| s.toggle(window, cx));
                cx.run_until_parked();
            }
            tab.update_in(cx, |t, window, cx| t.focus.focus(window, cx));
            cx.run_until_parked();
            sent(&rx);

            v.update(cx, |v, cx| {
                let (title, ok) = ("Start fresh?".into(), "Start fresh".into());
                let c = sb_core::actions::Confirm { title, body: "".into(), ok, cancel: "Cancel".into() };
                v.confirm = Some(("studio:a1".into(), c));
                cx.notify();
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("space escape");
            assert_eq!(sent(&rx), "", "Escape is the question's");
            assert!(v.read_with(cx, |v, _| v.confirm.is_none()));
            cx.simulate_keystrokes("enter");
            assert_eq!(sent(&rx), "\r");
        }
    }

    #[gpui::test]
    fn an_incoming_question_leaves_the_draft_at_the_keyboard(cx: &mut TestAppContext) {
        use crate::view::BoardView;
        let (tab, _rx) = attached_chat(cx);
        let app = tab.read_with(cx, |t, _| t.app.clone());
        let (v, cx) = cx.add_window_view(|window, cx| BoardView::new(None, window, cx));
        v.update(cx, |v, cx| {
            v.tabs.push(tab.clone());
            v.tab = v.tabs.len();
            v.focus_tab = true;
            cx.notify();
        });
        cx.run_until_parked();
        tab.update_in(cx, |t, window, cx| {
            let key = t.key.clone().unwrap();
            t.sync_conversation(cx);
            t.choose_view(&key, true, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("a");
        app.update(cx, |a, cx| {
            a.busy_ask = Some(crate::state::BusyAsk {
                what: "Stop",
                message: "Working".into(),
                busy: vec![],
                retry: crate::state::BusyRetry::Relaunch { key: "none".into(), body: Default::default() },
            });
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("b");
        assert!(app.read_with(cx, |a, _| a.busy_ask.is_some()));
        let composer = cx.update(|window, cx| window.focused(cx));
        cx.simulate_keystrokes("tab");
        assert_ne!(cx.update(|window, cx| window.focused(cx)), composer);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!app.read_with(cx, |a, _| a.busy_ask.is_some()));
        assert_eq!(cx.update(|window, cx| window.focused(cx)), composer);
        cx.simulate_keystrokes("c");
        let voice = v.read_with(cx, |v, _| v.voice.clone());
        for open in [true, false] {
            v.update(cx, |_, cx| {
                voice.update(cx, |v, _| v.open = open);
                cx.notify();
            });
            cx.run_until_parked();
        }
        tab.update_in(cx, |t, window, cx| {
            assert!(t.typing_message(window, cx));
            assert_eq!(t.visible_page().unwrap().read(cx).typed(), "abc");
        });
    }

    /// The list of what the agent needs is open with the keyboard on Yes, and a question comes up in front of it.
    #[gpui::test]
    fn a_second_enter_after_a_question_never_answers_the_agent(cx: &mut TestAppContext) {
        use crate::view::BoardView;
        const KEY: &str = "studio:a1";
        let (tab, _rx) = attached_chat(cx);
        let app = tab.read_with(cx, |t, _| t.app.clone());
        let raw = serde_json::json!({"features": ["private_todo"], "machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
            {"sid": "a1", "title": "Shop", "status": "idle", "todo": {"open": 1, "rev": 1}}]}]});
        app.update(cx, |a, _| a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.));
        let (v, cx) = cx.add_window_view(|window, cx| BoardView::new(None, window, cx));
        let lists = [v.read_with(cx, |v, _| v.foryou.clone()), tab.read_with(cx, |t, cx| t.for_you(cx))];
        for place in ["board", "tab", "sheet"] {
            let list = &lists[usize::from(place != "board")];
            v.update(cx, |v, cx| {
                (v.tabs, v.tab, v.float) = (vec![], 0, None);
                match place {
                    "tab" => (v.tabs, v.tab, v.focus_tab) = (vec![tab.clone()], 1, true),
                    "sheet" => v.place(tab.clone(), crate::place::Place::Float, cx),
                    _ => {}
                }
                cx.notify();
            });
            cx.run_until_parked();
            let press = |cx: &mut gpui::VisualTestContext| {
                let keystroke = gpui::Keystroke::parse("enter").unwrap();
                let down = KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false };
                cx.simulate_event(down);
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
                cx.run_until_parked();
            };
            let went = |cx: &gpui::VisualTestContext| list.read_with(cx, |l, cx| l.went(KEY, cx));
            list.update_in(cx, |l, window, cx| {
                let ask = serde_json::json!([{"id": "yes", "text": "May it go up?", "answer": "yesno", "at": 1}]);
                l.fill(KEY, ask, cx);
                l.show(window, cx);
            });
            cx.run_until_parked();
            list.update(cx, |l, _| l.wake()); // (it has been open for a while)
            let had = cx.update(|window, cx| window.focused(cx));

            app.update(cx, |a, cx| {
                a.busy_ask = Some(crate::state::BusyAsk {
                    what: "Stop",
                    message: "It works.".into(),
                    busy: vec![],
                    retry: crate::state::BusyRetry::Relaunch { key: "none".into(), body: Default::default() },
                });
                cx.notify();
            });
            cx.run_until_parked();
            v.update(cx, |v, _| v.asked_over = v.asked_over.map(|at| at - Duration::from_secs(1)));
            let n = went(cx);
            press(cx);
            assert!(app.read_with(cx, |a, _| a.busy_ask.is_none()), "this Enter was for the question ({place})");
            assert_eq!(went(cx), n, "and only for it ({place})");
            assert_eq!(cx.update(|window, cx| window.focused(cx)), had, "Done has the keyboard again");
            press(cx);
            assert_eq!(went(cx), n, "no reminder was ticked ({place})");
            list.update(cx, |l, _| l.wake());
            press(cx);
            assert_eq!(went(cx), n + 1, "a moment later it is meant ({place})");
            list.update_in(cx, |l, window, cx| l.toggle(window, cx));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_sub_chat_that_goes_away_leaves_the_keyboard_in_the_sheet(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        let (v, cx) = cx.add_window_view(|window, cx| crate::view::BoardView::new(None, window, cx));
        let say = |subs: &[&str], v: &mut crate::view::BoardView, cx: &mut Context<crate::view::BoardView>| {
            let sub =
                |s: &&str| serde_json::json!({"sid": s, "title": s, "parent": {"machine": "studio", "sid": "a1"}});
            let mut all = vec![serde_json::json!({"sid": "a1", "title": "Fix the search"})];
            all.extend(subs.iter().map(sub));
            let raw = serde_json::json!({"machines": [{"name": "studio", "online": true, "sessions": all}]});
            v.app.update(cx, |s, cx| {
                s.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
                s.live = true;
                cx.notify();
            });
        };
        v.update(cx, |v, cx| {
            say(&["s1", "s2"], v, cx);
            v.open_subs("studio:a1", false, sb_core::board::SubFilter::All, cx);
            v.select(Some("studio:s1".into()), cx);
            v.place(tab.clone(), crate::place::Place::Float, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("x");
        assert!(sent(&rx).ends_with('x'), "the keyboard is in the terminal");
        v.update(cx, |v, cx| say(&["s2"], v, cx));
        cx.run_until_parked();
        assert!(v.read_with(cx, |v, _| v.sub_list_shows() && v.sel.as_deref() == Some("studio:a1")));
        cx.simulate_keystrokes("y");
        assert_eq!(sent(&rx), "y", "still there");
    }

    #[gpui::test]
    fn a_name_typed_after_rename_never_reaches_the_program(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        let (v, cx) = cx.add_window_view(|window, cx| crate::view::BoardView::new(None, window, cx));
        let mut got = vec![];
        for float in [false, true] {
            v.update(cx, |v, cx| {
                (v.tabs, v.tab, v.float, v.chat_edit) = (vec![], 0, None, None);
                if float {
                    v.place(tab.clone(), crate::place::Place::Float, cx);
                } else {
                    (v.tabs, v.tab, v.focus_tab) = (vec![tab.clone()], 1, true);
                }
                cx.notify();
            });
            cx.run_until_parked();
            sent(&rx);
            cx.simulate_keystrokes("space");
            assert_eq!(sent(&rx), " ", "the keyboard is in the terminal (sheet: {float})");
            v.update(cx, |v, cx| {
                v.pending_rename = Some("studio:a1".into());
                cx.notify();
            });
            cx.run_until_parked();
            assert!(v.read_with(cx, |v, _| v.chat_edit.is_some()));
            sent(&rx); // (what the program was told of the focus)
            cx.simulate_keystrokes("space x");
            got.push(sent(&rx));
        }
        assert_eq!(got, ["", ""], "in a tab, in the sheet");
    }

    #[gpui::test]
    fn a_key_on_a_button_of_the_bar_never_reaches_the_program(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        let cx = cx.add_empty_window();
        let press = |on: FocusHandle, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                on.focus(window, cx);
                let keystroke = gpui::Keystroke::parse("enter").unwrap();
                let ev = KeyDownEvent { keystroke, is_held: false, prefer_character_input: false };
                tab.update(cx, |t, cx| t.on_key(&ev, window, cx));
            });
            sent(&rx)
        };
        let (own, button) = tab.update(cx, |t, cx| (t.focus.clone(), cx.focus_handle()));
        assert_eq!(press(button, cx), "");
        assert_eq!(press(own, cx), "\r");
    }

    struct Host(Entity<TermTab>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn the_list_opens_and_closes_in_a_chat_that_is_not_running(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        cx.update(crate::view::bind_keys);
        tab.update(cx, |t, cx| {
            t.key = Some("studio:a1".into());
            t.phase = Phase::Failed("No answer.".into());
            let raw = serde_json::json!({"features": ["private_todo"], "machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "a1", "title": "Shop", "status": "idle", "todo": {"open": 1, "rev": 1}}]}]});
            t.app.update(cx, |a, _| {
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
            });
        });
        let shown = tab.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Host(shown));
        let (own, list) = tab.read_with(cx, |t, _| (t.focus.clone(), t.foryou.clone()));
        cx.update(|window, cx| own.focus(window, cx));
        cx.run_until_parked();
        list.update_in(cx, |l, window, cx| l.toggle(window, cx));
        cx.run_until_parked();
        assert!(list.read_with(cx, |l, _| l.is_open()));
        cx.simulate_keystrokes("escape");
        assert!(!list.read_with(cx, |l, _| l.is_open()), "Escape gets to it");
        assert!(cx.update(|window, _| own.is_focused(window)), "and typing is the terminal's again");
    }

    #[gpui::test]
    fn a_card_cannot_replace_held_keys_or_finish_on_another_link(cx: &mut TestAppContext) {
        let (tab, rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            t.hold(b"mine", cx);
            t.reply_when_open("yes".into(), |ok, _| assert!(!ok), cx);
            assert!(t.waits_behind());
            t.ahead.clear();
            t.reply_when_open("yes".into(), |ok, _| assert!(!ok), cx);
        });
        cx.run_until_parked();
        tab.update(cx, |t, _| t.epoch += 1);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert!(!sent(&rx).contains('\r'));
    }

    #[gpui::test]
    fn a_replaced_home_cannot_take_a_ticket_or_file(cx: &mut TestAppContext) {
        let (tab, _rx) = attached_chat(cx);
        tab.update(cx, |t, cx| {
            let epoch = t.epoch;
            t.app.update(cx, |a, _| {
                a.paired_home(Some("first"));
                a.paired_home(Some("second"));
            });
            t.dial_again(cx);
            assert_eq!(t.epoch, epoch);
            let (machine, key) = (t.machine.clone(), t.key.clone());
            assert!(!t.deliver_upload(&machine, key.as_deref(), "file", cx));
        });
    }

    #[gpui::test]
    fn a_refused_command_never_sends_return_by_itself(cx: &mut TestAppContext) {
        let (tab, _) = attached(cx);
        let (tx, rx) = smol::channel::bounded(1);
        tx.try_send(ToHub::Focus).unwrap();
        tab.update(cx, |t, cx| {
            t.conn = Some(tx);
            t.type_cmds(vec!["/model".into()], cx);
        });
        cx.run_until_parked();
        assert_eq!(rx.try_recv().unwrap(), ToHub::Focus);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert!(rx.try_recv().is_err());
        assert_eq!(tab.read_with(cx, |t, _| notes(t)), 1);
    }

    #[gpui::test]
    fn a_previous_reconnect_timer_cannot_skip_the_next_wait(cx: &mut TestAppContext) {
        let (tab, _) = attached(cx);
        tab.update(cx, |t, cx| assert!(t.retry_later(cx)));
        cx.run_until_parked();
        let epoch = tab.update(cx, |t, cx| {
            t.stop_reconnect();
            assert!(t.retry_later(cx));
            t.epoch
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        assert_eq!(tab.read_with(cx, |t, _| t.epoch), epoch);
    }

    #[gpui::test]
    fn an_already_awake_chat_keeps_what_was_typed_during_resume(cx: &mut TestAppContext) {
        let (tab, _) = attached(cx);
        tab.update(cx, |t, cx| {
            t.sid = Some("a1".into());
            t.phase = Phase::Job(String::new());
            t.reviving = true;
            t.hold(b"first", cx);
            t.start_result(Ok(None), cx);
            assert!(t.coming_back());
            assert_eq!(t.ahead.open(Instant::now()).unwrap(), b"first");
        });
    }

    #[gpui::test]
    fn a_closed_writer_reports_unsent_keys(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        rx.close();
        tab.update(cx, |t, cx| {
            t.typed(vec![b'x'], cx);
            assert_eq!(notes(t), 1);
        });
    }

    #[gpui::test]
    fn full_paste_queue_reports_refusal_and_keeps_keys(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            for _ in 0..PASTE_SLOTS {
                assert!(t.send_paste(vec![b'a']));
            }
            t.pasted("extra", false, cx);
            assert!(notes(t) > 0);
            t.send(vec![b'x']);
            t.hear(vec![FromHub::Pasted], cx);
            assert!(t.send_paste(vec![b'b']));
        });
        assert_eq!(sent(&rx), format!("{}xb", "a".repeat(PASTE_SLOTS)));
    }

    #[gpui::test]
    fn paste_uses_a_single_clipboard_snapshot(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            let snapshot = ClipboardItem::new_string("first".into());
            t.paste_from(
                |cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string("changed".into()));
                    Some(snapshot)
                },
                cx,
            );
        });
        assert_eq!(sent(&rx), "first");
    }

    #[cfg(not(feature = "shots"))]
    #[gpui::test]
    fn an_empty_clipboard_does_not_report_a_failed_paste(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.phase = Phase::Failed("Offline".into());
            paste(t, "", cx);
            assert_eq!(notes(t), 0);
            paste(t, "text", cx);
            assert_eq!(notes(t), 1);
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn a_paste_waits_for_a_dropped_link_in_order(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.phase = Phase::Dial;
            t.reconnect = Some(Reconnect::default());
            assert!(t.link_away());
            t.hold(b"look at ", cx);
            paste(t, "the error", cx);
            t.hold(b" please", cx);
            t.opened(cx);
            assert_eq!(notes(t), 0);
        });
        assert_eq!(sent(&rx), "look at the error please");
    }

    #[gpui::test]
    fn a_paste_cut_off_by_a_lost_link_is_said_once_it_is_back(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        let lost = || FromHub::Closed(Closed::Lost("The connection to the terminal hub dropped.".into()));
        let back = |t: &mut TermTab, cx: &mut Context<TermTab>| {
            let (tx, _rx) = smol::channel::unbounded();
            t.conn = Some(tx);
            t.opened(cx);
        };
        tab.update(cx, |t, cx| {
            prompt(t, cx);
            // all of the first one arrived
            paste(t, "first", cx);
            t.on_hub(t.epoch, vec![FromHub::Pasted, lost()], cx);
            assert!(t.reconnect.is_some());
            back(t, cx);
            assert_eq!(notes(t), 0);
        });
        assert_eq!(sent(&rx), "\x1b[200~first\x1b[201~");
        let (tx, _rx) = smol::channel::unbounded();
        tab.update(cx, |t, cx| {
            t.conn = Some(tx);
            // one arrived, the second did not
            paste(t, "second", cx);
            paste(t, "third", cx);
            t.on_hub(t.epoch, vec![FromHub::Pasted, lost()], cx);
            assert_eq!(notes(t), 0, "it is said in the terminal that is back");
            back(t, cx);
            assert_eq!(notes(t), 1);
            // and only once
            t.on_hub(t.epoch, vec![lost()], cx);
            t.uploads.clear();
            back(t, cx);
            assert_eq!(notes(t), 0);
        });
    }

    #[gpui::test]
    fn a_stopped_local_shell_reports_unsent_text_and_file_paths(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.local = Some(Profile { id: "test".into(), name: "Shell".into(), program: "test".into(), args: vec![] });
            t.phase = Phase::Failed("Stopped".into());
            t.paste_from(|_| Some(ClipboardItem::new_string("echo hello".into())), cx);
            assert_eq!(notes(t), 1);
            t.uploads.clear();
            t.send_files(vec!["notes.txt".into()], cx);
            assert_eq!(notes(t), 1);
        });
        assert!(sent(&rx).is_empty());
    }

    #[gpui::test]
    fn a_failed_local_write_is_visible(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.on_hub(t.epoch, vec![FromHub::InputFailed], cx);
            assert_eq!(notes(t), 1);
        });
    }

    #[gpui::test]
    fn a_paste_that_ctrl_c_stopped_is_said_at_once(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.on_hub(t.epoch, vec![FromHub::CutOff], cx);
            assert_eq!(notes(t), 1);
        });
    }

    #[gpui::test]
    fn covering_a_window_pauses_the_grid_without_parking(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        tab.update(cx, |t, cx| {
            let before = t.hidden_since;
            t.focused = true;
            t.window_visibility(false, cx);
            assert!(!t.focused);
            t.events.send_event(TermEv::Bell);
            t.drain(cx);
            assert!(t.bell);
            assert!(t.grid_view.read(cx).hidden);
            assert_eq!(t.hidden_since, before);
            t.window_visibility(true, cx);
            assert_eq!(t.hidden_since, before);
        });
    }

    #[gpui::test]
    fn a_chat_covering_the_terminal_does_not_repaint_the_grid(cx: &mut TestAppContext) {
        let (tab, _rx) = attached_chat(cx);
        let grid = tab.update(cx, |t, cx| {
            let key = t.key.clone().unwrap();
            t.app.update(cx, |app, _| {
                app.settings.chat_views.insert(key);
            });
            t.view_choice = None;
            t.sync_conversation(cx);
            assert!(t.visible_page().is_some());
            t.grid_view.clone()
        });
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = count.clone();
        let _sub = tab.update(cx, |_, cx| cx.observe(&grid, move |_, _, _| seen.set(seen.get() + 1)));
        for _ in 0..8 {
            tab.update(cx, |_, cx| cx.notify());
        }
        assert_eq!(count.get(), 0);
        grid.update(cx, |g, _| assert!(g.hidden));
    }

    #[gpui::test]
    fn switching_tabs_does_not_invalidate_the_hidden_grid(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        let grid = tab.update(cx, |t, cx| {
            t.hide(cx);
            t.grid_view.clone()
        });
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = count.clone();
        let _sub = tab.update(cx, |_, cx| cx.observe(&grid, move |_, _, _| seen.set(seen.get() + 1)));
        for _ in 0..8 {
            tab.update(cx, |_, cx| cx.notify());
        }
        assert_eq!(count.get(), 0);
        grid.update(cx, |g, _| g.hidden = false);
        tab.update(cx, |_, cx| cx.notify());
        assert!(count.get() > 0);
    }

    #[gpui::test]
    fn closing_two_hundred_tabs_releases_their_terminals(cx: &mut TestAppContext) {
        for _ in 0..200 {
            let (tab, rx) = attached(cx);
            let weak = tab.downgrade();
            let grid = tab.update(cx, |t, cx| {
                t.blink_on = false;
                t.hide(cx);
                assert!(t.blink_on && t.blink_task.is_none() && t.blink_visibility.is_none());
                t.closed(cx);
                t.grid_view.downgrade()
            });
            drop(tab);
            cx.update(|_| {}); // what the tab held is let go at the end of an update
            cx.run_until_parked();
            assert!(weak.upgrade().is_none());
            assert!(grid.upgrade().is_none());
            assert_eq!(std::iter::from_fn(|| rx.try_recv().ok()).last(), Some(ToHub::Close));
        }
    }

    #[gpui::test]
    fn full_channel_retries_latest_size_then_focus(cx: &mut TestAppContext) {
        let (tab, _) = attached(cx);
        tab.update(cx, |t, _| {
            let (tx, rx) = smol::channel::bounded(1);
            tx.try_send(ToHub::Redraw).unwrap();
            t.conn = Some(tx);
            t.hub_sizes = true;
            t.focused = true;
            t.owner = false;
            t.want = Some((133, 45));
            t.apply_size(true);
            t.take_size();
            assert!(!t.owner);
            t.want = Some((144, 46));
            rx.try_recv().unwrap();
            assert!(t.retry_size());
            assert_eq!(rx.try_recv().unwrap(), ToHub::Resize { cols: 144, rows: 46 });
            assert!(!t.retry_size());
            assert_eq!(rx.try_recv().unwrap(), ToHub::Focus);
            assert!(t.owner);
        });
    }

    #[gpui::test]
    fn resizing_a_tab_keeps_one_connection(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, _| {
            for (cols, rows) in [(91, 27), (180, 48), (91, 27)] {
                t.want = Some((cols, rows));
                t.apply_size(true);
                t.apply_size(true);
                assert_eq!(t.size, (cols, rows));
                assert_eq!(rx.try_recv().ok(), Some(ToHub::Resize { cols, rows }));
                assert!(rx.try_recv().is_err());
            }
            t.resize_grid(144, 36);
            assert_eq!(t.size, (144, 36));
            assert!(rx.try_recv().is_err(), "a size from the server is never echoed");
            t.send(b"x".to_vec());
        });
        assert_eq!(sent(&rx), "x");
    }

    #[gpui::test]
    fn a_reconnect_cuts_the_old_link_and_a_closed_tab_does_not(cx: &mut TestAppContext) {
        let last = |rx: &Receiver<ToHub>| std::iter::from_fn(|| rx.try_recv().ok()).last();
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            paste(t, "a long one", cx);
            t.reconnect_quiet(cx);
            assert!(t.paste_cut, "it is said once the terminal is back");
        });
        assert_eq!(last(&rx), Some(ToHub::Cut));
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            paste(t, "a long one", cx);
            t.closed(cx);
        });
        assert_eq!(last(&rx), Some(ToHub::Close));
    }

    #[gpui::test]
    fn a_paste_waits_for_a_waking_tab(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.phase = Phase::Ticket;
            t.waking = true;
            t.reconnect = Some(Reconnect::default());
            paste(t, "two\nlines", cx);
            t.opened(cx);
        });
        assert_eq!(sent(&rx), "\x1b[200~two\rlines\x1b[201~");
    }

    #[gpui::test]
    fn nothing_gets_ahead_of_keys_that_wait_after_a_resume(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.phase = Phase::Hub;
            t.reviving = true;
            t.hold(b"first ", cx);
            t.opened(cx);
            assert!(t.settling());
            paste(t, "second ", cx);
            prompt(t, cx);
        });
        let w = cx.add_window(|_, _| gpui::Empty);
        w.update(cx, |_, window, cx| {
            tab.update(cx, |t, cx| t.replace_text_in_range(None, "third", window, cx));
        })
        .unwrap();
        assert_eq!(sent(&rx), "", "Claude Code has not drawn its prompt yet");
        cx.executor().advance_clock(REVIVE_SETTLE * 2);
        cx.run_until_parked();
        assert_eq!(sent(&rx), "first second third");
    }

    #[gpui::test]
    fn a_files_path_alone_waits_until_a_resumed_chat_is_ready(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        let wait = |by: Duration, cx: &mut TestAppContext| {
            for _ in 0..by.as_millis() / REVIVE_LOOK.as_millis() {
                cx.executor().advance_clock(REVIVE_LOOK);
                cx.run_until_parked();
            }
            tab.read_with(cx, |t, _| t.path_step())
        };
        let back = |cx: &mut TestAppContext| {
            tab.update(cx, |t, cx| {
                // the last connection's screen, which says nothing about this one
                prompt(t, cx);
                (t.phase, t.reviving, t.fresh) = (Phase::Hub, true, true);
                t.opened(cx);
                assert!(!t.ready());
                assert_eq!(t.path_step(), upload::ReplyStep::Wait);
            })
        };
        back(cx);
        assert_eq!(wait(REVIVE_SETTLE * 3, cx), upload::ReplyStep::Wait, "attached, and nothing drawn yet");
        tab.update(cx, prompt);
        assert_eq!(wait(REVIVE_LOOK, cx), upload::ReplyStep::Wait);
        assert_eq!(wait(REVIVE_SETTLE, cx), upload::ReplyStep::Type);

        // the link drops before the chat is ready: the wait starts over
        back(cx);
        tab.update(cx, |t, cx| {
            t.epoch += 1;
            (t.phase, t.fresh) = (Phase::Hub, true);
            t.opened(cx);
        });
        assert_eq!(wait(REVIVE_SETTLE * 3, cx), upload::ReplyStep::Wait);

        // Some programs never request bracketed paste. Use the same fallback as held typing.
        assert_eq!(wait(REVIVE_LIMIT, cx), upload::ReplyStep::Type);
        tab.update(cx, |t, cx| {
            assert!(t.paste_upload("image.png", cx));
        });
        assert_eq!(sent(&rx).matches("image.png ").count(), 1);
        tab.update(cx, prompt);
        assert_eq!(sent(&rx), "", "a late prompt cannot repeat the paste");
    }

    #[gpui::test]
    fn two_pastes_too_long_together_say_so(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.phase = Phase::Dial;
            t.reconnect = Some(Reconnect::default());
            let part = "x".repeat(typeahead::PASTE_MAX / 2 - 1000);
            for n in [0, 0, 1] {
                paste(t, &part, cx);
                assert_eq!(notes(t), n);
            }
            let Some(upload::UpState::Note(_, why)) = t.uploads.last().map(|u| &u.state) else { panic!() };
            assert!(why.starts_with("It's too long"), "{why}");
        });
    }

    #[gpui::test]
    fn a_paste_that_cannot_wait_is_reported(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.phase = Phase::Dial;
            t.reconnect = Some(Reconnect::default());
            t.hold(b"kept", cx);
            paste(t, &"x".repeat(typeahead::PASTE_MAX + 1), cx);
            assert_eq!(notes(t), 1);
            t.opened(cx);
            // not connected, and nothing is bringing it back
            t.uploads.clear();
            t.phase = Phase::Failed("The hub is away.".into());
            paste(t, "x", cx);
            assert_eq!(notes(t), 1);
        });
        assert_eq!(sent(&rx), "kept");
    }

    #[gpui::test]
    fn a_tab_closed_with_the_color_picker_open_puts_the_colors_back(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        for close in [TermTab::closed, TermTab::hide] {
            tab.update(cx, |t, cx| {
                t.colors_open = true;
                colors::set_preview(Some("light".into()), cx);
                close(t, cx);
                assert_eq!(cx.global::<colors::Preview>().0, None);
            });
        }
    }

    #[gpui::test]
    fn a_files_path_waits_behind_what_waits_already(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        tab.update(cx, |t, _| {
            assert_eq!(t.path_step(), upload::ReplyStep::Type);
            t.settling = Some(t.epoch);
            assert_eq!(t.path_step(), upload::ReplyStep::Wait);
            t.settling = None;
            t.phase = Phase::Dial;
            t.reconnect = Some(Reconnect::default());
            assert_eq!(t.path_step(), upload::ReplyStep::Wait);
            t.reconnect = None;
            t.phase = Phase::Failed("The hub is away.".into());
            assert_eq!(t.path_step(), upload::ReplyStep::GiveUp);
        });
    }

    #[gpui::test]
    fn only_a_paste_during_the_matching_start_follows_its_new_id(cx: &mut TestAppContext) {
        let (tab, rx) = attached(cx);
        tab.update(cx, |t, cx| {
            t.key = Some("studio:old".into());
            let before = t.upload_destination();
            t.phase = Phase::Job("resume".into());
            let during = t.upload_destination();
            let tx = t.conn.clone();
            let done = AppEvent::JobDone {
                id: "resume".into(),
                machine: Some("studio".into()),
                sid: Some("new".into()),
                bg: None,
            };
            t.on_app(&done, cx);
            t.phase = Phase::Open;
            t.conn = tx;
            t.settling = None;
            assert!(!t.deliver_upload(&before.0, t.upload_key(&before).as_deref(), "old.png", cx));
            assert!(t.deliver_upload(&during.0, t.upload_key(&during).as_deref(), "new.png", cx));
            t.key = Some("studio:other".into());
            assert!(!t.deliver_upload(&during.0, t.upload_key(&during).as_deref(), "wrong.png", cx));
        });
        assert_eq!(sent(&rx), "new.png ");
    }

    #[gpui::test]
    fn an_image_pasted_while_a_chat_is_starting_waits_for_the_terminal(cx: &mut TestAppContext) {
        let (tab, _rx) = attached(cx);
        tab.update(cx, |t, _| {
            t.reviving = false;
            t.reconnect = None;
            for p in [Phase::Job("j1".into()), Phase::Ticket, Phase::Dial, Phase::Hub] {
                t.phase = p;
                assert!(t.upload_waits_for_terminal());
                assert_eq!(t.path_step(), upload::ReplyStep::Wait);
            }
            t.phase = Phase::Open;
            assert_eq!(t.path_step(), upload::ReplyStep::Type);
        });
    }
}
