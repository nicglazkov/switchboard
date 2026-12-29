//! v2, History (the Session Browser): every chat on every machine, as a tab next to Board in the main window (and
//! still a window of its own from the palette). Search, machine and state filters,
//! threads folded into one row, and on the right the chat itself (its first message, the latest ones and Claude's
//! last answer, read from the transcript on its machine) with what brings it back: Resume, Open in Claude, a
//! terminal, and a name.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, div, prelude::*, px, relative, size,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::api::{ApiBrowseRow, ApiChatSummary, ApiCompact};
use sb_core::{fmt, names};

use crate::state::{AppEvent, AppState, Asleep, copy_text, open_link};
use crate::theme::{NUM, Theme};
use crate::ui;

/// How many chats' answers History keeps.
const KEPT: usize = 40;

/// What was read about the chats clicked last. A chat is read again after an error, and once it has moved on.
struct Answers<T>(Vec<Answer<T>>);

struct Answer<T> {
    key: String,
    /// When the chat was last active, as known when it was asked about.
    active: f64,
    asking: bool,
    got: Option<Result<T, String>>,
}

impl<T> Answers<T> {
    fn get(&self, key: &str) -> Option<&Result<T, String>> {
        self.0.iter().find(|a| a.key == key)?.got.as_ref()
    }

    /// The chat is shown, last active at `active`: whether to read it now. An answer it has stays until the new one.
    fn ask(&mut self, key: &str, active: f64) -> bool {
        let old = self.0.iter().position(|a| a.key == key).map(|i| self.0.remove(i));
        let read = !old.as_ref().is_some_and(|a| a.active >= active && (a.asking || matches!(a.got, Some(Ok(_)))));
        let got = old.as_ref().is_some_and(|a| matches!(a.got, Some(Ok(_))));
        self.0.push(match old {
            Some(a) if !read => a,
            Some(a) if got => Answer { active, asking: true, ..a },
            _ => Answer { key: key.to_string(), active, asking: true, got: None },
        });
        if self.0.len() > KEPT {
            self.0.remove(0);
        }
        read
    }

    /// The answer to the question asked at `active`; one asked since counts instead.
    fn answer(&mut self, key: &str, active: f64, res: Result<T, String>) {
        if let Some(a) = self.0.iter_mut().find(|a| a.key == key && a.active == active) {
            a.asking = false;
            a.got = Some(res);
        }
    }
}

/// The state filter. The server also tells a chat that is not running ("stopped") from a quiet one that is; a
/// person does not have to, so both are Quiet here (`states_asked`, `state_shown`).
const STATES: [(&str, &str); 5] =
    [("", "All"), ("live", "Running"), ("quiet", "Quiet"), ("archived", "Archived"), ("replaced", "Replaced")];

/// The server's states one filter choice asks for: Quiet is its "quiet" and its "stopped", so no chat drops out
/// of every filter. None: no state filter.
fn states_asked(filter: &str) -> Vec<Option<&'static str>> {
    match filter {
        "" => vec![None],
        "quiet" => vec![Some("quiet"), Some("stopped")],
        "live" => vec![Some("live")],
        "archived" => vec![Some("archived")],
        "replaced" => vec![Some("replaced")],
        _ => vec![None],
    }
}

/// Start both halves of Quiet before waiting. Keep the filter order for each page's offset.
async fn browse_pages<T, E, F>(queries: Vec<String>, start: impl FnMut(String) -> F) -> Result<Vec<T>, E>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    let reads: Vec<_> = queries.into_iter().map(start).collect();
    let mut pages = Vec::with_capacity(reads.len());
    for read in reads {
        pages.push(read.await?);
    }
    Ok(pages)
}

/// A row's state as History shows it: a chat that is not running is a quiet chat.
fn state_shown(state: Option<&str>) -> Option<&str> {
    match state {
        Some("stopped") => Some("quiet"),
        other => other,
    }
}

/// When a chat was last used, as the server sorts it: `last`, else its file's time.
fn row_at(r: &ApiBrowseRow) -> Option<f64> {
    r.last.or(r.mtime).filter(|t| *t > 0.)
}

/// Where each row of one answer stands in time, for the merge. A row the server sent no time for stands where the
/// row above it does: the server put it there, so it is no newer. Never rising, so a list keeps its own order.
fn times(rows: &[ApiBrowseRow]) -> Vec<f64> {
    let mut at = f64::INFINITY;
    rows.iter()
        .map(|r| {
            at = row_at(r).map_or(at, |t| t.min(at));
            at
        })
        .collect()
}

/// Everything one filter's requests (`states_asked`) have brought so far, as the one list History shows, newest
/// first, and how many chats the filter has in all. `parts`: each request's rows, page after page. `totals`: what
/// each says it has. `done`: it has no more to bring.
///
/// A chat or thread is shown and counted once: the two requests can both bring it (a chat that changed state
/// between them, a thread with a chat in each state), and then the newer row stays. While a request has more to
/// bring, nothing older than its oldest row is shown yet: its next page could belong above that, and Show more
/// must only ever add rows below the ones on screen.
fn merged(parts: &[Vec<ApiBrowseRow>], totals: &[u64], done: &[bool]) -> (Vec<ApiBrowseRow>, u64) {
    let at: Vec<Vec<f64>> = parts.iter().map(|p| times(p)).collect();
    let more = |i: usize| !done.get(i).copied().unwrap_or(true);
    let floor =
        (0..parts.len()).filter(|i| more(*i)).filter_map(|i| at[i].last().copied()).fold(f64::NEG_INFINITY, f64::max);
    let mut next = vec![0usize; parts.len()];
    let mut seen: HashSet<String> = HashSet::new();
    let (mut rows, mut twice, mut held) = (Vec::new(), 0u64, 0u64);
    loop {
        // the newest row not taken yet; of two as new, the earlier request's
        let mut pick: Option<(usize, f64)> = None;
        for i in 0..parts.len() {
            if let Some(t) = at[i].get(next[i])
                && pick.is_none_or(|(_, best)| *t > best)
            {
                pick = Some((i, *t));
            }
        }
        let Some((i, t)) = pick else { break };
        let r = &parts[i][next[i]];
        next[i] += 1;
        let k = key(&r.machine, &r.sid);
        // a thread's row carries its earlier chats: a row for one of those is the same thread again
        if seen.contains(&k) || r.history.iter().any(|o| seen.contains(&key(&o.machine, &o.sid))) {
            twice += 1;
            continue;
        }
        seen.insert(k);
        seen.extend(r.history.iter().map(|o| key(&o.machine, &o.sid)));
        if t >= floor {
            rows.push(r.clone());
        } else {
            held += 1;
        }
    }
    let shown = rows.len() as u64;
    let total = if (0..parts.len()).any(more) {
        totals.iter().sum::<u64>().saturating_sub(twice).max(shown + held)
    } else {
        shown
    };
    (rows, total)
}

type Children = HashMap<String, Vec<ApiBrowseRow>>;

fn tree_activity(head: &ApiBrowseRow, children: &Children) -> f64 {
    children
        .get(&key(&head.machine, &head.sid))
        .into_iter()
        .flatten()
        .filter_map(row_at)
        .fold(row_at(head).unwrap_or(0.), f64::max)
}

/// The selected chat may be an earlier part of a sub-chat's thread.
fn selected_thread<'a>(head: &'a ApiBrowseRow, subs: &'a [ApiBrowseRow], selected: &str) -> &'a ApiBrowseRow {
    let matches = |r: &ApiBrowseRow| key(&r.machine, &r.sid) == selected;
    subs.iter().find(|s| matches(s) || s.history.iter().any(matches)).unwrap_or(head)
}

fn from_board(s: &sb_core::model::Session) -> ApiBrowseRow {
    let state = match s.status.as_deref() {
        Some("busy" | "waiting" | "idle") => "live",
        Some("stopped") => "stopped",
        _ => "quiet",
    };
    ApiBrowseRow {
        machine: s.machine.clone(),
        label: Some(s.machine_label.clone()),
        sid: s.sid.clone(),
        title: Some(s.raw_title.clone()),
        folder: Some(s.folder_addr.clone()),
        agent: s.agent.clone(),
        model: Some(s.model.clone()),
        last: Some(s.active),
        state: Some(state.into()),
        ..Default::default()
    }
}

/// Group after merging pages. Keep raw offsets and thread history intact. A child can arrive
/// pages before its parent, so use the board's row until History supplies the full one.
fn trees(
    rows: Vec<ApiBrowseRow>,
    snap: &sb_core::model::Snapshot,
    hidden: &HashSet<String>,
    now: f64,
) -> (Vec<ApiBrowseRow>, Children) {
    let mut links = sb_core::board::tree_roots(snap, now, hidden);
    for row in &rows {
        let k = key(&row.machine, &row.sid);
        let parent =
            snap.session(&k).and_then(|s| s.parent.clone()).or_else(|| row.parent.as_ref().and_then(|p| p.key()));
        if let Some(p) = parent.filter(|p| !hidden.contains(p) && !hidden.contains(&k)) {
            links.entry(k).or_insert(p);
        }
    }
    let roots = sb_core::board::resolve_roots(links.keys().map(String::as_str), |k| links.get(k).map(String::as_str));
    let mut heads = Vec::new();
    let mut children = Children::new();
    let mut positions = HashMap::new();
    for r in rows {
        let k = key(&r.machine, &r.sid);
        if let Some(p) = roots.get(&k) {
            // The server already filtered the page. A matching child brings its parent too.
            if !positions.contains_key(p) {
                let Some((machine, sid)) = p.split_once(':') else {
                    heads.push(r);
                    continue;
                };
                positions.insert(p.clone(), heads.len());
                heads.push(snap.session(p).map(from_board).unwrap_or_else(|| ApiBrowseRow {
                    machine: machine.into(),
                    sid: sid.into(),
                    title: Some("Parent chat".into()),
                    ..Default::default()
                }));
            }
            children.entry(p.clone()).or_default().push(r);
        } else if let Some(&i) = positions.get(&k) {
            heads[i] = r;
        } else {
            positions.insert(k, heads.len());
            heads.push(r);
        }
    }
    // An older child may not have a page yet either. Replace these rows on the next merge.
    let loaded: HashSet<_> = heads
        .iter()
        .chain(children.values().flatten())
        .flat_map(|r| std::iter::once(r).chain(&r.history))
        .map(|r| key(&r.machine, &r.sid))
        .collect();
    for s in snap.machines.iter().flat_map(|m| &m.sessions) {
        if let Some(p) = roots.get(&s.key)
            && positions.contains_key(p)
            && !loaded.contains(&s.key)
        {
            children.entry(p.clone()).or_default().push(from_board(s));
        }
    }
    (heads, children)
}

