//! What an agent still needs from the person while it works on (#652): the button in a chat's top corner, the list it
//! opens, the line under the header while the agent can't go on, and on the board the same for every chat. The items,
//! and how a link or a command may be shown, are sb_core::todo.
//! Matching permissions have their own review and a separate button for the final answer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Global, Hsla, InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Window, WindowId, canvas, div, prelude::*, px,
    relative,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::jobs::JobState;
use sb_core::model::Lamp;
use sb_core::todo::{self, Act, Answer, Count, Item, State};
use sb_core::{CoreError, Session, fmt};

use crate::state::{AppEvent, AppState};
use crate::theme::{NUM, Theme, mix};
use crate::ui;

pub const W: f32 = 384.;
const MAX_H: f32 = 540.;
/// The room for an item's text in the list.
const TEXT_W: f32 = W - 28. - 24.;
/// In a window this narrow the button shows only the number.
pub const TIGHT: f32 = 520.;
/// And under this the line puts its buttons below the text.
const NARROW: f32 = 820.;
/// What "Read all" takes in the line, with its gap.
const READ_W: f32 = 74.;
const AGAIN: Duration = Duration::from_secs(10);

// ---------- the lists, shared by every window ----------

const CHANGED: &str = "The agent changed this just now. Look at it again.";
/// The same while an answer is typed: it was meant for the question before, and then after a first press on Save.
const CHECK: &str = "This question changed. Check your answer.";
const SAVE_AGAIN: &str = "This question changed. Save again if your answer still fits.";

type Rev = serde_json::Value;

enum Mark {
    /// On its way. `then`: what was pressed meanwhile (Undo right after a tick).
    Going { act: Act, then: Option<(Act, Rev)> },
    /// `rev`: what the item said when it was pressed. Try again is for that, not for what it says by then.
    Failed { act: Act, rev: Rev, why: String },
    /// The agent changed the item before the tick or answer got there. The person looks again and decides.
    Changed,
}

/// An answer being typed, and what the question's `rev` was when it was begun. It only ever counts for that one.
#[derive(Default, Clone)]
struct Draft {
    text: String,
    rev: Rev,
}

/// One that was settled elsewhere while an answer was being typed here. What was typed stays until it's removed.
struct Late {
    item: Item,
    why: &'static str,
}

#[derive(Default, Clone, PartialEq)]
enum Sending {
    #[default]
    No,
    Going,
    /// Taken, and it reaches the agent once this answer is done.
    Waits,
    /// It goes with the next message instead.
    Next,
    Failed(String),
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
    late: HashMap<String, Late>,
    /// Moves with every change made here: a list that was asked for before one is out of date.
    epoch: u64,
    send: Sending,
}

/// One item as it shows.
#[derive(Clone)]
struct Shown {
    item: Item,
    failed: Option<String>,
    /// The agent changed it since it was first shown: what to say about that.
    changed: Option<&'static str>,
    late: Option<&'static str>,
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
    /// Answers being typed, by chat and item. They outlive the list closing.
    drafts: HashMap<(String, String), Draft>,
    /// Blocking items whose line was folded away.
    folded: HashSet<(String, String)>,
}

impl EventEmitter<TodoEvent> for Todos {}

/// "Send now" for a chat that is asleep: the question whether to start it comes first.
pub struct SendAsleep(pub String);

