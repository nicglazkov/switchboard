//! The bar that finds text inside a chat (#734), shared by a chat's terminal, a plain terminal and a chat's page. Who
//! shows it gives it the text it can mark (`text`), and for a chat which one it is (`source`): the bar reads the rest
//! from the chat's transcript, a piece at a time while it is open. The matching itself is sb_core::find.
//!
//! All looking runs on a background thread, over text that is shared and never copied for a key, and stops as soon as
//! the query changes.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement, IntoElement, KeyBinding, NoAction, ParentElement, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription, Task, UniformListScrollHandle, Window,
    WindowId, actions, div, prelude::*, px,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::find::{self, Found, Hay, Hit, Hits, Past, Query, Slab};

use crate::state::AppState;
use crate::theme::Theme;
use crate::ui::{self, MAC};

actions!(find, [FindInChat, NextMatch, PreviousMatch, CloseFind, NextStop, PreviousStop]);

/// Between looks for newer messages while the chat writes.
const POLL: Duration = Duration::from_secs(3);
/// The transcript is read back this far (letters). The bar says so when there was more.
const DEEPEST: usize = 4_000_000;
/// And in at most this many pieces.
const PIECES: u32 = 400;
/// A computer isn't asked for each letter of a word that is being typed.
const TYPING: Duration = Duration::from_millis(150);
/// The longest text a computer is asked to look for. For a longer one the messages are read.
const SENT: usize = 400;
/// The bar's size: its own row, the line under it, and one older match.
pub const WIDTH: f32 = 380.;
const BAR: f32 = 42.;
const LINE: f32 = 30.;
const ROW: f32 = 46.;
const ROWS: usize = 5;

pub fn bind_keys(cx: &mut App) {
    // Ctrl+F belongs to the program in a terminal on Windows and Linux.
    let open = if MAC { "cmd-f" } else { "ctrl-shift-f" };
    let mut keys: Vec<KeyBinding> =
        // (a text field has a use of its own for Cmd+F, and would keep it)
        ["Board", "TermWindow", "Board > Input", "TermWindow > Input", "Find > Input"]
            .iter()
            .map(|c| KeyBinding::new(open, FindInChat, Some(c)))
            .collect();
    for c in ["Find", "Find > Input"] {
        let c = Some(c);
        keys.push(KeyBinding::new("escape", CloseFind, c));
        keys.push(KeyBinding::new("tab", NextStop, c));
        keys.push(KeyBinding::new("shift-tab", PreviousStop, c));
    }
    let typing = Some("Find > Input");
    keys.push(KeyBinding::new("enter", NextMatch, typing));
    keys.push(KeyBinding::new("shift-enter", PreviousMatch, typing));
    // The rest stays in the bar: Enter presses one of its buttons and does nothing else, and in the floating sheet
    // the arrows and Alt+Enter would act on the board behind it.
    for key in ["enter", "shift-enter", "alt-enter", "up", "down", "left", "right"] {
        keys.push(KeyBinding::new(key, NoAction, Some("Find")));
    }
    for key in ["alt-enter", "up", "down"] {
        keys.push(KeyBinding::new(key, NoAction, typing));
    }
    cx.bind_keys(keys);
}

pub enum FindEvent {
    /// Bring the current match into view. `asked`: the person went to it, it isn't only the first of a new query.
    Go { asked: bool },
    /// The bar closed. `esc`: by that key, which may still be down.
    Closed { esc: bool },
}

impl EventEmitter<FindEvent> for FindBar {}

/// Whose transcript to look through.
#[derive(Clone, PartialEq, Debug)]
pub struct Source {
    pub machine: String,
    pub sid: String,
    /// What the agent is called.
    pub agent: &'static str,
    /// A page shows everything from here on (None: all of it). A terminal shows only its screen.
    pub page: Option<Option<u64>>,
    /// The computer looks through the whole chat itself and sends what holds the text. An older one sends the
    /// messages, and the bar looks through the newest of them.
    pub whole: bool,
}

/// Whether a computer takes this to look for: something, and not too long.
fn can_ask(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= SENT
}