/// Whose chats: the person's own, or tasks a chat sent with run_on. Shown once the server marks them.
const BY: [(&str, &str); 3] = [("", "All chats"), ("you", "Your chats"), ("claude", sb_core::model::SENT_BY)];
const PAGE: usize = 200;
/// Messages can be narrowed to one agent, and to what was said lately (days).
const AGENTS: [(&str, &str); 6] = [
    ("", "All agents"),
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("antigravity", "Antigravity"),
    ("opencode", "OpenCode"),
    ("copilot", "GitHub Copilot"),
];
const SINCE: [(&str, &str); 5] =
    [("", "Any time"), ("1", "Last 24 hours"), ("7", "Last 7 days"), ("30", "Last 30 days"), ("365", "Last year")];
const NAMES_HINT: &str = "Search chat names, folders and prompts";
const SAID_HINT: &str = "Search chat messages";

/// Opens the browser, or brings it forward when it is open.
pub fn open(cx: &mut App) {
    let app = crate::state::app(cx);
    if let Some(h) = app.read(cx).browser_win
        && h.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let bounds = gpui::Bounds::centered(None, size(px(1180.), px(780.)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(crate::files::window_title("History, Switchboard", crate::ui::MAC).into()),
            appears_transparent: cfg!(target_os = "windows"),
            traffic_light_position: None,
        }),
        window_min_size: Some(size(px(760.), px(480.))),
        app_id: Some("switchboard".into()),
        window_background: WindowBackgroundAppearance::Opaque,
        window_decorations: Some(WindowDecorations::Server),
        ..Default::default()
    };
    match cx.open_window(opts, |window, cx| cx.new(|cx| BrowserView::new(window, cx))) {
        Ok(h) => {
            let any: AnyWindowHandle = h.into();
            app.update(cx, |s, _| s.browser_win = Some(any));
        }
        Err(e) => log::error!("could not open the session browser: {e:#}"),
    }
}

fn key(machine: &str, sid: &str) -> String {
    format!("{machine}:{sid}")
}

fn size_text(bytes: f64) -> String {
    if bytes >= 1_000_000. {
        format!("{:.1} MB", bytes / 1_000_000.)
    } else {
        format!("{} KB", (bytes / 1000.).round().max(1.) as u64)
    }
}

pub struct BrowserView {
    app: Entity<AppState>,
    /// Drawn inside the main window as the History tab (no window of its own).
    embedded: bool,
    /// The folder filter ("" is every folder), the folders that have chats, and its menu.
    folder: String,
    folders: Vec<String>,
    /// The open filter dropdown (machine, folder or state), if any.
    drop: ui::Drop,
    focus: FocusHandle,
    q: Entity<InputState>,
    rn: Entity<InputState>,
    machine: String,
    state: &'static str,
    /// "claude": only tasks a chat sent; "you": only the rest. `can_by`: the server marks them, so the filter shows.
    by: &'static str,
    can_by: bool,
    threads: bool,
    /// Messages in place of the chats: what was said in them (said.rs), and its own two filters.
    in_said: bool,
    said: Entity<crate::said::SaidView>,
    agent: &'static str,
    since: &'static str,
    rows: Vec<ApiBrowseRow>,
    children: Children,
    total: u64,
    loading: bool,
    /// What each of the filter's requests (`states_asked`) has brought so far, what it says it has in all, and
    /// whether it has no more: `rows` is these merged (`merged`), and a request's next page starts after its rows.
    parts: Vec<Vec<ApiBrowseRow>>,
    totals: Vec<u64>,
    done: Vec<bool>,
    /// When the list last came back from the server.
    loaded_at: f64,
    error: Option<String>,
    seq: u64,
    /// The chat shown on the right ("machine:sid"), and its row (a row of the list or an older chat of its thread).
    sel: Option<String>,
    sel_row: Option<ApiBrowseRow>,
    sums: Answers<ApiChatSummary>,
    /// The thread whose chats Additional history lists: the list row picked last ("machine:sid"). Picking one of
    /// its earlier chats keeps it, so the list stays put.
    head: Option<String>,
    /// Written summaries, read when a chat that has one is shown.
    notes: Answers<String>,
    /// Compact into one fresh chat: the thread it is for, and its cost once the server has worked it out.
    compact: Option<(String, Option<Result<ApiCompact, String>>)>,
    renaming: bool,
    /// The chat list: only the rows on screen are drawn (a GPUI list, since rows differ in height).
    list: gpui::ListState,
    side: ScrollHandle,
    _subs: Vec<Subscription>,
}

fn reply_label(r: &ApiBrowseRow) -> String {
    match sb_core::accounts::Agent::known(r.agent.as_deref()) {
        Some(agent) => format!("Last reply from {}", agent.name()),
        None => "Last reply".into(),
    }
}

/// It has a page in place of a terminal, and nothing to resume or start fresh.
fn acp(r: &ApiBrowseRow) -> Option<sb_core::accounts::Agent> {
    sb_core::accounts::Agent::known(r.agent.as_deref()).filter(|a| a.is_acp())
}

/// Opens a chat in a tab of the board window: attached when it runs, else to read, with the question whether to start it.
pub fn open_chat(app: &Entity<AppState>, r: &ApiBrowseRow, cx: &mut App) {
    let k = key(&r.machine, &r.sid);
    let on_board = app.read(cx).snap.session(&k).map(|s| s.alive);
    if let Some(agent) = acp(r) {
        // its page: nothing is brought back, whether the board has it or not
        let label = r.label.clone().unwrap_or_else(|| r.machine.clone());
        let title = r.title.clone().unwrap_or_else(|| "Untitled".into());
        let ev = match on_board {
            Some(_) => AppEvent::OpenTerm { key: k, resume: false },
            None => AppEvent::OpenTalk { agent, machine: r.machine.clone(), sid: r.sid.clone(), label, title },
        };
        return app.update(cx, |_, cx| cx.emit(ev));
    }
    match on_board {
        Some(alive) => app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key: k, resume: !alive })),
        None => {
            let chat = Asleep {
                machine: r.machine.clone(),
                sid: r.sid.clone(),
                title: r.title.clone().unwrap_or_else(|| "Untitled".into()),
                label: r.label.clone().unwrap_or_else(|| r.machine.clone()),
                agent: r.agent.clone(),
            };
            app.update(cx, |_, cx| cx.emit(AppEvent::OpenAsleep(chat)))
        }
    }
}

