//! Private reminders shared by the board and chat windows.
//! Matching permissions have their own review and a separate button for the final answer.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight,
    Global, Hsla, InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px, relative,
};
use sb_core::todo::{self, Act, Count, Item};
use sb_core::{CoreError, Session, fmt};

use crate::state::{AppEvent, AppState};
use crate::theme::{NUM, Theme};
use crate::ui;

pub const W: f32 = 384.;
const MAX_H: f32 = 540.;
/// The room for an item's text in the list.
const TEXT_W: f32 = W - 28. - 24.;
/// In a window this narrow the button shows only the number.
pub const TIGHT: f32 = 520.;
const AGAIN: Duration = Duration::from_secs(10);

// ---------- the lists, shared by every window ----------

const CHANGED: &str = "This reminder changed. Look at it again.";

type Rev = serde_json::Value;

enum Mark {
    /// On its way. `then`: what was pressed meanwhile (Undo right after a tick).
    Going { act: Act, then: Option<(Act, Rev)> },
    /// `rev`: what the item said when it was pressed. Try again is for that, not for what it says by then.
    Failed { act: Act, rev: Rev, why: String },
    /// The agent changed the item before the tick or answer got there. The person looks again and decides.
    Changed,
}

#[derive(Default)]
struct List {
    items: Vec<Item>,
    loaded: bool,
    loading: bool,
    /// The row's counts when it was last asked for. Other ones: something changed.
    seen: Option<Count>,
    /// The row's counts when the list here last changed. The row has others: it's newer than the list.
    row: Option<Count>,
    error: Option<String>,
    again: Option<Instant>,
    marks: HashMap<String, Mark>,
    /// Moves with every change made here: a list that was asked for before one is out of date.
    epoch: u64,
}

/// One item as it shows.
#[derive(Clone)]
struct Shown {
    item: Item,
    failed: Option<String>,
    /// The agent changed it since it was first shown: what to say about that.
    changed: Option<&'static str>,
}

pub enum TodoEvent {
    /// For a screen reader: the chat, and the words.
    Say(String, String),
}

pub struct Todos {
    scope_id: String,
    core: std::sync::Arc<sb_core::Core>,
    app: Entity<AppState>,
    lists: HashMap<String, List>,
    pruned_at: Option<f64>,
    // A short-lived navigation request, shared by the board and the tab at this home.
    jump: RefCell<Option<(Item, Instant)>>,
}

impl EventEmitter<TodoEvent> for Todos {}

struct Shared(Entity<AppState>, RefCell<HashMap<String, Entity<Todos>>>);
impl Global for Shared {}

impl Todos {
    pub fn of(app: &Entity<AppState>, cx: &mut App) -> Entity<Todos> {
        let scope_id = app.read(cx).chat_home();
        if cx.try_global::<Shared>().is_none() {
            cx.set_global(Shared(app.clone(), RefCell::default()));
        }
        if let Some(saved) = cx.global::<Shared>().1.borrow().get(&scope_id) {
            return saved.clone();
        }
        let core = app.read(cx).page_core.clone();
        let app = app.clone();
        let t = cx.new(|_| Todos {
            app,
            core,
            scope_id: scope_id.clone(),
            lists: HashMap::new(),
            pruned_at: None,
            jump: RefCell::new(None),
        });
        cx.global::<Shared>().1.borrow_mut().insert(scope_id, t.clone());
        t
    }

    /// Reads the lists of these chats again where the board says they changed.
    fn look(&mut self, keys: &[String], cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if app.chat_home() != self.scope_id {
            return;
        }
        let snap = &app.snap;
        // Right after a change of home the board is still empty: that says nothing about the lists kept here.
        if !snap.machines.is_empty() && self.pruned_at != Some(snap.fetched_at) && !self.lists.is_empty() {
            self.pruned_at = Some(snap.fetched_at);
            // A vanished row never appears in keys again. Keep requests until their callbacks run.
            let live: HashSet<_> = snap
                .machines
                .iter()
                .flat_map(|m| &m.sessions)
                .filter(|s| s.todo.is_some())
                .map(|s| s.key.as_str())
                .collect();
            self.lists.retain(|key, l| {
                live.contains(key.as_str()) || l.loading || l.marks.values().any(|m| matches!(m, Mark::Going { .. }))
            });
        }
        for k in keys {
            let Some(now) = self.app.read(cx).snap.session(k).map(|s| s.todo.clone()) else { continue };
            if now.is_none() && !self.lists.contains_key(k) {
                continue;
            }
            let l = self.lists.entry(k.clone()).or_default();
            if l.loading {
                continue;
            }
            match now {
                // (`seen` alone doesn't say it: after a load that failed there is none, and the old items are still here)
                None if l.seen.is_some() || l.error.is_some() || !l.items.is_empty() => {
                    l.seen = None;
                    self.took(k, Vec::new(), cx)
                }
                Some(c) if l.seen.as_ref() != Some(&c) && l.again.is_none_or(|t| t <= Instant::now()) => {
                    self.load(k.clone(), c, cx)
                }
                _ => {}
            }
        }
    }

    fn load(&mut self, key: String, at: Count, cx: &mut Context<Self>) {
        let Some((m, sid)) = split(&key) else { return };
        let l = self.lists.entry(key.clone()).or_default();
        (l.loading, l.seen) = (true, Some(at));
        let epoch = l.epoch;
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.todo(&m, &sid) }).await;
            let failed = res.is_err();
            let _ = this.update(cx, |s, cx| s.loaded(&key, epoch, res, cx));
            if failed {
                cx.background_executor().timer(AGAIN).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn loaded(&mut self, key: &str, epoch: u64, res: Result<todo::ApiList, CoreError>, cx: &mut Context<Self>) {
        let Some(l) = self.lists.get_mut(key) else { return };
        l.loading = false;
        match res {
            // something was ticked while this was on its way
            Ok(_) if l.epoch != epoch => l.seen = None,
            Ok(r) => {
                let items = r.items.iter().filter_map(|i| Item::from_api(key, i)).collect();
                self.took(key, items, cx);
            }
            Err(e) => (l.seen, l.again, l.error) = (None, Some(Instant::now() + AGAIN), Some(e.to_string())),
        }
        cx.notify();
    }

    fn took(&mut self, key: &str, items: Vec<Item>, cx: &mut Context<Self>) {
        let row = self.row(key, cx);
        let Some(l) = self.lists.get_mut(key) else { return };
        l.row = row;
        let mut say = Vec::new();
        for old in l.items.iter().filter(|i| i.open()) {
            let now = items.iter().find(|i| i.id == old.id);
            if matches!(l.marks.get(&old.id), Some(Mark::Going { .. })) {
                continue;
            }
            if let Some(now) = now.filter(|i| i.open()) {
                if now.rev != old.rev {
                    l.marks.insert(old.id.clone(), Mark::Changed);
                    say.push(format!("{CHANGED} {}", now.text));
                }
                continue;
            }
            l.marks.remove(&old.id);
        }
        (l.items, l.loaded, l.error, l.again) = (items, true, None, None);
        for s in say {
            cx.emit(TodoEvent::Say(key.to_string(), s));
        }
        cx.notify();
    }

    fn shown(&self, key: &str) -> Vec<Shown> {
        let Some(l) = self.lists.get(key) else { return Vec::new() };
        let mut out = Vec::new();
        for i in &l.items {
            let mark = l.marks.get(&i.id);
            let (item, failed) = match mark {
                Some(Mark::Going { act, then }) => (i.after(then.as_ref().map_or(act, |(a, _)| a)), None),
                Some(Mark::Failed { why, .. }) => (i.clone(), Some(why.clone())),
                Some(Mark::Changed) | None => (i.clone(), None),
            };
            let changed = matches!(mark, Some(Mark::Changed)).then_some(CHANGED);
            if item.open() {
                out.push(Shown { item, failed, changed });
            }
        }
        out
    }

    /// The counts of one chat, with what was pressed here a moment ago.
    /// Every number on the board and in a chat comes from here, so they always agree.
    fn count(&self, key: &str, cx: &App) -> Count {
        self.row_count(key, self.row(key, cx))
    }

    fn row_count(&self, key: &str, row: Option<Count>) -> Count {
        if let Some(l) = self.lists.get(key).filter(|l| l.loaded && (l.row == row || self.saving(key))) {
            // Both possible actions close the reminder. Counting needs no copies of text or commands.
            if l.marks.is_empty() {
                return todo::count(&l.items);
            }
            let open =
                l.items.iter().filter(|i| i.open() && !matches!(l.marks.get(&i.id), Some(Mark::Going { .. }))).count();
            return Count { open: open as u32, ..Count::default() };
        }
        row.unwrap_or_default()
    }

    fn row(&self, key: &str, cx: &App) -> Option<Count> {
        if self.app.read(cx).chat_home() != self.scope_id {
            return None;
        }
        self.app.read(cx).snap.session(key).and_then(|s| s.todo.clone())
    }

    #[cfg(test)]
    fn act(&mut self, key: &str, id: &str, act: Act, cx: &mut Context<Self>) {
        let seen = self.lists.get(key).and_then(|l| l.items.iter().find(|i| i.id == id)).map(|i| i.rev.clone());
        self.act_on(key, id, act, seen.unwrap_or_default(), cx);
    }

    fn act_on(&mut self, key: &str, id: &str, act: Act, rev: Rev, cx: &mut Context<Self>) {
        // A click can arrive after switching back to an older server at this address.
        if !self.app.read(cx).snap.features.iter().any(|f| f == "private_todo") {
            return;
        }
        let Some((m, sid)) = split(key) else { return };
        let Some(l) = self.lists.get_mut(key) else { return };
        cx.notify();
        if let Some(Mark::Going { then, .. }) = l.marks.get_mut(id) {
            *then = Some((act, rev));
            return;
        }
        l.marks.insert(id.to_string(), Mark::Going { act: act.clone(), then: None });
        let core = self.core.clone();
        let (k, i, a, r) = (key.to_string(), id.to_string(), act.clone(), rev.clone());
        cx.spawn(async move |this, cx| {
            let i2 = i.clone();
            let res = cx.background_executor().spawn(async move { core.todo_act(&m, &sid, &i2, &a, &r) }).await;
            let _ = this.update(cx, |s, cx| s.acted(&k, &i, (act, rev), res, cx));
        })
        .detach();
    }

    fn acted(
        &mut self,
        key: &str,
        id: &str,
        (act, rev): (Act, Rev),
        res: Result<todo::ApiDone, CoreError>,
        cx: &mut Context<Self>,
    ) {
        let row = self.row(key, cx);
        let Some(l) = self.lists.get_mut(key) else { return };
        l.row = row;
        cx.notify();
        l.epoch += 1;
        let then = match l.marks.remove(id) {
            Some(Mark::Going { then, .. }) => then,
            _ => None,
        };
        let say = match res {
            Ok(done) if done.changed => {
                let now = done.item.and_then(|d| Item::from_api(key, &d));
                l.seen = None;
                if let (Some(now), Some(i)) = (now, l.items.iter_mut().find(|i| i.id == id)) {
                    *i = now;
                }
                l.marks.insert(id.to_string(), Mark::Changed);
                return cx.emit(TodoEvent::Say(key.to_string(), CHANGED.into()));
            }
            Ok(done) => {
                if let Some(i) = l.items.iter_mut().find(|i| i.id == id) {
                    *i = done.item.and_then(|d| Item::from_api(key, &d)).unwrap_or_else(|| i.after(&act));
                }
                let left = todo::left(self.count(key, cx).open);
                match &act {
                    Act::Done => format!("Done. {left}"),
                    Act::Dismiss => format!("Dismissed. {left}"),
                }
            }
            Err(CoreError::Server { status: 404 | 409, .. }) => {
                // somebody else was first: the list says what it is now
                l.seen = None;
                return cx.emit(TodoEvent::Say(key.to_string(), "This changed on another device.".into()));
            }
            Err(e) => {
                let why = format!("Not saved. {e}");
                l.marks.insert(id.to_string(), Mark::Failed { act, rev, why: why.clone() });
                return cx.emit(TodoEvent::Say(key.to_string(), why));
            }
        };
        cx.emit(TodoEvent::Say(key.to_string(), say));
        if let Some((next, rev)) = then {
            self.act_on(key, id, next, rev, cx);
        }
    }

    fn again(&mut self, key: &str, id: &str, cx: &mut Context<Self>) {
        if let Some(Mark::Failed { act, rev, .. }) = self.lists.get_mut(key).and_then(|l| l.marks.remove(id)) {
            self.act_on(key, id, act, rev, cx);
        }
    }

    fn saving(&self, key: &str) -> bool {
        self.lists.get(key).is_some_and(|l| l.marks.values().any(|m| matches!(m, Mark::Going { .. })))
    }
}