/// One background search. Dropped, it stops.
struct Job {
    stop: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A piece of the transcript, and its matches with the query they are for.
struct Piece {
    slab: Arc<Slab>,
    hits: Option<(u64, Arc<Hits>)>,
}

/// A piece of the transcript as it came.
struct Answer {
    start: u64,
    end: u64,
    more: bool,
    reset: bool,
    /// More was written after it.
    again: bool,
    left_out: bool,
    slab: Slab,
}

/// How far the transcript is read.
#[derive(Default)]
struct Reading {
    start: Option<u64>,
    end: Option<u64>,
    /// Nothing older is left, or enough was read.
    done: bool,
    deep: bool,
    /// Some of a very long text wasn't looked through.
    left_out: bool,
    letters: usize,
    pieces: u32,
    task: Option<Task<()>>,
    error: Option<String>,
    polled: Option<Instant>,
    /// Looks for newer messages still to do: a chat writes them down a moment after it shows them.
    owed: u8,
}

pub struct FindBar {
    app: Entity<AppState>,
    chat_home: String,
    open: bool,
    /// Its tab isn't on screen: nothing is read.
    pub hidden: bool,
    input: Option<(WindowId, Entity<InputState>, Subscription)>,
    text: String,
    /// Which query this is. The answer to an older one is dropped.
    turn: u64,
    /// The first matches of this query are still to come.
    fresh: bool,
    job: Option<Job>,
    hay: Option<Arc<Hay>>,
    source: Option<Source>,
    pieces: Vec<Piece>,
    reading: Reading,
    pub found: Found,
    /// The page shows some long text without its middle.
    pub cut: bool,
    /// The person opened or folded the older ones. Otherwise they show while the current match is one of them.
    unfolded: Option<bool>,
    scroll: UniformListScrollHandle,
    /// The colors of what it lies on, when they aren't the app's.
    pub theme: Option<Theme>,
    /// Who has the keyboard after it.
    pub home: Option<FocusHandle>,
    focus: FocusHandle,
    tick: Option<Task<()>>,
}

impl FindBar {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> FindBar {
        let home = app.read(cx).chat_home();
        FindBar {
            chat_home: home,
            app,
            open: false,
            hidden: false,
            input: None,
            text: String::new(),
            turn: 0,
            fresh: false,
            job: None,
            hay: None,
            source: None,
            pieces: Vec::new(),
            reading: Reading::default(),
            found: Found::default(),
            cut: false,
            unfolded: None,
            scroll: UniformListScrollHandle::new(),
            theme: None,
            home: None,
            focus: cx.focus_handle(),
            tick: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The keyboard is in the bar.
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.open && self.focus.contains_focused(window, cx)
    }

    /// Opens it, or goes back to it: what was looked for last is there, selected.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.open, true);
        let input = self.field(window, cx);
        input.update(cx, |i, cx| {
            i.select_all(window, cx);
            i.focus(window, cx);
        });
        if !was {
            self.set_hidden(false, cx);
            self.asked(cx);
        }
        cx.notify();
    }