impl BrowserView {
    /// History, inside the main window.
    pub fn embedded(window: &mut Window, cx: &mut Context<Self>) -> BrowserView {
        let mut v = BrowserView::new(window, cx);
        v.embedded = true;
        v
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> BrowserView {
        let app = crate::state::app(cx);
        let q = cx.new(|cx| InputState::new(window, cx).placeholder(NAMES_HINT));
        let rn = cx.new(|cx| InputState::new(window, cx).placeholder("A name for this chat"));
        let subs = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.subscribe(&q, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.load_soon(cx);
                }
            }),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        q.update(cx, |q, cx| q.focus(window, cx));
        let said = cx.new(|cx| crate::said::SaidView::new(app.clone(), cx));
        cx.observe(&said, |_, _, cx| cx.notify()).detach();
        let mut v = BrowserView {
            app,
            in_said: false,
            said,
            agent: "",
            since: "",
            embedded: false,
            folder: String::new(),
            folders: Vec::new(),
            drop: ui::Drop::default(),
            focus,
            q,
            rn,
            machine: String::new(),
            state: "",
            by: "",
            can_by: false,
            threads: true,
            rows: Vec::new(),
            children: Children::new(),
            total: 0,
            loading: false,
            parts: Vec::new(),
            totals: Vec::new(),
            done: Vec::new(),
            error: None,
            seq: 0,
            sel: None,
            sel_row: None,
            loaded_at: 0.,
            sums: Answers(vec![]),
            head: None,
            notes: Answers(vec![]),
            compact: None,
            renaming: false,
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(600.)),
            side: ScrollHandle::new(),
            _subs: subs,
        };
        v.load(false, cx);
        v
    }

    fn load_soon(&mut self, cx: &mut Context<Self>) {
        // Keep Show more from using the previous search's offsets during the delay.
        self.loading = !self.in_said;
        self.seq += 1;
        let seq = self.seq;
        // (each search of the messages starts a program on every computer)
        let wait = Duration::from_millis(if self.in_said { 300 } else { 220 });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| {
                if s.seq == seq {
                    s.load(false, cx);
                }
            });
        })
        .detach();
    }

    /// History came back on screen: a list read a while ago is read again, so yesterday's is not shown as today's.
    pub fn shown_again(&mut self, cx: &mut Context<Self>) {
        if self.in_said {
            return self.said.update(cx, |s, cx| s.shown_again(cx));
        }
        if !self.loading && is_old(self.loaded_at, AppState::now()) {
            self.load(false, cx);
        }
    }

    /// The chats, or what was said in them.
    fn show_said(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !on {
            self.said.update(cx, |s, _| s.leave_messages());
        }
        self.in_said = on;
        self.drop.close();
        self.q.update(cx, |q, cx| {
            q.set_placeholder(if on { SAID_HINT } else { NAMES_HINT }, window, cx);
            q.focus(window, cx);
        });
        self.load(false, cx);
    }

    /// Looks for `text` in every message.
    pub fn look_for(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.q.update(cx, |q, cx| q.set_value(text, window, cx));
        self.show_said(true, window, cx);
    }

    fn load(&mut self, more: bool, cx: &mut Context<Self>) {
        use sb_core::net::enc;
        if more && self.loading {
            return;
        }
        self.seq += 1;
        let seq = self.seq;
        let text = self.q.read(cx).value().trim().to_string();
        if self.in_said {
            // (an answer about the chats that is still on its way counts for nothing now)
            self.loading = false;
            let query = sb_core::said::Query {
                text,
                machine: self.machine.clone(),
                folder: self.folder.clone(),
                agent: self.agent.into(),
                from: self.since.parse::<f64>().ok().map(|d| AppState::now() - d * 86_400.),
                limit: 0,
            };
            return self.said.update(cx, |s, cx| s.ask(query, cx));
        }
        let mut query = format!("thread={}&limit={PAGE}", if self.threads { 1 } else { 0 });
        if !text.is_empty() {
            query.push_str(&format!("&q={}", enc(&text)));
        }
        if !self.machine.is_empty() {
            query.push_str(&format!("&machine={}", enc(&self.machine)));
        }
        if !self.by.is_empty() {
            query.push_str(&format!("&by={}", self.by));
        }
        if !self.folder.is_empty() {
            query.push_str(&format!("&folder={}", enc(&self.folder)));
        }
        if !self.agent.is_empty() {
            query.push_str(&format!("&agent={}", enc(self.agent)));
        }
        // one request per server state the filter stands for (Quiet is two), each paged by itself
        let queries: Vec<String> = states_asked(self.state)
            .into_iter()
            .enumerate()
            .map(|(i, st)| {
                let mut q = query.clone();
                if let Some(st) = st {
                    q.push_str(&format!("&state={st}"));
                }
                if more {
                    q.push_str(&format!("&offset={}", self.parts.get(i).map_or(0, Vec::len)));
                }
                q
            })
            .collect();
        self.loading = true;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = browse_pages(queries, |q| {
                let reader = core.clone();
                cx.background_executor().spawn(async move { reader.browse(&q) })
            })
            .await;
            let _ = this.update(cx, |s, cx| {
                // (they are the same whatever was looked for, and Messages needs them too)
                if let Some(f) = res.as_ref().ok().and_then(|p| p.first()?.facets.as_ref()) {
                    s.folders = f.folders.clone();
                    s.can_by = f.sent.is_some();
                    cx.notify();
                }
                if s.seq != seq {
                    return;
                }
                s.loading = false;
                match res {
                    Ok(pages) => {
                        if !more {
                            s.parts.clear();
                        }
                        let n = pages.len();
                        s.parts.resize(n, Vec::new());
                        s.totals.resize(n, 0);
                        s.done.resize(n, false);
                        s.error = None;
                        s.loaded_at = AppState::now();
                        for (i, p) in pages.into_iter().enumerate() {
                            let came = p.rows.len();
                            s.parts[i].extend(p.rows);
                            let have = s.parts[i].len() as u64;
                            s.totals[i] = p.total.unwrap_or(have);
                            // a page with nothing on it is the end, whatever the total said
                            s.done[i] = came == 0 || have >= s.totals[i];
                        }
                        // Everything brought so far, merged again: a second page never lands above the first's rows.
                        let (rows, total) = merged(&s.parts, &s.totals, &s.done);
                        let raw = rows.len();
                        let (rows, children) = if s.threads {
                            let app = s.app.read(cx);
                            trees(rows, &app.snap, &app.hidden_set(), AppState::now())
                        } else {
                            (rows, Children::new())
                        };
                        let total = total.saturating_sub((raw - rows.len()) as u64);
                        s.children = children;
                        let below = more
                            && rows.len() >= s.rows.len()
                            && s.rows.iter().zip(&rows).all(|(a, b)| a.machine == b.machine && a.sid == b.sid);
                        if !below {
                            // a new result (or one whose rows moved): measure every row again, from the top
                            s.list.reset(0);
                        }
                        s.rows = rows;
                        s.total = total;
                        // The chat on the right is drawn from its own copy of the row: give it the new one.
                        if let Some(fresh) = s.sel_row.as_ref().map(|r| key(&r.machine, &r.sid)).and_then(|k| {
                            s.rows.iter().chain(s.children.values().flatten()).find(|r| key(&r.machine, &r.sid) == k)
                        }) {
                            s.sel_row = Some(fresh.clone());
                        }
                        let still =
                            s.sel.as_ref().is_some_and(|k| s.rows.iter().any(|r| key(&r.machine, &r.sid) == *k));
                        if !still
                            && s.sel_row.is_none()
                            && let Some(r) = s.rows.first().cloned()
                        {
                            s.pick(r, cx);
                        }
                        // Screenshots: SB_SHOT_HIST="<row>[,older][,cost]" picks a thread, one of its earlier chats, the cost.
                        #[cfg(feature = "shots")]
                        if let Some(spec) = std::env::var("SB_SHOT_HIST").ok().filter(|_| !more) {
                            let n: usize = spec.split(',').next().and_then(|x| x.parse().ok()).unwrap_or(0);
                            if let Some(r) = s.rows.get(n).cloned() {
                                s.pick(r.clone(), cx);
                                if spec.contains("older")
                                    && let Some(o) = r.history.first().cloned()
                                {
                                    s.show(o, cx);
                                }
                                if spec.contains("cost") {
                                    s.compact_cost(&r, cx);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        s.error = Some(e.to_string());
                        // A new search or filter that failed: the rows under the error would be the old one's.
                        if !more {
                            s.rows.clear();
                            s.children.clear();
                            s.parts.clear();
                            s.total = 0;
                            s.list.reset(0);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows a chat from the list: its thread's earlier chats go under Additional history.
    fn pick(&mut self, r: ApiBrowseRow, cx: &mut Context<Self>) {
        self.head = Some(key(&r.machine, &r.sid));
        self.show(r, cx)
    }

    /// Shows a chat on the right, from the list or from Additional history, and reads what it said (and its
    /// summary, when one is written).
    fn show(&mut self, r: ApiBrowseRow, cx: &mut Context<Self>) {
        let k = key(&r.machine, &r.sid);
        // the list may be a while old: the board knows how far a running chat is
        let live = self.app.read(cx).snap.session(&k).map_or(0., |s| s.active);
        let active = row_at(&r).unwrap_or(0.).max(live);
        if r.handoff == Some(true) && self.notes.ask(&k, active) {
            let core = self.app.read(cx).core.clone();
            let (m, sid, k2) = (r.machine.clone(), r.sid.clone(), k.clone());
            cx.spawn(async move |this, cx| {
                let res = cx.background_executor().spawn(async move { core.handoff_text(&m, &sid) }).await;
                let _ = this.update(cx, |s, cx| {
                    s.notes.answer(&k2, active, res.map_err(|e| e.to_string()));
                    cx.notify();
                });
            })
            .detach();
        }
        self.renaming = false;
        self.sel = Some(k.clone());
        self.sel_row = Some(r.clone());
        self.side.scroll_to_item(0);
        cx.notify();
        let can = self
            .app
            .read(cx)
            .snap
            .machine(&r.machine)
            .is_none_or(|m| m.features.is_empty() || m.features.iter().any(|f| f == "summary"));
        if !can || !self.sums.ask(&k, active) {
            return;
        }
        let core = self.app.read(cx).core.clone();
        let (m, sid) = (r.machine.clone(), r.sid.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.chat_summary(&m, &sid) }).await;
            let _ = this.update(cx, |s, cx| {
                s.sums.answer(&k, active, res.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
    }

    /// The cost of compacting the thread of `head` (the newest chat), asked of the server; nothing is written yet.
    fn compact_cost(&mut self, head: &ApiBrowseRow, cx: &mut Context<Self>) {
        let k = key(&head.machine, &head.sid);
        self.compact = Some((k.clone(), None));
        cx.notify();
        let core = self.app.read(cx).core.clone();
        let (m, sid) = (head.machine.clone(), head.sid.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.compact(&m, &sid, false) }).await;
            let _ = this.update(cx, |s, cx| {
                if s.compact.as_ref().is_some_and(|(x, _)| *x == k) {
                    s.compact = Some((k, Some(res.map_err(|e| e.to_string()))));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A filter dropdown over a list that comes from the server (machines, folders): its button and, while open, its
    /// menu. `pick` gets the chosen value.
    #[allow(clippy::too_many_arguments)]
    fn drop_list(
        &self,
        t: &Theme,
        id: &'static str,
        ic: Option<&str>,
        label: String,
        choices: Vec<(String, String)>,
        cur: String,
        pick: fn(&mut Self, String, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> AnyElement {
        let open = self.drop.is_open(id);
        let trigger = ui::dropdown(t, id, ic, label, open).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.drop.toggle(id);
            cx.notify();
        }));
        let menu = open.then(|| {
            let items = choices
                .into_iter()
                .map(|(value, label)| ui::DropItem {
                    label: label.into(),
                    on: value == cur,
                    off: false,
                    pick: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.drop.close();
                        pick(this, value.clone(), cx);
                        cx.notify();
                    })),
                    sub: None,
                    fold: None,
                    about: None,
                    icon: None,
                })
                .collect();
            ui::drop_menu(
                t,
                id,
                items,
                None,
                cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                    this.drop.close_out();
                    cx.notify();
                }),
            )
        });
        div().relative().flex_none().child(trigger).children(menu).into_any_element()
    }

    fn set_filter(&mut self, machine: Option<String>, state: Option<&'static str>, cx: &mut Context<Self>) {
        if let Some(m) = machine {
            self.machine = m;
        }
        if let Some(s) = state {
            self.state = s;
        }
        self.load(false, cx);
    }

    fn terminal(&mut self, r: &ApiBrowseRow, cx: &mut Context<Self>) {
        open_chat(&self.app.clone(), r, cx)
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.sel_row.clone() else { return };
        // The same rules as everywhere (rename.rs): the tag it had stays, an empty name goes back to the automatic one.
        let typed = self.rn.read(cx).value().to_string();
        let name = names::given(&typed, r.title.as_deref().unwrap_or(""));
        if name.is_empty() && !typed.trim().is_empty() {
            self.app.update(cx, |s, cx| s.toast(names::name_wrong("").unwrap_or_default(), None, true, cx));
            return;
        }
        let me = cx.entity().downgrade();
        let (m, sid, n2) = (r.machine.clone(), r.sid.clone(), name.clone());
        self.app.update(cx, |s, cx| {
            s.rename(
                m,
                sid,
                name,
                move |ok, cx| {
                    let _ = me.update(cx, |b, cx| {
                        if ok {
                            b.renamed(&r, &typed, &n2, cx);
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }

    fn renamed(&mut self, r: &ApiBrowseRow, typed: &str, name: &str, cx: &App) {
        let same = |row: &ApiBrowseRow| row.machine == r.machine && row.sid == r.sid;
        if self.sel_row.as_ref().is_some_and(same) && &*self.rn.read(cx).value() == typed {
            self.renaming = false;
        }
        if !name.is_empty() {
            let rows = self.rows.iter_mut().chain(self.children.values_mut().flatten());
            // Show more rebuilds the list from the original pages.
            for row in rows.chain(self.sel_row.iter_mut()).chain(self.parts.iter_mut().flatten()) {
                if same(row) {
                    row.title = Some(name.to_string());
                }
                for old in &mut row.history {
                    if same(old) {
                        old.title = Some(name.to_string());
                    }
                }
            }
        }
    }

    // ---------- rendering ----------

    fn lamp(&self, t: &Theme, r: &ApiBrowseRow, now: f64, cx: &App) -> AnyElement {
        if let Some(s) = self.app.read(cx).snap.session(&key(&r.machine, &r.sid)).filter(|s| s.alive) {
            return ui::lamp(t, s.lamp(now), 8.).into_any_element();
        }
        match state_shown(r.state.as_deref()) {
            Some("live") => div().flex_none().size(px(8.)).rounded_full().bg(t.run).into_any_element(),
            Some("quiet") => div().flex_none().size(px(8.)).rounded_full().bg(t.idle).into_any_element(),
            _ => ui::ring_lamp(t, 8.).into_any_element(),
        }
    }

    fn state_word(r: &ApiBrowseRow) -> Option<&'static str> {
        match state_shown(r.state.as_deref()) {
            Some("live") => Some("Running"),
            Some("quiet") => Some("Quiet"),
            Some("archived") => Some("Archived"),
            Some("replaced") => Some("Replaced"),
            _ => None,
        }
    }

    fn row(&self, t: &Theme, r: &ApiBrowseRow, now: f64, cx: &Context<Self>) -> AnyElement {
        let k = key(&r.machine, &r.sid);
        let on = self.sel.as_deref() == Some(k.as_str());
        let title = r.title.clone().filter(|x| !x.trim().is_empty()).unwrap_or_else(|| "Untitled".into());
        let (topic, tag) = names::split(&title);
        let mut meta = Vec::new();
        if !sb_core::board::hide_computers(&self.app.read(cx).snap) {
            meta.push(r.label.clone().unwrap_or_else(|| r.machine.clone()));
        }
        if let Some(f) = r.folder.clone().filter(|f| !f.is_empty()) {
            meta.push(f);
        }
        if let Some(p) = r.last_prompt.clone().or_else(|| r.first_prompt.clone()).filter(|p| !p.trim().is_empty()) {
            meta.push(p.lines().next().unwrap_or("").to_string());
        }
        let app = self.app.read(cx);
        if let Some(p) = app.snap.session(&k).and_then(|s| app.parent_name(s)) {
            meta.insert(0, format!("Sub-chat of {p}"));
        }
        let runs = match app.snap.session(&k) {
            Some(s) => app.runs(s),
            None => {
                let rows = app.snap.machine(&r.machine).map(|m| m.accounts.as_slice()).unwrap_or_default();
                sb_core::accounts::past_runs(r.agent.as_deref(), r.model.as_deref(), rows)
            }
        };
        if let Some(subs) = self.children.get(&k) {
            meta.insert(0, sb_core::board::subs_line(subs.len(), 0, 0, 0));
        }
        let n_older = r.history_count.unwrap_or(r.history.len() as u64);
        let hover = t.hover;
        let r2 = r.clone();
        div()
            .id(SharedString::from(format!("br-{k}")))
            .role(gpui::Role::ListBoxOption)
            .aria_label(title.clone())
            .aria_selected(on)
            .min_h(px(52.))
            .py(px(7.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(ui::R_CTRL))
            .cursor_pointer()
            .when(on, |d| d.bg(t.sel))
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .active(|d| d.opacity(0.8))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.sel_row = None;
                this.pick(r2.clone(), cx);
                // the second click of a double click, and only that one: a third must not open it again
                if ev.click_count() == 2 {
                    let r = r2.clone();
                    this.terminal(&r, cx);
                }
            }))
            .child(div().flex_none().w(px(10.)).flex().justify_center().child(self.lamp(t, r, now, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(crate::acct_ui::said_mark(t, runs, 13.5 * 1.35))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .max_w_full()
                                            .text_size(crate::ui::font(13.5))
                                            .line_height(relative(1.35))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if on { t.ink } else { t.ink2 })
                                            // Two lines at most, so a narrow window keeps the list a list.
                                            .line_clamp(2)
                                            .text_ellipsis()
                                            .child(topic.to_string()),
                                    )
                                    // a sent task's mark stands in for its "for Studio" name tag
                                    .when_some(tag.filter(|_| r.sent.is_none()), |d, tg| d.child(ui::tag(t, &tg)))
                                    .when(r.sent.is_some(), |d| d.child(ui::sent_mark(t))),
                            ),
                    )
                    .child(
                        // The whole prompt is in the details beside the list: here it stops after two lines.
                        ui::wrap(meta.join(" · "))
                            .text_size(crate::ui::font(12.))
                            .line_height(relative(1.4))
                            .text_color(t.faint)
                            .line_clamp(2)
                            .text_ellipsis(),
                    ),
            )
            .when(n_older > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(7.))
                        .h(crate::ui::font(20.))
                        .rounded_full()
                        .bg(t.chip_bg)
                        .text_size(crate::ui::font(11.))
                        .text_color(t.chip_ink)
                        .child(ui::icon("history", 11., t.dim))
                        .child(format!("{} chats", n_older + 1)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w(ui::font(54.))
                    .flex()
                    .justify_end()
                    .font_family(NUM)
                    .text_size(crate::ui::font(11.5))
                    .text_color(t.faint)
                    .child(fmt::sago(tree_activity(r, &self.children), now)),
            )
            .into_any_element()
    }

    fn fact(t: &Theme, label: &str, value: String) -> AnyElement {
        div()
            .flex()
            .gap(px(10.))
            .text_size(crate::ui::font(12.5))
            .child(div().flex_none().w(ui::font(76.)).text_color(t.faint).child(label.to_string()))
            .child(ui::wrap(value).flex_1().min_w_0().text_color(t.ink2))
            .into_any_element()
    }

    fn said(t: &Theme, label: &str, text: &str, when: Option<String>) -> AnyElement {
        let text = clipped(text, 700);
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::lbl(label, t.faint))
                    .children(when.map(|w| div().text_size(crate::ui::font(11.)).text_color(t.faint).child(w))),
            )
            .child(
                div()
                    .px(px(11.))
                    .py(px(8.))
                    .rounded(px(ui::R_CTRL))
                    .bg(if t.dark { t.bg2 } else { t.bg })
                    .border_1()
                    .border_color(t.rule)
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.5))
                    .text_color(t.ink2)
                    .child(text),
            )
            .into_any_element()
    }

    /// One chat in Additional history: its name, when and where, its size, its first and last message, and a
    /// tag when a summary is written. Clicking it shows it in full above.
    fn older_card(&self, t: &Theme, o: &ApiBrowseRow, badge: &str, shown: &str, cx: &Context<Self>) -> AnyElement {
        let ok = key(&o.machine, &o.sid);
        let on = ok == shown;
        let hover = t.hover;
        let title = o.title.clone().filter(|x| !x.trim().is_empty()).unwrap_or_else(|| "Untitled".into());
        let (topic, tag) = names::split(&title);
        let mut meta = Vec::new();
        if let Some(st) = o.started.or(o.last).filter(|v| *v > 0.) {
            meta.push(format!("{} {}", fmt::date_year(st), fmt::time(st)));
        }
        if !sb_core::board::hide_computers(&self.app.read(cx).snap) {
            meta.push(o.label.clone().unwrap_or_else(|| o.machine.clone()));
        }
        if let Some(c) = o.ctx.filter(|c| *c > 0.) {
            meta.push(fmt::k(c as u64));
        }
        let said = |label: &str, text: &Option<String>| {
            text.as_ref().and_then(|p| p.lines().find(|l| !l.trim().is_empty())).map(|line| {
                div()
                    .flex()
                    .gap(px(6.))
                    .text_size(crate::ui::font(12.))
                    .line_height(relative(1.45))
                    .child(div().flex_none().w(ui::font(34.)).text_color(t.faint).child(label.to_string()))
                    .child(ui::wrap(line.to_string()).flex_1().text_color(t.dim))
            })
        };
        let row = o.clone();
        div()
            .id(SharedString::from(format!("br-h-{ok}")))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(if on { t.accent } else { t.line })
            .when(on, |d| d.bg(t.sel))
            .when(!on, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .active(|d| d.opacity(0.8))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(6.))
                    .gap_y(px(3.))
                    .child(
                        div()
                            .max_w_full()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child(topic),
                    )
                    .when_some(tag.filter(|_| o.sent.is_none()), |d, tg| d.child(ui::tag(t, &tg)))
                    .when(o.sent.is_some(), |d| d.child(ui::sent_mark(t)))
                    .when(!badge.is_empty(), |d| d.child(ui::tag(t, badge)))
                    .when(o.handoff == Some(true), |d| d.child(ui::note_tag(t, "handoff", "Summary written"))),
            )
            .child(ui::wrap(meta.join(" · ")).text_size(crate::ui::font(12.)).text_color(t.faint))
            .children(said("First", &o.first_prompt))
            .children(said("Last", &o.last_prompt).filter(|_| o.last_prompt != o.first_prompt))
            .when(!on, |d| d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show(row.clone(), cx))))
            .into_any_element()
    }

    /// Compact into one fresh chat: what it does, then its cost, then a confirm. Nothing is written until then.
    fn compact_card(&self, t: &Theme, head: &ApiBrowseRow, cx: &Context<Self>) -> AnyElement {
        let hk = key(&head.machine, &head.sid);
        let n = head.history_count.unwrap_or(head.history.len() as u64) + 1;
        let busy = self.app.read(cx).busy.contains(&format!("{hk}:compact"));
        let ask = self.compact.as_ref().filter(|(x, _)| *x == hk).map(|(_, r)| r.clone());
        let mut card = div()
            .p(px(ui::PAD_CARD))
            .rounded(px(ui::R_CARD))
            .bg(t.bg)
            .border_1()
            .border_color(t.line)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div().flex().items_center().gap(px(7.)).child(ui::icon("fresh", 14., t.accent)).child(
                    div()
                        .text_size(crate::ui::font(13.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink)
                        .child("Start one chat from a summary"),
                ),
            )
            .child(
                ui::wrap(
                    "Switchboard combines the available chats into one summary and starts a new chat. It uses \
                     existing summaries where available. Otherwise, it reads a shortened copy of each chat. Your \
                     original chats stay in History.",
                )
                .text_size(crate::ui::font(12.5))
                .line_height(relative(1.45))
                .text_color(t.dim),
            );
        let _ = n;
        let h2 = head.clone();
        card = match ask {
            None => card.child(
                div().flex().child(
                    ui::line_btn(t, "br-compact-cost", 30.)
                        .px(px(12.))
                        .text_size(crate::ui::font(12.5))
                        .aria_label("See what it costs")
                        .child("See what it costs")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.compact_cost(&h2, cx))),
                ),
            ),
            Some(None) => card.child(
                div()
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.faint)
                    .child("Estimating the cost on each computer"),
            ),
            Some(Some(Err(e))) => card.child(ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad)).child(
                div().flex().child(
                    ui::line_btn(t, "br-compact-retry", 30.)
                        .px(px(12.))
                        .text_size(crate::ui::font(12.5))
                        .aria_label("Try again")
                        .child("Try again")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.compact_cost(&h2, cx))),
                ),
            ),
            Some(Some(Ok(c))) => {
                let cost = c.cost.clone().unwrap_or_default();
                let mut note = cost.text.clone();
                if c.found < c.chats {
                    note.push_str(&format!(
                        " Switchboard couldn't read {} of {} chats. They won't be included in the summary.",
                        c.chats - c.found,
                        c.chats
                    ));
                }
                if c.notes > 0 {
                    note.push_str(&format!(
                        " Switchboard will use {} existing {}.",
                        c.notes,
                        if c.notes == 1 { "summary" } else { "summaries" }
                    ));
                }
                let (m, sid, title, label) = (
                    c.machine.clone().unwrap_or_else(|| head.machine.clone()),
                    c.sid.clone().unwrap_or_else(|| head.sid.clone()),
                    head.title.clone(),
                    c.label.clone().unwrap_or_else(|| head.label.clone().unwrap_or_else(|| head.machine.clone())),
                );
                card.child(
                    ui::wrap(note).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.ink2),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            ui::primary_btn(t, "br-compact-go", 32.)
                                .px(px(14.))
                                .text_size(crate::ui::font(13.))
                                .when(busy, |d| d.opacity(0.6))
                                .child(ui::icon("fresh", 14., t.on_accent))
                                .child(if busy { "Starting" } else { "Start chat from summary" })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (m, sid, title, label) = (m.clone(), sid.clone(), title.clone(), label.clone());
                                    this.app.update(cx, |s, cx| s.compact_thread(&m, &sid, title, label, cx));
                                    this.compact = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            ui::line_btn(t, "br-compact-x", 32.)
                                .px(px(12.))
                                .text_size(crate::ui::font(12.5))
                                .aria_label("Cancel")
                                .child("Cancel")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.compact = None;
                                    cx.notify();
                                })),
                        ),
                )
            }
        };
        card.into_any_element()
    }

    fn detail(&self, t: &Theme, now: f64, focused: bool, cx: &Context<Self>) -> AnyElement {
        let Some(r) = self.sel_row.clone() else {
            let msg =
                if self.loading { "Loading chat history" } else { "Choose a chat to see its messages and details." };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(crate::ui::font(13.))
                .text_color(t.faint)
                .child(msg)
                .into_any_element();
        };
        let k = key(&r.machine, &r.sid);
        let app = self.app.read(cx);
        let s = app.snap.session(&k);
        let alive = s.is_some_and(|s| s.alive);
        let label = r.label.clone().unwrap_or_else(|| r.machine.clone());
        let title = r.title.clone().filter(|x| !x.trim().is_empty()).unwrap_or_else(|| "Untitled".into());
        let url = r.url.clone().or_else(|| s.and_then(|s| s.url.clone()));
        let can_rename = app.snap.machine(&r.machine).is_none_or(|m| m.features.iter().any(|f| f == "rename"));

        let head = if self.renaming {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .h(crate::ui::font(32.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(if focused { t.accent } else { t.line })
                        .text_size(crate::ui::font(13.5))
                        .text_color(t.ink)
                        .child(gpui_base::Input::new(&self.rn)),
                )
                .child(
                    ui::primary_btn(t, "br-rn-save", 32.)
                        .px(px(12.))
                        .text_size(crate::ui::font(12.5))
                        .aria_label("Save")
                        .child("Save")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_name(cx))),
                )
                .child(
                    ui::ghost(t, "br-rn-x", None, None)
                        .h(crate::ui::font(32.))
                        .px(px(8.))
                        .text_size(crate::ui::font(12.5))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.renaming = false;
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            let t2 = title.clone();
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                // The name and its tag ("fresh") wrap together, the tag after the last word.
                .child({
                    let (topic, tag) = names::split(&title);
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(8.))
                        .gap_y(px(4.))
                        .child(
                            div()
                                .max_w_full()
                                .text_size(crate::ui::font(16.))
                                .font_weight(FontWeight::BOLD)
                                .line_height(relative(1.3))
                                .text_color(t.ink)
                                .child(topic),
                        )
                        .when_some(tag, |d, tg| d.child(ui::tag(t, &tg)))
                })
                .when(can_rename, |d| {
                    d.child(
                        ui::ghost(t, "br-rn", None, None)
                            .h(crate::ui::font(26.))
                            .px(px(8.))
                            .text_size(crate::ui::font(12.))
                            .child("Rename")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.renaming = true;
                                let v = names::split(&t2).0.to_string();
                                this.rn.update(cx, |n, cx| {
                                    n.set_value(v, window, cx);
                                    n.focus(window, cx);
                                });
                                cx.notify();
                            })),
                    )
                })
                .into_any_element()
        };

        let state = Self::state_word(&r).unwrap_or("");
        let acp = acp(&r);
        let agy = acp.is_some();
        let single = sb_core::board::hide_computers(&app.snap);
        let mut facts = Vec::new();
        let folder = r.folder.as_deref().filter(|f| !f.is_empty());
        if !single || folder.is_some() {
            let place = match folder {
                Some(f) if single => f.to_string(),
                Some(f) => format!("{label}, {f}"),
                None => label.clone(),
            };
            facts.push(Self::fact(t, "Where", place));
        }
        if let Some(a) = acp {
            facts.push(Self::fact(t, "Agent", a.name().into()));
        }
        facts.push(Self::fact(
            t,
            "State",
            format!(
                "{state}{}",
                r.last.map(|l| format!(", last active {}", fmt::history_ago(l, now))).unwrap_or_default()
            ),
        ));
        if let Some(m) = &r.model {
            facts.push(Self::fact(t, "Model", fmt::model(m)));
        }
        let mut sizes = Vec::new();
        if let Some(c) = r.ctx.filter(|c| *c > 0.) {
            sizes.push(format!("{} context", fmt::k(c as u64)));
        }
        if let Some(b) = r.size.filter(|b| *b > 0.) {
            sizes.push(format!("{} transcript", size_text(b)));
        }
        if !sizes.is_empty() {
            facts.push(Self::fact(t, "Size", sizes.join(", ")));
        }
        if let Some(st) = r.started.filter(|v| *v > 0.) {
            facts.push(Self::fact(t, "Started", format!("{} {}", fmt::date_year(st), fmt::time(st))));
        }

        // Resume, Start fresh and Open terminal, each one click, with what it does under it.
        let r_term = r.clone();
        let r_fresh = r.clone();
        let fresh_busy = app.busy.contains(&format!("{k}:fresh"));
        let big = |id: &'static str, ic: &'static str, title: &str, note: String, primary: bool| {
            let b = if primary { ui::primary_btn(t, id, 54.) } else { ui::line_btn(t, id, 54.) };
            let (ink, sub) = if primary { (t.on_accent, t.on_accent.alpha(0.82)) } else { (t.ink, t.dim) };
            // Grows taller rather than letting a long note run into the next button.
            b.flex_1().min_w(px(110.)).h_auto().min_h(px(54.)).py(px(8.)).px(px(12.)).justify_start().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(if ic == "fresh" && fresh_busy {
                                ui::spinner("br-fresh-spin", 14., ink)
                            } else {
                                ui::icon(ic, 14., ink).into_any_element()
                            })
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(crate::ui::font(11.5))
                            .line_height(relative(1.3))
                            .text_color(sub)
                            .child(note),
                    ),
            )
        };
        let ctx_note = r
            .ctx
            .filter(|c| *c > 0.)
            .map(|c| format!("Resuming reads {} again", fmt::k(c as u64)))
            .unwrap_or_else(|| "Resume this chat".into());
        let mut acts = div().flex().flex_wrap().gap(px(8.));
        acts = acts.child(
            // Opening is the one step: a chat that is not running is brought back on the way (as in the inspector).
            if agy {
                big("br-term", "reply", "Open chat", "Read the messages and reply.".into(), true)
            } else {
                big("br-term", "term", "Open terminal", if alive { "It's running".into() } else { ctx_note }, true)
            }
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let r = r_term.clone();
                this.terminal(&r, cx)
            })),
        );
        acts = acts.children((!agy).then(|| {
            big(
                "br-fresh",
                "fresh",
                if fresh_busy { "Starting" } else { "Start fresh" },
                "Start a new chat from a summary.".into(),
                false,
            )
            .when(fresh_busy, |d| d.opacity(0.6))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let r = r_fresh.clone();
                let (m, sid, title) = (r.machine.clone(), r.sid.clone(), r.title.clone());
                this.app.update(cx, |s, cx| s.fresh_chat(&m, &sid, title, cx));
            }))
        }));
        let mut more = div().flex().items_center().gap(px(6.));
        more = more.child(match url {
            Some(u) => ui::ghost(t, "br-open", None, None)
                .h(crate::ui::font(28.))
                .px(px(8.))
                .text_size(crate::ui::font(12.5))
                .child(ui::icon("out", 13., t.dim))
                .child("Open in Claude")
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| open_link(cx, &u)))
                .into_any_element(),
            None => div().into_any_element(),
        });
        let sid = r.sid.clone();
        more = more.child(
            ui::ghost(t, "br-copy", None, None)
                .h(crate::ui::font(28.))
                .px(px(8.))
                .text_size(crate::ui::font(12.5))
                .child(ui::icon("copy", 13., t.dim))
                .child("Copy chat ID")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    copy_text(cx, sid.clone());
                    this.app.update(cx, |s, cx| s.toast("Chat ID copied", None, false, cx));
                })),
        );

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(head)
            .child(acts)
            .child(more)
            .child(div().flex().flex_col().gap(px(6.)).children(facts));
        match self.sums.get(&k) {
            Some(Ok(sum)) => {
                if let Some(first) = sum.first.as_ref().and_then(|f| f.text.clone()).filter(|x| !x.trim().is_empty()) {
                    body = body.child(Self::said(
                        t,
                        "First message",
                        &first,
                        sum.first.as_ref().and_then(|f| f.ts).map(|ts| fmt::history_ago(ts, now)),
                    ));
                }
                let recent: Vec<_> =
                    sum.recent.iter().filter(|x| x.text.as_deref().is_some_and(|s| !s.trim().is_empty())).collect();
                for (i, x) in recent.iter().rev().take(3).rev().enumerate() {
                    let label = if i == 0 { "Recent messages" } else { "" };
                    body = body.child(Self::said(
                        t,
                        label,
                        x.text.as_deref().unwrap_or(""),
                        x.ts.map(|ts| fmt::history_ago(ts, now)),
                    ));
                }
                if let Some(a) = sum.answer.clone().filter(|x| !x.trim().is_empty()) {
                    let head = reply_label(&r);
                    body = body.child(Self::said(t, &head, &a, None));
                }
            }
            Some(Err(e)) => {
                body = body.child(div().text_size(crate::ui::font(12.5)).text_color(t.faint).child(format!(
                    "Couldn't load this chat from {label}. {e} Check that the computer is online, then open \
                             the chat again."
                )))
            }
            None => {
                body = body.child(match (&r.first_prompt, &r.last_prompt) {
                    (Some(f), _) if !f.is_empty() => {
                        div().text_size(crate::ui::font(12.5)).text_color(t.faint).child(format!("First: {f}"))
                    }
                    (_, Some(l)) if !l.is_empty() => div()
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.faint)
                        .child(format!("Recent messages: {l}")),
                    _ if agy => div(),
                    _ => ui::loading(
                        t,
                        "br-read",
                        if single { "Loading the chat".to_string() } else { format!("Loading the chat from {label}") },
                    )
                    .text_size(crate::ui::font(12.5)),
                })
            }
        }
        // Its written summary, when there is one.
        if r.handoff == Some(true) {
            let note = match self.notes.get(&k) {
                Some(Ok(text)) => ui::wrap(text.clone())
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.5))
                    .text_color(t.ink2),
                Some(Err(e)) => {
                    ui::wrap(format!("Couldn't load the summary from {label}. {e} Check the connection and try again."))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.faint)
                }
                None => ui::loading(
                    t,
                    "br-note",
                    if single { "Reading the summary".to_string() } else { format!("Reading the summary on {label}") },
                )
                .text_size(crate::ui::font(12.5)),
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui::icon("handoff", 13., t.faint))
                            .child(ui::lbl("Summary", t.faint)),
                    )
                    .child(div().p(px(12.)).rounded(px(ui::R_CARD)).bg(t.bg).child(note)),
            );
        }
        // The thread: compact it, and every earlier chat, newest first.
        let root = self.head.as_ref().and_then(|h| self.rows.iter().find(|x| key(&x.machine, &x.sid) == *h));
        let subs = self.head.as_ref().and_then(|h| self.children.get(h)).map(Vec::as_slice).unwrap_or_default();
        let thread = root.map(|r| selected_thread(r, subs, &k));
        if let Some(head) = root.filter(|_| !subs.is_empty()) {
            body = body.child(ui::lbl("Sub-chats", t.faint));
            if thread.is_some_and(|s| !std::ptr::eq(s, head)) {
                body = body.child(self.older_card(t, head, "Parent", &k, cx));
            }
            for sub in subs {
                body = body.child(self.older_card(t, sub, "", &k, cx));
            }
        }
        if let Some(head) = thread.filter(|h| !h.history.is_empty()) {
            body = body.child(self.compact_card(t, head, cx));
            let hk = key(&head.machine, &head.sid);
            let n = head.history_count.unwrap_or(head.history.len() as u64);
            let mut list = div().flex().flex_col().gap(px(8.)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui::icon("history", 13., t.faint))
                    .child(ui::lbl("Additional history", t.faint))
                    .child(
                        div()
                            .text_size(crate::ui::font(12.))
                            .text_color(t.faint)
                            .child(format!("{n} earlier {}", if n == 1 { "chat" } else { "chats" })),
                    ),
            );
            if k != hk && self.head.as_deref() == Some(hk.as_str()) {
                list = list.child(self.older_card(t, head, "Newest", &k, cx));
            }
            for o in &head.history {
                list = list.child(self.older_card(t, o, "", &k, cx));
            }
            if (head.history.len() as u64) < n {
                list = list.child(
                    ui::wrap(format!(
                        "{} older chats aren't shown here. Search for them by name.",
                        n - head.history.len() as u64
                    ))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.faint),
                );
            }
            body = body.child(list);
        }
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("br-side")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.side)
                    .px(px(20.))
                    .py(px(18.))
                    .child(body),
            )
            .child(ui::scrollbar(&self.side))
            .into_any_element()
    }
}