fn split(key: &str) -> Option<(String, String)> {
    key.split_once(':').map(|(m, s)| (m.to_string(), s.to_string()))
}

fn who(it: &Item) -> String {
    format!("{}/{}", it.key, it.id)
}

// ---------- the button, the list and the line ----------

#[derive(Clone, PartialEq)]
pub enum Scope {
    /// One chat, with what its sub-chats ask for.
    Chat(String),
    /// Every chat on the board.
    All,
}

/// What a button stands for: the item, what it said, and whether it's open.
type Drawn = (String, Rev, bool);

/// Something the keys can reach in the list: its name, and the item it belongs to.
type Stop = (String, Option<usize>);

pub struct ForYou {
    review: Vec<sb_core::api::PermissionReview>,
    review_home: Option<String>,
    selected: HashSet<String>,
    receipts: HashMap<String, String>,
    app: Entity<AppState>,
    todos: Entity<Todos>,
    scope: Option<Scope>,
    /// The terminal's own colors, for what sits on its bar.
    bar: Option<Theme>,
    open: bool,
    /// Asked for from elsewhere: it opens on the next frame.
    opening: bool,
    before: Option<FocusHandle>,
    /// The chat itself: its terminal, or the box its messages are typed in.
    pub home: Option<FocusHandle>,
    /// Its tab shows a sleeping chat, and knows best where the keyboard goes from here.
    pub asleep: bool,
    /// The tab asks something itself: the line isn't there meanwhile.
    pub hushed: bool,
    shut: Option<Instant>,
    focus: FocusHandle,
    line_focus: FocusHandle,
    scroll: ScrollHandle,
    handles: RefCell<HashMap<String, FocusHandle>>,
    /// Top to bottom, as the last frame had them.
    stops: RefCell<Vec<Stop>>,
    /// The stop to go to once it's there. "": the first item. "l-": the line's next thing to press.
    go: Option<String>,
    /// The stop that has the keys, as of the last frame.
    at: Option<Stop>,
    /// Long ones that show whole.
    full: HashSet<String>,
    copied: Option<String>,
    reply: Option<(Item, String, String)>,
    reply_request: u64,
    said: (usize, String),
    /// What the buttons of the line and of the list are for: when that changes, a press may be meant for what was there.
    line_for: ui::Quiet<Vec<Drawn>>,
    list_for: ui::Quiet<Vec<Drawn>>,
    _subs: [Subscription; 3],
}

fn selected_rows(
    rows: &[sb_core::api::PermissionReview],
    mut selected: HashSet<String>,
) -> Vec<sb_core::api::PermissionReview> {
    rows.iter().filter(|r| selected.remove(&review_key(r))).cloned().collect()
}

#[test]
fn only_selected_questions_get_one_answer() {
    let mut rows: Vec<_> = (0..5)
        .map(|n| sb_core::api::PermissionReview {
            machine: "desk".into(),
            sid: n.to_string(),
            id: format!("q{n}"),
            title: "Build".into(),
            command: "make test".into(),
            folder: "/project".into(),
            review: "scope".into(),
        })
        .collect();
    let mut picked: HashSet<_> = rows.iter().take(3).map(review_key).collect();
    picked.remove(&review_key(&rows[1]));
    let mut replacement = rows[0].clone();
    replacement.command.push_str(" --all");
    let mut elsewhere = rows[2].clone();
    elsewhere.folder.push_str("/other");
    let mut new = rows[0].clone();
    new.id = "incoming".into();
    assert!(selected_rows(&[replacement, elsewhere, new], picked.clone()).is_empty());
    rows.push(rows[0].clone());
    assert_eq!(selected_rows(&rows, picked), vec![rows[0].clone(), rows[2].clone()]);
}

fn review_control(row: &sb_core::api::PermissionReview) -> String {
    format!("{:?}", (&row.machine, &row.sid, &row.id, &row.review))
}

fn review_key(row: &sb_core::api::PermissionReview) -> String {
    format!("{:?}", (&row.machine, &row.sid, &row.id, &row.review, &row.command, &row.folder))
}

impl ForYou {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> ForYou {
        let todos = Todos::of(&app, cx);
        let subs = [
            cx.observe(&app, |s: &mut ForYou, _, cx| {
                if s.todos.read(cx).scope_id != s.app.read(cx).chat_home() {
                    // Old loads and receipts finish on their original entity. Retire controls for that home.
                    let mut next = ForYou::new(s.app.clone(), cx);
                    next.reply_request = s.reply_request;
                    next.scope = s.scope.take();
                    next.bar = s.bar.take();
                    next.home = s.home.take();
                    next.asleep = s.asleep;
                    next.hushed = s.hushed;
                    *s = next;
                }
                cx.notify();
            }),
            cx.observe(&todos, |_, _, cx| cx.notify()),
            cx.subscribe(&todos, |s: &mut ForYou, _, ev: &TodoEvent, cx| {
                let TodoEvent::Say(key, text) = ev;
                if s.keys(cx).contains(key) {
                    s.say(text.clone(), cx);
                }
            }),
        ];
        ForYou {
            review: Vec::new(),
            review_home: None,
            selected: HashSet::new(),
            receipts: HashMap::new(),
            app,
            todos,
            scope: None,
            bar: None,
            open: false,
            opening: false,
            before: None,
            home: None,
            asleep: false,
            hushed: false,
            shut: None,
            focus: cx.focus_handle(),
            line_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            handles: RefCell::default(),
            stops: RefCell::default(),
            go: None,
            at: None,
            full: HashSet::new(),
            copied: None,
            reply: None,
            reply_request: 0,
            said: (0, String::new()),
            line_for: Default::default(),
            list_for: Default::default(),
            _subs: subs,
        }
    }