    pub fn set_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.hidden = hidden;
        if hidden {
            self.tick = None;
        } else if self.open && self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |b, cx| b.read(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    pub fn close(&mut self, esc: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        // (what was read goes with it: a long chat is a lot of text)
        (self.job, self.tick, self.hay) = (None, None, None);
        self.forget();
        self.found = Found::default();
        self.unfolded = None;
        if let Some(home) = &self.home {
            home.focus(window, cx);
        }
        cx.emit(FindEvent::Closed { esc });
        cx.notify();
    }

    fn forget(&mut self) {
        self.pieces.clear();
        self.reading = Reading::default();
    }

    fn field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let win = window.window_handle().window_id();
        if self.input.as_ref().is_none_or(|(w, ..)| *w != win) {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
            let text = self.text.clone();
            input.update(cx, |i, cx| i.set_value(text, window, cx));
            let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let now = input.read(cx).value().to_string();
                    if this.text != now {
                        this.text = now;
                        this.asked(cx);
                    }
                }
            });
            self.input = Some((win, input, sub));
        }
        self.input.as_ref().map(|(_, i, _)| i.clone()).expect("just made")
    }

    // ---------- what it looks through ----------

    /// The text it can mark, and the rows in view. The same text again is left alone.
    pub fn text(&mut self, hay: Arc<Hay>, view: Option<Range<i64>>, cx: &mut Context<Self>) {
        self.found.view = view;
        if self.open && !self.hay.as_ref().is_some_and(|h| Arc::ptr_eq(h, &hay)) {
            self.hay = Some(hay);
            self.look(cx);
        }
    }

    pub fn source(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        // (also for the same chat: closing the bar forgot it)
        self.found.shown_from = source.as_ref().and_then(|s| s.page).flatten();
        if self.source == source {
            return;
        }
        let chat = |s: &Option<Source>| s.as_ref().map(|s| (s.machine.clone(), s.sid.clone(), s.page.is_some()));
        if chat(&self.source) != chat(&source) {
            // (after /clear the tab holds another chat)
            self.forget();
        }
        self.source = source;
        // (a new query's own matches come first)
        if !self.fresh {
            self.line_up(cx);
        }
        self.read(cx);
    }

    /// The chat wrote something.
    pub fn wrote(&mut self) {
        self.reading.owed = 2;
    }

    /// Another query, or the first.
    fn asked(&mut self, cx: &mut Context<Self>) {
        self.turn += 1;
        (self.job, self.fresh) = (None, true);
        self.reading.error = None;
        if self.source.as_ref().is_some_and(|s| s.whole) {
            // (what was read is the last query's. Dropping it also stops asking for more)
            self.forget();
        }
        if self.query().is_none() {
            self.found.clear();
            self.fresh = false;
        }
        self.look(cx);
        self.read(cx);
        cx.notify();
    }

    fn query(&self) -> Option<Query> {
        // (only a chat's lines go on after a line end: the agent wrapped them)
        Query::new(&self.text, self.source.is_some())
    }

    /// Looks through what this query hasn't been looked for in. One search at a time: the next one starts with what
    /// came in meanwhile.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.job.is_some() || !self.open {
            return;
        }
        let Some(q) = self.query() else { return };
        let turn = self.turn;
        let seen = self.found.here.as_ref().filter(|_| !self.fresh).map(|(h, _)| h);
        let hay = self.hay.clone().filter(|h| !seen.is_some_and(|s| Arc::ptr_eq(s, h)));
        let slabs: Vec<Arc<Slab>> = self
            .pieces
            .iter()
            .filter(|p| p.hits.as_ref().is_none_or(|h| h.0 != turn))
            .map(|p| p.slab.clone())
            .collect();
        if hay.is_none() && slabs.is_empty() {
            if self.fresh {
                self.line_up(cx);
            }
            return;
        }
        // (the transcript is without the marks for bold and code)
        let old = Query::new(&find::plain(&self.text), true);
        let stop = Arc::new(AtomicBool::new(false));
        let halt = stop.clone();
        let task = cx.spawn(async move |this, cx| {
            let work = cx.background_executor().spawn(async move {
                let halt = || halt.load(Ordering::Relaxed);
                let here = match hay {
                    Some(h) => Some((find::find(&h, &q, &halt)?, h)),
                    None => None,
                };
                let mut past = Vec::new();
                for s in slabs {
                    let hits = old.as_ref().map_or_else(|| Some(Hits::default()), |q| find::find(&s.hay, q, &halt))?;
                    past.push((s, Arc::new(hits)));
                }
                Some((here, past))
            });
            let Some((here, past)) = work.await else { return };
            let _ = this.update(cx, |b, cx| {
                if b.turn != turn {
                    return;
                }
                b.job = None;
                if let Some((hits, hay)) = here {
                    b.found.here = Some((hay, Arc::new(hits)));
                }
                for (s, hits) in past {
                    if let Some(p) = b.pieces.iter_mut().find(|p| Arc::ptr_eq(&p.slab, &s)) {
                        p.hits = Some((turn, hits));
                    }
                }
                b.line_up(cx);
                b.look(cx);
            });
        });
        self.job = Some(Job { stop, _task: task });
    }

    /// Puts what was found in order. The page moves only for a new query, not for text that came in.
    fn line_up(&mut self, cx: &mut Context<Self>) {
        let turn = self.turn;
        let of = |p: &Piece| {
            p.hits.as_ref().filter(|h| h.0 == turn).map(|h| Past { slab: p.slab.clone(), hits: h.1.clone() })
        };
        self.found.past = self.pieces.iter().filter_map(of).collect();
        let fresh = std::mem::take(&mut self.fresh);
        let nowhere = !self.found.is_placed();
        self.found.line_up(fresh);
        if (fresh || nowhere) && self.found.cur.is_some() {
            self.go(false, cx);
        }
        cx.notify();
    }

    // ---------- the transcript ----------

    fn wants(&self) -> bool {
        self.open && !self.hidden && self.reading.task.is_none() && self.reading.error.is_none()
    }

    /// Reads the next piece, if there is one to read: the newest first, then back, and what was written since.
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(mut s) = self.source.clone().filter(|_| self.wants() && self.query().is_some()) else { return };
        let text = find::plain(&self.text);
        s.whole &= can_ask(&text);
        let r = &mut self.reading;
        let newer = r.end.filter(|_| s.page.is_none() && r.owed > 0 && r.polled.is_none_or(|at| at.elapsed() >= POLL));
        let before = match (newer, r.start, s.page) {
            (Some(_), ..) => None,
            _ if r.done => return,
            // (everything the chat has is on the page)
            (.., Some(None)) => return,
            (None, Some(at), Some(Some(from))) => Some(at.min(from)),
            (None, Some(at), None) => Some(at),
            (None, None, Some(from)) => from,
            (None, None, None) => None,
        };
        if newer.is_some() {
            (r.owed, r.polled) = (r.owed - 1, Some(Instant::now()));
        }
        let app = self.app.read(cx);
        if app.chat_home() != self.chat_home {
            return;
        }
        let core = app.page_core.clone();
        let of = s.clone();
        let wait = (s.whole && self.reading.end.is_none()).then_some(TYPING);
        self.reading.task = Some(cx.spawn(async move |this, cx| {
            if let Some(d) = wait {
                cx.background_executor().timer(d).await;
            }
            let work = async move {
                let t = if s.whole {
                    core.find_in_chat(&s.machine, &s.sid, &text, newer, before)?
                } else {
                    core.transcript(&s.machine, &s.sid, newer, before)?
                };
                let slab = find::slab(&t.items, s.agent);
                Ok(Answer {
                    start: t.start,
                    end: t.end,
                    more: t.more,
                    reset: t.reset,
                    again: t.newer == Some(true),
                    left_out: t.left_out == Some(true) || slab.cut,
                    slab,
                })
            };
            let res = cx.background_executor().spawn(work).await;
            let _ = this.update(cx, |b, cx| b.took(&of, newer.is_some(), before, res, cx));
        }));
        cx.notify();
    }

    /// The answer to one `read`: what was written since (`newer`), or the piece that ends at `before`.
    fn took(
        &mut self,
        of: &Source,
        newer: bool,
        before: Option<u64>,
        res: Result<Answer, sb_core::CoreError>,
        cx: &mut Context<Self>,
    ) {
        self.reading.task = None;
        if self.app.read(cx).chat_home() != self.chat_home {
            return;
        }
        let same = |a: &Source| (&a.machine, &a.sid) == (&of.machine, &of.sid);
        if !self.source.as_ref().is_some_and(same) {
            return self.read(cx);
        }
        match res {
            Err(e) => {
                if newer {
                    // Keep the failed read for Try again, even if the older history is complete.
                    self.reading.owed = self.reading.owed.max(1);
                    self.reading.polled = None;
                }
                self.reading.error = Some(e.to_string());
            }
            Ok(a) if a.reset && newer => self.forget(),
            Ok(a) if newer && self.reading.end.is_some_and(|end| a.end <= end) => {
                // A normal empty poll can precede the transcript write. Keep the delayed check.
                if a.again {
                    self.reading.owed = 0;
                }
            }
            Ok(a) => {
                let r = &mut self.reading;
                r.left_out |= a.left_out;
                r.letters += a.slab.hay.len();
                r.pieces += 1;
                let at = if newer { self.pieces.len() } else { 0 };
                if newer {
                    r.end = Some(a.end);
                    if a.again {
                        (r.owed, r.polled) = (r.owed.max(1), None);
                    }
                } else {
                    r.end = r.end.or(Some(a.end));
                    r.deep = a.more && (r.letters >= DEEPEST || (r.pieces >= PIECES && !of.whole));
                    // (an answer that got nowhere is the last one)
                    r.done = !a.more || r.deep || before.is_some_and(|b| a.start >= b);
                    r.start = Some(a.start);
                }
                if !a.slab.blocks.is_empty() {
                    self.pieces.insert(at, Piece { slab: Arc::new(a.slab), hits: None });
                    self.look(cx);
                }
            }
        }
        self.read(cx);
        cx.notify();
    }

    /// Older messages are still on their way.
    fn is_reading(&self) -> bool {
        let page_has_all = matches!(&self.source, Some(Source { page: Some(None), .. }));
        self.source.is_some() && !page_has_all && !self.reading.done && self.reading.error.is_none()
    }

    // ---------- moving ----------

    fn go(&mut self, asked: bool, cx: &mut Context<Self>) {
        // (one that was folded opens again for a match in it)
        self.unfolded = self.unfolded.filter(|u| *u);
        self.scroll_older();
        cx.emit(FindEvent::Go { asked });
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.found.step(by);
        self.go(true, cx);
    }

    fn scroll_older(&self) {
        if let Some(at) = self.found.cur.filter(|c| *c < self.found.past_count()) {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    /// Tab goes round inside the bar.
    fn walk(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        for _ in 0..500 {
            if on {
                window.focus_next(cx)
            } else {
                window.focus_prev(cx)
            }
            if self.focus.contains_focused(window, cx) {
                return;
            }
        }
        self.show(window, cx);
    }

    // ---------- drawing ----------

    /// The older ones show.
    fn is_unfolded(&self) -> bool {
        let there = matches!(self.found.current(), Some(Hit::Past { .. }));
        self.found.past_count() > 0 && self.unfolded.unwrap_or(there)
    }

    /// What the line under the bar says when it isn't about the older matches.
    fn note(&self) -> Option<(String, bool)> {
        self.query()?;
        if self.reading.error.is_some() {
            return Some(("Couldn't load older messages. Choose Try again to search them.".into(), true));
        }
        if self.is_reading() {
            return Some(("Searching older messages".into(), false));
        }
        if self.reading.deep {
            return Some((
                "Only recent messages were searched. Earlier messages may contain more matches.".into(),
                false,
            ));
        }
        (self.reading.left_out || self.cut).then(|| ("Some long messages were only partly searched.".into(), false))
    }

    /// How tall it is now, so what it lies on can keep the current match out from under it.
    pub fn height(&self) -> f32 {
        let older = self.found.past_count();
        let list = if self.is_unfolded() { ROW * older.min(ROWS) as f32 + 6. } else { 0. };
        let lines = usize::from(older > 0) + usize::from(self.note().is_some());
        BAR + LINE * lines as f32 + list
    }

    fn row(&self, t: &Theme, i: usize, cx: &Context<Self>) -> AnyElement {
        let Some((b, m)) = self.found.hits.get(i).and_then(|h| self.found.block(*h)) else {
            return div().h(px(ROW)).into_any_element();
        };
        let (text, m) = find::excerpt(&b.text, m);
        let on = self.found.cur == Some(i);
        let when = b.ts.map(|ts| sb_core::fmt::ago(ts, AppState::now()));
        let hover = t.hover;
        let (over, ink) = mark(t, on);
        let look = HighlightStyle {
            color: Some(ink.unwrap_or(t.ink)),
            background_color: Some(over),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        div()
            .h(px(ROW))
            .w_full()
            .px(px(6.))
            .child(
                div()
                    .id(("find-older", i))
                    .role(Role::ListBoxOption)
                    .aria_label(format!("{}: {text}", b.who))
                    .aria_selected(on)
                    .size_full()
                    .px(px(8.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(1.))
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .map(|d| if on { d.bg(t.sel) } else { d.hover(move |s| s.bg(hover)) })
                    // (the keyboard stays in the field)
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.found.go(i);
                        this.go(true, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .text_size(crate::ui::font(11.5))
                            .text_color(t.dim)
                            .child(ui::line(b.who.clone()).flex_1())
                            .children(when.map(|w| div().flex_none().font_features(ui::tnum()).child(w))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(crate::ui::font(12.5))
                            .text_color(t.ink2)
                            .child(StyledText::new(text).with_highlights([(m, look)])),
                    ),
            )
            .into_any_element()
    }

    fn older(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.found.past_count();
        if n == 0 {
            return None;
        }
        let open = self.is_unfolded();
        let page = self.source.as_ref().is_some_and(|s| s.page.is_some());
        let words = if page {
            format!("{n} earlier in this chat")
        } else if n == 1 {
            "1 match outside this view".into()
        } else {
            format!("{n} matches outside this view")
        };
        let t = *t;
        let list = open.then(|| {
            let rows = gpui::uniform_list(
                "find-list",
                n,
                cx.processor(move |this: &mut FindBar, range: Range<usize>, _, cx| {
                    range.map(|i| this.row(&t, i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full();
            div()
                .id("find-rows")
                .role(Role::ListBox)
                .aria_label(words.clone())
                .relative()
                .h(px(ROW * n.min(ROWS) as f32))
                .mb(px(6.))
                .child(rows)
                .child(ui::scrollbar(&self.scroll))
        });
        let fold = ui::ghost(&t, "find-fold", None, None)
            .role(Role::Button)
            .aria_expanded(open)
            .aria_label(words.clone())
            .w_full()
            .child(ui::line(words).flex_1())
            .child(ui::icon(if open { "up" } else { "down" }, 11., t.dim))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.unfolded = Some(!open);
                this.scroll_older();
                cx.notify();
            }));
        let line = div().h(px(LINE)).px(px(6.)).flex().items_center().border_t_1().border_color(t.line).child(fold);
        Some(div().flex().flex_col().child(line).children(list).into_any_element())
    }
}

/// A match's own background and letters. The current one stands out from the others by more than its color.
pub fn mark(t: &Theme, current: bool) -> (gpui::Hsla, Option<gpui::Hsla>) {
    if current { (gpui::rgb(0xF2B441).into(), Some(gpui::rgb(0x1C1503).into())) } else { (t.cold.opacity(0.32), None) }
}

impl Focusable for FindBar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FindBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let t = self.theme.unwrap_or_else(|| Theme::get(cx));
        let input = self.field(window, cx);
        self.found.partial = self.reading.error.is_some() || self.reading.deep || self.reading.left_out || self.cut;
        let count = match self.query() {
            None => String::new(),
            // (nothing yet isn't "no matches")
            Some(_) if self.found.hits.is_empty() && (self.fresh || self.job.is_some() || self.is_reading()) => {
                "Searching".into()
            }
            Some(_) => find::count(&self.found),
        };
        let none = self.found.hits.is_empty();
        let on = input.focus_handle(cx).is_focused(window);
        let button = |id: &'static str, ic: &str, name: &'static str| {
            // (a background of its own: without one the focus ring fills the button)
            ui::icon_btn(&t, id, ic, 26.).bg(t.panel2).role(Role::Button).aria_label(name)
        };
        let step = |id, ic, name: &'static str, key: &'static str, by: isize| {
            let b = button(id, ic, name).aria_keyshortcuts(key).tooltip(ui::tip(name));
            b.when(none, |d| d.opacity(ui::OFF))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.step(by, cx)))
        };
        // (a screen reader finds the field here: it has no role of its own)
        let keys = input.focus_handle(cx).tab_stop(false);
        let row = div()
            .h(px(BAR))
            .flex_none()
            .pl(px(12.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(ui::icon("search", 14., if on { t.accent } else { t.faint }).flex_none())
            .child(
                div()
                    .id("find-field")
                    .role(Role::SearchInput)
                    .aria_label("Find")
                    .aria_value(self.text.clone())
                    .track_focus(&keys)
                    .flex_1()
                    .min_w_0()
                    .px(px(4.))
                    .text_size(crate::ui::font(13.))
                    .text_color(t.ink)
                    .child(gpui_base::input::Input::new(&input)),
            )
            .child(
                div()
                    .id("find-count")
                    .role(Role::Status)
                    .aria_label(count.clone())
                    .a11y_synthetic_children(|b| b.parent_node().set_live(gpui::accesskit::Live::Polite))
                    .flex_none()
                    .px(px(4.))
                    .whitespace_nowrap()
                    .text_size(crate::ui::font(12.))
                    .text_color(t.dim)
                    .font_features(ui::tnum())
                    .child(SharedString::from(count)),
            )
            .child(step("find-prev", "up", "Previous match", "Shift+Enter", -1))
            .child(step("find-next", "down", "Next match", "Enter", 1))
            .child(
                button("find-close", "x", "Close")
                    .aria_keyshortcuts("Escape")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(false, window, cx))),
            );
        let note = self.note().map(|(words, failed)| {
            div()
                .h(px(LINE))
                .pl(px(12.))
                .pr(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .border_t_1()
                .border_color(t.line)
                .text_size(crate::ui::font(12.))
                .text_color(if failed { t.bad } else { t.dim })
                .child(ui::line(words).flex_1())
                .when(failed, |d| {
                    d.child(ui::ghost(&t, "find-again", Some("Try again"), None).role(Role::Button).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.reading.error = None;
                            this.read(cx);
                            cx.notify();
                        }),
                    ))
                })
        });
        let older = self.older(&t, cx);
        let room = f32::from(window.viewport_size().width) - 28.;
        div()
            .id("find")
            .key_context("Find")
            .role(Role::Search)
            .aria_label("Find")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousMatch, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close(true, window, cx)))
            .on_action(cx.listener(|this, _: &NextStop, window, cx| this.walk(true, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousStop, window, cx| this.walk(false, window, cx)))
            // Nothing done here is for what lies under it.
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .w(px(WIDTH.min(room)))
            .flex()
            .flex_col()
            .rounded(px(ui::R_SHEET))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .overflow_hidden()
            .child(row)
            .children(note)
            .children(older)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn said(start: u64, more: bool, words: &[&str]) -> Result<Answer, sb_core::CoreError> {
        let items: Vec<_> = words.iter().map(|w| serde_json::json!({"k": "text", "text": w, "o": start})).collect();
        let slab = find::slab(&serde_json::from_value::<Vec<_>>(items.into()).unwrap(), "Claude");
        let left_out = slab.cut;
        Ok(Answer { start, end: 900, more, reset: false, again: false, left_out, slab })
    }

    /// A bar that looks for `text` in a chat. No server answers: the test does.
    fn bar(whole: bool, text: &str, cx: &mut TestAppContext) -> (Entity<FindBar>, Source) {
        let app = cx.update(crate::state::init_for_test);
        let (machine, sid) = ("studio".to_string(), "a".to_string());
        let s = Source { machine, sid, agent: "Claude", page: None, whole };
        let b = cx.new(|cx| FindBar::new(app, cx));
        b.update(cx, |b, cx| {
            (b.open, b.text) = (true, text.into());
            b.source(Some(s.clone()), cx);
            b.asked(cx);
        });
        (b, s)
    }

    #[gpui::test]
    fn a_failed_last_poll_can_be_retried_after_history_is_complete(cx: &mut TestAppContext) {
        let (bar, source) = bar(false, "word", cx);
        bar.update(cx, |b, cx| {
            b.took(&source, false, None, said(0, false, &[]), cx);
            b.reading.polled = Some(Instant::now());
            b.took(&source, true, None, Err(sb_core::CoreError::Unreachable), cx);
            assert!(b.reading.task.is_none() && b.reading.error.is_some());
            b.reading.error = None;
            b.read(cx);
            assert!(b.reading.task.is_some());
        });
    }

    #[gpui::test]
    fn an_empty_first_poll_keeps_the_delayed_check(cx: &mut TestAppContext) {
        let (bar, source) = bar(false, "word", cx);
        bar.update(cx, |b, cx| {
            b.took(&source, false, None, said(0, false, &[]), cx);
            b.wrote();
            b.read(cx);
            b.took(&source, true, None, said(900, false, &[]), cx);
            assert_eq!(b.reading.owed, 1);
            assert!(b.reading.task.is_none());
        });
    }

    #[gpui::test]
    fn hidden_search_sleeps_and_a_stationary_cursor_cannot_spin(cx: &mut TestAppContext) {
        let (bar, source) = bar(false, "word", cx);
        bar.update(cx, |b, cx| {
            b.set_hidden(false, cx);
            assert!(b.tick.is_some());
            b.set_hidden(true, cx);
            assert!(b.tick.is_none());
            b.reading.end = Some(900);
            b.reading.owed = 1;
            let mut a = said(800, false, &["word"]).unwrap();
            a.again = true;
            b.took(&source, true, None, Ok(a), cx);
            assert_eq!(b.reading.owed, 0);
            assert!(b.pieces.is_empty());
        });
    }

    #[gpui::test]
    fn what_the_computer_found_is_there_at_once_and_goes_with_the_word(cx: &mut TestAppContext) {
        let (b, s) = bar(true, "walrus", cx);
        let count = |cx: &TestAppContext| b.read_with(cx, |b, _| find::count(&b.found));
        b.update(cx, |b, cx| {
            b.took(&s, false, None, said(500, true, &["a walrus here"]), cx);
            assert_eq!(b.note().unwrap().0, "Searching older messages");
        });
        cx.run_until_parked();
        assert_eq!(count(cx), "1 of 1", "it can be used while the rest is looked through");
        // a step that found nothing is no end, however many there were
        b.update(cx, |b, cx| {
            b.reading.error = None;
            for n in 0..PIECES as u64 + 10 {
                let at = b.reading.start;
                b.took(&s, false, at, said(499 - n, true, &[]), cx);
            }
            assert!(b.is_reading());
            let at = b.reading.start;
            b.took(&s, false, at, said(0, false, &["The Walrus"]), cx);
            assert!(!b.is_reading() && b.note().is_none(), "all of the chat was looked through");
        });
        cx.run_until_parked();
        assert_eq!(count(cx), "2 of 2");
        // another word: what was found for the last one goes, and nobody asks on for it
        b.update(cx, |b, cx| {
            b.text = "zebra".into();
            b.asked(cx);
            assert!(b.pieces.is_empty() && b.reading.start.is_none());
        });
        cx.run_until_parked();
        assert_eq!(count(cx), "No matches");
    }

    #[test]
    fn a_pasted_page_is_looked_for_in_the_messages_themselves() {
        assert!(can_ask("red box") && can_ask(&"\u{e4}".repeat(SENT)));
        assert!(!can_ask(&"a".repeat(SENT + 1)) && !can_ask(&find::plain("`")));
    }

    #[gpui::test]
    fn an_older_helper_sends_messages_and_they_are_kept_for_the_next_word(cx: &mut TestAppContext) {
        let (b, s) = bar(false, "walrus", cx);
        b.update(cx, |b, cx| {
            b.took(&s, false, None, said(0, false, &["a walrus and a zebra", "one\n[...]\ntwo"]), cx);
            b.text = "zebra".into();
            b.asked(cx);
            assert_eq!(b.pieces.len(), 1);
            assert_eq!(b.note().unwrap().0, "Some long messages were only partly searched.");
        });
        cx.run_until_parked();
        b.read_with(cx, |b, _| assert_eq!(find::count(&b.found), "1 of 1"));
    }
}