fn history_segments(width: f32, scale: f32, choices: &[(String, String)]) -> bool {
    // Leave room for the icon, gap and padding even with long computer labels.
    choices.len() <= 4
        && choices.iter().map(|(_, label)| 48. + label.chars().count() as f32 * 12.5 * scale).sum::<f32>()
            <= width - 32.
}

fn history_detail_width(width: f32, embedded: bool) -> f32 {
    if embedded { (width * 0.46).clamp(350., 460.) } else { 400. }
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(16. * ui::text_scale(self.app.read(cx).settings.ui_text_scale)));
        let body = self.body(window, cx);
        if self.embedded {
            // Inside the main window, which has its own frame and title bar.
            return body.into_any_element();
        }
        crate::frame::framed(window, &Theme::get(cx), "History", body).into_any_element()
    }
}

/// A list read this long ago (seconds) is read again when History is shown.
const OLD_AFTER: f64 = 30.;

fn is_old(loaded_at: f64, now: f64) -> bool {
    now - loaded_at > OLD_AFTER || now < loaded_at
}

/// The first `max` characters of a message, with "…" when there was more.
fn clipped(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().nth(max).is_some() {
        out.push('\u{2026}');
    }
    out
}

impl BrowserView {
    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let now = AppState::now();
        let q_focused = self.q.focus_handle(cx).is_focused(window);
        let rn_focused = self.rn.focus_handle(cx).is_focused(window);
        let well = if t.dark { t.bg2 } else { t.bg };