impl EventEmitter<SendAsleep> for ForYou {}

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
            drafts: HashMap::new(),
            folded: HashSet::new(),
        });
        cx.global::<Shared>().1.borrow_mut().insert(scope_id, t.clone());
        t
    }

    /// Reads the lists of these chats again where the board says they changed.
    fn look(&mut self, keys: &[String], cx: &mut Context<Self>) {
        for k in keys {
            let Some(now) = self.app.read(cx).snap.session(k).map(|s| s.todo.clone()) else { continue };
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
            if self.drafts.get(&(key.to_string(), old.id.clone())).is_some_and(|d| !d.text.trim().is_empty()) {
                let why = match now.map(|i| i.state) {
                    Some(State::Answered) => "This was answered on another device.",
                    Some(State::Done) => "This was ticked on another device.",
                    Some(State::Dismissed) => "This was dismissed on another device.",
                    _ => "The agent no longer needs this.",
                };
                l.late.insert(old.id.clone(), Late { item: old.clone(), why });
                say.push(format!("{why} What you typed is still here."));
            }
        }
        l.late.retain(|id, _| !items.iter().any(|i| i.id == *id && i.open()));
        if l.loaded {
            let new = items.iter().filter(|i| i.open() && !l.items.iter().any(|o| o.id == i.id));
            say.extend(new.map(|i| format!("New for you: {}", i.text)));
        }
        (l.items, l.loaded, l.error, l.again) = (items, true, None, None);
        if !l.items.iter().any(Item::waits_to_go) && l.send != Sending::Going {
            l.send = Sending::No;
        }
        for s in say {
            cx.emit(TodoEvent::Say(key.to_string(), s));
        }
        cx.notify();
    }

    fn shown(&self, key: &str) -> Vec<Shown> {
        let Some(l) = self.lists.get(key) else { return Vec::new() };
        let mut out = Vec::new();
        for i in l.items.iter().filter(|i| !l.late.contains_key(&i.id)) {
            let mark = l.marks.get(&i.id);
            let (item, failed) = match mark {
                Some(Mark::Going { act, then }) => (i.after(then.as_ref().map_or(act, |(a, _)| a)), None),
                Some(Mark::Failed { why, .. }) => (i.clone(), Some(why.clone())),
                Some(Mark::Changed) | None => (i.clone(), None),
            };
            let changed = matches!(mark, Some(Mark::Changed)).then(|| {
                match self.drafts.get(&(i.key.clone(), i.id.clone())).filter(|d| !d.text.trim().is_empty()) {
                    None => CHANGED,
                    Some(d) if d.rev != i.rev => CHECK,
                    Some(_) => SAVE_AGAIN,
                }
            });
            if item.open() || item.waits_to_go() {
                out.push(Shown { item, failed, changed, late: None });
            }
        }
        out.extend(l.late.values().map(|g| Shown {
            item: g.item.clone(),
            failed: None,
            changed: None,
            late: Some(g.why),
        }));
        out
    }

    /// The counts of one chat, with what was pressed here a moment ago.
    /// Every number on the board and in a chat comes from here, so they always agree.
    fn count(&self, key: &str, cx: &App) -> Count {
        let row = self.row(key, cx);
        if self.lists.get(key).is_some_and(|l| l.loaded && (l.row == row || self.saving(key))) {
            let live = self.shown(key).into_iter().filter(|s| s.late.is_none()).map(|s| s.item);
            return todo::count(&live.collect::<Vec<_>>());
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
                    // the next press on Save is for what it says now
                    if let Some(d) = self.drafts.get_mut(&(key.to_string(), id.to_string())) {
                        d.rev = now.rev.clone();
                    }
                    *i = now;
                }
                l.marks.insert(id.to_string(), Mark::Changed);
                return cx.emit(TodoEvent::Say(key.to_string(), CHANGED.into()));
            }
            Ok(done) => {
                if let Some(i) = l.items.iter_mut().find(|i| i.id == id) {
                    *i = done.item.and_then(|d| Item::from_api(key, &d)).unwrap_or_else(|| i.after(&act));
                }
                if act != Act::Reopen && l.send != Sending::Going {
                    l.send = Sending::No;
                }
                if matches!(act, Act::Answer(_)) {
                    self.drafts.remove(&(key.to_string(), id.to_string()));
                }
                let left = todo::left(self.count(key, cx).open);
                match &act {
                    Act::Done => format!("Done. {left}"),
                    Act::Answer(a) => format!("Answer saved. {a} {left}"),
                    Act::Dismiss => format!("Dismissed. {left}"),
                    Act::Reopen => "Open again.".into(),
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

    fn drop_late(&mut self, key: &str, id: &str, cx: &mut Context<Self>) {
        self.drafts.remove(&(key.to_string(), id.to_string()));
        if let Some(l) = self.lists.get_mut(key) {
            l.late.remove(id);
        }
        cx.notify();
    }

    fn draft(&self, it: &Item) -> String {
        self.drafts.get(&(it.key.clone(), it.id.clone())).map(|d| d.text.clone()).unwrap_or_default()
    }

    fn typed(&mut self, at: &(String, String), text: String, cx: &mut Context<Self>) {
        let rev = self.lists.get(&at.0).and_then(|l| l.items.iter().find(|i| i.id == at.1)).map(|i| i.rev.clone());
        let d = self.drafts.entry(at.clone()).or_default();
        if d.text.trim().is_empty() {
            d.rev = rev.unwrap_or_default();
        }
        d.text = text;
        cx.notify();
    }

    /// A message with these is on its way, so there's nothing to take back any more.
    fn told(&self, key: &str) -> bool {
        matches!(self.sending(key), Sending::Going | Sending::Waits)
    }

    // A tick or answer shows up immediately, before the server can include it in Send now.
    fn saving(&self, key: &str) -> bool {
        self.lists.get(key).is_some_and(|l| l.marks.values().any(|m| matches!(m, Mark::Going { .. })))
    }

    fn sending(&self, key: &str) -> Sending {
        self.lists.get(key).map(|l| l.send.clone()).unwrap_or_default()
    }

    fn sent(&mut self, key: &str, how: Sending, say: &str, cx: &mut Context<Self>) {
        let Some(l) = self.lists.get_mut(key) else { return };
        l.send = how;
        if !say.is_empty() {
            cx.emit(TodoEvent::Say(key.to_string(), say.to_string()));
        }
        cx.notify();
    }

    /// Tells the agent now what was ticked and answered. While it's answering, it gets it right after.
    fn send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((m, sid)) = split(key) else { return };
        if self.told(key) || self.saving(key) {
            return;
        }
        let app = self.app.read(cx);
        let core = self.core.clone();
        let busy = app.snap.session(key).is_some_and(|s| s.lamp(AppState::now()) == Lamp::Run);
        self.lists.entry(key.to_string()).or_default();
        self.sent(key, Sending::Going, "", cx);
        let k = key.to_string();
        cx.spawn(async move |this, cx| {
            let c = core.clone();
            let res = cx.background_executor().spawn(async move { c.todo_send(&m, &sid) }).await;
            let job = match res {
                Err(e) => return drop(this.update(cx, |s, cx| s.over(&k, Some(e.to_string()), cx))),
                Ok(r) if r.state.as_deref() == Some("next") => {
                    let say = "It goes with your next message.";
                    return drop(this.update(cx, |s, cx| s.sent(&k, Sending::Next, say, cx)));
                }
                Ok(r) => r.job,
            };
            let Some(job) = job else { return drop(this.update(cx, |s, cx| s.over(&k, None, cx))) };
            if busy {
                let _ = this.update(cx, |s, cx| s.sent(&k, Sending::Waits, WAITS, cx));
            }
            loop {
                cx.background_executor().timer(Duration::from_millis(1200)).await;
                if this.upgrade().is_none() {
                    return;
                }
                let (c, j) = (core.clone(), job.clone());
                let why = match cx.background_executor().spawn(async move { c.poll_job(&j) }).await {
                    Ok(j) => match JobState::parse(j.state.as_deref().unwrap_or_default()) {
                        JobState::Done => None,
                        JobState::Error => Some(j.error.unwrap_or_else(|| {
                            "The answer didn't reach the chat. Check the connection and send it again.".into()
                        })),
                        _ => continue,
                    },
                    Err(CoreError::Unreachable | CoreError::Timeout) => continue,
                    Err(e) => Some(e.to_string()),
                };
                return drop(this.update(cx, |s, cx| s.over(&k, why, cx)));
            }
        })
        .detach();
    }

    /// The send is over: the list is read again, and says what the agent has.
    fn over(&mut self, key: &str, why: Option<String>, cx: &mut Context<Self>) {
        if let Some(l) = self.lists.get_mut(key) {
            l.seen = None;
        }
        match why.map(|w| format!("Couldn't send your answers. {w} Check the chat before trying again.")) {
            Some(w) => self.sent(key, Sending::Failed(w.clone()), &w, cx),
            None => self.sent(key, Sending::No, "Sent.", cx),
        }
    }
}

const WAITS: &str = "Sent. The chat will receive it after the current reply finishes.";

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

fn as_drawn(it: &Item) -> Drawn {
    (who(it), it.rev.clone(), it.open())
}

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
    inputs: HashMap<String, (WindowId, Entity<InputState>, Subscription)>,
    /// Long ones that show whole.
    full: HashSet<String>,
    copied: Option<String>,
    reply: Option<(Item, String, String)>,
    reply_request: u64,
    said: (usize, String),
    line_w: Rc<Cell<f32>>,
    /// What the buttons of the line and of the list are for: when that changes, a press may be meant for what was there.
    line_for: ui::Quiet<Vec<Drawn>>,
    list_for: ui::Quiet<Vec<Drawn>>,
    /// The ones in the list that can be taken back.
    undo_for: ui::Quiet<Vec<String>>,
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
    rows.push(rows[0].clone());
    assert_eq!(selected_rows(&rows, picked), vec![rows[0].clone(), rows[2].clone()]);
}

fn review_key(row: &sb_core::api::PermissionReview) -> String {
    format!("{:?}", (&row.machine, &row.sid, &row.id, &row.review))
}