    pub fn set(&mut self, scope: Option<Scope>, bar: Option<Theme>) {
        if self.scope != scope {
            self.scope = scope;
            self.reply = None;
            self.open = false;
            self.full.clear();
            self.handles.borrow_mut().clear();
            self.said.1.clear();
        }
        self.bar = bar;
    }

    /// The keyboard is in the open list or in the line.
    pub fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.open && self.focus.contains_focused(window, cx) || self.line_focus.contains_focused(window, cx)
    }

    /// Whether a chat is asleep.
    fn is_asleep(&self, key: &str, cx: &App) -> bool {
        self.app.read(cx).snap.session(key).is_some_and(|s| !s.alive && !s.is_acp())
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The button is there.
    pub fn shows(&self, cx: &App) -> bool {
        self.open || self.count(cx).any()
    }

    /// The keyboard is in the line.
    pub fn in_line(&self, window: &Window, cx: &App) -> bool {
        self.line_focus.contains_focused(window, cx)
    }

    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.said = (self.said.0 + 1, text);
        cx.notify();
    }

    /// The chats it shows: itself and its sub-chats, or all of them.
    fn keys(&self, cx: &App) -> Vec<String> {
        let snap = &self.app.read(cx).snap;
        if !snap.features.iter().any(|f| f == "private_todo") {
            return Vec::new();
        }
        let Some(scope) = &self.scope else { return Vec::new() };
        let mut has: Vec<_> = snap
            .machines
            .iter()
            .flat_map(|m| &m.sessions)
            .filter(|s| {
                s.todo.is_some()
                    && match scope {
                        Scope::All => true,
                        Scope::Chat(k) => s.key != *k && s.parent.as_ref() == Some(k),
                    }
            })
            .collect();
        has.sort_by(|a, b| b.active.total_cmp(&a.active));
        let keys = has.into_iter().map(|s| s.key.clone());
        match scope {
            Scope::All => keys.collect(),
            Scope::Chat(k) => std::iter::once(k.clone()).chain(keys).collect(),
        }
    }

    /// The button in words, also when only the number fits on it. A chat's number has its sub-chats' in it, which have
    /// their own on the board: this says so.
    fn name(&self, n: &Count, cx: &App) -> String {
        let name = todo::button_name(n, self.scope == Some(Scope::All));
        let own = match &self.scope {
            Some(Scope::Chat(k)) => self.todos.read(cx).count(k, cx).open,
            _ => n.open,
        };
        match n.open - own.min(n.open) {
            0 => name,
            1 => format!("{name}, 1 from a sub-chat"),
            subs => format!("{name}, {subs} from sub-chats"),
        }
    }

    fn count(&self, cx: &App) -> Count {
        let t = self.todos.read(cx);
        let mut n = self.keys(cx).iter().fold(Count::default(), |n, k| n.plus(&t.count(k, cx)));
        if self.scope == Some(Scope::All) {
            let count = self.app.read(cx).snap.matching.iter().map(|rows| rows.len() as u32).sum::<u32>();
            n.open += count;
            n.blocking += count;
        }
        n
    }

    /// Opens it on the next frame, from a click elsewhere (a chat's count on the board).
    pub fn open_soon(&mut self, cx: &mut Context<Self>) {
        self.opening = true;
        cx.notify();
    }

    pub fn opens_soon(&self) -> bool {
        self.opening
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.before = self.home.clone().filter(|_| self.asleep).or_else(|| window.focused(cx));
        }
        self.review.clear();
        self.selected.clear();
        self.receipts.clear();
        self.review_home = None;
        self.open = true;
        self.go = Some(String::new());
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        self.reply = None;
        self.selected.clear();
        (self.go, self.at) = (None, None);
        self.full.clear();
        self.handles.borrow_mut().retain(|id, _| id.starts_with("l-"));
        self.review.clear();
        self.receipts.clear();
        self.review_home = None;
        if let Some(f) = self.before.take() {
            f.focus(window, cx);
        }
        cx.notify();
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx)
        } else if self.count(cx).any() {
            self.show(window, cx)
        } else {
            self.say("No reminders in this chat.".into(), cx)
        }
    }

    fn handle(&self, id: &str, cx: &App) -> FocusHandle {
        self.handles.borrow_mut().entry(id.to_string()).or_insert_with(|| cx.focus_handle()).clone()
    }

    /// Makes `el` a button the keys can reach. `at`: the item it belongs to. (The line's own aren't in the list.)
    fn stop(&self, el: Stateful<Div>, id: &str, at: Option<usize>, cx: &App) -> Stateful<Div> {
        if !id.starts_with("l-") {
            self.stops.borrow_mut().push((id.to_string(), at));
        }
        el.track_focus(&self.handle(id, cx)).role(Role::Button)
    }

    /// The next stop (Tab), or the next item (the arrows).
    fn walk(&mut self, by: isize, items: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = {
            let stops = self.stops.borrow();
            let at = self.at.as_ref().and_then(|(id, _)| stops.iter().position(|(s, _)| s == id));
            next_stop(&stops, at, by, items)
        };
        if let Some(next) = next {
            self.focus_on(&next, window, cx);
        }
    }

    fn focus_on(&mut self, stop: &Stop, window: &mut Window, cx: &mut Context<Self>) {
        self.handle(&stop.0, cx).focus(window, cx);
        self.at = Some(stop.clone());
        if let Some(i) = stop.1 {
            self.scroll.scroll_to_item(i);
        }
        cx.notify();
    }

    /// Moves the keys after a frame: to where something asked for them, or, when what had them is gone, to the
    /// nearest thing of the same item.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops.borrow().clone();
        match self.go.take() {
            Some(go) => {
                // (never something that's ticked: Enter would take that back)
                let open: Vec<bool> = self.groups(cx).iter().flat_map(|(_, l)| l).map(|s| s.item.open()).collect();
                let on = |i: &usize| open.get(*i).copied().unwrap_or(true);
                let first = || {
                    let it = stops.iter().find(|(s, i)| i.as_ref().is_some_and(on) && !s.starts_with("go:"));
                    it.or_else(|| stops.iter().find(|(s, _)| s == "send"))
                };
                match if go.is_empty() { first() } else { stops.iter().find(|(s, _)| *s == go) } {
                    Some(s) => self.focus_on(s, window, cx),
                    None if self.open => self.go = Some(go).filter(|g| g.is_empty() && open.is_empty()), // (it's on its way)
                    None => {}
                }
            }
            None => {
                if let Some((id, item)) = self.at.clone()
                    && self.open
                    && !stops.iter().any(|(s, _)| *s == id)
                    && self.handle(&id, cx).is_focused(window)
                    && let Some(to) = stops.iter().find(|(_, i)| *i == item).or(stops.last())
                {
                    self.focus_on(to, window, cx);
                }
            }
        }
        self.at = stops.into_iter().find(|(s, _)| self.handle(s, cx).is_focused(window));
    }

    /// `rev`: that of the item as it was drawn, or as it was when its answer was begun.
    fn act(
        &mut self,
        (key, id, rev): (&str, &str, Rev),
        act: Act,
        _line: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus.contains_focused(window, cx) {
            self.go = Some(String::new());
        }
        self.todos.update(cx, |t, cx| t.act_on(key, id, act, rev, cx));
    }

    fn dead(&self, line: bool, ev: Option<&ClickEvent>) -> bool {
        if line { self.line_for.dead(ev) } else { self.list_for.dead(ev) }
    }

    /// The keyboard is in the open list when this has it.
    pub fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// A question in front of it is gone, and the keyboard is back here: a quick second Enter was for that one.
    pub fn pause(&mut self) {
        self.line_for.pause();
        self.list_for.pause();
    }

    /// Tests: these are in the list.
    #[cfg(test)]
    pub(crate) fn fill(&mut self, key: &str, items: serde_json::Value, cx: &mut Context<Self>) {
        let l = serde_json::from_value(serde_json::json!({ "items": items })).unwrap();
        self.todos.update(cx, |t, cx| {
            let row = t.row(key, cx);
            let of = t.lists.entry(key.to_string()).or_default();
            of.seen = row; // (it asks nobody for them)
            let epoch = of.epoch;
            t.loaded(key, epoch, Ok(l), cx)
        });
    }

    /// Tests: nothing waits anymore.
    #[cfg(test)]
    pub(crate) fn wake(&mut self) {
        self.line_for.wake();
        self.list_for.wake();
    }

    /// Tests: moves with every press that went out and came back.
    #[cfg(test)]
    pub(crate) fn went(&self, key: &str, cx: &App) -> u64 {
        self.todos.read(cx).lists[key].epoch
    }

    /// What a press on a button of the line or of the list does. Every one goes through here, so none can answer what
    /// has only just come up under it.
    fn press(
        &self,
        line: bool,
        cx: &Context<Self>,
        does: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let scope = self.todos.read(cx).scope_id.clone();
        cx.listener(move |this, ev: &ClickEvent, window, cx| {
            if scope == this.app.read(cx).chat_home() && !this.dead(line, Some(ev)) {
                does(this, window, cx)
            }
        })
    }

    fn copy(&mut self, id: String, text: String, say: &str, cx: &mut Context<Self>) {
        crate::state::copy_text(cx, text);
        self.copied = Some(id.clone());
        self.say(say.to_string(), cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |s, cx| {
                if s.copied.as_ref() == Some(&id) {
                    s.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_reply(&mut self, item: Item, cx: &mut Context<Self>) {
        if self.reply.as_ref().is_some_and(|(shown, _, _)| shown == &item) {
            self.reply = None;
            cx.notify();
            return;
        }
        let (Some(source), Some(id)) = (item.source.clone(), item.reply.clone()) else { return };
        let core = self.todos.read(cx).core.clone();
        let home = self.todos.read(cx).scope_id.clone();
        self.reply_request += 1;
        let request = self.reply_request;
        self.reply = Some((item.clone(), home.clone(), "Loading reply…".into()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move {
                    let page = core.transcript_from(&source.machine, &source.sid, "at", source.at).ok()?;
                    source.read(&id, &page)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.app.read(cx).chat_home() == home
                    && s.reply_request == request
                    && let Some((shown, from, value)) = &mut s.reply
                    && *shown == item
                    && *from == home
                {
                    *value = text.unwrap_or_else(|| "Couldn’t load the original reply. Close it and try again.".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn reminder_target(&self, key: &str, page: &sb_core::talk::Page, cx: &App) -> Option<Result<usize, ()>> {
        let mut jump = self.todos.read(cx).jump.borrow_mut();
        let (item, when) = jump.as_ref()?;
        if when.elapsed() > Duration::from_secs(30) {
            *jump = None;
            return None;
        }
        if item.key != key || page.after().is_none() {
            return None;
        }
        if let Some(source) = &item.source {
            if format!("{}:{}", source.machine, source.sid) != key {
                *jump = None;
                return None;
            }
            if page.before().is_some_and(|start| source.at < start) {
                return Some(Err(()));
            }
        }
        let row = page.reminder_row(item.reply.as_deref()?, item.source.as_ref());
        *jump = None;
        row.map(Ok)
    }

    fn go_to(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.before = None;
        self.close(window, cx);
        self.app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key, resume: false }));
    }

    fn title(&self, key: &str, cx: &App) -> String {
        self.app.read(cx).snap.session(key).map(|s| s.topic.clone()).unwrap_or_default()
    }

    // ---------- drawing ----------

    /// Copy a command or inspect the source and link.
    fn controls(&self, t: &Theme, it: &Item, at: Option<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let line = at.is_none();
        let who = who(it);
        let pre = if line { "l-" } else { "" };
        let edge = if line { t.faint } else { t.line2 };
        let base = |id: &str| {
            // (a ground of its own, or the focus ring would fill it)
            ui::line_btn(t, SharedString::from(id.to_string()), 28.)
                .shadow(vec![Theme::ring(edge)])
                .bg(t.panel)
                .font_weight(FontWeight::SEMIBOLD)
        };
        let btn = |id: &str, name: String| self.stop(base(id), id, at, cx).aria_label(name);
        let mut out: Vec<AnyElement> = Vec::new();
        if let Some(c) = &it.command {
            // the line has room for a short one; the list shows every one whole
            let short = c.chars().count() <= 44 && !c.contains('\n');
            if line && (!short || it.no_copy.is_some()) {
                out.push(
                    btn("l-command", "See the command in the list".into())
                        .child("See the command")
                        .on_click(self.press(line, cx, move |this, window, cx| this.show(window, cx)))
                        .into_any_element(),
                );
            } else if it.no_copy.is_none() {
                let id = format!("{pre}copy:{who}");
                let done = self.copied.as_ref() == Some(&id);
                if line {
                    out.push(
                        div()
                            .flex_none()
                            .h(crate::ui::font(28.))
                            .px(px(9.))
                            .flex()
                            .items_center()
                            .rounded(px(ui::R_CTRL))
                            .bg(t.bg)
                            .font_family(NUM)
                            .text_size(crate::ui::font(12.))
                            .text_color(t.ink2)
                            .child(c.clone())
                            .into_any_element(),
                    );
                }
                let c = c.clone();
                out.push(
                    btn(&id, format!("Copy the command: {c}"))
                        .child(ui::icon(if done { "check" } else { "copy" }, 13., t.dim))
                        .child(if done { "Copied" } else { "Copy" })
                        .on_click(self.press(line, cx, move |this, _, cx| {
                            this.copy(id.clone(), c.clone(), "Copied. Nothing has run.", cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        if !line && it.source.is_some() && it.reply.is_some() {
            let item = it.clone();
            let label =
                if self.reply.as_ref().is_some_and(|(shown, _, _)| shown == it) { "Hide reply" } else { "Show reply" };
            out.push(
                btn(&format!("reply:{who}"), label.into())
                    .child(label)
                    .on_click(self.press(false, cx, move |this, _, cx| this.show_reply(item.clone(), cx)))
                    .into_any_element(),
            );
        }
        if let Some(l) = &it.link {
            let url = l.url.clone();
            out.push(
                btn(&format!("{pre}link:{who}"), format!("Open {}", l.shown))
                    .max_w_full()
                    .flex_shrink(1.)
                    .min_w_0()
                    .child(ui::icon("link", 13., t.dim).flex_none())
                    .child(ui::line(format!("Open {}", if line { l.short(30) } else { l.label(38) })))
                    .tooltip(ui::tip_text(l.url.clone()))
                    .on_click(self.press(line, cx, move |_, _, cx| crate::state::open_link(cx, &url)))
                    .into_any_element(),
            );
        }
        out
    }

    /// Tick a reminder as done.
    fn mark(&self, t: &Theme, s: &Shown, at: Option<usize>, cx: &Context<Self>) -> AnyElement {
        let it = &s.item;
        let on = !it.open();
        let id = format!("{}box:{}", if at.is_none() { "l-" } else { "" }, who(it));
        let (k, i, rev, line) = (it.key.clone(), it.id.clone(), it.rev.clone(), at.is_none());
        let fill = if t.dark { t.bg2 } else { t.panel };
        // (14 px to look at, 24 to hit)
        self.stop(ui::focusable_flat(div().id(SharedString::from(id.clone())), t), &id, at, cx)
            .role(Role::CheckBox)
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .aria_label(it.text.clone())
            .flex_none()
            .size(px(24.))
            .m(px(-5.))
            .when(!line, |d| d.mt(px(-2.)))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(ui::R_ITEM))
            .cursor_pointer()
            .child(ui::check_mark(t, on, false).when(!on, |d| d.shadow(vec![Theme::ring(t.dim)]).bg(fill)))
            .on_click(self.press(line, cx, move |this, window, cx| {
                let act = Act::Done;
                this.act((&k, &i, rev.clone()), act, line, window, cx)
            }))
            .into_any_element()
    }

    /// A quiet button in an item.
    #[allow(clippy::too_many_arguments)]
    fn quiet(
        &self,
        t: &Theme,
        id: String,
        name: String,
        label: &str,
        ic: Option<&str>,
        at: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let b = ui::ghost(t, SharedString::from(id.clone()), Some(label), ic);
        self.stop(b, &id, Some(at), cx).aria_label(name)
    }

    fn row(&self, t: &Theme, s: &Shown, at: usize, of: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        let it = &s.item;
        let who = who(it);
        let k = it.key.clone();
        let mark = self.mark(t, s, Some(at), cx);
        let live = it.open();
        let long = live && lines(&it.text, 13.5, TEXT_W, window) > 3;
        let whole = self.full.contains(&who);
        let mut col = div().flex_1().min_w_0().flex().flex_col().child(
            ui::wrap(it.text.clone())
                .text_size(crate::ui::font(13.5))
                .line_height(relative(1.45))
                .text_color(if live { t.ink } else { t.dim })
                .when(long && !whole, |d| d.line_clamp(3).text_ellipsis()),
        );
        if long {
            let id = format!("full:{who}");
            let w = who.clone();
            let b = ui::link(t, SharedString::from(id.clone()), if whole { "Show less" } else { "Read all" });
            col = col.child(
                div().mt(px(2.)).flex().child(
                    self.stop(b, &id, Some(at), cx)
                        .aria_expanded(whole)
                        .text_size(crate::ui::font(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(self.press(false, cx, move |this, _, cx| {
                            if !this.full.remove(&w) {
                                this.full.insert(w.clone());
                            }
                            cx.notify();
                        })),
                ),
            );
        }
        if live {
            let name = self.title(&it.key, cx);
            let name = if name.is_empty() { it.key.clone() } else { name };
            let id = format!("sub:{who}");
            let reminder = it.clone();
            let (k, ink) = (k.clone(), t.ink2);
            let b = ui::focusable_flat(div().id(SharedString::from(id.clone())), t);
            col = col.child(
                div().flex().child(
                    self.stop(b, &id, Some(at), cx)
                        .aria_label(format!("Open {name}"))
                        .min_w_0()
                        .rounded(px(ui::R_MIN))
                        .cursor_pointer()
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim)
                        .hover(move |d| d.text_color(ink))
                        .child(ui::line(format!("Open {name}")))
                        .on_click(self.press(false, cx, move |this, window, cx| {
                            let jump = reminder.reply.as_ref().map(|_| (reminder.clone(), Instant::now()));
                            this.todos.read(cx).jump.replace(jump);
                            this.go_to(k.clone(), window, cx)
                        })),
                ),
            );
        }
        if live {
            col = self.open_row(t, s, at, col, cx);
        }
        div()
            .id(SharedString::from(format!("item:{who}")))
            .role(Role::ListItem)
            .aria_position_in_set(at + 1)
            .aria_size_of_set(of)
            .pt(px(10.))
            .px(px(14.))
            .pb(px(7.))
            .flex()
            .items_start()
            .gap(px(10.))
            .child(mark)
            .child(col)
            .into_any_element()
    }

    /// An open item under its text.
    fn open_row(&self, t: &Theme, s: &Shown, at: usize, col: Div, cx: &Context<Self>) -> Div {
        let it = &s.item;
        let who = who(it);
        let (k, i, rev) = (it.key.clone(), it.id.clone(), it.rev.clone());
        let ctl = self.controls(t, it, Some(at), cx);
        let failed = s.failed.as_ref().map(|why| {
            let (k, i) = (k.clone(), i.clone());
            let again =
                self.quiet(t, format!("again:{who}"), format!("Try again, {}", it.text), "Try again", None, at, cx);
            div()
                .mt(px(6.))
                .flex()
                .items_start()
                .gap(px(6.))
                .child(small(t, why.clone()).flex_1().text_color(t.bad))
                .child(again.mt(px(-3.)).text_color(t.ink).font_weight(FontWeight::SEMIBOLD).on_click(self.press(
                    false,
                    cx,
                    move |this, _, cx| this.todos.update(cx, |t, cx| t.again(&k, &i, cx)),
                )))
        });
        let dismiss = self.quiet(t, format!("drop:{who}"), format!("Remove, {}", it.text), "Remove", None, at, cx);
        let done = self.quiet(t, format!("done:{who}"), format!("Done, {}", it.text), "Done", None, at, cx);
        let target = (k.clone(), i.clone(), rev.clone());
        col.children(it.command.as_ref().map(|c| {
            div()
                .id(SharedString::from(format!("cmd:{who}")))
                .mt(px(7.))
                .max_h(px(150.))
                .overflow_y_scroll()
                .px(px(9.))
                .py(px(6.))
                .rounded(px(ui::R_CTRL))
                .bg(t.bg)
                .font_family(NUM)
                .text_size(crate::ui::font(12.))
                .line_height(relative(1.5))
                .text_color(t.ink2)
                .child(ui::wrap(c.trim_end().to_string()))
        }))
        .when(
            it.command.as_ref().is_some_and(|c| c.lines().map(|l| 1 + l.chars().count() / 44).sum::<usize>() > 7),
            |d| d.child(small(t, "Scroll to read the full command before copying it.").mt(px(4.))),
        )
        .children(it.no_copy.map(|why| small(t, why).mt(px(4.))))
        .when(!ctl.is_empty(), |d| {
            d.child(div().mt(px(8.)).flex().flex_wrap().items_center().gap(px(6.)).children(ctl))
        })
        .children(self.reply.as_ref().filter(|(shown, _, _)| shown == it).map(|(_, _, text)| {
            div()
                .id(SharedString::from(format!("original:{who}")))
                .mt(px(7.))
                .max_h(px(200.))
                .overflow_y_scroll()
                .p(px(9.))
                .rounded(px(ui::R_CTRL))
                .bg(t.bg)
                .text_size(crate::ui::font(13.))
                .text_color(t.ink2)
                .child(ui::wrap(text.clone()))
        }))
        .children(s.changed.map(|say| small(t, say).mt(px(6.)).text_color(t.need)))
        .children(failed)
        .child(
            div()
                .mt(px(3.))
                .mr(px(-6.))
                .flex()
                .items_center()
                .text_size(crate::ui::font(12.))
                .text_color(t.dim)
                .when(it.at > 0., |d| d.child(fmt::time(it.at)))
                .child(done.on_click(self.press(false, cx, move |this, window, cx| {
                    this.act((&target.0, &target.1, target.2.clone()), Act::Done, false, window, cx)
                })))
                .child(ui::spacer())
                .child(dismiss.on_click(self.press(false, cx, move |this, window, cx| {
                    this.act((&k, &i, rev.clone()), Act::Dismiss, false, window, cx)
                }))),
        )
    }

    /// What it shows, in order. Where every chat is listed, each chat's items are together.
    fn groups(&self, cx: &App) -> Vec<(Option<String>, Vec<Shown>)> {
        if self.scope == Some(Scope::All) && !self.review.is_empty() {
            return Vec::new();
        }
        let todos = self.todos.read(cx);
        let sort = |mut l: Vec<Shown>| {
            l.sort_by(|a, b| todo::order(&a.item, &b.item));
            l
        };
        let keys = self.keys(cx);
        if self.scope == Some(Scope::All) {
            let each = keys.into_iter().map(|k| (Some(k.clone()), sort(todos.shown(&k))));
            each.filter(|(_, l)| !l.is_empty()).collect()
        } else {
            vec![(None, sort(keys.iter().flat_map(|k| todos.shown(k)).collect()))]
        }
    }

    fn permissions(&self, t: &Theme, cx: &Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap(px(6.)).text_color(t.ink);
        let app = self.app.read(cx);
        let home = app.chat_home();
        let waiting = app.review_wait.get(&home).is_some_and(|wait| wait.waiting());
        if waiting {
            if self.review.is_empty() {
                return list.child(ui::wrap("Checking for new questions. You can still answer in each chat."));
            }
            list = list.child(ui::wrap("Checking for new questions."));
        }
        if self.review.is_empty() {
            for (index, group) in self.app.read(cx).snap.matching.iter().enumerate() {
                let Some(first) = group.first() else { continue };
                let rows = group.clone();
                list = list.child(ui::wrap(first.command.clone())).child(
                    ui::line_btn(t, SharedString::from(format!("review-{}", review_control(first))), 36.)
                        .aria_label(format!("Review group {}, {} requests, {}", index + 1, rows.len(), first.command))
                        .child(format!("Review together ({})", rows.len()))
                        .on_click(self.press(false, cx, move |v, _, cx| {
                            let app = v.app.read(cx);
                            if app.review_wait.get(&app.chat_home()).is_some_and(|wait| wait.waiting())
                                || !app.snap.matching.contains(&rows)
                            {
                                return;
                            }
                            v.review = rows.clone();
                            v.review_home = Some(v.app.read(cx).chat_home());
                            v.selected.clear();
                            v.receipts.clear();
                            cx.notify();
                        })),
                );
            }
            return list;
        }
        for row in &self.review {
            let id = review_key(row);
            list = list.child(ui::wrap(format!("{}: {}\n{}\n{}", row.machine, row.title, row.folder, row.command)));
            if let Some(result) = self.receipts.get(&id) {
                list = list.child(ui::wrap(result.clone()));
            } else if !waiting {
                let shown = row.clone();
                list = list.child(
                    ui::line_btn(t, SharedString::from(format!("select-{}", review_control(row))), 36.)
                        .aria_label(format!(
                            "{} {} on {} in {}: {}",
                            if self.selected.contains(&id) { "Deselect" } else { "Select" },
                            row.title,
                            row.machine,
                            row.folder,
                            row.command
                        ))
                        .child(if self.selected.contains(&id) { "Selected" } else { "Select" })
                        .on_click(self.press(false, cx, move |v, _, cx| {
                            let app = v.app.read(cx);
                            if app.review_wait.get(&app.chat_home()).is_some_and(|wait| wait.waiting())
                                || !v.review.contains(&shown)
                                || v.receipts.contains_key(&id)
                            {
                                return;
                            }
                            if !v.selected.remove(&id) {
                                v.selected.insert(id.clone());
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let n = self.selected.len();
        if n > 0 && !waiting {
            for (choice, title) in [("allow", format!("Allow {n} once")), ("deny", format!("Deny {n}"))] {
                let ids = self.selected.clone();
                let displayed = self.review.clone();
                list = list.child(ui::line_btn(t, choice, 36.).aria_label(title.clone()).child(title).on_click(
                    self.press(false, cx, move |v, _, cx| {
                        if ids == v.selected && displayed == v.review {
                            v.send_permissions(choice, cx);
                        }
                    }),
                ));
            }
        }
        list.child(ui::line_btn(t, "review-done", 36.).aria_label("Done reviewing").child("Done reviewing").on_click(
            self.press(false, cx, |v, _, cx| {
                v.review.clear();
                v.selected.clear();
                v.receipts.clear();
                v.review_home = None;
                cx.notify();
            }),
        ))
    }

    fn send_permissions(&mut self, choice: &'static str, cx: &mut Context<Self>) {
        let home = self.review_home.clone();
        if Some(self.app.read(cx).chat_home()) != home {
            self.review.clear();
            self.selected.clear();
            self.receipts.clear();
            self.review_home = None;
            cx.notify();
            return;
        }
        let app = self.app.read(cx);
        if app.review_wait.get(&app.chat_home()).is_some_and(|wait| wait.waiting()) {
            return;
        }
        let selected = std::mem::take(&mut self.selected);
        for row in selected_rows(&self.review, selected) {
            let id = review_key(&row);
            if self.receipts.contains_key(&id) {
                continue;
            }
            let key = format!("{}:{}", row.machine, row.sid);
            let snap = &self.app.read(cx).snap;
            let unchanged = snap
                .matching
                .iter()
                .flatten()
                .filter(|r| r.machine == row.machine && r.sid == row.sid && r.id == row.id)
                .all(|r| review_key(r) == id);
            let still_same = unchanged
                && snap.session(&key).is_some_and(|s| {
                    s.requests.iter().any(|q| q.id == row.id && q.review.as_deref() == Some(row.review.as_str()))
                });
            if !still_same {
                self.receipts.insert(id, "Question changed. Review it again.".into());
                continue;
            }
            self.receipts.insert(id.clone(), "Sending…".into());
            let core = self.todos.read(cx).core.clone();
            let target_home = home.clone();
            let app = self.app.clone();
            let scope = app.read(cx).chat_home();
            app.update(cx, |a, cx| {
                a.review_wait.entry(scope.clone()).or_default().start();
                cx.notify();
            });
            cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move { core.review_answer(&row, choice) }).await;
                app.update(cx, |a, cx| {
                    if a.review_wait.get_mut(&scope).is_some_and(|wait| wait.finish(result.is_err()))
                        && a.chat_home() == scope
                    {
                        a.refresh(cx);
                    }
                    cx.notify();
                });
                let _ = this.update(cx, |v, cx| {
                    if v.review_home != target_home || Some(v.app.read(cx).chat_home()) != target_home {
                        return;
                    }
                    let text = match result {
                        Ok(()) => "Answered",
                        Err(CoreError::Server { status: 409, .. }) => "Question changed. Review it again.",
                        Err(_) => "Check the chat before answering again.",
                    };
                    v.receipts.insert(id, text.into());
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn panel(&self, (win_w, win_h): (f32, f32), window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let all = self.scope == Some(Scope::All);
        let title = if !all {
            "Reminders"
        } else if self.review.is_empty() {
            "For you"
        } else {
            "Review permissions"
        };
        let close = self
            .stop(ui::icon_btn(&t, "close", "close", 26.).aria_label("Close the list"), "close", None, cx)
            .on_click(self.press(false, cx, move |this, window, cx| this.close(window, cx)));
        let groups = self.groups(cx);
        let of = groups.iter().map(|(_, l)| l.len()).sum::<usize>();
        let mut rows = Vec::new();
        for (key, items) in &groups {
            let mut head = key.as_ref().map(|k| self.group_head(&t, k, rows.len(), cx));
            for s in items {
                let at = rows.len();
                let first = head.is_some();
                let row = div().when(at > 0, |d| d.border_t_1().border_color(if first { t.line2 } else { t.line }));
                rows.push(row.children(head.take()).child(self.row(&t, s, at, of, window, cx)).into_any_element());
            }
        }
        if rows.is_empty() && !(all && (!self.review.is_empty() || !self.app.read(cx).snap.matching.is_empty())) {
            rows.push(self.empty(&t, cx));
        }
        let mut shadow = t.drop();
        shadow.push(Theme::ring(t.line2));
        let panel = div()
            .id("fy-panel")
            .debug_selector(|| "fy-panel".into())
            .role(Role::Dialog)
            .aria_label(title)
            .track_focus(&self.focus)
            .key_context("Board ForYou")
            .map(|d| keyed(d, cx))
            .w(px((W * ui::text_scale(self.app.read(cx).settings.ui_text_scale)).min((win_w - 2. * ui::EDGE).max(0.))))
            .max_h(px((win_h - 100.).clamp(200., MAX_H)))
            .flex()
            .flex_col()
            .rounded(px(ui::R_POP))
            .bg(t.panel2)
            .shadow(shadow)
            .occlude()
            .text_color(t.ink)
            .on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                this.shut = Some(Instant::now());
                this.close(window, cx)
            }))
            .child(
                div()
                    .flex_none()
                    .pt(px(11.))
                    .pr(px(8.))
                    .pb(px(9.))
                    .pl(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(ui::line(title).flex_1().text_size(crate::ui::font(13.5)).font_weight(FontWeight::SEMIBOLD))
                    .child(close),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink(1.)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("fy-list")
                            .role(Role::List)
                            .aria_label(title)
                            .flex_shrink(1.)
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .when(
                                all && (!self.review.is_empty() || !self.app.read(cx).snap.matching.is_empty()),
                                |d| d.child(self.permissions(&t, cx).p(px(12.))),
                            )
                            .children(rows),
                    )
                    .child(ui::scrollbar(&self.scroll)),
            );
        let place = gpui::anchored()
            .anchor(Anchor::TopRight)
            .offset(gpui::point(px(0.), px(6.)))
            .snap_to_window_with_margin(px(ui::EDGE))
            .child(panel);
        div().absolute().top_full().right_0().child(gpui::deferred(place).with_priority(1)).into_any_element()
    }

    fn group_head(&self, t: &Theme, key: &str, at: usize, cx: &Context<Self>) -> AnyElement {
        let name = self.title(key, cx);
        let asleep = self.is_asleep(key, cx);
        let aria = if asleep { format!("Go to {name}, asleep") } else { format!("Go to {name}") };
        let id = format!("go:{key}");
        let (hover, k) = (t.hover, key.to_string());
        self.stop(ui::focusable_flat(div().id(SharedString::from(id.clone())), t), &id, Some(at), cx)
            .aria_label(aria)
            .h(ui::font(32.))
            .mt(px(4.))
            .mx(px(6.))
            .px(px(8.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .active(|d| d.opacity(0.8))
            .child(
                ui::line(name)
                    .flex_1()
                    .text_size(crate::ui::font(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink2),
            )
            .when(asleep, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(ui::R_CHIP))
                        .bg(t.press)
                        .text_size(crate::ui::font(11.))
                        .text_color(t.dim)
                        .child("Asleep"),
                )
            })
            .child(ui::icon("chev", 12., t.dim))
            .on_click(self.press(false, cx, move |this, window, cx| this.go_to(k.clone(), window, cx)))
            .into_any_element()
    }

    /// Nothing to list: it's on its way, it couldn't be read, or there's nothing left.
    fn empty(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let keys = self.keys(cx);
        let todos = self.todos.read(cx);
        let error = keys.iter().find_map(|k| todos.lists.get(k)?.error.clone());
        let d = div().px(px(14.)).py(px(16.)).flex().items_start().gap(px(8.));
        if !self.count(cx).any() {
            return d.child(small(t, "No reminders left.")).into_any_element();
        }
        let Some(e) = error else {
            return d.child(ui::loading(t, "fy-load", "Loading the list")).into_any_element();
        };
        d.child(
            small(t, format!("Couldn't load your reminders. {e} Check the connection and reopen the list."))
                .flex_1()
                .text_color(t.bad),
        )
        .child(
            self.stop(ui::line_btn(t, "reload", 28.).bg(t.panel), "reload", Some(0), cx).child("Try again").on_click(
                self.press(false, cx, move |this, _, cx| {
                    this.todos.update(cx, |t, cx| {
                        for k in &keys {
                            if let Some(l) = t.lists.get_mut(k) {
                                l.again = None;
                            }
                        }
                        cx.notify();
                    })
                }),
            ),
        )
        .into_any_element()
    }

    fn line(&mut self, _: &mut Window, _: &mut Context<Self>) -> AnyElement {
        div().into_any_element()
    }

    fn button(&self, t: &Theme, n: &Count, tight: bool, cx: &Context<Self>) -> Stateful<Div> {
        let open = self.open;
        let hover = t.hover;
        let name = self.name(n, cx);
        ui::focusable(div().id("fy-open"), t)
            .track_focus(&self.handle("button", cx))
            .flex_none()
            .h(crate::ui::font(26.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(t.line2)
            .bg(if open { t.press } else { t.panel2 })
            .text_size(crate::ui::font(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.ink)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(|d| d.opacity(0.8))
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_expanded(open)
            .aria_keyshortcuts(if ui::MAC { "Meta+Shift+Y" } else { "Control+Shift+Y" })
            .child(badge(t, n, 14.))
            .child(todo::button(n, tight))
            .child(ui::icon(if open { "up" } else { "down" }, 10., t.dim))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(!open, |d| {
                let keys = ui::mod_cap(if ui::MAC { "Shift Y" } else { "Shift+Y" });
                d.tooltip(ui::tip_text(format!("{name} ({keys})")))
            })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let just = this.shut.take().is_some_and(|at| at.elapsed().as_millis() < 400);
                if this.open {
                    this.close(window, cx)
                } else if !just {
                    this.show(window, cx)
                }
            }))
    }
}

/// The list's keys.
fn keyed(d: Stateful<Div>, cx: &Context<ForYou>) -> Stateful<Div> {
    use crate::view::{Escape, FocusNext, FocusPrev, Next, Prev, ToFirst, ToLast};
    d.on_action(cx.listener(|this, _: &Next, window, cx| this.walk(1, true, window, cx)))
        .on_action(cx.listener(|this, _: &Prev, window, cx| this.walk(-1, true, window, cx)))
        .on_action(cx.listener(|this, _: &ToFirst, window, cx| this.walk(isize::MIN / 2, true, window, cx)))
        .on_action(cx.listener(|this, _: &ToLast, window, cx| this.walk(isize::MAX / 2, true, window, cx)))
        .on_action(cx.listener(|this, _: &FocusNext, window, cx| this.walk(1, false, window, cx)))
        .on_action(cx.listener(|this, _: &FocusPrev, window, cx| this.walk(-1, false, window, cx)))
        .on_action(cx.listener(|this, _: &Escape, window, cx| this.close(window, cx)))
}

/// Which stop comes next. Past an end Tab goes round, and the arrows stay.
fn next_stop(stops: &[Stop], at: Option<usize>, by: isize, items: bool) -> Option<Stop> {
    if stops.is_empty() {
        return None;
    }
    if !items {
        let n = stops.len() as isize;
        let to = at.map_or(if by > 0 { 0 } else { n - 1 }, |a| (a as isize + by).rem_euclid(n));
        return Some(stops[to as usize].clone());
    }
    let last = stops.iter().filter_map(|(_, i)| *i).max()? as isize;
    let from = at.and_then(|a| stops[a].1).map_or(if by > 0 { -1 } else { last + 1 }, |i| i as isize);
    let to = (from + by).clamp(0, last) as usize;
    stops.iter().find(|(_, i)| *i == Some(to)).cloned()
}

fn small(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.dim)
}

/// Only matching permission requests get the attention dot.
fn badge(t: &Theme, n: &Count, size: f32) -> AnyElement {
    if n.blocking > 0 {
        return div().flex_none().size(px(7.)).rounded_full().bg(t.need).into_any_element();
    }
    ui::icon(if n.open > 0 { "list" } else { "check" }, size, t.accent).flex_none().into_any_element()
}

fn run(len: usize, weight: FontWeight, color: Hsla) -> gpui::TextRun {
    let mut font = gpui::font(crate::theme::UI);
    font.weight = weight;
    gpui::TextRun { len, font, color, background_color: None, underline: None, strikethrough: None }
}

fn lines(text: &str, size: f32, w: f32, window: &Window) -> usize {
    let r = run(text.len(), FontWeight::NORMAL, gpui::black());
    let shaped = window.text_system().shape_text(text.to_string().into(), px(size), &[r], Some(px(w)), None);
    shaped.map_or(1, |l| l.iter().map(|l| l.wrap_boundaries().len() + 1).sum())
}

impl Render for ForYou {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = self.keys(cx);
        // The board only needs the counts, and the rows have those: the lists are read once somebody opens it.
        if self.open || self.opening || matches!(self.scope, Some(Scope::Chat(_))) {
            self.todos.update(cx, |t, cx| t.look(&keys, cx));
        }
        let n = self.count(cx);
        if self.opening && self.scope.is_some() {
            self.opening = false;
            if n.any() {
                self.show(window, cx);
            }
        }
        self.stops.borrow_mut().clear();
        let size = window.viewport_size();
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        let mut panel = None;
        if self.open {
            let shown: Vec<Shown> = self.groups(cx).into_iter().flat_map(|(_, l)| l).collect();
            self.list_for.see(shown.iter().map(|s| (who(&s.item), s.item.rev.clone(), true)).collect());
            panel = Some(self.panel((w, h), window, cx));
        }
        self.settle(window, cx);
        let t = self.bar.unwrap_or_else(|| Theme::get(cx));
        let button = (n.any() || self.open).then(|| self.button(&t, &n, w <= TIGHT, cx));
        // Read out by a screen reader without moving the keys. A new id each time, so the same words twice are read
        // twice.
        let said = (!self.said.1.is_empty()).then(|| {
            div()
                .id(("fy-said", self.said.0))
                .role(Role::Status)
                .aria_label(self.said.1.clone())
                .a11y_synthetic_children(|b| b.parent_node().set_live(gpui::accesskit::Live::Polite))
                .absolute()
                .size(px(1.))
        });
        div().flex_none().relative().children(button).children(panel).children(said)
    }
}

/// The line under a chat's header, as a view of its own.
pub struct Line(Entity<ForYou>, #[allow(dead_code)] Subscription);

impl Line {
    pub fn new(of: &Entity<ForYou>, cx: &mut Context<Self>) -> Line {
        Line(of.clone(), cx.observe(of, |_, _, cx| cx.notify()))
    }
}

impl Render for Line {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |f, cx| f.line(window, cx))
    }
}

/// A chat's count on the board: "6 for you", or only the number on a sub-chat's row.
pub fn chip(t: &Theme, id: String, n: &Count, small: bool) -> Stateful<Div> {
    let hover = t.press;
    ui::focusable(div().id(SharedString::from(id)), t)
        .role(Role::Button)
        .aria_label(todo::button_name(n, false))
        .flex_none()
        .h(crate::ui::font(if small { 18. } else { 20. }))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(ui::R_CHIP))
        .bg(t.panel3)
        .text_size(crate::ui::font(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.ink)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(|d| d.opacity(0.8))
        .child(badge(t, n, 12.))
        .child(todo::button(n, small))
}

/// What a chat's row says is open. Nothing when the only thing is already its Needs you card.
pub fn on_row(s: &Session, cx: &App) -> Option<Count> {
    let active =
        cx.try_global::<Shared>().and_then(|shared| shared.1.borrow().get(&shared.0.read(cx).chat_home()).cloned());
    let n = match active {
        Some(t) => t.read(cx).row_count(&s.key, s.todo.clone()),
        None => s.todo.clone()?,
    };
    (n.open > 0).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    struct Page(Entity<ForYou>, Entity<Line>);
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone()).child(self.1.clone())
        }
    }

    const KEY: &str = "studio:a1";

    fn items(l: serde_json::Value) -> todo::ApiList {
        serde_json::from_value(serde_json::json!({"items": l})).unwrap()
    }

    /// The list of one chat on Studio, open or not. (No server here: what is asked for fails.)
    fn page(
        l: serde_json::Value,
        cx: &mut TestAppContext,
    ) -> (Entity<ForYou>, Entity<Todos>, &mut gpui::VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"features": ["private_todo"], "machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "a1", "title": "Shop", "status": "idle", "todo": {"open": 3, "blocking": 1, "rev": 1}},
                {"sid": "b1", "title": "Icons", "status": "idle", "todo": {"open": 1, "rev": 1}, "started_by": "chat",
                 "parent": {"machine": "studio", "sid": "a1"}}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        let mut made = None;
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let f = cx.new(|cx| ForYou::new(app, cx));
            f.update(cx, |f, _| f.set(Some(Scope::Chat(KEY.into())), None));
            let line = cx.new(|cx| Line::new(&f, cx));
            made = Some(f.clone());
            Page(f, line)
        });
        vcx.run_until_parked();
        let f = made.unwrap();
        let todos = f.read_with(vcx, |f, _| f.todos.clone());
        todos.update(vcx, |t, cx| t.loaded(KEY, 0, Ok(items(l)), cx));
        vcx.run_until_parked();
        (f, todos, vcx)
    }

    fn three() -> serde_json::Value {
        serde_json::json!([
            {"id": "tick", "text": "Look at the pictures", "at": 1},
            {"id": "type", "text": "What should it say?", "answer": "text", "at": 2},
            {"id": "yes", "text": "May it go up?", "answer": "yesno", "blocks": true, "at": 3}])
    }

    #[gpui::test]
    fn identical_chat_keys_at_another_home_do_not_share_items(cx: &mut TestAppContext) {
        let (f, first, cx) = page(three(), cx);
        let app = f.read_with(cx, |f, _| f.app.clone());
        for (id, count) in [("first", 3), ("second", 0), ("first", 3)] {
            app.update(cx, |a, cx| {
                a.paired_home(Some(id));
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(f.read_with(cx, |f, cx| f.todos.read(cx).shown(KEY).len()), count);
        }
        assert_eq!(first.read_with(cx, |t, _| t.shown(KEY).len()), 3);
    }

    #[gpui::test]
    fn a_new_board_releases_old_lists_but_keeps_inflight_work(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        let app = f.read_with(cx, |f, _| f.app.clone());
        app.update(cx, |a, _| {
            a.snap.fetched_at += 1.;
            a.snap.machines[0].sessions.iter_mut().find(|s| s.key == KEY).unwrap().todo = None;
        });
        todos.update(cx, |t, cx| {
            for n in 0..200 {
                t.lists.insert(format!("studio:old{n}"), List::default());
            }
            t.lists.entry("studio:pending".into()).or_default().loading = true;
            t.look(&[KEY.into()], cx);
            assert!(!t.lists.contains_key(KEY));
            assert!(t.lists.contains_key("studio:pending"));
            assert!(!t.lists.keys().any(|k| k.starts_with("studio:old")));
        });
    }

    #[gpui::test]
    fn closing_the_list_discards_a_pending_reply(cx: &mut TestAppContext) {
        let mut rows = three();
        rows[0]["reply"] = "3.0".into();
        rows[0]["source"] = serde_json::json!({"machine":"desk","sid":"old","at":3,"digest":"a"});
        let (f, todos, cx) = page(rows, cx);
        let item = todos.read_with(cx, |t, _| t.shown(KEY).into_iter().find(|s| s.item.id == "tick").unwrap().item);
        f.update_in(cx, |f, window, cx| {
            f.show(window, cx);
            f.show_reply(item, cx);
            assert!(f.reply.is_some());
            let _ = f.handle("row", cx);
            f.close(window, cx);
            assert!(!f.handles.borrow().contains_key("row"));
        });
        cx.run_until_parked();
        assert!(f.read_with(cx, |f, _| f.reply.is_none()));
    }

    #[gpui::test]
    fn board_shortcut_opens_matching_questions_without_tasks(cx: &mut TestAppContext) {
        let (f, _, cx) = page(three(), cx);
        let app = f.read_with(cx, |f, _| f.app.clone());
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"machines": []});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1.);
            let row = sb_core::api::PermissionReview {
                machine: "desk".into(),
                sid: "a".into(),
                id: "1".into(),
                title: "Build".into(),
                command: "make".into(),
                folder: "app".into(),
                review: "r".into(),
            };
            let other = sb_core::api::PermissionReview { sid: "b".into(), ..row.clone() };
            let changed = sb_core::api::PermissionReview { review: "other".into(), ..row.clone() };
            assert_ne!(super::review_key(&row), super::review_key(&changed));
            assert_ne!(super::review_key(&row), super::review_key(&other));
            a.snap.matching = vec![vec![row, other]];
        });
        f.update_in(cx, |f, window, cx| {
            f.set(Some(Scope::All), None);
            f.toggle(window, cx);
            assert!(f.is_open());
            assert_eq!(f.count(cx).open, 2);
        });
    }

    #[gpui::test]
    fn one_press_removes_each_reminder_and_the_last_button(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        f.update_in(cx, |f, window, cx| {
            f.fill("studio:b1", serde_json::json!([{"id":"child","text":"Read this"}]), cx);
            assert_eq!(f.count(cx).open, 4);
            assert!(f.name(&f.count(cx), cx).contains("sub-chat"));
            assert!(f.shows(cx));
            f.set(Some(Scope::All), None);
            assert_eq!(f.groups(cx).len(), 2);
            f.review.push(sb_core::api::PermissionReview {
                machine: "studio".into(),
                sid: "a1".into(),
                id: "1".into(),
                title: "Build".into(),
                command: "make".into(),
                folder: "app".into(),
                review: "r".into(),
            });
            assert!(f.groups(cx).is_empty());
            f.review.clear();
            assert_eq!(f.groups(cx).len(), 2);
            for (key, id, action) in [
                (KEY, "tick", Act::Done),
                (KEY, "type", Act::Dismiss),
                (KEY, "yes", Act::Done),
                ("studio:b1", "child", Act::Dismiss),
            ] {
                let before = f.count(cx).open;
                f.act((key, id, Rev::Null), action, false, window, cx);
                assert_eq!(f.count(cx).open, before - 1);
            }
            assert!(!f.shows(cx));
            assert!(f.groups(cx).is_empty());
            assert!(todos.read(cx).shown(KEY).is_empty());
        });
    }

    #[gpui::test]
    fn downgrade_hides_cached_reminders_and_ignores_stale_actions(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        let app = f.read_with(cx, |f, _| f.app.clone());
        app.update(cx, |a, _| a.snap.features = vec!["todo".into()]);
        assert!(!f.read_with(cx, |f, cx| f.shows(cx)));
        todos.update(cx, |t, cx| {
            t.act(KEY, "tick", Act::Done, cx);
            assert!(!t.saving(KEY));
        });
    }

    #[gpui::test]
    fn a_tick_that_could_not_be_sent_is_open_again(cx: &mut TestAppContext) {
        let (_, todos, cx) = page(three(), cx);
        todos.update(cx, |t, cx| {
            t.act(KEY, "tick", Act::Done, cx);
            assert_eq!((t.count(KEY, cx).open, t.count(KEY, cx).unsent), (2, 0), "ticked at once");
            t.acted(KEY, "tick", (Act::Done, Rev::Null), Err(CoreError::Unreachable), cx);
            assert_eq!((t.count(KEY, cx).open, t.count(KEY, cx).unsent), (3, 0));
            t.again(KEY, "tick", cx);
            assert_eq!(t.count(KEY, cx).open, 2);
        });
    }

    #[gpui::test]
    fn the_keys_bring_an_item_all_the_way_into_view(cx: &mut TestAppContext) {
        let ten = (0..10).map(|i| {
            let command = "cd ~/shop\n./import --dry-run orders.csv";
            serde_json::json!({"id": format!("i{i}"), "text": format!("Run step {i}"), "command": command, "at": i})
        });
        let (f, _, cx) = page(ten.collect(), cx);
        cx.simulate_resize(gpui::size(px(500.), px(700.)));
        f.update_in(cx, |f, window, cx| f.show(window, cx));
        cx.run_until_parked();
        let in_view = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            f.read_with(cx, |f, _| {
                let at = f.at.as_ref().unwrap().1.unwrap();
                let (all, off) = (f.scroll.bounds(), f.scroll.offset().y);
                let row = f.scroll.bounds_for_item(at).unwrap();
                assert!(all.size.height > px(200.) && f.scroll.max_offset().y > px(200.), "it does scroll");
                let ok = row.top() + off >= all.top() - px(1.) && row.bottom() + off <= all.bottom() + px(1.);
                assert!(ok, "item {at}: {row:?} moved {off:?} in {all:?}");
                at
            })
        };
        assert_eq!(in_view(cx), 0);
        for (key, n) in [("down", 9), ("up", 9)] {
            for _ in 0..n {
                cx.simulate_keystrokes(key);
                in_view(cx);
            }
        }
        cx.simulate_keystrokes("end");
        assert_eq!(in_view(cx), 9);
        cx.simulate_keystrokes("home");
        assert_eq!(in_view(cx), 0);
    }

    #[gpui::test]
    fn an_older_list_does_not_undo_a_tick(cx: &mut TestAppContext) {
        let (_, todos, cx) = page(three(), cx);
        todos.update(cx, |t, cx| {
            t.act(KEY, "tick", Act::Done, cx);
            t.acted(KEY, "tick", (Act::Done, Rev::Null), Ok(Default::default()), cx);
            t.loaded(KEY, 0, Ok(items(three())), cx); // (asked for before the tick)
            assert_eq!(t.count(KEY, cx).open, 2);
            assert_eq!(t.lists[KEY].seen, None, "it's read again");
        });
    }

    #[test]
    fn tab_goes_round_and_the_arrows_stop_at_the_ends() {
        let s = |n: &str, i| (n.to_string(), i);
        let l = [s("close", None), s("a", Some(0)), s("a2", Some(0)), s("b", Some(1)), s("send", None)];
        let go = |at, by, items| next_stop(&l, at, by, items).unwrap().0;
        assert_eq!((go(Some(4), 1, false), go(Some(0), -1, false)), ("close".into(), "send".into()));
        assert_eq!((go(Some(1), 1, true), go(Some(3), 1, true)), ("b".into(), "b".into()));
        assert_eq!((go(Some(4), -1, true), go(None, 1, true)), ("b".into(), "a".into()));
        assert_eq!(go(Some(3), isize::MIN / 2, true), "a");
        assert_eq!(next_stop(&[], None, 1, false), None);
    }
}

#[test]
fn lost_permission_reply_waits_for_a_new_list_even_after_closing() {
    let mut wait = crate::state::ReviewWait::default();
    wait.start();
    wait.start();
    assert!(!wait.finish(true));
    assert!(wait.waiting());
    assert!(wait.finish(false)); // request a read once the whole batch settles
    assert!(!wait.refreshed(false, true)); // earlier read arriving late
    assert!(!wait.refreshed(true, false)); // failed or superseded read
    assert!(wait.waiting());
    assert!(wait.refreshed(true, true));
    assert!(!wait.waiting());
    wait.start();
    assert!(!wait.finish(false));
    assert!(!wait.waiting());
}