        let machines: Vec<(String, String)> =
            self.app.read(cx).snap.machines.iter().map(|m| (m.name.clone(), m.label.clone())).collect();
        // The machine filter: segmented buttons for up to four choices, a dropdown past that.
        let mut mchoices = vec![(String::new(), "All computers".to_string())];
        let show_machines = machines.len() != 1 || !self.machine.is_empty();
        mchoices.extend(machines);
        let scale = ui::text_scale(self.app.read(cx).settings.ui_text_scale);
        let mseg = if history_segments(f32::from(window.viewport_size().width), scale, &mchoices) {
            let mut seg = ui::seg_box(&t);
            for (name, label) in mchoices {
                let on = self.machine == name;
                let id = if name.is_empty() { "br-m-all".to_string() } else { format!("br-m-{name}") };
                seg = seg.child(
                    ui::seg_btn(&t, SharedString::from(id), on, false)
                        .aria_label(label.clone())
                        .when(!name.is_empty(), |b| b.child(ui::machine_icon(&name, 14., t.dim)))
                        .child(label)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.set_filter(Some(name.clone()), None, cx)
                        })),
                );
            }
            seg.into_any_element()
        } else {
            let cur = mchoices.iter().find(|m| m.0 == self.machine).map(|m| m.1.clone()).unwrap_or_default();
            self.drop_list(
                &t,
                "br-machine",
                Some(ui::machine_glyph(&self.machine)),
                cur,
                mchoices,
                self.machine.clone(),
                |this, m, cx| this.set_filter(Some(m), None, cx),
                cx,
            )
        };
        let in_said = self.in_said;
        let agents = Some(ui::choice(
            &t,
            cx,
            "br-agent",
            self.drop.is_open("br-agent"),
            &AGENTS,
            self.agent,
            false,
            None,
            |v| &mut v.drop,
            |v, a, cx| {
                v.agent = a;
                v.load(false, cx);
            },
        ));
        let since = in_said.then(|| {
            ui::choice(
                &t,
                cx,
                "br-since",
                self.drop.is_open("br-since"),
                &SINCE,
                self.since,
                false,
                None,
                |v| &mut v.drop,
                |v, d, cx| {
                    v.since = d;
                    v.load(false, cx);
                },
            )
        });
        let mut what = ui::seg_box(&t);
        for (said, label) in [(false, "Chats"), (true, "Messages")] {
            let id = if said { "br-said" } else { "br-chats" };
            what = what.child(
                ui::seg_btn(&t, id, in_said == said, false)
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.show_said(said, window, cx))),
            );
        }
        let sseg = ui::choice(
            &t,
            cx,
            "br-state",
            self.drop.is_open("br-state"),
            &STATES,
            self.state,
            false,
            None,
            |v| &mut v.drop,
            |v, st, cx| v.set_filter(None, Some(st), cx),
        );
        let byseg = (self.can_by && !in_said).then(|| {
            ui::choice(
                &t,
                cx,
                "br-by",
                self.drop.is_open("br-by"),
                &BY,
                self.by,
                false,
                None,
                |v| &mut v.drop,
                |v, by, cx| {
                    v.by = by;
                    v.load(false, cx);
                },
            )
        });
        let threads = self.threads;
        let (hover, accent, line2, on_accent) = (t.hover, t.accent, t.line2, t.on_accent);
        let thread_btn = ui::focusable_flat(div().id("br-threads"), &t)
            .role(gpui::Role::CheckBox)
            .aria_label("One row per thread")
            .aria_toggled(if threads { gpui::Toggled::True } else { gpui::Toggled::False })
            .flex_none()
            .h(crate::ui::font(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(ui::R_CTRL))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(|d| d.opacity(0.8))
            .text_size(crate::ui::font(12.5))
            .text_color(if threads { t.ink } else { t.dim })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.threads = !this.threads;
                this.load(false, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ui::R_MIN))
                    .when(threads, |d| d.bg(accent))
                    .when(!threads, |d| d.shadow(vec![Theme::ring(line2)]))
                    .when(threads, |d| d.child(ui::icon("check", 10., on_accent))),
            )
            .child("One row per thread");

        let search = div()
            .flex_1()
            .min_w(ui::font(300.))
            .max_w(ui::font(420.))
            .h(crate::ui::font(34.))
            .px(px(11.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(if q_focused { t.accent } else { t.line })
            .when(q_focused, |d| d.shadow(vec![Theme::ring(t.accent)]))
            .bg(well)
            .text_size(crate::ui::font(13.))
            .text_color(t.ink)
            .child(ui::icon("search", 14., t.faint))
            .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.q)));

        // The folder filter: every folder that has chats, in a menu under its button.
        let folder_label = if self.folder.is_empty() { "Every folder".to_string() } else { self.folder.clone() };
        let folders: Vec<(String, String)> = std::iter::once((String::new(), "Every folder".to_string()))
            .chain(self.folders.iter().map(|f| (f.clone(), f.clone())))
            .collect();
        let folder_btn = self.drop_list(
            &t,
            "br-folder",
            Some("folder"),
            folder_label,
            folders,
            self.folder.clone(),
            |this, f, cx| {
                this.folder = f;
                this.load(false, cx);
            },
            cx,
        );
        let count = if in_said {
            self.said.read(cx).count()
        } else if self.loading && self.rows.is_empty() {
            "Searching".to_string()
        } else {
            format!(
                "{} {}",
                self.total,
                if self.total == 1 {
                    "chat"
                } else if self.threads {
                    "threads"
                } else {
                    "chats"
                }
            )
        };

        // The list's lines: a day heading before each day's first chat, the chats, then Show more.
        let mut lines: Vec<HistLine> = Vec::new();
        let filtered = !self.q.read(cx).value().trim().is_empty()
            || !self.machine.is_empty()
            || !self.folder.is_empty()
            || !self.state.is_empty()
            || !self.by.is_empty();
        if let Some(e) = &self.error {
            lines.push(HistLine::Note(
                format!("Couldn't load your chat history. {e} Check the connection and open History again."),
                true,
            ));
        } else if self.rows.is_empty() && !self.loading && self.total == 0 {
            lines.push(HistLine::Note(
                if filtered {
                    "No matching chats. Try fewer words or clear a filter.".into()
                } else {
                    "No chats in History yet. Start a chat on the board.".into()
                },
                false,
            ));
        } else if self.rows.is_empty() && self.loading {
            lines.push(HistLine::Loading);
        }
        let mut group = String::new();
        for (i, r) in self.rows.iter().enumerate() {
            let g = fmt::day_heading(tree_activity(r, &self.children), now);
            if g != group {
                lines.push(HistLine::Day(g.clone()));
                group = g;
            }
            lines.push(HistLine::Row(i));
        }
        if (self.rows.len() as u64) < self.total {
            lines.push(HistLine::More);
        } else if !self.loading && self.error.is_none() && !self.q.read(cx).value().trim().is_empty() {
            lines.push(HistLine::Said);
        }
        let n = lines.len();
        let had = self.list.item_count();
        if n > had && had > 0 {
            // Show more added rows at the end: keep the place and the rows already measured
            self.list.splice(had..had, n - had);
        } else if n != had {
            self.list.reset(n);
        }
        let lines = std::rc::Rc::new(lines);
        let list = gpui::list(
            self.list.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let t = Theme::get(cx);
                let now = AppState::now();
                let line = match lines.get(ix) {
                    Some(HistLine::Note(text, bad)) => div()
                        .px(px(12.))
                        .py(px(18.))
                        .text_size(crate::ui::font(13.))
                        .text_color(if *bad { t.bad } else { t.faint })
                        .child(text.clone()),
                    Some(HistLine::Loading) => {
                        ui::loading(&t, "br-list-load", "Loading the chats").px(px(12.)).py(px(18.))
                    }
                    Some(HistLine::Day(g)) => div()
                        .pt(px(16.))
                        .pb(px(6.))
                        .px(px(12.))
                        .text_size(crate::ui::font(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.dim)
                        .child(g.clone()),
                    Some(HistLine::Row(i)) => match this.rows.get(*i) {
                        Some(r) => div().child(this.row(&t, r, now, cx)),
                        None => div(),
                    },
                    Some(HistLine::More) => div().pt(px(10.)).pb(px(16.)).flex().justify_center().child(
                        ui::line_btn(&t, "br-more", 30.)
                            .px(px(12.))
                            .text_size(crate::ui::font(12.5))
                            .when(this.loading, |d| d.child(ui::spinner("br-more-spin", 13., t.dim)))
                            .child(if this.loading {
                                "Loading more".to_string()
                            } else {
                                format!("Show more ({} left)", this.total.saturating_sub(this.rows.len() as u64))
                            })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.load(true, cx))),
                    ),
                    Some(HistLine::Said) => div().py(px(14.)).px(px(12.)).flex().child(
                        ui::line_btn(&t, "br-said-too", 30.)
                            .px(px(12.))
                            .text_size(crate::ui::font(12.5))
                            .child(ui::icon("search", 13., t.dim))
                            .aria_label("Search the messages too")
                            .child("Search the messages too")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.show_said(true, window, cx))),
                    ),
                    None => div(),
                };
                div().px(px(10.)).child(line).into_any_element()
            }),
        )
        .size_full();
        let list = div().relative().flex_1().min_h_0().child(list).child(ui::scrollbar(&self.list));

        div()
            .id("browser")
            .relative()
            .key_context("Browser")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .font_family(crate::theme::UI)
            .text_color(t.ink)
            .child(
                div()
                    .flex_none()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(t.rule)
                    .bg(t.bg2)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::ui::font(17.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("History"),
                            )
                            .child(what)
                            .child(search)
                            .child(
                                div().ml_auto().flex_none().text_size(ui::font(12.5)).text_color(t.faint).child(count),
                            )
                            .child(
                                ui::ghost(&t, "br-reload", Some("Refresh"), Some("update"))
                                    .aria_label("Refresh")
                                    .h(crate::ui::font(28.))
                                    .px(px(8.))
                                    .text_size(crate::ui::font(12.5))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.load(false, cx))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.))
                            .when(show_machines, |d| d.child(mseg))
                            .child(folder_btn)
                            .children(agents)
                            .children(since)
                            .when(!in_said, |d| d.child(sseg))
                            .children(byseg)
                            .when(!in_said, |d| d.child(thread_btn)),
                    ),
            )
            .child(if in_said {
                div().flex_1().min_h_0().child(self.said.clone())
            } else {
                div().flex_1().min_h_0().flex().child(div().flex_1().min_w_0().flex().flex_col().child(list)).child(
                    div()
                        .flex_none()
                        .w(px(history_detail_width(f32::from(window.viewport_size().width), self.embedded)))
                        .h_full()
                        .min_h_0()
                        .border_l_1()
                        .border_color(t.rule)
                        .bg(t.panel)
                        .child(self.detail(&t, now, rn_focused, cx)),
                )
            })
    }
}