impl ForYou {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> ForYou {
        let todos = Todos::of(&app, cx);
        let subs = [
            cx.observe(&app, |s: &mut ForYou, _, cx| {
                if s.todos.read(cx).scope_id != s.app.read(cx).chat_home() {
                    // Old loads and receipts finish on their original entity. Keep its drafts
                    // for a return visit, but retire all controls bound to those items.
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
            inputs: HashMap::new(),
            full: HashSet::new(),
            copied: None,
            reply: None,
            reply_request: 0,
            said: (0, String::new()),
            line_w: Rc::new(Cell::new(0.)),
            line_for: Default::default(),
            undo_for: Default::default(),
            list_for: Default::default(),
            _subs: subs,
        }
    }

    pub fn set(&mut self, scope: Option<Scope>, bar: Option<Theme>) {
        if self.scope != scope {
            self.scope = scope;
            self.reply = None;
            self.open = false;
            self.inputs.clear();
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

    /// Whether a chat's process is asleep and would need to be started before sending.
    fn is_asleep(&self, key: &str, cx: &App) -> bool {
        self.app.read(cx).snap.session(key).is_some_and(|s| !s.alive && !s.is_acp())
    }

    /// Open each sleeping chat with its own question. Leave missing chats alone.
    pub(crate) fn send(&mut self, keys: &[String], window: &mut Window, cx: &mut Context<Self>) {
        if keys.iter().any(|k| self.todos.read(cx).saving(k)) {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let (asleep, up): (Vec<&String>, Vec<&String>) = keys
            .iter()
            .filter(|k| seen.insert(k.to_string()) && self.app.read(cx).snap.session(k).is_some())
            .partition(|k| self.is_asleep(k, cx));
        self.todos.update(cx, |t, cx| up.into_iter().for_each(|k| t.send(k, cx)));
        if !asleep.is_empty() {
            self.leave_line(window, cx);
            self.close(window, cx);
            for k in asleep.into_iter().rev() {
                cx.emit(SendAsleep(k.clone()));
            }
        }
    }

    /// This chat is up now, after the question.
    pub fn send_all(&mut self, key: &str, cx: &mut Context<Self>) {
        self.todos.update(cx, |t, cx| t.send(key, cx));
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
        let has = snap.sessions().into_iter().filter(|s| s.todo.is_some());
        match &self.scope {
            None => Vec::new(),
            Some(Scope::All) => {
                let mut l: Vec<&Session> = has.collect();
                l.sort_by_key(|s| s.todo.as_ref().is_none_or(|t| t.blocking == 0));
                l.into_iter().map(|s| s.key.clone()).collect()
            }
            Some(Scope::Chat(k)) => {
                let subs = has.filter(|s| s.key != *k && s.parent.as_ref() == Some(k)).map(|s| s.key.clone());
                std::iter::once(k.clone()).chain(subs).collect()
            }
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
            1 => name.replacen(" for you", " for you, 1 of them from a sub-chat", 1),
            subs => name.replacen(" for you", &format!(" for you, {subs} of them from sub-chats"), 1),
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
            self.say("This chat has no tasks for you.".into(), cx)
        }
    }

    fn handle(&self, id: &str, cx: &App) -> FocusHandle {
        if let Some((_, input, _)) = self.inputs.get(id) {
            return input.focus_handle(cx);
        }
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
            Some(go) if go == "l-" => {
                if let Some(s) = self.blocker(cx) {
                    self.ready(true, &s.item, window, cx);
                    let what = match s.item.answer {
                        _ if !s.item.open() => "l-send".to_string(),
                        None => format!("l-box:{}", who(&s.item)),
                        Some(Answer::YesNo) => format!("l-Yes:{}", who(&s.item)),
                        Some(Answer::Text) => format!("l-type:{}", who(&s.item)),
                    };
                    self.handle(&what, cx).focus(window, cx);
                }
            }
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
        line: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // (in the list Undo comes up where the answer was given, and takes the keys)
        if act == Act::Reopen && (self.todos.read(cx).told(key) || !line && self.undo_for.dead(None)) {
            return;
        }
        // After a tick the keys stay on the box. Where the buttons go away they move to Undo, and in the line to
        // what comes next there.
        if line && self.line_focus.contains_focused(window, cx) {
            self.go = Some("l-".into());
        } else if !line && matches!(act, Act::Answer(_) | Act::Dismiss) && self.focus.contains_focused(window, cx) {
            self.go = Some(format!("undo:{key}/{id}"));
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

    fn save(&mut self, key: &str, id: &str, line: bool, window: &mut Window, cx: &mut Context<Self>) {
        let d = self.todos.read(cx).drafts.get(&(key.to_string(), id.to_string())).cloned().unwrap_or_default();
        if !d.text.trim().is_empty() {
            self.act((key, id, d.rev), Act::Answer(d.text.trim().to_string()), line, window, cx);
        }
    }

    /// The field for an answer that is typed, in this window. The line and the list have their own, and both show
    /// what was typed in either.
    fn ready(&mut self, line: bool, it: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if it.answer != Some(Answer::Text) || !it.open() {
            return;
        }
        let name = format!("{}type:{}", if line { "l-" } else { "" }, who(it));
        let win = window.window_handle().window_id();
        if self.inputs.get(&name).is_none_or(|(w, ..)| *w != win) {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Your answer")
                    .validate(|s: &str, _| s.chars().count() <= todo::ANSWER_MAX)
            });
            let at = (it.key.clone(), it.id.clone());
            let sub = cx.subscribe_in(&input, window, move |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let v = input.read(cx).value().to_string();
                    this.todos.update(cx, |t, cx| t.typed(&at, v, cx));
                }
                InputEvent::PressEnter { .. } if !this.dead(line, None) => this.save(&at.0, &at.1, line, window, cx),
                _ => {}
            });
            self.inputs.insert(name.clone(), (win, input, sub));
        }
        let draft = self.todos.read(cx).draft(it);
        let input = self.inputs[&name].1.clone();
        if *input.read(cx).value() != *draft && !input.focus_handle(cx).is_focused(window) {
            input.update(cx, |i, cx| i.set_value(draft, window, cx));
        }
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

    fn go_to(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.before = None;
        self.close(window, cx);
        self.app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key, resume: false }));
    }

    fn title(&self, key: &str, cx: &App) -> String {
        self.app.read(cx).snap.session(key).map(|s| s.topic.clone()).unwrap_or_default()
    }

    // ---------- drawing ----------

    /// Yes and No, a field, Copy and the link: what an open item can take. `at`: its place in the list, or None for
    /// the line.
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
        match it.answer {
            Some(Answer::YesNo) => {
                for word in ["Yes", "No"] {
                    let (k, i, rev) = (it.key.clone(), it.id.clone(), it.rev.clone());
                    out.push(
                        btn(&format!("{pre}{word}:{who}"), format!("{word}, {}", it.text))
                            .px(px(14.))
                            .child(word)
                            .on_click(self.press(line, cx, move |this, window, cx| {
                                let act = Act::Answer(word.to_lowercase());
                                this.act((&k, &i, rev.clone()), act, line, window, cx)
                            }))
                            .into_any_element(),
                    );
                }
            }
            Some(Answer::Text) => {
                let name = format!("{pre}type:{who}");
                if let Some((_, input, _)) = self.inputs.get(&name) {
                    if !line {
                        self.stops.borrow_mut().push((name.clone(), at));
                    }
                    out.push(
                        div()
                            .id(SharedString::from(format!("box-{name}")))
                            .role(Role::Group)
                            .aria_label(format!("Your answer to: {}", it.text))
                            .h(ui::font(28.))
                            .flex_1()
                            .min_w(px(if line { 170. } else { 120. }))
                            .when(line, |d| d.max_w(px(260.)))
                            .px(px(9.))
                            .flex()
                            .items_center()
                            .rounded(px(ui::R_CTRL))
                            .bg(if t.dark { t.bg2 } else { t.panel })
                            .shadow(vec![Theme::ring(edge)])
                            .text_size(crate::ui::font(13.))
                            .text_color(t.ink)
                            .child(gpui_base::Input::new(input))
                            .into_any_element(),
                    );
                    let id = format!("{pre}save:{who}");
                    let (k, i) = (it.key.clone(), it.id.clone());
                    out.push(if input.read(cx).value().trim().is_empty() {
                        let b = base(&id).role(Role::Button).aria_label("Save the answer").child("Save");
                        b.opacity(ui::OFF).cursor_default().into_any_element()
                    } else {
                        btn(&id, "Save the answer".into())
                            .child("Save")
                            .on_click(self.press(line, cx, move |this, window, cx| this.save(&k, &i, line, window, cx)))
                            .into_any_element()
                    });
                }
            }
            None => {}
        }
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

    /// The box in front, or a question mark where there is something to answer.
    fn mark(&self, t: &Theme, s: &Shown, at: Option<usize>, cx: &Context<Self>) -> AnyElement {
        let it = &s.item;
        if s.late.is_some() || it.answer.is_some() && it.open() {
            return div()
                .flex_none()
                .when(at.is_some(), |d| d.mt(px(3.)))
                .size(px(14.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .shadow(vec![Theme::ring(t.dim)])
                .text_size(crate::ui::font(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(t.dim)
                .child(if s.late.is_some() { "!" } else { "?" })
                .into_any_element();
        }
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
                let act = if on { Act::Reopen } else { Act::Done };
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
        let (k, i) = (it.key.clone(), it.id.clone());
        let mark = self.mark(t, s, Some(at), cx);
        let live = it.open() && s.late.is_none();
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
        if live && matches!(&self.scope, Some(Scope::Chat(k)) if *k != it.key) {
            let name = self.title(&it.key, cx);
            let id = format!("sub:{who}");
            let (k, ink) = (k.clone(), t.ink2);
            let b = ui::focusable_flat(div().id(SharedString::from(id.clone())), t);
            col = col.child(
                div().flex().child(
                    self.stop(b, &id, Some(at), cx)
                        .aria_label(format!("Go to the sub-chat {name}"))
                        .min_w_0()
                        .rounded(px(ui::R_MIN))
                        .cursor_pointer()
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim)
                        .hover(move |d| d.text_color(ink))
                        .child(ui::line(format!("From the sub-chat {name}")))
                        .on_click(self.press(false, cx, move |this, window, cx| this.go_to(k.clone(), window, cx))),
                ),
            );
        }
        if let Some(why) = s.late {
            let typed = self.todos.read(cx).draft(it);
            let (id, text) = (format!("keep:{who}"), typed.clone());
            let done = self.copied.as_ref() == Some(&id);
            let keep = self
                .stop(ui::line_btn(t, SharedString::from(id.clone()), 28.).bg(t.panel), &id, Some(at), cx)
                .aria_label("Copy what you typed")
                .child(ui::icon(if done { "check" } else { "copy" }, 13., t.dim))
                .child(if done { "Copied" } else { "Copy" })
                .on_click(self.press(false, cx, move |this, _, cx| this.copy(id.clone(), text.clone(), "Copied.", cx)));
            let drop = self
                .quiet(t, format!("drop:{who}"), format!("Remove, {}", it.text), "Remove", None, at, cx)
                .h(ui::font(28.))
                .on_click(
                    self.press(false, cx, move |this, _, cx| this.todos.update(cx, |t, cx| t.drop_late(&k, &i, cx))),
                );
            col = col
                .child(small(t, why).mt(px(3.)).text_color(t.ink2))
                .child(small(t, format!("You typed: {typed}")).mt(px(2.)))
                .child(div().mt(px(6.)).pb(px(5.)).flex().gap(px(6.)).child(keep).child(drop));
        } else if live {
            col = self.open_row(t, s, at, col, cx);
        } else {
            let undo = (!self.todos.read(cx).told(&it.key)).then(|| {
                self.quiet(t, format!("undo:{who}"), format!("Undo, {}", it.text), "Undo", Some("undo"), at, cx)
            });
            col = col.child(
                div()
                    .mt(px(1.))
                    .mr(px(-6.))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(small(t, it.result()).flex_1().py(px(3.)).text_color(t.ink2))
                    .children(undo.map(|b| {
                        b.on_click(self.press(false, cx, move |this, window, cx| {
                            this.act((&k, &i, Rev::Null), Act::Reopen, false, window, cx)
                        }))
                    })),
            );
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
        let dismiss = self.quiet(t, format!("drop:{who}"), format!("Dismiss, {}", it.text), "Dismiss", None, at, cx);
        col.when(it.blocks, |d| {
            d.child(
                div()
                    .mt(px(1.))
                    .text_size(crate::ui::font(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.need)
                    .child("The chat needs this before it can continue."),
            )
        })
        .children(it.command.as_ref().map(|c| {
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
                .when(it.at > 0., |d| d.child(format!("Asked at {}", fmt::time(it.at))))
                .child(ui::spacer())
                .child(dismiss.on_click(self.press(false, cx, move |this, window, cx| {
                    this.act((&k, &i, rev.clone()), Act::Dismiss, false, window, cx)
                }))),
        )
    }

    /// What it shows, in order. Where every chat is listed, each chat's items are together.
    fn groups(&self, cx: &App) -> Vec<(Option<String>, Vec<Shown>)> {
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
                    ui::line_btn(t, SharedString::from(format!("review-{}", review_key(first))), 36.)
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
                    ui::line_btn(t, SharedString::from(format!("select-{id}")), 36.)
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
            let still_same = self.app.read(cx).snap.session(&key).is_some_and(|s| {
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
        let title = if all { "Tasks for you" } else { "What this chat needs" };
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
            )
            .children(self.foot(&t, cx));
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
            return d.child(small(t, "All tasks complete.")).into_any_element();
        }
        let Some(e) = error else {
            return d.child(ui::loading(t, "fy-load", "Loading the list")).into_any_element();
        };
        d.child(
            small(t, format!("Couldn't load your tasks. {e} Check the connection and reopen the list."))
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

    /// How what was ticked and answered gets to the agent.
    fn foot(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let todos = self.todos.read(cx);
        let mut keys = self.keys(cx);
        keys.retain(|k| todos.count(k, cx).unsent > 0);
        let n: u32 = keys.iter().map(|k| todos.count(k, cx).unsent).sum();
        if n == 0 {
            return None;
        }
        let how: Vec<Sending> = keys.iter().map(|k| todos.sending(k)).collect();
        let failed = how.iter().find_map(|s| if let Sending::Failed(w) = s { Some(w.clone()) } else { None });
        let going = how.contains(&Sending::Going);
        let saving = keys.iter().any(|k| todos.saving(k));
        let waits = how.iter().all(|s| *s == Sending::Waits);
        let next = how.iter().all(|s| *s == Sending::Next);
        let blocks = keys.iter().any(|k| todos.shown(k).iter().any(|s| s.item.blocks && s.item.waits_to_go()));
        let (text, ink) = match failed {
            Some(w) => (w, t.bad),
            None if waits => (WAITS.to_string(), t.dim),
            None if self.scope == Some(Scope::All) => (format!("{n} ready to send."), t.dim),
            None => (todo::goes(n), t.dim),
        };
        let send = if blocks {
            ui::primary_btn(t, "send", 28.).text_size(crate::ui::font(12.5))
        } else {
            ui::line_btn(t, "send", 28.).bg(t.panel).font_weight(FontWeight::SEMIBOLD)
        };
        let send = (!waits && !next).then(|| {
            if going || saving {
                return send.child(if saving { "Saving" } else { "Sending" }).opacity(ui::OFF).cursor_default();
            }
            self.stop(send, "send", None, cx).aria_label("Send now").child("Send now").on_click(self.press(
                false,
                cx,
                move |this, window, cx| this.send(&keys, window, cx),
            ))
        });
        Some(
            div()
                .flex_none()
                .pt(px(9.))
                .pr(px(10.))
                .pb(px(9.))
                .pl(px(14.))
                .min_h(crate::ui::font(46.))
                .border_t_1()
                .border_color(t.line)
                .flex()
                .items_center()
                .gap(px(10.))
                .child(small(t, text).flex_1().text_color(ink))
                .children(send)
                .into_any_element(),
        )
    }

    /// What the line under the header shows: the first thing this chat's agent can't go on without, or the one that's
    /// done with and not sent yet. None: no line.
    fn blocker(&self, cx: &App) -> Option<Shown> {
        let Some(Scope::Chat(k)) = &self.scope else { return None };
        let todos = self.todos.read(cx);
        let mut l: Vec<Shown> = todos.shown(k).into_iter().filter(|s| s.item.blocks && s.late.is_none()).collect();
        l.retain(|s| !todos.folded.contains(&(k.clone(), s.item.id.clone())));
        l.sort_by(|a, b| b.item.open().cmp(&a.item.open()).then(todo::order(&a.item, &b.item)));
        l.into_iter().next()
    }

    /// The line goes, or the person is done with it: the keys go back to the chat.
    fn leave_line(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.line_focus.contains_focused(window, cx)
            && let Some(home) = &self.home
        {
            home.focus(window, cx);
        }
    }

    fn fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Scope::Chat(k)) = self.scope.clone() else { return };
        self.leave_line(window, cx);
        self.todos.update(cx, |t, cx| {
            let blocking = t.shown(&k).into_iter().filter(|s| s.item.blocks);
            t.folded.extend(blocking.map(|s| (k.clone(), s.item.id)).collect::<Vec<_>>());
            cx.notify();
        });
        self.say("Folded. It is still in your list.".into(), cx);
    }

    /// The line under the header (`Line` draws it).
    fn line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = self.blocker(cx).filter(|_| !self.hushed) else { return div().into_any_element() };
        let it = &s.item;
        self.line_for.see(vec![as_drawn(it)]);
        self.ready(true, it, window, cx);
        let t = self.bar.unwrap_or_else(|| Theme::get(cx));
        let wide = f32::from(window.viewport_size().width) >= NARROW;
        let text = ui::wrap(it.text.clone())
            .text_size(crate::ui::font(13.5))
            .line_height(relative(1.4))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if it.open() { t.ink } else { t.dim })
            .text_ellipsis()
            .map(|d| if wide { d.whitespace_nowrap().overflow_hidden() } else { d.line_clamp(2) });
        let room = self.line_w.get();
        // (`room` counts what "Read all" takes, so the button can't switch itself on and off)
        let cut = room > 0.
            && if wide { natural(&it.text, 13.5, window) > room } else { lines(&it.text, 13.5, room, window) > 2 };
        let (seen, me) = (self.line_w.clone(), cx.entity().downgrade());
        let extra = if cut && wide { READ_W } else { 0. };
        let measure = canvas(
            move |b, _, cx| {
                let w = f32::from(b.size.width) + extra;
                if (seen.replace(w) - w).abs() > 0.5 {
                    cx.defer(move |cx| drop(me.update(cx, |_, cx| cx.notify())));
                }
            },
            |_, _, _, _| {},
        );
        let cell = div().relative().min_w_0().child(text).child(measure.absolute().inset_0());
        let read = cut.then(|| {
            let who = who(it);
            self.stop(ui::link(&t, "l-read", "Read all"), "l-read", None, cx)
                .aria_label("Read all of it in the list")
                .text_size(crate::ui::font(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(self.press(true, cx, move |this, window, cx| {
                    this.show(window, cx);
                    this.full.insert(who.clone());
                }))
        });
        let word = div()
            .min_w_0()
            .text_size(crate::ui::font(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if it.open() { t.need } else { t.ink2 })
            .child(ui::line(if it.open() { "Waiting for you".to_string() } else { it.result() }).max_w(px(320.)));
        let after = self.line_end(&t, &s, cx);
        let fold = self
            .stop(ui::icon_btn(&t, "l-fold", "up", 26.).aria_label("Collapse this item"), "l-fold", None, cx)
            .tooltip(ui::tip_text("Collapse this item"))
            .on_click(self.press(true, cx, move |this, window, cx| this.fold(window, cx)));
        let mark = self.mark(&t, &s, None, cx);
        let row = || div().min_w_0().flex().items_center().gap(px(10.));
        let body = if wide {
            row()
                .child(mark)
                .child(word.flex_none())
                .child(cell.flex_1())
                .children(read)
                .child(row().gap(px(6.)).flex_none().children(after))
                .child(fold)
        } else {
            let under = row().gap(px(6.)).flex_wrap().pl(px(24.));
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(row().child(mark).child(word.flex_1()).child(fold))
                .child(div().w_full().pl(px(24.)).child(cell))
                .child(under.children(read).children(after))
        };
        div()
            .id("fy-line")
            .debug_selector(|| "fy-line".into())
            // (the open list has it too. Its room stays, so the list's button and a terminal don't move)
            .when(self.open, |d| d.invisible())
            .role(Role::Group)
            .aria_label("The agent waits for this")
            .track_focus(&self.line_focus)
            .key_context("Board ForYouLine")
            .on_action(cx.listener(|_, _: &crate::view::FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &crate::view::FocusPrev, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &crate::view::Escape, window, cx| this.leave_line(window, cx)))
            .relative()
            .flex_none()
            .min_h(crate::ui::font(44.))
            .px(px(16.))
            .py(px(7.))
            .flex()
            .flex_col()
            .justify_center()
            .border_b_1()
            .border_color(t.line)
            .bg(mix(t.panel, t.need, if t.dark { 0.12 } else { 0.05 }))
            .child(div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(t.need))
            .child(div().debug_selector(|| "fy-line-body".into()).child(body))
            .into_any_element()
    }

    /// The line's right side: what to do, or once that's done, how it gets to the agent.
    fn line_end(&self, t: &Theme, s: &Shown, cx: &Context<Self>) -> Vec<AnyElement> {
        let it = &s.item;
        let (k, i) = (it.key.clone(), it.id.clone());
        let mut out: Vec<AnyElement> = Vec::new();
        if it.open() {
            if let Some(say) = s.changed {
                out.push(small(t, say).text_color(t.need).into_any_element());
            }
            if let Some(why) = &s.failed {
                out.push(small(t, why.clone()).text_color(t.bad).into_any_element());
                out.push(
                    self.stop(ui::line_btn(t, "l-again", 28.).bg(t.panel), "l-again", None, cx)
                        .child("Try again")
                        .on_click(
                            self.press(true, cx, move |this, _, cx| this.todos.update(cx, |t, cx| t.again(&k, &i, cx))),
                        )
                        .into_any_element(),
                );
            }
            out.extend(self.controls(t, it, None, cx));
            return out;
        }
        let how = self.todos.read(cx).sending(&it.key);
        let (say, ink) = match &how {
            Sending::Failed(w) => (w.clone(), t.bad),
            Sending::Waits => (WAITS.to_string(), t.ink2),
            Sending::Next => ("It goes with your next message.".into(), t.ink2),
            _ => ("The chat can continue after you send this.".into(), t.ink2),
        };
        out.push(small(t, say).text_color(ink).into_any_element());
        if !matches!(how, Sending::Going | Sending::Waits) {
            let k = k.clone();
            out.push(
                self.stop(
                    ui::ghost(t, "l-undo", Some("Undo"), Some("undo")).h(crate::ui::font(28.)),
                    "l-undo",
                    None,
                    cx,
                )
                .aria_label(format!("Undo, {}", it.text))
                .on_click(self.press(true, cx, move |this, window, cx| {
                    this.act((&k, &i, Rev::Null), Act::Reopen, true, window, cx)
                }))
                .into_any_element(),
            );
        }
        if !matches!(how, Sending::Waits | Sending::Next) {
            let b = ui::primary_btn(t, "l-send", 28.).text_size(crate::ui::font(12.5));
            out.push(if self.todos.read(cx).saving(&k) {
                b.child("Saving").opacity(ui::OFF).cursor_default().into_any_element()
            } else if how == Sending::Going {
                b.child("Sending").opacity(ui::OFF).cursor_default().into_any_element()
            } else {
                self.stop(b, "l-send", None, cx)
                    .aria_label("Send now")
                    .child("Send now")
                    .on_click(
                        self.press(true, cx, move |this, window, cx| this.send(std::slice::from_ref(&k), window, cx)),
                    )
                    .into_any_element()
            });
        }
        out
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

/// The dot while an agent waits, else a list, else a tick for what's only left to send.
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

fn natural(text: &str, size: f32, window: &Window) -> f32 {
    let r = run(text.len(), FontWeight::MEDIUM, gpui::black());
    f32::from(window.text_system().shape_line(text.to_string().into(), px(size), &[r], None).width).ceil()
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
            self.undo_for.see(shown.iter().filter(|s| !s.item.open()).map(|s| who(&s.item)).collect());
            for s in shown {
                if s.late.is_none() {
                    self.ready(false, &s.item, window, cx);
                }
            }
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

/// Above the box a message is typed in: what goes along with it.
pub fn along(f: &Entity<ForYou>, cx: &App) -> Option<String> {
    let f = f.read(cx);
    let Some(Scope::Chat(k)) = &f.scope else { return None };
    todo::along(f.todos.read(cx).count(k, cx).unsent)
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
        Some(t) => t.read(cx).count(&s.key, cx),
        None => s.todo.clone()?,
    };
    let card = s.ask_now(AppState::now()).is_some_and(|a| a.todo.is_some());
    (n.open > 0 && !(card && n.open == 1)).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyDownEvent, TestAppContext};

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
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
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

    fn at(f: &Entity<ForYou>, cx: &mut gpui::VisualTestContext) -> String {
        f.read_with(cx, |f, _| f.at.clone()).map(|(s, _)| s).unwrap_or_default()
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
            f.close(window, cx);
        });
        cx.run_until_parked();
        assert!(f.read_with(cx, |f, _| f.reply.is_none()));
    }

    #[gpui::test]
    fn the_keys_walk_the_list_and_answer(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        cx.simulate_keystrokes("secondary-shift-y"); // (the page isn't a board: nothing opens)
        f.update_in(cx, |f, window, cx| f.toggle(window, cx));
        cx.run_until_parked();
        assert_eq!(at(&f, cx), "Yes:studio:a1/yes", "what blocks is first");
        cx.simulate_keystrokes("down");
        assert_eq!(at(&f, cx), "box:studio:a1/tick");
        cx.simulate_keystrokes("tab");
        assert_eq!(at(&f, cx), "drop:studio:a1/tick");
        cx.simulate_keystrokes("down");
        assert_eq!(at(&f, cx), "type:studio:a1/type");
        cx.simulate_input("Two days");
        assert_eq!(todos.read_with(cx, |t, _| t.shown(KEY).len()), 3);
        f.update(cx, |f, _| f.list_for.wake());
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        // it went out, and with no server it's back, with what was typed and why
        let s = todos.read_with(cx, |t, _| t.shown(KEY).into_iter().find(|s| s.item.id == "type").unwrap());
        assert!(s.item.open() && s.failed.as_ref().is_some_and(|w| w.starts_with("Not saved.")), "{:?}", s.failed);
        assert_eq!(todos.read_with(cx, |t, _| t.draft(&s.item)), "Two days");
        cx.simulate_keystrokes("escape");
        assert!(!f.read_with(cx, |f, _| f.is_open()));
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
    fn send_now_waits_for_the_tick_to_be_saved(cx: &mut TestAppContext) {
        let (_, todos, cx) = page(three(), cx);
        todos.update(cx, |t, cx| {
            t.act(KEY, "tick", Act::Done, cx);
            t.send(KEY, cx);
            assert!(t.saving(KEY) && !t.told(KEY));
            t.acted(KEY, "tick", (Act::Done, Rev::Null), Ok(Default::default()), cx);
            assert!(!t.saving(KEY) && !t.told(KEY));
        });
    }

    #[gpui::test]
    fn a_tick_that_could_not_be_sent_is_open_again(cx: &mut TestAppContext) {
        let (_, todos, cx) = page(three(), cx);
        todos.update(cx, |t, cx| {
            t.act(KEY, "tick", Act::Done, cx);
            assert_eq!((t.count(KEY, cx).open, t.count(KEY, cx).unsent), (2, 1), "ticked at once");
            t.acted(KEY, "tick", (Act::Done, Rev::Null), Err(CoreError::Unreachable), cx);
            assert_eq!((t.count(KEY, cx).open, t.count(KEY, cx).unsent), (3, 0));
            t.again(KEY, "tick", cx);
            assert_eq!(t.count(KEY, cx).open, 2);
            t.act(KEY, "tick", Act::Reopen, cx); // (Undo before the tick got there)
            assert_eq!(t.count(KEY, cx).open, 3);
            t.acted(KEY, "tick", (Act::Done, Rev::Null), Ok(Default::default()), cx);
            assert_eq!(t.count(KEY, cx).open, 3, "and the undo follows it");
        });
    }

    #[gpui::test]
    fn what_was_typed_stays_when_the_item_is_closed_elsewhere(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        f.update_in(cx, |f, window, cx| f.show(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down down");
        cx.simulate_input("Two d");
        let mut now = three();
        now[1]["state"] = "answered".into();
        now[1]["said"] = "Three days".into();
        todos.update(cx, |t, cx| t.loaded(KEY, 0, Ok(items(now)), cx));
        cx.run_until_parked();
        let late = todos.read_with(cx, |t, _| t.shown(KEY).into_iter().find(|s| s.item.id == "type").unwrap());
        assert_eq!(late.late, Some("This was answered on another device."));
        assert_eq!(todos.read_with(cx, |t, _| t.draft(&late.item)), "Two d");
        assert_eq!(todos.read_with(cx, |t, cx| t.count(KEY, cx).open), 2);
        assert_eq!(at(&f, cx), "keep:studio:a1/type", "the keys stay with it");
        todos.update(cx, |t, cx| t.drop_late(KEY, "type", cx));
        let (open, late) =
            todos.read_with(cx, |t, _| (t.shown(KEY).len(), t.shown(KEY).iter().any(|s| s.late.is_some())));
        assert_eq!((open, late), (3, false), "now it shows as answered, until it's sent");
    }

    #[gpui::test]
    fn an_answer_is_only_for_what_was_shown(cx: &mut TestAppContext) {
        let (_, todos, cx) = page(three(), cx);
        let mut now = three();
        now[2]["text"] = "May everything be deleted?".into();
        now[2]["rev"] = 2.into();
        let item = serde_json::from_value(now[2].clone()).unwrap();
        todos.update(cx, |t, cx| {
            t.act(KEY, "yes", Act::Answer("yes".into()), cx);
            let done = todo::ApiDone { item: Some(item), changed: true };
            t.acted(KEY, "yes", (Act::Answer("yes".into()), Rev::Null), Ok(done), cx);
            let s = t.shown(KEY).into_iter().find(|s| s.item.id == "yes").unwrap();
            assert!(
                s.item.open() && s.changed.is_some() && s.failed.is_none(),
                "it's asked again, and nothing resends"
            );
            assert_eq!(s.item.text, "May everything be deleted?");
            // a failed one is tried again for the words it was pressed under
            t.acted(KEY, "tick", (Act::Done, 1.into()), Err(CoreError::Unreachable), cx);
            assert!(matches!(&t.lists[KEY].marks["tick"], Mark::Failed { rev, .. } if *rev == 1));
        });
    }

    /// What the chat's button, the board's button and the two rows say.
    fn numbers(f: &Entity<ForYou>, cx: &mut gpui::VisualTestContext) -> (u32, u32, u32, u32) {
        cx.update(|_, cx| {
            let app = f.read(cx).app.clone();
            let all = cx.new(|cx| ForYou::new(app.clone(), cx));
            all.update(cx, |f, _| f.set(Some(Scope::All), None));
            let row = |k: &str| on_row(app.read(cx).snap.session(k).unwrap(), cx).map_or(0, |n| n.open);
            (f.read(cx).count(cx).open, all.read(cx).count(cx).open, row(KEY), row("studio:b1"))
        })
    }

    #[gpui::test]
    fn answered_and_dismissed_items_leave_only_the_child_open(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        for (id, act, left) in [
            ("type", Act::Answer("Two days".into()), 2),
            ("tick", Act::Dismiss, 1),
            ("yes", Act::Answer("yes".into()), 0),
        ] {
            for _ in 0..2 {
                todos.update(cx, |t, cx| t.acted(KEY, id, (act.clone(), Rev::Null), Ok(Default::default()), cx));
                assert_eq!(numbers(&f, cx), (left + 1, left + 1, left, 1));
                assert_eq!(todos.read_with(cx, |t, cx| t.count(KEY, cx).unsent), 3 - left);
            }
        }
    }

    #[gpui::test]
    fn every_number_says_the_same(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        assert_eq!(numbers(&f, cx), (4, 4, 3, 1), "the chat's has its sub-chat's in it");
        let name = f.read_with(cx, |f, cx| f.name(&f.count(cx), cx));
        assert_eq!(name, "4 things for you, 1 of them from a sub-chat, the agent waits for 1");
        // a tick counts everywhere at once
        todos.update(cx, |t, cx| t.act(KEY, "tick", Act::Done, cx));
        assert_eq!(numbers(&f, cx), (3, 3, 2, 1));
        todos.update(cx, |t, cx| t.acted(KEY, "tick", (Act::Done, Rev::Null), Ok(Default::default()), cx));
        assert_eq!(numbers(&f, cx), (3, 3, 2, 1));
        // the row moved on: a list that was read before that is no longer believed
        let app = f.read_with(cx, |f, _| f.app.clone());
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "a1", "title": "Shop", "status": "idle", "todo": {"open": 7, "rev": 2}},
                {"sid": "b1", "title": "Icons", "status": "idle", "todo": {"open": 1, "rev": 1}, "started_by": "chat",
                 "parent": {"machine": "studio", "sid": "a1"}}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        assert_eq!(numbers(&f, cx), (8, 8, 7, 1));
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

    #[gpui::test]
    fn the_line_shows_only_what_blocks_and_stays_folded(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        let line = |cx: &mut gpui::VisualTestContext| f.read_with(cx, |f, cx| f.blocker(cx).map(|s| s.item.id));
        assert_eq!(line(cx).as_deref(), Some("yes"));
        f.update_in(cx, |f, window, cx| f.fold(window, cx));
        assert_eq!(line(cx), None);
        let mut more = three();
        more.as_array_mut()
            .unwrap()
            .push(serde_json::json!({"id": "new", "text": "And this", "blocks": true, "at": 4}));
        todos.update(cx, |t, cx| t.loaded(KEY, 0, Ok(items(more)), cx));
        assert_eq!(line(cx).as_deref(), Some("new"), "another one blocks: it's back, with that one");
    }

    #[gpui::test]
    fn the_line_makes_way_for_the_open_list_and_nothing_moves(cx: &mut TestAppContext) {
        let (f, _, cx) = page(three(), cx);
        let line = |cx: &mut gpui::VisualTestContext| (cx.debug_bounds("fy-line"), cx.debug_bounds("fy-line-body"));
        let (room, body) = line(cx);
        assert!(room.is_some() && body.is_some());
        f.update_in(cx, |f, window, cx| f.toggle(window, cx));
        cx.run_until_parked();
        assert_eq!(line(cx), (room, None), "the question stands there once");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(line(cx), (room, body));
    }

    #[gpui::test]
    fn an_opened_list_starts_at_what_is_still_open(cx: &mut TestAppContext) {
        let mut l = three();
        (l[2]["state"], l[2]["reply"]) = ("answered".into(), "yes".into());
        let (f, todos, cx) = page(l.clone(), cx);
        let open = |cx: &mut gpui::VisualTestContext| {
            f.update_in(cx, |f, window, cx| f.toggle(window, cx));
            cx.run_until_parked();
            assert!(f.read_with(cx, |f, _| f.is_open()));
        };
        let first = f.read_with(cx, |f, cx| f.groups(cx)[0].1[0].item.id.clone());
        assert_eq!(first, "yes", "the answered one is on top");
        open(cx);
        assert_eq!(at(&f, cx), "box:studio:a1/tick");
        cx.simulate_keystrokes("escape");
        for i in 0..2 {
            l[i]["state"] = "done".into();
        }
        todos.update(cx, |t, cx| t.loaded(KEY, 0, Ok(items(l)), cx));
        open(cx);
        assert_eq!(at(&f, cx), "send", "with nothing open, on Send now");
    }

    fn blocking(n: usize) -> serde_json::Value {
        let one = |i| serde_json::json!({"id": format!("i{i}"), "text": format!("Step {i}"), "blocks": true, "at": i});
        (0..n).map(one).collect()
    }

    fn enter(cx: &mut gpui::VisualTestContext) {
        let k = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(KeyDownEvent { keystroke: k.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: k });
        cx.run_until_parked();
    }

    /// Moves with every press that went out and came back. (With no server here, as failed.)
    fn went(todos: &Entity<Todos>, cx: &mut gpui::VisualTestContext) -> u64 {
        cx.run_until_parked();
        todos.read_with(cx, |t, _| t.lists[KEY].epoch)
    }

    fn focus(f: &Entity<ForYou>, id: &str, cx: &mut gpui::VisualTestContext) {
        f.update_in(cx, |f, window, cx| f.handle(id, cx).focus(window, cx));
        cx.run_until_parked();
    }

    #[test]
    fn every_button_asks_if_it_was_meant() {
        let src: String = include_str!("foryou.rs").split_whitespace().collect();
        let src = src.split("#[cfg(test)]modtests").next().unwrap();
        // (the one more is the button that opens the list)
        assert_eq!(src.matches(".on_click(").count(), src.matches(".on_click(self.press(").count() + 1);
    }

    #[gpui::test]
    fn a_second_save_never_sends_the_next_draft(cx: &mut TestAppContext) {
        let one = |i: u8| serde_json::json!({"id": format!("i{i}"), "text": format!("Name {i}?"), "answer": "text", "blocks": true, "at": i});
        let (f, todos, cx) = page([1, 2].map(one).into(), cx);
        todos.update(cx, |t, cx| {
            t.typed(&(KEY.into(), "i1".into()), "Shop".into(), cx);
            t.typed(&(KEY.into(), "i2".into()), "Not don".into(), cx);
        });
        cx.run_until_parked();
        let into = |id: &str, cx: &mut gpui::VisualTestContext| {
            let name = format!("l-type:{KEY}/{id}");
            f.update_in(cx, |f, window, cx| f.inputs[&name].1.focus_handle(cx).focus(window, cx));
            cx.run_until_parked();
        };
        into("i1", cx);
        f.update(cx, |f, _| f.line_for.wake());
        let n = went(&todos, cx);
        enter(cx);
        assert_eq!(went(&todos, cx), n + 1, "the first one went out");
        let act = Act::Answer("Shop".into());
        todos.update(cx, |t, cx| t.acted(KEY, "i1", (act, Rev::Null), Ok(Default::default()), cx));
        cx.run_until_parked();
        assert_eq!(f.read_with(cx, |f, cx| f.blocker(cx).unwrap().item.id), "i2");
        let n = went(&todos, cx);
        into("i2", cx);
        enter(cx);
        focus(&f, "l-save:studio:a1/i2", cx);
        enter(cx);
        assert_eq!(went(&todos, cx), n, "neither Enter in the box nor Save sends what isn't done");
        f.update(cx, |f, _| f.line_for.wake());
        enter(cx);
        assert_eq!(went(&todos, cx), n + 1);
    }

    #[gpui::test]
    fn a_second_enter_does_not_take_the_answer_back(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        f.update_in(cx, |f, window, cx| f.show(window, cx));
        cx.run_until_parked();
        let act = Act::Answer("yes".into());
        todos.update(cx, |t, cx| t.acted(KEY, "yes", (act, Rev::Null), Ok(Default::default()), cx));
        cx.run_until_parked();
        focus(&f, "undo:studio:a1/yes", cx);
        f.update(cx, |f, _| f.list_for.wake()); // (what is in the list is the same)
        let n = went(&todos, cx);
        enter(cx);
        assert_eq!(went(&todos, cx), n);
        f.update(cx, |f, _| f.undo_for.wake());
        enter(cx);
        assert_eq!(went(&todos, cx), n + 1, "later it does");
    }

    #[gpui::test]
    fn try_again_waits_a_moment_too(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        let gone = Err(CoreError::Unreachable);
        todos.update(cx, |t, cx| t.acted(KEY, "tick", (Act::Done, Rev::Null), gone, cx));
        f.update_in(cx, |f, window, cx| f.show(window, cx));
        cx.run_until_parked();
        focus(&f, "again:studio:a1/tick", cx);
        let n = went(&todos, cx);
        enter(cx);
        assert_eq!(went(&todos, cx), n);
        f.update(cx, |f, _| f.list_for.wake());
        enter(cx);
        assert_eq!(went(&todos, cx), n + 1);
    }

    #[gpui::test]
    fn a_second_press_never_ticks_the_next_one(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(blocking(3), cx);
        let open = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            let l = todos.read_with(cx, |t, _| t.shown(KEY));
            l.into_iter().filter(|s| s.item.open() && s.failed.is_none()).map(|s| s.item.id).collect::<Vec<_>>()
        };
        f.update_in(cx, |f, window, cx| f.handle("l-box:studio:a1/i0", cx).focus(window, cx));
        cx.run_until_parked();
        enter(cx);
        assert_eq!(open(cx), ["i0", "i1", "i2"], "it just came up");
        f.update(cx, |f, _| f.line_for.wake());
        enter(cx);
        // (with no server here the tick comes back as failed)
        assert_eq!(open(cx), ["i1", "i2"]);
        todos.update(cx, |t, cx| t.acted(KEY, "i0", (Act::Done, Rev::Null), Ok(Default::default()), cx));
        cx.run_until_parked();
        assert_eq!(f.read_with(cx, |f, cx| f.blocker(cx).unwrap().item.id), "i1");
        f.update_in(cx, |f, window, cx| f.handle("l-box:studio:a1/i1", cx).focus(window, cx));
        enter(cx);
        assert_eq!(open(cx), ["i1", "i2"], "nobody has read this one yet");
        f.update(cx, |f, _| f.line_for.wake());
        enter(cx);
        assert_eq!(open(cx), ["i2"]);
    }

    #[gpui::test]
    fn a_typed_answer_is_for_the_question_it_was_begun_under(cx: &mut TestAppContext) {
        let mut l = three();
        l[1]["rev"] = 1.into();
        let (f, todos, cx) = page(l.clone(), cx);
        f.update_in(cx, |f, window, cx| f.show(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("down down");
        cx.simulate_input("Two d");
        l[1]["text"] = "What should be deleted?".into();
        l[1]["rev"] = 2.into();
        todos.update(cx, |t, cx| t.loaded(KEY, 0, Ok(items(l.clone())), cx));
        cx.run_until_parked();
        cx.simulate_input("ays");
        let now = |cx: &mut gpui::VisualTestContext| {
            let find = |t: &Todos| t.shown(KEY).into_iter().find(|s| s.item.id == "type").unwrap();
            todos.read_with(cx, |t, _| {
                (find(t), t.draft(&find(t).item), t.drafts[&(KEY.into(), "type".into())].rev.clone())
            })
        };
        let (s, text, rev) = now(cx);
        assert_eq!((s.changed, text.as_str(), rev), (Some(CHECK), "Two days", 1.into()));
        f.update(cx, |f, _| f.list_for.wake());
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        todos.read_with(cx, |t, _| {
            let sent = matches!(&t.lists[KEY].marks["type"], Mark::Failed { rev, .. } if *rev == 1);
            assert!(sent, "it went out for the old question, so the server doesn't take it");
        });
        let item = serde_json::from_value(l[1].clone()).unwrap();
        let done = todo::ApiDone { item: Some(item), changed: true };
        let act = Act::Answer("Two days".into());
        todos.update(cx, |t, cx| t.acted(KEY, "type", (act, 1.into()), Ok(done), cx));
        let (s, text, rev) = now(cx);
        assert_eq!(
            (s.changed, text.as_str(), rev),
            (Some(SAVE_AGAIN), "Two days", 2.into()),
            "one more press sends it"
        );
    }

    #[gpui::test]
    fn nothing_waits_once_the_row_says_so_also_after_a_failed_load(cx: &mut TestAppContext) {
        let (f, todos, cx) = page(three(), cx);
        todos.update(cx, |t, cx| t.loaded(KEY, 0, Err(CoreError::Unreachable), cx));
        assert!(f.read_with(cx, |f, cx| f.blocker(cx).is_some()));
        let app = f.read_with(cx, |f, _| f.app.clone());
        app.update(cx, |a, cx| {
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
                "sessions": [{"sid": "a1", "title": "Shop", "status": "idle"}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(f.read_with(cx, |f, cx| f.blocker(cx).is_none()));
        assert!(todos.read_with(cx, |t, _| t.lists[KEY].items.is_empty() && t.lists[KEY].error.is_none()));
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

    #[gpui::test]
    fn asleep_chat_is_marked_for_the_board_list(cx: &mut TestAppContext) {
        let (f, _, cx) = page(three(), cx);
        let app = f.read_with(cx, |f, _| f.app.clone());
        app.update(cx, |a, cx| {
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
            "sessions": [
                {"sid": "a1", "title": "Sleeping", "kind": "background", "status": "stopped"},
                {"sid": "a2", "title": "Running", "kind": "background", "status": "idle"},
                {"sid": "a3", "title": "Agy", "agent": "antigravity", "status": "stopped"}
            ]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            cx.notify();
        });
        cx.run_until_parked();
        f.read_with(cx, |f, cx| {
            assert!(f.is_asleep("studio:a1", cx));
            assert!(!f.is_asleep("studio:a2", cx));
            assert!(!f.is_asleep("studio:a3", cx));
        });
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