/// One line of the History list.
enum HistLine {
    /// The list cannot show chats: why (and whether it is an error).
    Note(String, bool),
    Loading,
    /// "Today", "Yesterday", a date: before the first chat of each day.
    Day(String),
    /// A chat: its index in the loaded rows.
    Row(usize),
    More,
    /// After a search of the chats: the same in their messages.
    Said,
}

#[cfg(test)]
mod tests {
    use super::{STATES, clipped, is_old, merged, state_shown, states_asked, times};
    use sb_core::api::ApiBrowseRow;

    #[test]
    fn quiet_starts_both_reads_before_waiting_and_keeps_offsets_in_order() {
        let starts = std::cell::Cell::new(0);
        let queries = vec![String::from("quiet"), String::from("stopped")];
        let result = smol::block_on(super::browse_pages(queries.clone(), |query| {
            starts.set(starts.get() + 1);
            let count = &starts;
            async move {
                assert_eq!(count.get(), 2);
                Ok::<_, ()>(query)
            }
        }));
        assert_eq!(result, Ok(queries));
    }

    fn row(sid: &str, last: f64, state: &str) -> ApiBrowseRow {
        ApiBrowseRow { sid: sid.into(), last: Some(last), state: Some(state.into()), ..Default::default() }
    }

    #[test]
    fn long_computer_filters_use_the_existing_menu() {
        let choices = vec![(String::new(), "All computers".to_string()); 4];
        for scale in [1.25, 1.5] {
            assert!(!super::history_segments(820., scale, &choices));
            assert!(super::history_segments(820., scale, &choices[..2]));
        }
    }

    #[test]
    fn history_keeps_room_for_results_on_a_narrow_board() {
        assert!(820. - super::history_detail_width(820., true) >= 440.);
        assert_eq!(super::history_detail_width(1280., true), 460.);
        assert_eq!(super::history_detail_width(820., false), 400.);
    }

    #[test]
    fn history_names_the_agent_that_replied() {
        let mut chat = row("a", 1., "quiet");
        assert_eq!(super::reply_label(&chat), "Last reply from Claude Code");
        chat.agent = Some("codex".into());
        assert_eq!(super::reply_label(&chat), "Last reply from Codex CLI");
    }

    #[gpui::test]
    fn show_more_cannot_replace_a_new_search(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let (v, cx) = cx.add_window_view(super::BrowserView::new);
        v.update_in(cx, |v, _, cx| {
            v.loading = false;
            v.load_soon(cx);
            let waiting = v.seq;
            v.load(true, cx);
            assert_eq!(v.seq, waiting);
            v.load(false, cx);
            let searching = v.seq;
            assert!(searching > waiting);
            v.load(true, cx);
            assert_eq!(v.seq, searching);
        });
    }

    #[gpui::test]
    fn late_rename_preserves_the_next_edit(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let (v, cx) = cx.add_window_view(super::BrowserView::new);
        v.update_in(cx, |v, _, cx| {
            let old = row("a", 1., "quiet");
            let mut next = row("b", 2., "quiet");
            next.history.push(old.clone());
            v.parts.push(vec![next.clone()]);
            v.rows.push(next.clone());
            v.sel_row = Some(next);
            v.renaming = true;
            v.renamed(&old, "", "First", cx);
            assert!(v.renaming);
            assert_eq!(v.rows[0].history[0].title.as_deref(), Some("First"));
            assert_eq!(v.parts[0][0].history[0].title.as_deref(), Some("First"));
            v.sel_row = Some(old.clone());
            v.renamed(&old, "First", "First", cx);
            assert!(v.renaming, "the text changed while saving");
            v.renamed(&old, "", "", cx);
            assert!(!v.renaming);
        });
    }

    #[test]
    fn history_keeps_a_tree_together_across_pages() {
        let raw = serde_json::json!({
            "now": 1000, "machines": [
                {"name":"a", "sessions":[{"sid":"p", "title":"Parent", "active":1}]},
                {"name":"b", "sessions":[
                    {"sid":"c", "activity":"working", "active":5, "parent":{"machine":"a","sid":"p"}},
                    {"sid":"q", "activity":"needs", "active":4, "parent":{"machine":"b","sid":"c"}},
                    {"sid":"i", "activity":"quiet", "active":3, "parent":{"machine":"a","sid":"p"}}
                ]}
            ]
        });
        let snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1000.);
        let chat = |sid: &str| {
            let (machine, at) = if sid == "p" { ("a", 1.) } else { ("b", 5.) };
            ApiBrowseRow { machine: machine.into(), ..row(sid, at, "quiet") }
        };
        for page in [
            vec![chat("q")],
            vec![chat("p")],
            vec![chat("c"), chat("q"), chat("i")],
            vec![chat("c"), chat("p")],
            vec![chat("p"), chat("c")],
        ] {
            let (heads, kids) = super::trees(page, &snap, &Default::default(), 1000.);
            assert_eq!(heads.len(), 1);
            assert_eq!(heads[0].sid, "p");
            let mut ids: Vec<_> = kids["a:p"].iter().map(|r| r.sid.as_str()).collect();
            ids.sort_unstable();
            assert_eq!(ids, ["c", "i", "q"]);
            assert_eq!(super::tree_activity(&heads[0], &kids), 5.);
            assert!(heads[0].history.is_empty());
        }
        let historical = |id: &str| {
            serde_json::from_value(serde_json::json!({
                "machine":"a", "sid":id, "parent":{"machine":"a","sid":"absent"}
            }))
            .unwrap()
        };
        let (heads, kids) = super::trees(vec![historical("one"), historical("two")], &snap, &Default::default(), 1000.);
        assert_eq!(heads.len(), 1);
        assert_eq!(kids["a:absent"].len(), 2);
        let mut child = chat("c");
        child.history.push(chat("old"));
        let (heads, kids) = super::trees(vec![child, chat("p")], &snap, &Default::default(), 1000.);
        for (selected, expected) in [("b:old", "c"), ("b:c", "c"), ("a:p", "p")] {
            assert_eq!(super::selected_thread(&heads[0], &kids["a:p"], selected).sid, expected);
        }
    }

    #[test]
    fn a_chat_that_is_not_running_is_a_quiet_chat_in_history() {
        assert!(STATES.iter().all(|(k, word)| *k != "stopped" && !word.contains("Stopped")), "no Stopped filter");
        assert_eq!(state_shown(Some("stopped")), Some("quiet"));
        assert_eq!(state_shown(Some("live")), Some("live"));
        // every state the server has is reached by some filter, so no chat drops out of all of them
        let reached: Vec<&str> = STATES.iter().flat_map(|(k, _)| states_asked(k)).flatten().collect();
        for st in ["live", "quiet", "stopped", "archived", "replaced"] {
            assert!(reached.contains(&st), "{st}");
        }
        assert_eq!(states_asked("quiet"), vec![Some("quiet"), Some("stopped")]);
        assert_eq!(states_asked(""), vec![None], "All asks once, with no state");
    }

    fn ids(rows: &[ApiBrowseRow]) -> String {
        rows.iter().map(|r| r.sid.clone()).collect::<Vec<_>>().join("")
    }

    #[test]
    fn quiet_is_two_lists_shown_as_one_newest_first() {
        let quiet = vec![row("a", 90., "quiet"), row("c", 50., "quiet")];
        let rest = vec![row("b", 70., "stopped"), row("d", 10., "stopped")];
        let (rows, total) = merged(&[quiet.clone(), rest.clone()], &[2, 2], &[true, true]);
        assert_eq!((ids(&rows).as_str(), total), ("abcd", 4));
        let (rows, total) = merged(&[Vec::new(), rest], &[0, 2], &[true, true]);
        assert_eq!((ids(&rows).as_str(), total), ("bd", 2));
        // one request (every other filter): as it came, even where the server's order is not by time
        let one = vec![row("x", 5., "live"), row("y", 9., "live")];
        let (rows, total) = merged(&[one], &[40], &[false]);
        assert_eq!((ids(&rows).as_str(), total), ("xy", 40));
    }

    #[test]
    fn a_chat_both_requests_bring_is_shown_and_counted_once() {
        // it changed state between the two requests
        let quiet = vec![row("a", 90., "quiet"), row("b", 70., "quiet")];
        let rest = vec![row("b", 70., "stopped"), row("d", 10., "stopped")];
        let (rows, total) = merged(&[quiet, rest], &[2, 2], &[true, true]);
        assert_eq!((ids(&rows).as_str(), total), ("abd", 3));
        // threads: one thread with a quiet chat and an older one that is not running comes from both requests,
        // each time under the chat that matched; the newer row stays, with the other in its history
        let mut head = row("new", 90., "quiet");
        head.history = vec![row("old", 40., "stopped")];
        let (rows, total) =
            merged(&[vec![head, row("q", 60., "quiet")], vec![row("old", 40., "stopped")]], &[9, 5], &[false, false]);
        assert_eq!(ids(&rows), "newq");
        assert_eq!(total, 13, "the totals added, less the one that came twice");
        // the same row twice in one request (the list moved between two pages)
        let (rows, _) = merged(&[vec![row("a", 9., "quiet"), row("a", 9., "quiet")]], &[2], &[true]);
        assert_eq!(ids(&rows), "a");
    }

    #[test]
    fn show_more_never_puts_newer_rows_under_older_ones() {
        // page one: quiet reaches back to 80 and has more, the other list is all here
        let quiet1 = vec![row("a", 100., "quiet"), row("b", 80., "quiet")];
        let rest = vec![row("x", 90., "stopped"), row("y", 50., "stopped"), row("z", 20., "stopped")];
        let (first, total) = merged(&[quiet1.clone(), rest.clone()], &[4, 3], &[false, true]);
        assert_eq!(ids(&first), "axb", "nothing older than quiet's oldest row yet: its next page could go above");
        assert_eq!(total, 7, "Show more still counts the rows held back");
        // page two brings quiet's 70 and 30: they land between rows, which were not on screen yet
        let quiet2 = [quiet1, vec![row("c", 70., "quiet"), row("e", 30., "quiet")]].concat();
        let (second, total) = merged(&[quiet2, rest], &[4, 3], &[true, true]);
        assert_eq!((ids(&second).as_str(), total), ("axbcyez", 7));
        assert!(ids(&second).starts_with(&ids(&first)), "only added below what was shown");
        // an empty page ends a list whose total said there was more: the count is what there is
        let (rows, total) = merged(&[vec![row("a", 9., "quiet")], Vec::new()], &[5, 0], &[true, true]);
        assert_eq!((rows.len(), total), (1, 1));
    }

    #[test]
    fn a_row_without_a_time_stays_where_the_server_put_it() {
        // the server sorts by `last`, else the file's time: with that sent, it is the row's time
        let mut by_file = row("m", 0., "quiet");
        by_file.last = None;
        by_file.mtime = Some(60.);
        let quiet = vec![row("a", 90., "quiet"), by_file, row("c", 50., "quiet")];
        assert_eq!(times(&quiet), [90., 60., 50.]);
        // with neither, it stands with the row above it, so it is not sent to the bottom or the top
        let mut bare = row("n", 0., "stopped");
        bare.last = None;
        let rest = vec![row("b", 70., "stopped"), bare, row("d", 10., "stopped")];
        assert_eq!(times(&rest), [70., 70., 10.]);
        let (rows, _) = merged(&[quiet, rest], &[3, 3], &[true, true]);
        assert_eq!(ids(&rows), "abnmcd");
    }

    #[test]
    fn a_cut_message_says_it_was_cut() {
        assert_eq!(clipped("hello", 5), "hello");
        assert_eq!(clipped("hello there", 5), "hello\u{2026}");
        assert_eq!(clipped("\u{e9}\u{e9}\u{e9}", 2), "\u{e9}\u{e9}\u{2026}");
    }

    #[test]
    fn history_shown_later_is_read_again() {
        assert!(!is_old(1000., 1010.), "flipping back and forth does not reload");
        assert!(is_old(1000., 1031.));
        assert!(is_old(0., 1000.), "never loaded");
        assert!(is_old(1000., 900.), "the clock moved back");
    }
}

#[cfg(test)]
mod answers_tests {
    use super::{Answers, KEPT};

    #[test]
    fn a_chat_is_read_again_after_an_error_or_newer_activity() {
        let mut a = Answers(vec![]);
        assert!(a.ask("studio:a", 5.));
        assert!(!a.ask("studio:a", 5.), "on its way");
        a.answer("studio:a", 5., Err("asleep".into()));
        assert_eq!(a.get("studio:a"), Some(&Err("asleep".into())));

        assert!(a.ask("studio:a", 5.), "tried again");
        assert_eq!(a.get("studio:a"), None, "reading it");
        a.answer("studio:a", 5., Ok("one"));
        assert!(!a.ask("studio:a", 5.), "nothing new");

        assert!(a.ask("studio:a", 9.), "it moved on");
        assert_eq!(a.get("studio:a"), Some(&Ok("one")), "the old one shows until then");
        a.answer("studio:a", 5., Ok("late"));
        assert_eq!(a.get("studio:a"), Some(&Ok("one")));
        a.answer("studio:a", 9., Ok("two"));
        assert_eq!(a.get("studio:a"), Some(&Ok("two")));
    }

    #[test]
    fn only_the_last_chats_are_kept() {
        let mut a = Answers(vec![]);
        for i in 0..KEPT + 1 {
            a.ask(&i.to_string(), 1.);
            a.answer(&i.to_string(), 1., Ok(i));
        }
        assert_eq!(a.0.len(), KEPT);
        assert!(a.get("0").is_none() && a.get("1").is_some());
    }

    #[gpui::test]
    fn the_same_words_and_filters_go_on_into_the_messages(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let (v, cx) = cx.add_window_view(super::BrowserView::new);
        v.update_in(cx, |v, window, cx| {
            v.machine = "studio".into();
            v.since = "7";
            v.look_for("header".into(), window, cx);
            let q = v.said.read(cx).query.clone();
            assert!(v.in_said && !v.loading);
            assert_eq!((q.text.as_str(), q.machine.as_str(), q.from.is_some()), ("header", "studio", true));
            v.show_said(false, window, cx);
            assert!(!v.in_said && v.loading, "the chats are looked for again");
        });
    }

    #[gpui::test]
    fn messages_opened_first_have_the_folders_too(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let core = crate::state::core_for_test(|path| match path.starts_with("/api/browse") {
            true => r#"{"ok":true,"total":0,"rows":[],"facets":{"folders":["~/code/site"]}}"#,
            false => r#"{"ok":true}"#,
        });
        app.update(cx, |s, _| s.core = core);
        let (v, cx) = cx.add_window_view(|window, cx| {
            let mut view = super::BrowserView::new(window, cx);
            view.look_for("header".into(), window, cx);
            view
        });
        cx.run_until_parked();
        v.read_with(cx, |v, _| {
            assert!(v.in_said && !v.loading);
            assert_eq!(v.folders, ["~/code/site"]);
        });
    }
}
