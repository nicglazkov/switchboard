//! The conversation in a terminal tab or a chat without a terminal. Its messages and tools, the questions
//! it asks with exactly the answers it offers, a box to write in, and Stop. It sits in a tab as a terminal does
//! (term/mod.rs `page`), so tabs, windows and the floating sheet work the same. What it may say and do is sb_core::talk.

use crate::ui::ControlName;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext, ClickEvent, Context, Div, Entity, Focusable, FontWeight, HighlightStyle, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription,
    TextLayout, Window, WindowId, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, TextareaState};
use sb_core::CoreError;
use sb_core::accounts::Agent;
use sb_core::find::{Hay, Hit, Hits, is_cut};
use sb_core::model::Lamp;
use sb_core::talk::{self, ApiRequest, Choice, Outcome, Page, Row, SendState, ToolState};

use crate::find::{FindBar, Source};
use crate::requests::{HasRequest, RequestForm, Stand};
use crate::state::{AppEvent, AppState};
use crate::theme::{NUM, Theme};
use crate::ui;

fn suggestions(text: &str, names: &[String], agent: Agent) -> Vec<String> {
    if text.starts_with('/') && !text.contains(char::is_whitespace) {
        let commands: &[&str] = match agent {
            Agent::Claude | Agent::Silk => &["/model", "/permissions", "/compact", "/review", "/help"],
            Agent::Codex => &["/model", "/approvals", "/compact", "/review", "/help"],
            _ => &[],
        };
        return commands.iter().copied().filter(|s| s.starts_with(text) && *s != text).map(str::to_owned).collect();
    }
    let Some(prefix) = text
        .split_whitespace()
        .last()
        .and_then(|s| s.strip_prefix('@'))
        .filter(|_| !text.ends_with(char::is_whitespace))
    else {
        return Vec::new();
    };
    names
        .iter()
        .filter(|n| n.starts_with(prefix) && !n.contains(char::is_control))
        .take(5)
        .map(|n| format!("@{n}"))
        .collect()
}

#[test]
fn completions_belong_to_this_provider_and_last_word() {
    let names = ["猫.rs".to_string(), "x.txt".to_string()];
    assert_eq!(suggestions("Read @猫", &names, Agent::Codex), vec!["@猫.rs"]);
    assert!(suggestions("Read @猫 ", &names, Agent::Codex).is_empty());
    assert_eq!(suggestions("/per", &[], Agent::Claude), vec!["/permissions"]);
    assert!(suggestions("/per", &[], Agent::Codex).is_empty());
    assert!(suggestions("/model", &[], Agent::Claude).is_empty());
}

fn original_chat(current: &str, failed: Option<&str>) -> Option<String> {
    failed.filter(|key| *key != current && !key.trim().is_empty()).map(str::to_owned)
}

pub(crate) fn open_original(snap: &sb_core::model::Snapshot, key: &str) -> AppEvent {
    // The old chat can already have left the board by the time sign-in fails.
    if snap.session(key).is_none()
        && let Some((machine, sid)) = key.split_once(':')
    {
        return AppEvent::OpenAsleep(crate::state::Asleep {
            machine: machine.into(),
            sid: sid.into(),
            label: snap.machine(machine).map_or_else(|| machine.into(), |m| m.label.clone()),
            title: "Original chat".into(),
            agent: None,
        });
    }
    AppEvent::OpenTerm { key: key.into(), resume: false }
}

#[test]
fn original_outside_the_board_opens_from_history() {
    let raw = serde_json::from_value(serde_json::json!({"machines":[
        {"name":"work","label":"Work","online":true,"sessions":[{"sid":"new","status":"idle"}]}
    ]}))
    .unwrap();
    let snap = sb_core::model::normalize(&raw, 1.);
    let AppEvent::OpenAsleep(old) = open_original(&snap, "work:old") else { panic!("expected History") };
    assert_eq!((old.machine.as_str(), old.sid.as_str(), old.label.as_str()), ("work", "old", "Work"));
    let AppEvent::OpenAsleep(other) = open_original(&snap, "personal:new") else { panic!("expected History") };
    assert_eq!((other.machine.as_str(), other.sid.as_str()), ("personal", "new"));
    assert!(matches!(open_original(&snap, "work:new"), AppEvent::OpenTerm { resume: false, .. }));
}

fn image_fits(size: usize) -> bool {
    size > 0 && size as u64 <= crate::term::upload::MAX
}

#[test]
fn recovery_and_paste_use_only_valid_inputs() {
    assert_eq!(original_chat("b:2", Some("a:1")).as_deref(), Some("a:1"));
    assert_eq!(original_chat("b:2", Some("b:2")), None);
    assert_eq!(original_chat("b:2", None), None);
    assert!(!image_fits(0));
    assert!(image_fits(1));
    assert!(!image_fits(crate::term::upload::MAX as usize + 1));
}

/// Between looks while something moves; a quiet chat is read on every fifth.
const FAST: Duration = Duration::from_millis(1000);
const SLOW_LOOKS: u32 = 5;
/// Looks at a quiet chat after which a message its computer took no longer shows as on its way.
const CALM_LOOKS: u32 = 8;
/// How many times a message's job is asked about before nobody can say what became of it.
const JOB_LOOKS: u32 = 150;
/// A message typed into the terminal is in the chat's file a moment later. A hook of the person's own can take longer.
const TYPED_LOOKS: u32 = 25;
const TYPED_EVERY: Duration = Duration::from_millis(600);
/// All those looks together, also when the home computer takes the calls and answers none.
const TYPED_FOR: Duration = Duration::from_secs(20);
/// One question about a message's job.
const JOB_ANSWER: Duration = Duration::from_secs(15);
/// From here on a message whose request got no answer says so. The request itself goes on.
const QUIET_AFTER: Duration = Duration::from_secs(15);
const COLUMN: f32 = 760.;
/// Said over a box with more than is written down (typed.rs), as soon as it has.
const TOO_LONG: &str = "This draft is too long to save. Copy it somewhere safe before quitting Switchboard.";
/// While a sleeping chat starts.
const STARTING: &str = "Starting the chat.";

/// Above the messages while the find bar is open, so it covers none for good.
const UNDER_BAR: f32 = 52.;
/// At most this many older pieces are loaded to get to a match in them.
const BACK: u8 = 20;

/// The parts of a row that the find bar looks through, for its number in the text it gets.
const PARTS: i64 = 4;
const TEXT: i64 = 0;
const CMD: i64 = 1;
const OUT: i64 = 2;

/// The matches on the page (find.rs).
#[derive(Default)]
struct Finding {
    /// What the page held when its text was copied.
    span: Option<(u64, u64, usize)>,
    hay: Option<Arc<Hay>>,
    /// Some of it is shown without its middle.
    cut: bool,
    /// The search the marks are of, and where the page began then: older messages move every row.
    of: Option<(Arc<Hits>, Option<usize>, u64)>,
    /// For each part of a row: the first and last letter of its matches, and which is the current one.
    marks: HashMap<i64, Vec<(u32, u32, bool)>>,
    /// The current one's text as it was drawn, and where in it.
    at: RefCell<Option<(TextLayout, usize)>>,
    /// Scroll to it after the next frame.
    bring: bool,
    /// Older pieces still to load on the way to it.
    back: u8,
    /// Rows prepended above since the last `find_sync`, so `Found` shifts its `Here` place with them.
    shift: i64,
}

/// How one answer stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Going,
    Gone(Choice),
    /// Nobody knows if it arrived: the same answer again counts once.
    Unsure,
    Refused(String),
}

/// The page as a sleeping chat's (term/asleep.rs), told by its tab on each frame.
#[derive(Clone)]
pub struct Rest {
    /// The chat is starting.
    pub going: bool,
    /// The quiet Start beside the box.
    pub start: bool,
    /// A message waits for the answer to the question.
    pub ask: bool,
    /// Why a message can't start it, when it can't.
    pub no_message: Option<&'static str>,
    /// The question, over the conversation.
    pub over: gpui::AnyView,
    /// The last screen, when there is one: shown while the conversation can't be read.
    pub screen: Option<gpui::AnyView>,
}

pub enum PageEvent {
    /// The quiet Start.
    Start,
    /// A message was sent to a sleeping chat. It stays in the box until the person has said how to start the chat.
    Ask,
}

impl gpui::EventEmitter<PageEvent> for ChatPage {}

enum AgentPanel {
    Loading,
    Error(String),
    List(talk::Subagents),
    Text(String, talk::ApiTranscript, bool),
}

pub struct ChatPage {
    /// It shows a sleeping chat.
    pub rest: Option<Rest>,
    /// What the empty box says.
    hint: Option<&'static str>,
    app: Entity<AppState>,
    home: String,
    core: Arc<sb_core::Core>,
    pub machine: String,
    pub sid: String,
    /// Whose chat it is, for its words, while the board doesn't have it.
    pub agent: Agent,
    page: Page,
    pub terminal: Option<gpui::WeakEntity<crate::term::TermTab>>,
    pub terminal_wait: Option<&'static str>,
    pub terminal_epoch: Option<u64>,
    asks: Vec<ApiRequest>,
    /// Guards the Allow/Deny cards against a double click or a new card swapping in under the pointer (#674).
    quiet: ui::Quiet<Vec<String>>,
    request: Option<RequestForm>,
    /// Why its question can't be answered from here.
    asks_why: Option<String>,
    answers: HashMap<String, Answer>,
    /// The text box belongs to a window; what is typed moves along (`typed`).
    input: Option<(WindowId, Entity<TextareaState>, Subscription)>,
    typed: String,
    // Only serialize the POSTs. A job can keep running while the next message goes out.
    previous_post: Option<smol::channel::Receiver<()>>,
    deferred: Option<String>,
    /// Something was written here since the page opened (not only kept from before).
    wrote: bool,
    /// Text for the box, put there on the next frame.
    put: Option<String>,
    /// Why the last message, or Stop, didn't go.
    error: Option<String>,
    read_error: Option<String>,
    older_error: Option<String>,
    agent_panel: Option<AgentPanel>,
    agent_request: u64,
    names: Option<(String, Vec<String>)>,
    listing: bool,
    reading: bool,
    reading_asks: bool,
    asks_unknown: bool,
    board_at_read: Option<(f64, Lamp, u32, bool)>,
    refresh_after_read: bool,
    reading_older: bool,
    transcript_generation: u64,
    stopping: bool,
    /// Tools whose output is open.
    open: HashSet<ToolId>,
    list: gpui::ListState,
    auto_before: Option<u64>,
    /// Go to the end on the next frame, wherever the person was.
    to_end: bool,
    hidden: bool,
    /// The find bar, whose chat this is, and how far below the top it goes. Its tab has it.
    pub find: Option<(Entity<FindBar>, Option<Source>, f32)>,
    finding: Finding,
    /// Ids this page sent or took over. Another window may have the same chat open and wait for others.
    mine: HashSet<String>,
    /// Messages the home computer hasn't answered for a while.
    unheard: HashSet<String>,
    checked_receipts: HashSet<String>,
    looks: u32,
    calm: u32,
    pub switch: Entity<crate::modelswitch::ModelSwitch>,
    /// What its agent needs from the person (#652), and the line for it under the bar.
    pub foryou: Entity<crate::foryou::ForYou>,
    foryou_line: Entity<crate::foryou::Line>,
    /// Its tab's line with the branch, code changes and pull request.
    pub changes: Option<Entity<crate::changes::Line>>,
    _tick: Option<gpui::Task<()>>,
    _sub: Subscription,
    _same: Subscription,
}

impl ChatPage {
    pub fn new(app: Entity<AppState>, machine: String, sid: String, cx: &mut Context<Self>) -> ChatPage {
        Self::new_for(app, machine, sid, None, cx)
    }

    pub fn new_for(
        app: Entity<AppState>,
        machine: String,
        sid: String,
        agent: Option<Agent>,
        cx: &mut Context<Self>,
    ) -> ChatPage {
        let sub = cx.observe(&app, |p, _, cx| {
            p.settle(cx);
            p.send_deferred(cx);
            if !p.hidden {
                cx.notify();
            }
        });
        let same = cx.subscribe(&app, |p, _, ev: &AppEvent, cx| {
            if matches!(ev, AppEvent::Typed(chat) if *chat == p.chat()) {
                p.same(cx);
            }
        });
        let home = app.read(cx).chat_home();
        let core = app.read(cx).page_core.clone();
        let switch = cx.new(|cx| crate::modelswitch::ModelSwitch::new(app.clone(), cx));
        switch.update(cx, |s, cx| s.set(Some(&format!("{machine}:{sid}")), None, false, cx));
        let foryou = cx.new(|cx| crate::foryou::ForYou::new(app.clone(), cx));
        let list = crate::foryou::Scope::Chat(format!("{machine}:{sid}"));
        foryou.update(cx, |f, _| f.set(Some(list), None));
        let foryou_line = cx.new(|cx| crate::foryou::Line::new(&foryou, cx));
        let mut p = ChatPage {
            rest: None,
            previous_post: None,
            deferred: None,
            find: None,
            finding: Finding::default(),
            hint: None,
            app,
            machine,
            sid,
            agent: agent.unwrap_or(Agent::Antigravity),
            page: Page::default(),
            terminal: None,
            terminal_wait: None,
            terminal_epoch: None,
            asks: Vec::new(),
            quiet: ui::Quiet::default(),
            request: None,
            asks_why: None,
            answers: HashMap::new(),
            input: None,
            typed: String::new(),
            wrote: false,
            put: None,
            error: None,
            read_error: None,
            older_error: None,
            agent_panel: None,
            agent_request: 0,
            names: None,
            listing: false,
            reading: false,
            reading_asks: false,
            asks_unknown: false,
            board_at_read: None,
            refresh_after_read: false,
            reading_older: false,
            transcript_generation: 0,
            stopping: false,
            open: HashSet::new(),
            list: gpui::ListState::new(0, gpui::ListAlignment::Bottom, px(250.)),
            auto_before: None,
            to_end: true,
            hidden: false,
            mine: HashSet::new(),
            unheard: HashSet::new(),
            checked_receipts: HashSet::new(),
            looks: 0,
            calm: 0,
            switch,
            foryou,
            foryou_line,
            changes: None,
            home,
            core,
            _tick: Some(Self::timer(cx)),
            _sub: sub,
            _same: same,
        };
        if let Some(text) = p.app.read(cx).typed(&p.chat()).map(str::to_string) {
            (p.typed, p.put) = (text.clone(), Some(text));
        }
        for u in p.app.read(cx).unsent(&p.chat()) {
            p.page.hold(&u.id, &u.text);
            if let Some(from) = u.from {
                p.page.typed_from(&u.id, from);
            }
            p.mine.insert(u.id);
        }
        p.settle(cx);
        p.read(cx);
        p
    }

    fn timer(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FAST).await;
                if this.update(cx, |p, cx| p.tick(cx)).is_err() {
                    break;
                }
            }
        })
    }

    fn here(&self, cx: &App) -> bool {
        self.home == self.app.read(cx).chat_home()
    }

    pub fn chat(&self) -> String {
        format!("{}:{}", self.machine, self.sid)
    }

    /// What is in the box stays the chat's, whatever becomes of this page (typed.rs).
    fn keep(&self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        self.app.update(cx, |a, cx| {
            let key = self.chat();
            a.typed_put(&key, &self.typed, cx);
            if self.terminal.is_some() {
                a.keep_in_chat(&key);
            }
        });
    }

    /// The chat has one text, in whichever tab it's written.
    fn same(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        let now = self.app.read(cx).typed(&self.chat()).unwrap_or_default();
        if self.typed != now && !(now.is_empty() && self.typed.trim().is_empty()) {
            self.deferred = None;
            self.typed = now.to_string();
            self.put = Some(self.typed.clone());
            cx.notify();
        }
    }

    /// Messages whose end became known without this page: it was closed and opened again while they were on their way,
    /// or another window has the chat too. One that isn't kept any more may have arrived or be in the other's box.
    fn settle(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        if self.page.can_send() {
            return;
        }
        let kept = self.app.read(cx).unsent(&self.chat());
        let open: Vec<String> =
            self.page.out().iter().filter(|s| s.state != SendState::Taken).map(|s| s.id.clone()).collect();
        for id in open {
            match kept.iter().find(|u| u.id == id) {
                None => {
                    self.page.settled_elsewhere(&id);
                    self.checked_receipts.remove(&id);
                    self.mine.remove(&id);
                    self.read(cx);
                }
                Some(talk::Unsent { why: Some(why), .. }) => self.was_sent(&id, Outcome::Refused(why.clone()), cx),
                Some(_) => self.check_receipt(&id, cx),
            }
        }
    }

    // Read once per uncertain bubble, including after reopening the page. Never replay input.
    fn check_receipt(&mut self, id: &str, cx: &mut Context<Self>) {
        if id.starts_with("tty-") {
            return self.check_typed(id, cx);
        }
        if !self.page.out().iter().any(|s| s.id == id && s.state == SendState::Unsure)
            || self.app.read(cx).delivering.contains(id)
            || !self.checked_receipts.insert(id.to_string())
        {
            return;
        }
        let (core, app, home) = (self.core.clone(), self.app.clone(), self.home.clone());
        let (machine, sid, id) = (self.machine.clone(), self.sid.clone(), id.to_string());
        cx.spawn(async move |this, cx| {
            let (client, mid) = (core.clone(), id.clone());
            let Ok(job) =
                cx.background_executor().spawn(async move { client.lookup_message(&machine, &sid, &mid) }).await
            else {
                return;
            };
            let (how, answered) = Self::follow(core, job, &app, &home, id.starts_with("wait-"), cx).await;
            if matches!(how, Outcome::Unsure) {
                return;
            }
            let _ = this.update(cx, |p, cx| {
                if p.here(cx)
                    && !app.read(cx).delivering.contains(&id)
                    && p.page.out().iter().any(|s| s.id == id && s.state == SendState::Unsure)
                {
                    p.finish_message(&id, how, answered, cx);
                }
            });
        })
        .detach();
    }

    /// The same for one typed into the terminal: only what the chat wrote since can tell. While the page is open, its
    /// own reads go on looking.
    fn check_typed(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(s) = self.page.out().iter().find(|s| s.id == id && s.state == SendState::Unsure) else { return };
        let Some(from) = s.from else { return };
        if self.app.read(cx).delivering.contains(id) || !self.checked_receipts.insert(id.to_string()) {
            return;
        }
        let find = talk::Arrival::new(&s.text, from);
        let (core, app, home) = (self.core.clone(), self.app.clone(), self.home.clone());
        let (machine, sid, id) = (self.machine.clone(), self.sid.clone(), id.to_string());
        cx.spawn(async move |this, cx| {
            if !matches!(Self::arrived(core, machine, sid, find, 1, &app, &home, cx).await, Outcome::Done) {
                return;
            }
            let _ = this.update(cx, |p, cx| {
                if p.here(cx) && p.page.out().iter().any(|s| s.id == id && s.state == SendState::Unsure) {
                    p.was_sent(&id, Outcome::Done, cx);
                }
            });
        })
        .detach();
    }

    /// One look at what a chat wrote after `after`.
    fn read_on(
        core: &sb_core::Core,
        machine: &str,
        sid: &str,
        after: Option<u64>,
    ) -> Result<talk::ApiTranscript, CoreError> {
        #[cfg(test)]
        if let Some(r) = tests::READS.with_borrow_mut(|r| r.as_mut().map(|r| r(after))) {
            return r;
        }
        core.transcript(machine, sid, after, None)
    }

    /// Where the chat ends now. None: nobody could say.
    fn end_now(core: &sb_core::Core, machine: &str, sid: &str, mut after: Option<u64>) -> Option<u64> {
        for _ in 0..20 {
            match Self::read_on(core, machine, sid, after) {
                Ok(t) if t.newer == Some(true) && after.is_none_or(|o| t.end > o) => after = Some(t.end),
                Ok(t) => return Some(t.end),
                // (a chat nobody has written to has no file yet)
                Err(CoreError::Server { status: 400, message }) if message.starts_with("session not found") => {
                    return Some(0);
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// What a call says, or None once it took too long. A server that hangs can hold one for over a minute.
    async fn within<T>(most: Duration, call: impl Future<Output = T>, cx: &gpui::AsyncApp) -> Option<T> {
        let late = cx.background_executor().timer(most);
        smol::future::or(async { Some(call.await) }, async {
            late.await;
            None
        })
        .await
    }

    /// What a call says, however long it takes. `late` runs once when it took this long.
    async fn said_late<T>(
        most: Duration,
        call: impl Future<Output = T>,
        late: impl FnOnce(),
        cx: &gpui::AsyncApp,
    ) -> T {
        let timer = cx.background_executor().timer(most);
        let word = async {
            timer.await;
            late();
            std::future::pending().await
        };
        smol::future::or(call, word).await
    }

    /// Whether a message typed into the terminal got into the chat. Reads only: nothing is ever typed again.
    #[allow(clippy::too_many_arguments)]
    async fn arrived(
        core: Arc<sb_core::Core>,
        machine: String,
        sid: String,
        mut find: talk::Arrival,
        looks: u32,
        app: &Entity<AppState>,
        home: &str,
        cx: &mut gpui::AsyncApp,
    ) -> Outcome {
        let mut left = looks;
        let began = cx.background_executor().now();
        while left > 0 {
            let time = TYPED_FOR.saturating_sub(cx.background_executor().now().saturating_duration_since(began));
            if time.is_zero() {
                break;
            }
            if !app.update(cx, |a, _| a.chat_home() == home) {
                return Outcome::Unsure;
            }
            let (c, m, s, after) = (core.clone(), machine.clone(), sid.clone(), find.after);
            let read = cx.background_executor().spawn(async move { Self::read_on(&c, &m, &s, Some(after)) });
            if let Some(Ok(t)) = Self::within(time, read, cx).await {
                match find.look(&t) {
                    Some(true) => return Outcome::Done,
                    Some(false) if t.newer == Some(true) && t.end > after => continue,
                    Some(false) => {}
                    None => return Outcome::Unsure,
                }
            }
            left -= 1;
            if left > 0 {
                cx.background_executor().timer(TYPED_EVERY).await;
            }
        }
        Outcome::Unsure
    }

    /// What this page waited for and no longer does is not kept either.
    fn drop_settled(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        let out = self.page.out();
        let gone = |u: &talk::Unsent| {
            self.mine.contains(&u.id) && !out.iter().any(|s| s.id == u.id && s.state != SendState::Taken)
        };
        let ids: Vec<String> = self.app.read(cx).unsent(&self.chat()).into_iter().filter(gone).map(|u| u.id).collect();
        self.checked_receipts.retain(|id| out.iter().any(|s| &s.id == id && s.state != SendState::Taken));
        self.mine.retain(|id| out.iter().any(|s| &s.id == id && s.state != SendState::Taken));
        if !ids.is_empty() {
            self.app.update(cx, |a, cx| a.unsent_drop(&ids, cx));
        }
    }

    fn session<'a>(&self, cx: &'a App) -> Option<&'a sb_core::Session> {
        self.app.read(cx).snap.session(&self.chat())
    }

    fn label(&self, cx: &App) -> String {
        self.app.read(cx).snap.machine(&self.machine).map_or_else(|| self.machine.clone(), |m| m.label.clone())
    }

    fn lamp(&self, cx: &App) -> Option<Lamp> {
        self.session(cx).map(|s| s.lamp(AppState::now()))
    }

    /// It is answering: what was read last says so, or the list does.
    fn working(&self, cx: &App) -> bool {
        self.page.working || self.lamp(cx) == Some(Lamp::Run)
    }

    /// The chat itself is asking, apart from checklist items and start requests.
    fn asking(&self, cx: &App) -> bool {
        let listed = |s: &sb_core::Session| s.ask.as_ref().is_some_and(|a| a.todo.is_some());
        // (the server's question about a sub-chat is no question of its own: it has its own card above the page)
        self.lamp(cx) == Some(Lamp::Wait) && !self.session(cx).is_some_and(|s| s.starts_only || listed(s))
    }

    // A terminal prompt must receive a structured answer, never pasted keys.
    // For ordinary chats /message resolves the current question on the helper.
    fn typed_reply(q: &ApiRequest, text: &str) -> Option<sb_core::request::Reply> {
        if q.by.as_deref() == Some("switchboard") || q.id.is_empty() {
            return None;
        }
        if !q.questions.is_empty() {
            return q.answered(&[], &vec![text.to_string(); q.questions.len()]);
        }
        let choice = if q.kind.as_deref() == Some("plan") && q.offers().contains(&Choice::Keep) {
            Choice::Keep
        } else {
            Choice::Deny
        };
        q.with_note(choice, text)
    }

    /// Why nothing can be written now, when nothing can.
    fn blocked(&self, cx: &App) -> Option<String> {
        if !self.here(cx) {
            return Some("Reopen the chat in its original home.".into());
        }
        let app = self.app.read(cx);
        if app.away().is_some() {
            return Some(talk::AWAY.into());
        }
        if app.snap.machine(&self.machine).is_some_and(|m| m.is_offline()) {
            return Some(talk::computer_away(&self.label(cx)));
        }
        let chat = app.storage_key(&self.chat());
        if self.page.can_send() && app.settings.unsent.iter().any(|u| u.chat == chat) {
            return Some("A message is pending in another window. Reopen this chat to check it.".into());
        }
        if let Some(files) = app.chat_uploads.get(&chat) {
            if files.pending > 0 {
                return Some(format!("Attaching files ({})", files.pending));
            }
            return Some(files.failed.join(" "));
        }
        if let Some(r) = &self.rest {
            return if r.going { Some(STARTING.into()) } else { r.no_message.map(str::to_string) };
        }
        if let Some(wait) = self.terminal_wait {
            return Some(wait.into());
        }
        if self.terminal.is_some() && self.session(cx).is_none() {
            return Some("Can't check this chat. Open Terminal to see its status.".into());
        }
        None
    }

    fn away(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        app.away().is_some() || app.snap.machine(&self.machine).is_some_and(|m| m.is_offline())
    }

    /// Off screen: it reads nothing until it is drawn again.
    pub fn hide(&mut self) {
        self.hidden = true;
        self._tick = None;
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.hidden) {
            self._tick = Some(Self::timer(cx));
            // A reply already in flight may predate the whole time away.
            self.refresh_after_read = self.reading;
            self.read(cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn transcript_for_test(&mut self) -> &mut sb_core::talk::Page {
        &mut self.page
    }

    /// What is in the box.
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// It holds something the person wrote on this page.
    pub fn writing(&self) -> bool {
        self.wrote && !self.typed.trim().is_empty()
    }

    // With the terminal open the text goes straight in, also in the middle of a turn.
    fn direct_input(&self) -> bool {
        self.terminal.is_some()
    }

    /// A separate message can follow another POST from this page.
    pub fn can_send(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        let chat = app.storage_key(&self.chat());
        self.here(cx)
            && (self.page.can_send()
                || (!self.direct_input()
                    && self.page.out().iter().all(|s| s.state != SendState::Unsure && !s.id.starts_with("tty-"))))
            && !app.chat_uploads.contains_key(&chat)
            && !app.settings.unsent.iter().any(|u| u.chat == chat && !self.mine.contains(&u.id))
    }

    /// A message is on its way (`only`: its computer hasn't taken it yet).
    pub fn sending(&self, only: bool) -> bool {
        self.page.out().iter().any(|s| s.state == SendState::Going || (!only && s.state == SendState::Taken))
    }

    #[cfg(test)]
    pub(crate) fn out_now(&self) -> Vec<SendState> {
        self.page.out().iter().map(|s| s.state).collect()
    }

    /// Text from elsewhere (a file's path) goes into the box, after what is there.
    pub fn add_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let sep = if self.typed.is_empty() || self.typed.ends_with(char::is_whitespace) { "" } else { " " };
        self.typed = format!("{}{sep}{text}", self.typed);
        self.put = Some(self.typed.clone());
        self.wrote = true;
        self.keep(cx);
        cx.notify();
    }

    /// The keyboard goes to the box.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text_box(window, cx).update(cx, |i, cx| i.focus(window, cx));
    }

    /// The keyboard is in the box.
    pub fn at_box(&self, window: &Window, cx: &App) -> bool {
        self.input.as_ref().is_some_and(|(_, i, _)| i.focus_handle(cx).is_focused(window))
    }

    // ---------- reading ----------

    // A whole turn can start and finish between ticks. Compare with the board when the
    // last read started, so even a change during that read gets picked up.
    fn board_activity(&self, cx: &App) -> Option<(f64, Lamp, u32, bool)> {
        let s = self.session(cx)?;
        Some((s.active, s.lamp(AppState::now()), s.queued, self.app.read(cx).link_up() && !self.away(cx)))
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        // (a message on its way is followed even off screen, by its own job)
        if self.hidden {
            return;
        }
        let queued = self.session(cx).map_or(0, |s| s.queued);
        let working = self.working(cx);
        if working || queued > 0 {
            self.calm = 0;
        } else if !self.page.out().is_empty() {
            self.calm = self.calm.saturating_add(1).min(CALM_LOOKS);
            if self.calm == CALM_LOOKS && self.page.out().iter().any(|s| s.state == SendState::Taken) {
                self.page.quiet();
                cx.notify();
            }
        }
        self.looks = self.looks.saturating_add(1);
        let pending = self.page.out().iter().any(|s| s.state != SendState::Unsure || self.calm < CALM_LOOKS);
        let moving = working || self.asking(cx) || pending || !self.asks.is_empty() || self.asks_unknown;
        if moving || self.looks >= SLOW_LOOKS || self.board_activity(cx) != self.board_at_read {
            self.read(cx);
        }
    }

    fn read_agents(&mut self, target: Option<(String, Option<u64>)>, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        self.agent_request += 1;
        let request = self.agent_request;
        self.agent_panel = Some(AgentPanel::Loading);
        cx.notify();
        let core = self.core.clone();
        let (machine, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match target {
                        None => core.subagents(&machine, &sid).map(AgentPanel::List),
                        Some((id, before)) => core
                            .subagent_text(&machine, &sid, &id, before)
                            .map(|page| AgentPanel::Text(id, page, before.is_some())),
                    }
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                if request == p.agent_request && p.agent_panel.is_some() {
                    p.agent_panel = Some(result.unwrap_or_else(|e| AgentPanel::Error(e.to_string())));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn agent_view(&self, t: &Theme, panel: &AgentPanel, cx: &Context<Self>) -> Div {
        let mut body = div().id("agent-list").overflow_y_scroll().flex_1().min_h_0();
        match panel {
            AgentPanel::Loading => body = body.child("Loading subagents…"),
            AgentPanel::Error(e) => body = body.child(ui::wrap(e.clone())),
            AgentPanel::List(list) => {
                if list.agents.is_empty() {
                    body = body.child("No subagents yet.");
                }
                for (depth, a) in list.tree() {
                    let id = a.id.clone();
                    let link =
                        ui::link(t, SharedString::from(format!("sub-{id}")), format!("{} ({})", a.name, a.state))
                            .on_click(
                                cx.listener(move |p, _: &ClickEvent, _, cx| {
                                    p.read_agents(Some((id.clone(), None)), cx)
                                }),
                            );
                    let mut row = div().pl(px(depth.min(6) as f32 * 12.)).child(link);
                    let details = a.details();
                    if !details.is_empty() {
                        row = row.child(ui::wrap(details));
                    }
                    if let Some(task) = a.asked.as_ref().filter(|s| !s.is_empty() && *s != &a.name) {
                        row = row.child(ui::wrap(format!("Task: {task}")));
                    }
                    if let Some(note) = a.result.as_ref().or(a.error.as_ref()) {
                        row = row.child(ui::wrap(note.clone()));
                    }
                    body = body.child(row);
                }
                if list.more > 0 {
                    body = body.child(format!("{} older subagents are missing from this list.", list.more));
                }
            }
            AgentPanel::Text(id, page, older) => {
                if *older {
                    let id = id.clone();
                    body = body.child(ui::link(t, "sub-newest", "Newest messages").on_click(
                        cx.listener(move |p, _: &ClickEvent, _, cx| p.read_agents(Some((id.clone(), None)), cx)),
                    ));
                }
                if page.more {
                    let (id, at) = (id.clone(), page.start);
                    body = body.child(ui::link(t, "sub-older", "Older messages").on_click(
                        cx.listener(move |p, _: &ClickEvent, _, cx| p.read_agents(Some((id.clone(), Some(at))), cx)),
                    ));
                }
                for item in &page.items {
                    if let Some(text) =
                        item.text.as_ref().or(item.out.as_ref()).or(item.cmd.as_ref()).or(item.name.as_ref())
                    {
                        body = body.child(ui::wrap(text.clone()));
                    }
                }
            }
        }
        div()
            .h(px(200.))
            .flex()
            .flex_col()
            .p(px(8.))
            .child(
                ui::link(
                    t,
                    "sub-refresh",
                    if matches!(panel, AgentPanel::Text(..)) { "Back to subagents" } else { "Refresh" },
                )
                .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.read_agents(None, cx))),
            )
            .child(body)
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        if self.hidden {
            return;
        }
        // Neither endpoint should hold up the other. Keep one read of each in flight.
        let check = self.asking(cx) || !self.asks.is_empty() || self.asks_unknown;
        if self.terminal.is_none() && !self.reading_asks && check {
            self.reading_asks = true;
            let epoch = self.app.read(cx).prefs_epoch;
            let questions = self.question_ids(cx);
            let board = self.board_activity(cx);
            let core = self.core.clone();
            let (m, sid) = (self.machine.clone(), self.sid.clone());
            cx.spawn(async move |this, cx| {
                let res = cx.background_executor().spawn(async move { core.requests(&m, &sid) }).await;
                let _ = this.update(cx, |p, cx| {
                    p.reading_asks = false;
                    if !p.here(cx) || p.terminal.is_some() || epoch != p.app.read(cx).prefs_epoch {
                        return;
                    }
                    if board != p.board_activity(cx) && !p.asks.is_empty() {
                        p.asks_unknown = true;
                    } else if p.questions_read(res, questions, cx) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.read_transcript(cx);
    }

    // Catching up on a long transcript should not poll the same questions once per page.
    fn read_transcript(&mut self, cx: &mut Context<Self>) {
        if self.reading || self.hidden || !self.here(cx) {
            return;
        }
        self.reading = true;
        self.board_at_read = self.board_activity(cx);
        self.looks = 0;
        let core = self.core.clone();
        let after = self.page.after();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { Self::read_on(&core, &m, &sid, after) }).await;
            let _ = this.update(cx, |p, cx| {
                p.reading = false;
                let mut again = false;
                match res {
                    Ok(t) => {
                        again = t.newer == Some(true) && after.is_none_or(|o| t.end > o);
                        let changed = p.take_transcript(after, t);
                        if p.read_error.take().is_some() || changed {
                            p.drop_settled(cx);
                            cx.notify();
                        }
                    }
                    Err(e) => {
                        let error = e.to_string();
                        if p.read_error.as_ref() != Some(&error) {
                            p.read_error = Some(error);
                            cx.notify();
                        }
                    }
                }
                if std::mem::take(&mut p.refresh_after_read) {
                    p.read(cx);
                } else if again {
                    p.read_transcript(cx);
                }
            });
        })
        .detach();
    }

    fn question_ids(&self, cx: &App) -> Vec<String> {
        self.session(cx).into_iter().flat_map(|s| &s.requests).map(|a| a.id.clone()).collect()
    }

    fn questions_read(&mut self, result: Result<talk::ApiRequests, CoreError>, before: Vec<String>, cx: &App) -> bool {
        // A late read or a reply containing only the server's own cards cannot settle an agent question.
        let current = self.question_ids(cx);
        let Ok(mut r) = result else {
            let why = "Couldn’t check the question. Trying again.";
            let changed = !self.asks_unknown || self.asks_why.as_deref() != Some(why);
            self.asks_unknown = true;
            self.asks_why = Some(why.into());
            return changed;
        };
        let had_rows = !r.asks.is_empty();
        r.asks.retain(|a| a.by.as_deref() != Some("switchboard"));
        if current != before || (r.asks.is_empty() && !self.asks.is_empty() && had_rows) {
            return !std::mem::replace(&mut self.asks_unknown, true);
        }
        let was_unknown = self.asks_unknown;
        self.asks_unknown = false;
        for card in &self.asks {
            if current.contains(&card.id) && !r.asks.iter().any(|a| a.id == card.id) {
                r.asks.push(card.clone());
                self.asks_unknown = true;
            }
        }
        self.answers.retain(|id, _| r.asks.iter().any(|a| a.id == *id));
        let why = r.says.or(r.why).filter(|_| r.asks.is_empty());
        if self.asks == r.asks && self.asks_why == why && was_unknown == self.asks_unknown {
            return false;
        }
        self.asks_why = why;
        self.quiet.see(r.asks.iter().map(|a| a.id.clone()).collect());
        self.asks = r.asks;
        true
    }

    fn take_transcript(&mut self, after: Option<u64>, t: talk::ApiTranscript) -> bool {
        if after == Some(t.end) && !t.reset && t.items.is_empty() && t.working.is_none_or(|w| w == self.page.working) {
            return false;
        }
        if t.reset && after == self.page.after() {
            // A replacement can have exactly the same offsets and row count.
            self.transcript_generation = self.transcript_generation.wrapping_add(1);
            self.reading_older = false;
            self.older_error = None;
            self.auto_before = None;
            self.finding = Finding::default();
            self.open.clear();
            self.to_end = true;
        }
        self.page.take(after, t);
        true
    }

    fn prepend_rows(&mut self, added: usize) {
        self.finding.shift += added as i64 * PARTS;
        // Some helpers provide no tool ID. Keep expanded output with its original row.
        if self.open.iter().any(|id| matches!(id, ToolId::Row(_))) {
            self.open = self
                .open
                .drain()
                .map(|id| match id {
                    ToolId::Row(n) => ToolId::Row(n + added),
                    named => named,
                })
                .collect();
        }
    }

    fn read_older(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        let Some(at) = self.page.before().filter(|_| !self.reading_older) else { return };
        self.reading_older = true;
        self.older_error = None;
        let generation = self.transcript_generation;
        let core = self.core.clone();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.transcript(&m, &sid, None, Some(at)) }).await;
            let _ = this.update(cx, |p, cx| {
                if p.transcript_generation != generation {
                    return;
                }
                p.reading_older = false;
                match res {
                    Ok(t) => {
                        let had = p.page.row_count();
                        p.page.take_older(at, t);
                        let added = p.page.row_count().saturating_sub(had);
                        if added > 0 {
                            p.prepend_rows(added);
                        }
                        if added > 0 && p.list.item_count() == had + 2 {
                            let mut top = p.list.logical_scroll_top();
                            p.list.splice(1..1, added);
                            top.item_ix += added;
                            p.list.scroll_to(top);
                        }
                    }
                    Err(e) => p.older_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---------- finding ----------

    /// There is no conversation to show.
    pub fn unread(&self) -> bool {
        self.page.is_empty() && self.read_error.is_some()
    }

    fn finds(&self, cx: &App) -> Option<Entity<FindBar>> {
        self.find.as_ref().map(|f| f.0.clone()).filter(|b| b.read(cx).is_open())
    }

    /// The person is taken to the current match. `asked`: they went there, so older messages may be loaded for it.
    pub fn find_go(&mut self, asked: bool, cx: &mut Context<Self>) {
        if asked {
            self.older_error = None;
        }
        self.finding.bring = true;
        self.finding.back = if asked { BACK } else { 0 };
        cx.notify();
    }

    /// On each frame while the bar is open: gives it the page's text, and takes the marks.
    fn find_sync(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.finds(cx) else {
            self.finding = Finding::default();
            return;
        };
        if !self.page.loaded || self.unread() {
            return;
        }
        let span = self.page.span();
        let mut rows_of = None;
        if self.finding.span.replace(span) != Some(span) {
            let mut hay = Hay::default();
            let mut map = Vec::new();
            self.finding.cut = false;
            for (idx, row) in self.page.rows().iter().enumerate() {
                let n = idx as i64 * PARTS;
                if let Some(id) = self.page.row_item_id(idx) {
                    map.push((n..n + PARTS, id.to_string()));
                }
                match row {
                    Row::You(t)
                    | Row::Said(t)
                    | Row::Thought(t)
                    | Row::Pasted { text: t, .. }
                    | Row::Note { text: t, .. } => {
                        self.finding.cut |= is_cut(t);
                        hay.text(n + TEXT, t);
                    }
                    Row::Tool { what, cmd, out, .. } => {
                        hay.text(n + TEXT, first_line(what));
                        // (the command is often the line itself)
                        for (part, t) in [(CMD, cmd.filter(|c| c != what)), (OUT, *out)] {
                            if let Some(t) = t {
                                self.finding.cut |= is_cut(t);
                                hay.text(n + part, t);
                            }
                        }
                    }
                }
            }
            self.finding.hay = Some(Arc::new(hay));
            rows_of = Some(map);
        }
        let source = self.find.as_ref().and_then(|f| f.1.clone());
        let source = source.map(|s| Source { page: Some(self.page.before()), ..s });
        let hay = self.finding.hay.clone();
        let shift = std::mem::take(&mut self.finding.shift);
        bar.update(cx, |b, cx| {
            b.set_hidden(false, cx);
            (b.theme, b.cut) = (None, self.finding.cut);
            b.source(source, cx);
            if let Some(map) = rows_of {
                b.found.set_rows_of(map);
            }
            if shift != 0 {
                b.found.shift_here(shift);
            }
            if let Some(h) = hay {
                b.text(h, None, cx);
            }
        });
        let found = &bar.read(cx).found;
        let current = found.current();
        let cur = found.current_here();
        match &found.here {
            None => (self.finding.of, self.finding.marks) = (None, HashMap::new()),
            Some((hay, hits)) if self.finding.hay.as_ref().is_some_and(|h| Arc::ptr_eq(h, hay)) => {
                let same = |o: &(Arc<Hits>, Option<usize>, u64)| Arc::ptr_eq(&o.0, hits) && o.1 == cur;
                if !self.finding.of.as_ref().is_some_and(same) {
                    self.finding.of = Some((hits.clone(), cur, span.0));
                    self.finding.marks.clear();
                    for (i, m) in hits.at.iter().enumerate() {
                        for s in hay.spans(m) {
                            self.finding.marks.entry(s.row).or_default().push((s.from, s.last, cur == Some(i)));
                        }
                    }
                }
            }
            // (new messages are being looked through: the old marks are still right, unless the rows moved)
            Some(_) if self.finding.of.as_ref().is_some_and(|o| o.2 != span.0) => {
                (self.finding.of, self.finding.marks) = (None, HashMap::new())
            }
            Some(_) => {}
        }
        match current {
            Some(Hit::Here(_)) => {
                if self.finding.bring {
                    self.unfold_current();
                }
                self.finding.back = 0;
            }
            Some(hit @ Hit::Past { .. }) => {
                let at = found.block(hit).map(|(b, _)| b.at);
                let older = at.is_some_and(|at| self.page.before().is_some_and(|start| at < start));
                if older && self.finding.back > 0 && !self.reading_older && self.older_error.is_none() {
                    self.finding.back -= 1;
                    self.finding.bring = true;
                    self.read_older(cx);
                }
            }
            None => {}
        }
    }

    /// A match in a tool's command or output that is folded: it opens.
    fn unfold_current(&mut self) {
        let part = self.finding.marks.iter().find(|(_, m)| m.iter().any(|m| m.2)).map(|(id, _)| *id);
        let Some(part) = part.filter(|p| p % PARTS != TEXT) else { return };
        let n = (part / PARTS) as usize;
        if let Some(Row::Tool { id, .. }) = self.page.row(n) {
            let id = tool_id(id, n);
            self.open.insert(id);
        }
    }

    /// A part of a row, with its matches marked.
    fn marked(&self, t: &Theme, part: i64, text: &str) -> StyledText {
        let styled = StyledText::new(text.to_string());
        let Some(marks) = self.finding.marks.get(&part) else { return styled };
        let mut looks = Vec::with_capacity(marks.len());
        let mut current = None;
        for &(from, last, on) in marks {
            let (from, last) = (from as usize, last as usize);
            let Some(c) = text.get(last..).and_then(|s| s.chars().next()) else { continue };
            if !text.is_char_boundary(from) || from > last {
                continue;
            }
            let (over, ink) = crate::find::mark(t, on);
            let look = HighlightStyle { background_color: Some(over), color: ink, ..Default::default() };
            looks.push((from..last + c.len_utf8(), look));
            if on && current.is_none() {
                current = Some(from);
            }
        }
        let styled = styled.with_highlights(looks);
        if let Some(from) = current {
            *self.finding.at.borrow_mut() = Some((styled.layout().clone(), from));
        }
        styled
    }

    // Once a long row is laid out, bring the line within it into view too.
    fn bring(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some((layout, at)) = self.finding.at.borrow_mut().take() else { return };
        let pos = layout.position_for_index(at).unwrap_or(layout.bounds().origin);
        let offset = pos.y - layout.bounds().origin.y;
        if offset > px(100.) {
            self.list.scroll_to(gpui::ListOffset { item_ix: n, offset_in_item: offset - px(80.) });
            cx.notify();
        }
    }

    // ---------- writing ----------

    pub(crate) fn send(&mut self, cx: &mut Context<Self>) {
        if self.can_defer(cx) {
            self.deferred = Some(self.typed.clone());
            self.keep(cx);
            return cx.notify();
        }
        // (`blocked` is on screen already)
        if self.blocked(cx).is_some() {
            return;
        }
        if self.typed.trim().chars().count() > talk::SAY_MAX {
            self.error = Some(format!("Shorten your message to {} characters or fewer.", talk::SAY_MAX));
            return cx.notify();
        }
        if self.rest.as_ref().is_some_and(|r| r.ask) && !self.typed.trim().is_empty() {
            // (the Enter that sent it also put a line break in the box)
            self.typed = self.typed.trim_end().to_string();
            self.put = Some(self.typed.clone());
            self.keep(cx);
            cx.notify();
            return cx.emit(PageEvent::Ask);
        }
        self.send_now(cx);
    }

    fn can_defer(&self, cx: &App) -> bool {
        if !self.here(cx)
            || self.deferred.is_some()
            || self.typed.trim().chars().count() > talk::SAY_MAX
            || self.rest.as_ref().is_some_and(|r| r.no_message.is_some())
        {
            return false;
        }
        let app = self.app.read(cx);
        let key = app.storage_key(&self.chat());
        if let Some(files) = app.chat_uploads.get(&key) {
            return files.pending > 0 && files.failed.is_empty();
        }
        !self.typed.trim().is_empty() && self.terminal.is_none() && self.away(cx) && self.can_send(cx)
    }

    fn send_deferred(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.deferred.as_ref() else { return };
        if !self.here(cx) || self.typed != *text {
            self.deferred = None;
            return;
        }
        if self.blocked(cx).is_some() || !self.can_send(cx) {
            return;
        }
        if self.app.read(cx).typed(&self.chat()) == Some(text.as_str()) {
            self.deferred = None;
            self.send(cx);
        }
    }

    fn supports_wait(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        let Some(s) = self.session(cx) else { return false };
        let Some(m) = app.snap.machine(&self.machine) else { return false };
        self.terminal.is_none()
            && app.live
            && app.away().is_none()
            && app.snap.features.iter().any(|f| f == "wait_awake")
            && m.features.iter().any(|f| f == "wait_awake")
            && m.features.iter().any(|f| f == "answer")
            && (s.kind != sb_core::model::Kind::Terminal || matches!(s.status.as_deref(), None | Some("stopped")))
            && (s.is_claude() || s.is_codex() || (s.is_acp() && m.features.iter().any(|f| f == "acp_wait_awake")))
    }

    fn can_wait(&self, cx: &App) -> bool {
        self.can_send(cx)
            && self.supports_wait(cx)
            && !self.typed.trim().is_empty()
            && self.typed.trim().chars().count() <= talk::SAY_MAX
            && !self.rest.as_ref().is_some_and(|r| r.going || r.no_message.is_some())
            && !needs_terminal(&self.typed)
            && self.deferred.is_none()
            && (self.away(cx)
                || self.working(cx)
                || self.asking(cx)
                || !self.asks.is_empty()
                || self.session(cx).is_some_and(|s| !s.alive))
    }

    fn send_when_ready(&mut self, cx: &mut Context<Self>) {
        if !self.can_wait(cx) {
            return;
        }
        if self.app.read(cx).typed(&self.chat()).map(str::trim) != Some(self.typed.trim()) {
            self.error = Some("The draft changed. Check the chat.".into());
            return cx.notify();
        }
        let Some(s) = self.page.wait_send(&self.typed) else { return };
        self.typed.clear();
        self.put = Some(String::new());
        self.to_end = true;
        self.post(s, cx);
        self.keep(cx);
    }

    /// Sends what is in the box; a sleeping chat wakes up with it.
    pub fn send_now(&mut self, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }
        if self.terminal.is_some() {
            if self.asks.is_empty() && needs_terminal(&self.typed) {
                self.error = Some("Use Terminal for this command. Your text is still here.".into());
                return cx.notify();
            }
            let app = self.app.read(cx);
            if app.typed(&self.chat()).map(str::trim) != Some(self.typed.trim())
                || app.unsent(&self.chat()).iter().any(|u| !self.mine.contains(&u.id))
            {
                self.error = Some("The draft changed or another message is waiting. Check the chat.".into());
                return cx.notify();
            }
        }
        let text = self.typed.clone();
        let sending = if self.direct_input() { self.page.terminal_send(&text) } else { self.page.send_next(&text) };
        let Some(s) = sending else { return };
        self.typed.clear();
        self.put = Some(String::new());
        self.to_end = true;
        self.post(s, cx);
        // (kept as a message on its way from here on)
        self.keep(cx);
    }

    fn can_recover(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.here(cx) {
            return false;
        }
        self.settle(cx);
        let app = self.app.read(cx);
        !self.page.out().iter().any(|s| app.delivering.contains(&s.id))
    }

    /// The one that may not have arrived, again: the same message with the same id.
    fn send_again(&mut self, cx: &mut Context<Self>) {
        if !self.can_recover(cx) {
            return;
        }
        let Some(s) = self.page.send_again() else { return };
        if s.id.starts_with("wait-") && !self.supports_wait(cx) {
            self.page.sent(&s.id, Outcome::Unsure);
            self.error = Some("Reconnect and check the waiting message in the chat where you wrote it.".into());
            return cx.notify();
        }
        // (its computer may have forgotten the id by now, and would take it as a new message)
        let old = |u: &talk::Unsent| u.id == s.id && AppState::now() - u.at > talk::SAME_MESSAGE;
        if self.app.read(cx).unsent(&self.chat()).iter().any(old) {
            self.page.sent(&s.id, Outcome::Unsure);
            self.back_to_box(cx);
            self.error = Some(talk::TOO_OLD.into());
            return;
        }
        self.post(s, cx);
    }

    /// The person gives up on the one in doubt: its text is theirs again.
    fn back_to_box(&mut self, cx: &mut Context<Self>) {
        if !self.can_recover(cx) {
            return;
        }
        if let Some(text) = self.page.forget() {
            self.give_back(&text, cx);
            self.drop_settled(cx);
            cx.notify();
        }
    }

    fn post(&mut self, s: talk::Sending, cx: &mut Context<Self>) {
        self.error = None;
        self.calm = 0;
        let (app, chat) = (self.app.clone(), self.chat());
        let saved = app.update(cx, |a, cx| {
            a.delivering.insert(s.id.clone());
            cx.notify();
            a.unsent_put(chat.clone(), &s)
        });
        let retry = !self.mine.insert(s.id.clone());
        let terminal_answer =
            self.terminal.is_some() && s.id.starts_with("tty-") && (!self.asks.is_empty() || self.asking(cx));
        if let Some(tab) = self.terminal.clone().filter(|_| s.id.starts_with("tty-") && !terminal_answer) {
            // Bind the send to the displayed prompt before waiting for the draft to reach disk.
            let owner = (cx.entity().entity_id(), self.terminal_epoch, self.agent);
            let (core, home, after) = (self.core.clone(), self.home.clone(), self.page.after());
            let (machine, sid) = (self.machine.clone(), self.sid.clone());
            cx.spawn(async move |this, cx| {
                let ready = cx.background_executor().spawn(async move { crate::save::before_send(saved) }).await;
                let (mut written, mut from) = (false, None);
                if ready.is_ok()
                    && let Ok((epoch, check)) = tab.update(cx, |t, cx| t.chat_check(&chat, cx))
                {
                    // The chat's end just before the typing tells this message from the same words said earlier.
                    let (c, m, id) = (core.clone(), machine.clone(), sid.clone());
                    let end = cx.background_executor().spawn(async move { Self::end_now(&c, &m, &id, after) });
                    let late = cx.background_executor().timer(Duration::from_secs(3));
                    let end = smol::future::or(end, async move {
                        late.await;
                        None
                    });
                    let timeout = cx.background_executor().timer(Duration::from_secs(5));
                    let check = smol::future::or(check, async move {
                        timeout.await;
                        None
                    });
                    let says;
                    (says, from) = smol::future::zip(check, end).await;
                    if says == Some(false) {
                        written = tab
                            .update(cx, |t, cx| t.owns_input(owner, cx) && t.chat_input(&chat, epoch, &s.text, cx))
                            .unwrap_or(false);
                    }
                }
                // A hub acknowledgment says only that bytes reached the hub. The chat's own file has the word.
                let how = if let Err(e) = ready {
                    Outcome::Refused(e.to_string())
                } else if written {
                    let find = from.and_then(|from| {
                        app.update(cx, |a, _| a.unsent_from(&s.id, from));
                        // (the page may be closed by now)
                        let mine = this.update(cx, |p, _| p.page.typed_from(&s.id, from));
                        mine.unwrap_or_else(|_| Some(talk::Arrival::new(&s.text, from)))
                    });
                    match find {
                        Some(find) => Self::arrived(core, machine, sid, find, TYPED_LOOKS, &app, &home, cx).await,
                        None => {
                            cx.background_executor().timer(Duration::from_secs(4)).await;
                            Outcome::Unsure
                        }
                    }
                } else {
                    Outcome::Refused("Open Terminal to check the prompt.".into())
                };
                if this.update(cx, |p, cx| p.was_sent(&s.id, how.clone(), cx)).is_err() {
                    app.update(cx, |a, cx| a.unsent_is(&s.id, &how, cx));
                }
            })
            .detach();
            return cx.notify();
        }
        let core = self.core.clone();
        let home = self.home.clone();
        let reply = self
            .asks
            .first()
            .filter(|_| terminal_answer)
            .and_then(|q| Self::typed_reply(q, &s.text).map(|r| (q.id.clone(), r)));
        let (m, sid, id) = (self.machine.clone(), self.sid.clone(), s.id.clone());
        let (posted, next) = smol::channel::bounded::<()>(1);
        let previous = self.previous_post.replace(next);
        cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            let c = core.clone();
            let ready = cx.background_executor().spawn(async move { crate::save::before_send(saved) }).await;
            let res = match ready {
                Err(e) => Err(e),
                // A changed home must not inherit a retry, even if it uses the same local tunnel address.
                Ok(()) if !app.update(cx, |a, _| a.chat_home() == home) => Err(CoreError::Unreachable),
                Ok(()) => {
                    let call = cx.background_executor().spawn(async move {
                        match reply {
                            Some((qid, answer)) => c.answer_request(&m, &sid, &qid, &answer).map(|_| None),
                            None => c.message(&m, &sid, &s.text, &s.id),
                        }
                    });
                    let quiet = |on: bool, cx: &mut gpui::AsyncApp| {
                        let _ = this.update(cx, |p, cx| {
                            if if on { p.unheard.insert(id.clone()) } else { p.unheard.remove(&id) } {
                                cx.notify();
                            }
                        });
                    };
                    let res = Self::said_late(QUIET_AFTER, call, || quiet(true, &mut cx.clone()), cx).await;
                    quiet(false, cx);
                    res
                }
            };
            drop(posted);
            let (how, answered) = match res {
                Ok(Some(job)) => Self::follow(core, job, &app, &home, id.starts_with("wait-"), cx).await,
                Ok(None) => (Outcome::Done, true),
                other => (talk::outcome(&other), false),
            };
            // (the page may be closed by now: what became of it is kept for the next one)
            let how = retry_outcome(retry, how);
            if this.update(cx, |p, cx| p.finish_message(&id, how.clone(), answered, cx)).is_err() {
                app.update(cx, |a, cx| a.unsent_is(&id, &how, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// What became of a message's job. A look that fails says nothing about the message.
    async fn follow(
        core: Arc<sb_core::Core>,
        job: String,
        app: &Entity<AppState>,
        home: &str,
        waiting: bool,
        cx: &mut gpui::AsyncApp,
    ) -> (Outcome, bool) {
        // A guarded message can spend 15 minutes waiting for its chat.
        let (looks, delay) = if waiting { (192, 5000) } else { (JOB_LOOKS, 800) };
        let mut misses = 0;
        let mut heard = cx.background_executor().now();
        let silent = Duration::from_millis(delay * u64::from(looks));
        while misses < looks && cx.background_executor().now().saturating_duration_since(heard) < silent {
            misses += 1;
            if !app.update(cx, |a, _| a.chat_home() == home) {
                return (Outcome::Unsure, false);
            }
            let (c, id) = (core.clone(), job.clone());
            let poll = cx.background_executor().spawn(async move { c.poll_job(&id) });
            match Self::within(JOB_ANSWER, poll, cx).await.unwrap_or(Err(CoreError::Timeout)) {
                Ok(j) => {
                    if !app.update(cx, |a, _| a.chat_home() == home) {
                        return (Outcome::Unsure, false);
                    }
                    if matches!(j.state.as_deref(), Some("running" | "queued")) {
                        misses = 0;
                        heard = cx.background_executor().now();
                    }
                    let outcome = if waiting { talk::waiting_job_outcome(&j) } else { talk::job_outcome(&j) };
                    if let Some(how) = outcome {
                        return (how, j.answered == Some(true));
                    }
                }
                // the server started again and knows no such job
                Err(CoreError::Server { status: 404, .. }) => return (Outcome::Unsure, false),
                Err(_) => {}
            }
            cx.background_executor().timer(Duration::from_millis(delay)).await;
        }
        (Outcome::Unsure, false)
    }

    fn finish_message(&mut self, id: &str, how: Outcome, answered: bool, cx: &mut Context<Self>) {
        if answered && matches!(how, Outcome::Done) {
            self.page.settled_elsewhere(id);
        }
        self.was_sent(id, how, cx);
    }

    fn was_sent(&mut self, id: &str, how: Outcome, cx: &mut Context<Self>) {
        if !self.here(cx) {
            self.app.update(cx, |a, cx| a.unsent_is(id, &how, cx));
            return;
        }
        self.app.update(cx, |a, cx| {
            if a.delivering.remove(id) {
                cx.notify();
            }
        });
        let unsure = matches!(how, Outcome::Unsure);
        if let Some((text, why)) = self.page.sent(id, how) {
            self.give_back(&text, cx);
            self.error = Some(format!("Your message wasn't sent. {why} Check the message and try again."));
        }
        if unsure {
            self.check_receipt(id, cx);
        }
        self.drop_settled(cx);
        self.read(cx);
        cx.notify();
    }

    /// Text goes back into the box, before what was typed since.
    fn give_back(&mut self, text: &str, cx: &mut Context<Self>) {
        self.typed = if self.typed.trim().is_empty() { text.to_string() } else { format!("{text}\n\n{}", self.typed) };
        self.put = Some(self.typed.clone());
        self.keep(cx);
        // (its other copy goes now, so this one doesn't wait for a pause in typing)
        self.app.update(cx, |a, _| a.typed_flush());
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        if self.stopping {
            return;
        }
        self.stopping = true;
        self.error = None;
        let core = self.core.clone();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        let app = self.app.clone();
        let title = self.session(cx).map(|s| s.topic.clone()).unwrap_or_else(|| self.machine.clone());
        let action = cx.background_executor().spawn(async move { core.interrupt(&m, &sid) });
        let work = app.update(cx, |a, cx| a.work_notice("Stop reply", title, cx));
        cx.spawn(async move |this, cx| {
            let res = action.await;
            app.update(cx, |a, cx| a.settle_work(&work, matches!(talk::outcome(&res), Outcome::Unsure), cx));
            let _ =
                this.update(cx, |p, cx| {
                    p.stopping = false;
                    match talk::outcome(&res) {
                        Outcome::Done => {}
                        Outcome::Refused(why) => p.error = Some(why),
                        Outcome::Unsure => p.error = Some(
                            "Switchboard couldn't confirm that the chat stopped. Check the chat before trying again."
                                .into(),
                        ),
                    }
                    p.read(cx);
                    cx.notify();
                });
        })
        .detach();
        cx.notify();
    }

    fn answer(&mut self, id: String, choice: Choice, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        if matches!(self.answers.get(&id), Some(Answer::Going | Answer::Gone(_))) {
            return;
        }
        // (the card may have changed under the click)
        if !self.asks.iter().any(|a| a.id == id && a.buttons().contains(&choice)) {
            return;
        }
        self.answers.insert(id.clone(), Answer::Going);
        let core = self.core.clone();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let res = cx.background_executor().spawn(async move { core.answer(&m, &sid, &id2, choice) }).await;
            let _ = this.update(cx, |p, cx| {
                let how = match talk::outcome(&res) {
                    Outcome::Done => Answer::Gone(choice),
                    Outcome::Unsure => Answer::Unsure,
                    Outcome::Refused(why) => Answer::Refused(why),
                };
                p.answers.insert(id, how);
                p.read(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---------- drawing ----------

    fn text_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        let win = window.window_handle().window_id();
        if self.input.as_ref().is_none_or(|(w, _, _)| *w != win) {
            let input = cx
                .new(|cx| TextareaState::new(window, cx).placeholder("Message").auto_grow(1, 8).submit_on_enter(true));
            self.hint = None;
            let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Change => {
                    let now = input.read(cx).value().to_string();
                    if this.typed != now && this.put.is_none() {
                        this.deferred = None;
                        (this.typed, this.wrote) = (now, true);
                        this.keep(cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => this.send(cx),
                _ => {}
            });
            self.input = Some((win, input, sub));
            if !self.typed.is_empty() {
                self.put.get_or_insert(self.typed.clone());
            }
        }
        let input = self.input.as_ref().map(|(_, i, _)| i.clone()).expect("just made");
        if let Some(text) = self.put.take() {
            self.typed = text.clone();
            // (put in rather than set, so the caret stands after it)
            input.update(cx, |i, cx| {
                i.set_value("", window, cx);
                i.insert(text, window, cx);
            });
        }
        let hint = match &self.rest {
            Some(r) => r.no_message.unwrap_or("Write a message"),
            None => match self.whose(cx) {
                Agent::Claude => "Message Claude Code",
                Agent::Silk | Agent::Gemini => "Write a message",
                Agent::Codex => "Message Codex",
                Agent::OpenCode => "Message OpenCode",
                Agent::Copilot => "Message GitHub Copilot",
                _ => "Message Antigravity",
            },
        };
        if self.hint.replace(hint) != Some(hint) {
            input.update(cx, |i, cx| i.set_placeholder(hint, window, cx));
        }
        input
    }

    fn whose(&self, cx: &App) -> Agent {
        self.session(cx).and_then(|s| Agent::known(s.agent.as_deref())).unwrap_or(self.agent)
    }

    fn show_agents_toggle(&self, cx: &App) -> bool {
        // The row or its capabilities can vanish while the panel is open.
        self.agent_panel.is_some()
            || self.session(cx).is_some_and(|session| {
                let snap = &self.app.read(cx).snap;
                snap.agent_has(session, "subagents").unwrap_or_else(|| {
                    self.whose(cx) == Agent::Claude
                        && snap.machine(&self.machine).is_some_and(|m| m.features.iter().any(|f| f == "subagents"))
                })
            })
    }

    /// The bar on top: what it is doing, and Stop while there is something to stop.
    fn head(&self, t: &Theme, tight: bool, cx: &Context<Self>) -> Div {
        let (work, ask) = (self.working(cx), self.asking(cx) || !self.asks.is_empty());
        let (word, ink) = if self.away(cx) {
            (sb_core::chat_states::BAD, t.bad)
        } else if ask || self.lamp(cx) == Some(Lamp::Wait) {
            (sb_core::chat_states::NEED, t.need)
        } else if self.terminal_wait.is_some() {
            ("Waiting", t.dim)
        } else if work {
            (sb_core::chat_states::RUN, t.run)
        } else {
            ("Ready", t.dim)
        };
        div()
            .flex_none()
            .h(crate::ui::font(44.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.line)
            .child(ui::spoken("chat-status", self.terminal_wait.filter(|_| word == "Waiting").unwrap_or(word)))
            .child(crate::acct_ui::outline_mark(t, self.whose(cx), 18., t.dim))
            .child(
                ui::line(format!("{} on {}", self.whose(cx).name(), self.label(cx)))
                    .flex_1()
                    .text_size(ui::font(13.))
                    .text_color(t.dim),
            )
            .child(
                ui::line_btn(t, "chat-evidence", 28.)
                    .aria_label("Review changes and compare pictures")
                    .tooltip(ui::tip("Run checks, get a second opinion or compare pictures"))
                    .child(if tight { "Review" } else { "Review & pictures" })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        let reply = this.page.rows().into_iter().rev().find_map(|row| match row {
                            Row::Said(text) => Some(text),
                            _ => None,
                        });
                        crate::evidence::open(
                            this.home.clone(),
                            this.machine.clone(),
                            this.sid.clone(),
                            this.label(cx),
                            reply,
                            cx,
                        );
                    })),
            )
            .when(!tight || ink == t.need || word == "Offline", |d| {
                d.child(div().flex_none().text_size(ui::font(12.5)).text_color(ink).child(word))
            })
            .when((work || ask) && !(self.terminal.is_some() && ask), |d| {
                let interrupt = self.session(cx).and_then(|s| self.app.read(cx).snap.agent_has(s, "interrupt"));
                if interrupt_in_terminal(self.whose(cx), interrupt) {
                    let Some(tab) = self.terminal.clone() else { return d };
                    let key = self.chat();
                    return d.child(
                        ui::line_btn(t, "chat-interrupt-terminal", 28.)
                            .role(gpui::Role::Button)
                            .aria_label("Open Terminal to interrupt the reply")
                            .tooltip(ui::tip_text("Open Terminal to interrupt the reply"))
                            .child(if tight { "Terminal" } else { "Stop in Terminal" })
                            .on_click(move |_: &ClickEvent, window, cx| {
                                let _ = tab.update(cx, |tab, cx| tab.choose_view(&key, false, window, cx));
                            }),
                    );
                }
                let word = if self.stopping {
                    "Stopping"
                } else if self.terminal.is_some() {
                    "Stop chat"
                } else {
                    "Stop"
                };
                let b = ui::line_btn(t, "chat-stop", 28.)
                    .role(gpui::Role::Button)
                    .aria_label(word)
                    .tooltip(ui::tip(word))
                    .child(ui::icon("stop", 12., t.dim))
                    .when(!tight, |d| d.child(word));
                d.child(if self.stopping {
                    b.opacity(ui::OFF)
                } else {
                    b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx)))
                })
            })
            .when(self.show_agents_toggle(cx), |d| {
                d.child(
                    ui::link(t, "chat-agents", if self.agent_panel.is_some() { "Hide subagents" } else { "Subagents" })
                        .on_click(cx.listener(|p, _: &ClickEvent, _, cx| {
                            if p.agent_panel.take().is_none() {
                                p.read_agents(None, cx);
                            }
                            cx.notify();
                        })),
                )
            })
            .child(self.foryou.clone())
            .child(self.switch.clone())
    }

    fn you(&self, t: &Theme, text: StyledText) -> Div {
        div().w_full().flex().justify_end().child(
            div()
                .min_w_0()
                .child(text)
                .max_w(relative(0.82))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(ui::R_CARD))
                .bg(t.sel)
                .text_size(ui::font(13.5))
                .line_height(relative(1.5))
                .text_color(t.ink),
        )
    }

    fn tool(&self, t: &Theme, n: usize, row: &Row, cx: &Context<Self>) -> Option<Div> {
        let Row::Tool { id, verb, what, cmd, out, add, cut, has_diff, state } = row else { return None };
        let id = tool_id(*id, n);
        let part = n as i64 * PARTS;
        let more = cmd.is_some() || out.is_some();
        let open = more && self.open.contains(&id);
        let (word, ink) = match state {
            ToolState::Going if !self.asks.is_empty() => ("Waiting for you", t.need),
            ToolState::Going => ("Running", t.run),
            ToolState::NoResult => ("No result", t.dim),
            ToolState::Failed => ("Failed", t.bad),
            ToolState::Stopped => ("Stopped", t.dim),
            ToolState::Done => ("", t.dim),
        };
        let hover = t.hover;
        let line = div()
            .id(SharedString::from(format!("chat-tool-{n}")))
            .w_full()
            .min_h(crate::ui::font(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(sb_core::chat_states::GAP))
            .rounded(px(ui::R_ITEM))
            .text_size(ui::font(12.5))
            .text_color(t.dim)
            .child(
                div()
                    .flex_none()
                    .w(px(12.))
                    .when(more, |d| d.child(ui::icon(if open { "down" } else { "chev" }, 11., t.dim))),
            )
            .child(div().flex_none().text_color(t.ink2).child(verb.to_string()))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.marked(
                t,
                part + TEXT,
                first_line(what),
            )))
            .when_some(*add, |d, a| {
                d.child(
                    div()
                        .flex_none()
                        .font_family(crate::theme::NUM)
                        .text_size(ui::font(11.5))
                        .text_color(t.warm)
                        .child(format!("+{a}")),
                )
            })
            .when_some(*cut, |d, c| {
                d.child(
                    div()
                        .flex_none()
                        .font_family(crate::theme::NUM)
                        .text_size(ui::font(11.5))
                        .text_color(t.bad)
                        .child(format!("-{c}")),
                )
            })
            .when(!word.is_empty(), |d| d.child(div().flex_none().text_color(ink).child(word)))
            .when(more, |d| {
                ui::focusable_flat(d, t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("{} {verb} {what}", if open { "Collapse" } else { "Expand" }))
                    .aria_expanded(open)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(|d| d.opacity(0.8))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.open.remove(&id) {
                            this.open.insert(id.clone());
                        }
                        cx.notify();
                    }))
            });
        Some(div().w_full().flex().flex_col().child(line).when(open, |d| {
            d.child(
                code(t)
                    .ml(px(28.))
                    .when_some(*cmd, |d, c| d.child(copy_part(t, n, "command", "Copy command", c)))
                    .when_some(*cmd, |d, c| {
                        // (the same words as the line above are marked there)
                        d.child(div().min_w_0().text_color(t.ink).child(self.marked(t, part + CMD, c)))
                    })
                    .when_some(*out, |d, o| {
                        let label = if *has_diff { "Copy diff" } else { "Copy output" };
                        let d = d.child(copy_part(t, n, "output", label, o));
                        // Search offsets are relative to the whole output, including its line breaks.
                        if *has_diff && !self.finding.marks.contains_key(&(part + OUT)) {
                            let mut diff_box = div().min_w_0().flex().flex_col();
                            for dl in o.lines() {
                                let col = if dl.starts_with("+ ") || dl.starts_with("+\t") {
                                    t.warm
                                } else if dl.starts_with("- ") || dl.starts_with("-\t") {
                                    t.bad
                                } else {
                                    t.dim
                                };
                                diff_box = diff_box.child(div().min_w_0().text_color(col).child(dl.to_string()));
                            }
                            d.child(diff_box)
                        } else {
                            d.child(div().min_w_0().child(self.marked(t, part + OUT, o)))
                        }
                    }),
            )
        }))
    }

    fn note(&self, t: &Theme, text: StyledText, sign_in: bool, answers: bool, cx: &Context<Self>) -> Div {
        let who = self.whose(cx);
        let on = self.app.read(cx).snap.machine(&self.machine);
        // (nothing is known of the sign-in there, so no button)
        let held = on.is_some_and(|m| talk::held_back(who, m.os.as_deref()));
        let agy = on.and_then(|m| m.acp(who).cloned());
        let signed_out = sign_in && agy.as_ref().is_none_or(|a| a.state() != talk::AgyState::Ready);
        let can = agy.is_none_or(|a| a.may_sign_in());
        div()
            .w_full()
            .p(px(12.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line2)
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .child(
                div()
                    .min_w_0()
                    .child(text)
                    .w_full()
                    .text_size(ui::font(13.))
                    .line_height(relative(1.5))
                    .text_color(t.ink2),
            )
            .when(signed_out && held, |d| d.child(small(t, format!("Sign in to {} on that computer.", who.name()))))
            .when(signed_out && can && !held, |d| {
                let busy = self.app.read(cx).acp_signing(&self.machine, who);
                let b = ui::line_btn(t, "chat-sign-in", 30.).child(if busy { "Signing in" } else { "Sign in" });
                d.child(if busy {
                    b.opacity(ui::OFF)
                } else {
                    b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let m = this.machine.clone();
                        this.app.update(cx, |s, cx| s.acp_open(m, who, talk::AgyRun::SignIn, cx));
                    }))
                })
            })
            .when(signed_out && !can && !held, |d| d.child(small(t, talk::NO_SIGN_IN)))
            // (it only leads there: turning it on is a click on the switch itself)
            .when(answers, |d| {
                d.child(
                    ui::line_btn(t, "chat-answers", 30.).aria_label("Open Settings").child("Open Settings").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            crate::settings::open_answers(this.machine.clone(), who, cx)
                        }),
                    ),
                )
            })
    }

    // The same request IDs, fields and submission guard as the board. Never type an approval into a PTY.
    fn live_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let mut why = None;
        let request = match self.session(cx).map(|s| app.stand(s)) {
            Some(Stand::Card(short, _)) => {
                why = Some("Loading the question. You can also open Terminal.".to_string());
                app.request_text(&short.id).cloned()
            }
            Some(Stand::Terminal { why: text, .. }) => {
                why = Some(text);
                None
            }
            Some(Stand::Sent) => {
                why = Some("Answer sent.".into());
                None
            }
            _ => None,
        };
        self.asks.clear();
        self.asks_unknown = false;
        self.asks_why = why;
        if let Some(r) = request {
            self.prepare_form(r.clone(), window, cx);
            self.asks.push(r);
        } // A refresh can temporarily omit the request. Only reuse a form with the same ID.
    }

    fn live_answers(&self, t: &Theme, r: &ApiRequest, cx: &Context<Self>) -> Div {
        use sb_core::startask::Sent;
        let mut col = div().w_full().flex().flex_col().gap(px(sb_core::chat_states::GAP));
        let Some(f) = self.request.as_ref().filter(|f| f.id == r.id) else { return col };
        for qi in 0..r.questions.len() {
            col = col.child(self.question(*t, cx, r, f, qi));
        }
        let offers = r.offers();
        let no = |c: &Choice| matches!(c, Choice::Deny | Choice::Keep);
        let words = f.say.read(cx).value().trim().to_string();
        if offers.iter().any(no) {
            col = col.child(crate::askcard::field(t, &f.say));
            if words.chars().count() > sb_core::request::SAY_MAX {
                col = col.child(small(t, sb_core::request::TOO_LONG).text_color(t.bad));
            } else if !words.is_empty() {
                col = col.child(small(t, "Your note goes with a refusal. Clear it to approve."));
            }
        }
        if let Some(why) = r.no_yes() {
            col = col.child(small(t, why));
        }
        match self.app.read(cx).request_status(&r.id) {
            Some(Sent::Going) => return col.child(small(t, "Sending your answer")),
            Some(Sent::Done) => return col.child(small(t, "Answer sent.")),
            Some(Sent::Unsure) => return col.child(small(t, "Not sure your answer arrived. Check Terminal.")),
            Some(Sent::Refused(why)) => col = col.child(small(t, why.clone()).text_color(t.bad)),
            None => {}
        }
        if offers.is_empty() {
            return col.child(small(t, "Open Terminal to answer this question."));
        }
        let typed: Vec<_> = f.typed.iter().map(|e| e.read(cx).value().to_string()).collect();
        let mut row = div().flex().flex_wrap().gap(px(sb_core::chat_states::GAP));
        for c in offers {
            let reply = match c {
                Choice::Answer => r.answered(&f.picks, &typed),
                _ => r.with_note(c, &words),
            };
            let id = SharedString::from(format!("chat-{}-{}", c.key(), r.id));
            let b = ui::line_btn(t, id, 32.).role(gpui::Role::Button).aria_label(c.label()).child(c.label());
            let seen = r.clone();
            row = row.child(if let Some(reply) = reply.filter(|a| r.fits(a) && !self.away(cx)) {
                b.on_click(cx.listener(move |p, ev: &ClickEvent, _, cx| {
                    if !p.here(cx)
                        || !p
                            .request
                            .as_ref()
                            .is_some_and(|f| f.id == seen.id && reply.matches_note(&f.say.read(cx).value()))
                    {
                        cx.notify();
                        return;
                    }
                    let key = p.chat();
                    p.app.update(cx, |app, cx| {
                        if app.request_click(ev) && app.request_text(&seen.id) == Some(&seen) {
                            app.answer_request(&key, &seen, reply.clone(), cx);
                        }
                    });
                }))
            } else {
                b.opacity(ui::OFF)
            });
        }
        col.child(row)
    }

    fn click_answer(&mut self, id: String, choice: Choice, ev: Option<&ClickEvent>, cx: &mut Context<Self>) {
        if !self.quiet.dead(ev) {
            self.answer(id, choice, cx);
        }
    }

    /// One question, its whole text, and exactly the answers it offers.
    fn card(&self, t: &Theme, r: &ApiRequest, cx: &Context<Self>) -> Div {
        let how = self.answers.get(&r.id);
        let title =
            r.title.clone().or_else(|| r.line.clone()).unwrap_or_else(|| format!("{} asks", self.whose(cx).name()));
        let buttons = r.buttons();
        let mut row = div().flex().flex_wrap().items_center().gap(px(sb_core::chat_states::GAP));
        match how {
            Some(Answer::Going) => row = row.child(small(t, "Sending your answer")),
            Some(Answer::Gone(c)) => row = row.child(small(t, format!("Answered: {}", c.label()))),
            _ => {
                for c in &buttons {
                    let (id, c) = (r.id.clone(), *c);
                    let el = SharedString::from(format!("chat-{}-{}", c.key(), r.id));
                    let b = if c == Choice::Allow { ui::primary_btn(t, el, 32.) } else { ui::line_btn(t, el, 32.) };
                    row = row.child(
                        b.role(gpui::Role::Button)
                            .aria_label(c.label())
                            .text_size(ui::font(13.))
                            .child(c.label())
                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                this.click_answer(id.clone(), c, Some(ev), cx)
                            })),
                    );
                }
                if buttons.is_empty() {
                    row = row.child(small(
                        t,
                        "This version of Switchboard can't answer this question. Update the app on this computer.",
                    ));
                }
            }
        }
        let trouble = match how {
            Some(Answer::Unsure) => {
                Some("Switchboard couldn't confirm your answer. You can send the same answer again. It will only count once.".to_string())
            }
            Some(Answer::Refused(why)) => Some(why.clone()),
            _ => None,
        };
        div()
            .w_full()
            .p(px(14.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.need)
            .bg(t.panel)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                ui::wrap(title.clone())
                    .text_size(ui::font(13.5))
                    .line_height(relative(1.4))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink),
            )
            .when_some(r.line.clone().filter(|l| *l != title && r.detail.is_none()), |d, l| d.child(small(t, l)))
            .children(r.detail.iter().flatten().map(|x| {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(small(t, x.name.clone()))
                    .child(code(t).child(ui::wrap(x.value.clone()).text_color(t.ink)))
            }))
            .children(r.note.clone().map(|n| small(t, n).text_color(t.ink2)))
            .child(if self.terminal.is_some() { self.live_answers(t, r, cx) } else { row })
            .children(trouble.map(|w| small(t, w).text_color(t.bad)))
    }

    /// What this window sent and the chat doesn't show yet.
    fn on_its_way(&self, t: &Theme, s: &talk::Sending, cx: &Context<Self>) -> Div {
        let active = self.app.read(cx).delivering.contains(&s.id);
        let word = match s.state {
            SendState::Going | SendState::Unsure if active && self.unheard.contains(&s.id) => {
                "Your home computer isn't answering. Still trying to send this."
            }
            SendState::Unsure if active => "Sending",
            SendState::Going if s.id.starts_with("wait-") => "Queued for idle",
            SendState::Going => "Sending",
            SendState::Taken => "Sent",
            SendState::Unsure if s.id.starts_with("tty-") => {
                "Not sure it arrived. Check Terminal before sending again."
            }
            SendState::Unsure => "This message may not have arrived.",
        };
        let unsure = s.state == SendState::Unsure && !active;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(!s.seen, |d| d.child(self.you(t, StyledText::new(s.text.clone())).opacity(0.7)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .gap(px(6.))
                    .child(small(t, word).when(unsure, |d| d.text_color(t.bad)))
                    .when(unsure && !s.id.starts_with("tty-"), |d| {
                        d.child(
                            ui::ghost(t, "chat-again", Some("Retry"), None)
                                .aria_label("Retry message")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send_again(cx))),
                        )
                    })
                    .when(unsure, |d| {
                        let id = s.id.clone();
                        d.child(
                            ui::ghost(t, "chat-confirm", Some("I found it"), None)
                                .role(gpui::Role::Button)
                                .aria_label("I found my message")
                                .on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                                    if !p.can_recover(cx) {
                                        return;
                                    }
                                    p.page.settled_elsewhere(&id);
                                    p.drop_settled(cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(unsure, |d| {
                        d.child(
                            ui::ghost(t, "chat-back", Some("Restore message to draft"), None)
                                .aria_label("Restore message to draft")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_box(cx))),
                        )
                    }),
            )
    }

    fn message_row(&self, ix: usize, t: &Theme, cx: &Context<Self>) -> Div {
        let mut col = div().w_full().max_w(px(COLUMN)).px(px(20.)).py(px(7.)).flex().flex_col().gap(px(14.));
        if ix == 0 && self.page.before().is_some() {
            let label = if self.reading_older { "Loading" } else { "Show earlier" };
            let b = ui::ghost(t, "chat-older", Some(label), None).role(gpui::Role::Button).aria_label(label);
            col = col.child(
                div()
                    .flex()
                    .justify_center()
                    .child(b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.read_older(cx)))),
            );
        }
        if ix == 0 {
            return col;
        }
        let n = ix - 1;
        if let Some(row) = self.page.row(n).as_ref() {
            let part = n as i64 * PARTS + TEXT;
            col = match row {
                Row::You(text) | Row::Pasted { text, .. } => col.child(self.you(t, self.marked(t, part, text))),
                Row::Said(text) => {
                    let copy = text.to_string();
                    let blocks = fenced_blocks(text);
                    col.child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w_0()
                                    .child(self.marked(t, part, text))
                                    .flex_1()
                                    .text_size(ui::font(13.5))
                                    .line_height(relative(1.55))
                                    .text_color(t.ink),
                            )
                            .child(
                                ui::icon_btn(t, SharedString::from(format!("chat-copy-{n}")), "copy", 24.)
                                    .aria_label("Copy reply")
                                    .tooltip(ui::tip_text("Copy reply"))
                                    .on_click(move |_: &ClickEvent, _, cx| crate::state::copy_text(cx, copy.clone())),
                            ),
                    )
                    .children(blocks.iter().enumerate().map(|(i, body)| {
                        let label = if blocks.len() == 1 { "Copy code".into() } else { format!("Copy code {}", i + 1) };
                        copy_part(t, n, &format!("code-{i}"), &label, body)
                    }))
                }
                Row::Thought(text) => col.child(
                    div()
                        .min_w_0()
                        .text_size(ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.dim)
                        .italic()
                        .child(self.marked(t, part, text)),
                ),
                // (only the last thing in the chat offers to sign in: an older one is past)
                Row::Note { text, sign_in, answers, model_change } => {
                    if *model_change {
                        col.child(
                            div()
                                .w_full()
                                .py(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(div().flex_1().h(px(1.)).bg(t.line2))
                                .child(
                                    div()
                                        .px(px(8.))
                                        .py(px(2.))
                                        .rounded(px(999.))
                                        .bg(t.panel2)
                                        .text_size(ui::font(11.5))
                                        .text_color(t.dim)
                                        .child(self.marked(t, part, text)),
                                )
                                .child(div().flex_1().h(px(1.)).bg(t.line2)),
                        )
                    } else {
                        let last = self.page.latest_answers(n);
                        col.child(self.note(
                            t,
                            self.marked(t, part, text),
                            *sign_in && n + 1 == self.page.row_count(),
                            *answers && last,
                            cx,
                        ))
                    }
                }
                Row::Tool { .. } => col.children(self.tool(t, n, row, cx)),
            };
            return col;
        }
        for r in &self.asks {
            col = col.child(self.card(t, r, cx));
        }
        let explain = (self.terminal.is_some() || self.asks_unknown) && self.asks_why.is_some();
        if self.asks.is_empty() && (self.asking(cx) || explain) {
            col = col.child(small(t, self.asks_why.clone().unwrap_or_else(|| "Loading the chat's question".into())));
        }
        for s in self.page.out().iter().filter(|s| !s.seen || s.state == SendState::Unsure) {
            col = col.child(self.on_its_way(t, s, cx));
        }
        if self.page.is_empty() {
            let word = match &self.read_error {
                _ if self.page.loaded && self.terminal.is_some() => {
                    "No messages yet. Write the first one below.".into()
                }
                _ if self.page.loaded => "No messages yet.".into(),
                Some(e) => e.clone(),
                None => "Loading the chat".to_string(),
            };
            col = col.child(small(t, word));
        }
        col
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = paths.await;
            let _ = this.update(cx, |p, cx| match result {
                Ok(Ok(Some(paths))) => p.attach(paths, cx),
                Ok(Ok(None)) => {}
                _ => {
                    p.error = Some("Couldn't open the file picker. Drag files into the chat.".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Keep one batch in order and only one file in memory. A view change never redirects a path to the terminal.
    fn attach(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        self.attach_batch(paths, None, cx);
    }

    fn list_names(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.session(cx).filter(|_| self.here(cx)).map(|s| s.folder_addr.clone()) else { return };
        let (core, machine) = (self.core.clone(), self.machine.clone());
        if self.listing {
            return;
        }
        self.listing = true;
        cx.notify();
        let path = folder.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.files(&machine, &path, None) }).await;
            let _ = this.update(cx, |p, cx| {
                p.listing = false;
                cx.notify();
                if !p.here(cx) || !p.session(cx).is_some_and(|s| s.folder_addr == folder) {
                    return;
                }
                match result {
                    Ok(files) if !files.privacy_blocked() => {
                        let names = files.files.into_iter().filter(|f| f.open).map(|f| f.name).collect();
                        p.names = Some((folder, names));
                    }
                    Ok(_) => p.error = Some("The helper can't read this folder.".into()),
                    Err(e) => p.error = Some(e.to_string()),
                }
            });
        })
        .detach();
    }

    fn paste_file(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            for entry in item.entries() {
                match entry {
                    gpui::ClipboardEntry::Image(img) => {
                        if !image_fits(img.bytes.len()) {
                            self.error = Some("Choose a nonempty image up to 20 MB.".into());
                            return cx.notify();
                        }
                        let name = format!("image.{:?}", img.format).to_lowercase();
                        return self.attach_batch(vec![name.into()], Some(img.bytes.clone()), cx);
                    }
                    gpui::ClipboardEntry::ExternalPaths(p) => return self.attach(p.paths().to_vec(), cx),
                    _ => {}
                }
            }
        }
        self.error = Some("Copy a file or image first.".into());
        cx.notify();
    }

    fn attach_batch(&mut self, paths: Vec<std::path::PathBuf>, mut image: Option<Vec<u8>>, cx: &mut Context<Self>) {
        if !self.here(cx) {
            return;
        }
        if paths.is_empty() {
            return;
        }
        let (app, chat) = (self.app.clone(), self.chat());
        let terminal = self.terminal.is_some();
        let storage = app.read(cx).storage_key(&chat);
        let home = self.home.clone();
        app.update(cx, |a, cx| {
            a.chat_uploads.entry(storage.clone()).or_default().pending += paths.len();
            cx.notify();
        });
        self.wrote = true;
        self.error = None;
        cx.notify();
        let (core, machine) = (self.core.clone(), self.machine.clone());
        cx.spawn(async move |this, cx| {
            for path in paths {
                if !app.update(cx, |a, _| a.chat_home() == home) {
                    app.update(cx, |a, cx| {
                        if let Some(files) = a.chat_uploads.get_mut(&storage) {
                            files.pending = files.pending.saturating_sub(1);
                            files.failed.push("Home changed. Attach the file again.".into());
                        }
                        cx.notify();
                    });
                    continue;
                }
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
                let work = app.update(cx, |a, cx| a.work_notice("Upload", name.clone(), cx));
                let pasted = image.take();
                let (core, machine, file) = (core.clone(), machine.clone(), name.clone());
                let token = work.clone();
                let (result, failed) = cx
                    .background_executor()
                    .spawn(async move {
                        let data = match pasted.map(Ok).unwrap_or_else(|| crate::term::upload::read_file(&path)) {
                            Ok(bytes) if !bytes.is_empty() => bytes,
                            Ok(_) => return (Err("This file is empty.".to_string()), None),
                            Err(e) => return (Err(e), None),
                        };
                        let res =
                            core.upload_once(&machine, &file, &data, &std::sync::atomic::AtomicU64::new(0), &token);
                        let unsure = matches!(talk::outcome(&res), Outcome::Unsure);
                        (res.map(|u| u.path).map_err(|e| e.to_string()), unsure.then_some((machine, data)))
                    })
                    .await;
                let selected = this.update(cx, |p, _| p.deferred.take()).ok().flatten();
                let next = app.update(cx, |a, cx| {
                    a.upload_result(&work, failed, cx);
                    let draft = a.typed.get(&storage).unwrap_or_default().to_string();
                    let files = a.chat_uploads.get_mut(&storage)?;
                    let text = files.finish(&draft, result.map_err(|why| format!("Couldn't attach {name}. {why}")));
                    let send = files.failed.is_empty() && selected.as_deref() == Some(draft.as_str());
                    if files.ready() {
                        a.chat_uploads.remove(&storage);
                    }
                    if let Some(ref text) = text {
                        a.typed.put(&storage, text, AppState::now());
                        if a.storage_key(&chat) == storage {
                            cx.emit(AppEvent::Typed(chat.clone()));
                        }
                        if terminal {
                            a.typed.keep_in_chat(&storage);
                        }
                        a.typed_flush();
                    }
                    cx.notify();
                    text.filter(|_| send)
                });
                if let Some(next) = next {
                    let _ = this.update(cx, |p, cx| {
                        p.same(cx);
                        if p.typed == next {
                            p.deferred = Some(next);
                            p.send_deferred(cx);
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn composer(&self, t: &Theme, input: &Entity<TextareaState>, focused: bool, cx: &Context<Self>) -> Div {
        let names = self
            .names
            .as_ref()
            .filter(|(folder, _)| self.here(cx) && self.session(cx).is_some_and(|s| &s.folder_addr == folder));
        let mut options = div().flex().flex_wrap().gap(px(4.));
        let at_file = self.typed.split_whitespace().last().is_some_and(|w| w.starts_with('@'))
            && !self.typed.ends_with(char::is_whitespace);
        let choices = suggestions(&self.typed, names.map_or(&[][..], |(_, n)| n.as_slice()), self.whose(cx));
        if at_file {
            let title = if self.listing {
                "Listing files…"
            } else if names.is_none() {
                "List files"
            } else if choices.is_empty() {
                "No match. Refresh files"
            } else {
                "Refresh files"
            };
            options = options.child(
                ui::line_btn(t, "list-files", 28.)
                    .child(title)
                    .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.list_names(cx))),
            );
        }
        let show_options = at_file || !choices.is_empty();
        for (i, choice) in choices.into_iter().enumerate() {
            let before = self.typed.clone();
            options = options.child(
                ui::line_btn(t, ("completion", i), 28.)
                    .control_name(format!("Insert {choice}"))
                    .max_w_full()
                    .child(ui::line(choice.clone()))
                    .on_click(cx.listener(move |p, _: &ClickEvent, window, cx| {
                        if p.typed != before || !p.here(cx) || p.put.is_some() {
                            return;
                        }
                        let start = before.split_whitespace().last().map_or(0, |word| before.len() - word.len());
                        p.typed = format!("{}{} ", &before[..start], choice);
                        p.put = Some(p.typed.clone());
                        p.deferred = None;
                        p.wrote = true;
                        p.keep(cx);
                        p.focus(window, cx);
                        cx.notify();
                    })),
            );
        }
        let blocked = self.blocked(cx);
        let files = self.app.read(cx).chat_uploads.get(&self.app.read(cx).storage_key(&self.chat()));
        let can = self.can_defer(cx) || (blocked.is_none() && self.can_send(cx) && !self.typed.trim().is_empty());
        // What is wrong now comes before what went wrong; with neither, what a message would do.
        let line = match (&blocked, self.error.as_ref().or(self.older_error.as_ref()), &self.read_error) {
            _ if self.deferred.is_some() => {
                let note = if files.is_some() { "Sends after upload." } else { "Sends when connected." };
                Some((note.to_string(), t.dim))
            }
            (_, Some(e), _) => Some((e.clone(), t.bad)),
            (Some(b), _, _) => Some((b.clone(), t.dim)),
            (_, _, Some(e)) if self.page.loaded => Some((e.clone(), t.bad)),
            _ if self.asks.first().is_some_and(|q| q.kind.as_deref() == Some("permission")) => {
                Some(("Sending declines the request and gives your instructions instead.".into(), t.dim))
            }
            _ if !self.asks.is_empty() => Some(("Your message answers the question.".into(), t.dim)),
            _ if self.working(cx) => Some(("Your message goes to the running chat.".to_string(), t.dim)),
            _ => None,
        };
        // A sleeping chat: what stands in a message's way is said once there is one, and with none the button starts it.
        let empty = self.typed.trim().is_empty();
        let line = line.filter(|_| {
            self.rest.is_none()
                || !empty
                || self.error.is_some()
                || self.older_error.is_some()
                || self.away(cx)
                || files.is_some()
        });
        let start = files.is_none() && self.rest.as_ref().is_some_and(|r| r.start && (empty || r.no_message.is_some()));
        let send = ui::primary_btn(t, "chat-send", 32.).role(gpui::Role::Button).aria_label("Send").child("Send");
        div().flex_none().w_full().flex().justify_center().border_t_1().border_color(t.line).child(
            div()
                .w_full()
                .max_w(px(COLUMN))
                .px(px(20.))
                .pt(px(10.))
                .pb(px(14.))
                .flex()
                .flex_col()
                .gap(px(sb_core::chat_states::GAP))
                .children((self.typed.len() > crate::typed::MAX).then(|| small(t, TOO_LONG).text_color(t.bad)))
                .children(line.map(|(l, c)| small(t, l).text_color(c)))
                .when(self.can_wait(cx), |d| {
                    d.child(
                        ui::line_btn(t, "send-when-ready", 32.)
                            .role(gpui::Role::Button)
                            .aria_label("Send when awake and idle. Waits up to 15 minutes. It won’t wake the chat or answer a question.")
                            .child("Send when awake and idle")
                            .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.send_when_ready(cx))),
                    )
                })
                .when(files.is_some_and(|f| f.pending == 0 && !f.failed.is_empty()), |d| {
                    d.child(
                        ui::ghost(t, "omit-files", Some("Continue without failed files"), None)
                            .role(gpui::Role::Button)
                            .aria_label("Continue without failed files")
                            .on_click(cx.listener(|p, _: &ClickEvent, _, cx| {
                                if !p.here(cx) {
                                    return;
                                }
                                p.app.update(cx, |a, cx| {
                                    let chat = a.storage_key(&p.chat());
                                    if a.chat_uploads.get(&chat).is_some_and(|f| f.pending == 0) {
                                        a.chat_uploads.remove(&chat);
                                        cx.notify();
                                    }
                                });
                            })),
                    )
                })
                .children(show_options.then_some(options))
                .children(
                    original_chat(&self.chat(), self.session(cx).and_then(|s| s.handover_login_failed.as_deref())).map(
                        |key| {
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .child(small(t, "The new chat couldn't sign in.").text_color(t.bad))
                                .child(
                                    ui::line_btn(t, "recover-original", 30.)
                                        .aria_label("Open original chat")
                                        .child("Open original chat")
                                        .on_click(cx.listener(move |p, _: &ClickEvent, _, cx| {
                                            if p.here(cx)
                                                && p.session(cx).and_then(|s| s.handover_login_failed.as_ref())
                                                    == Some(&key)
                                            {
                                                p.app.update(cx, |app, cx| cx.emit(open_original(&app.snap, &key)));
                                            }
                                        })),
                                )
                        },
                    ),
                )
                .children(self.session(cx).and_then(|s| {
                    crate::waiting::limit_card(t, &self.app, self.app.read(cx), s, crate::waiting::At::Page)
                }))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(sb_core::chat_states::GAP))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    ui::line_btn(t, "paste-file", 28.)
                                        .control_name("Paste a file or image")
                                        .child("Paste file")
                                        .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.paste_file(cx))),
                                )
                                .child(
                                    ui::line_btn(t, "pick-files", 32.)
                                        .role(gpui::Role::Button)
                                        .control_name("Attach files")
                                        .child("Attach")
                                        .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.pick(cx))),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(ui::R_CTRL))
                                .border_1()
                                .border_color(if focused { t.accent } else { t.line2 })
                                .bg(if t.dark { t.bg2 } else { t.panel })
                                .text_size(ui::font(13.5))
                                .line_height(relative(1.45))
                                .text_color(t.ink)
                                .child(gpui_base::Textarea::new(input)),
                        )
                        .child(if start {
                            ui::line_btn(t, "chat-start", 34.)
                                .role(gpui::Role::Button)
                                .aria_label("Start this chat")
                                .child("Start")
                                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PageEvent::Start)))
                        } else if can {
                            send.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(cx)))
                        } else {
                            send.opacity(ui::OFF).cursor_default()
                        }),
                ),
        )
    }
}

fn small(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(ui::font(12.5)).line_height(relative(1.45)).text_color(t.dim)
}

fn retry_outcome(retry: bool, how: Outcome) -> Outcome {
    // A refusal of a retry says nothing about the first request.
    if retry && matches!(how, Outcome::Refused(_)) { Outcome::Unsure } else { how }
}

fn needs_terminal(text: &str) -> bool {
    // An interactive picker changes keyboard ownership and may never appear
    // in the transcript. Leave the draft untouched for the person to review.
    let text = text.trim();
    matches!(
        text,
        "exit"
            | "quit"
            | "/exit"
            | "/quit"
            | "/model"
            | "/permissions"
            | "/approvals"
            | "/resume"
            | "/login"
            | "/logout"
            | "/config"
            | "/settings"
            | "/mcp"
            | "/theme"
    ) || sb_core::term::keys::is_command(text)
}

fn interrupt_in_terminal(agent: Agent, advertised: Option<bool>) -> bool {
    !advertised.unwrap_or(agent != Agent::Codex)
}

fn copy_part(t: &Theme, row: usize, part: &str, label: &str, text: &str) -> gpui::Stateful<Div> {
    let value = text.to_owned();
    ui::ghost(t, SharedString::from(format!("copy-{row}-{part}")), Some(label), Some("copy"))
        .role(gpui::Role::Button)
        .aria_label(label.to_owned())
        .on_click(move |_: &ClickEvent, _, cx| crate::state::copy_text(cx, value.clone()))
}

/// Only closed Markdown fences. Keep indentation and line endings from the reply.
fn fenced_blocks(text: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut open: Option<(char, usize, usize)> = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let start = pos;
        pos += line.len();
        let trim = line.trim_start_matches(' ');
        if line.len() - trim.len() > 3 {
            continue;
        }
        let Some(mark @ ('`' | '~')) = trim.chars().next() else { continue };
        let rest = trim.trim_start_matches(mark);
        let len = trim.len() - rest.len();
        if let Some((ch, min, from)) = open {
            if ch == mark && len >= min && rest.trim().is_empty() {
                let body = &text[from..start];
                if !body.trim().is_empty() {
                    blocks.push(body);
                }
                open = None;
            }
        } else if len >= 3 && (mark != '`' || !rest.contains(mark)) {
            open = Some((mark, len, pos));
        }
    }
    blocks
}

/// Commands and what they printed, wrapped as they are.
fn code(t: &Theme) -> Div {
    div()
        .min_w_0()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(ui::R_CTRL))
        .bg(t.bg2)
        .flex()
        .flex_col()
        .gap(px(6.))
        .font_family(NUM)
        .text_size(ui::font(12.))
        .line_height(relative(1.5))
        .text_color(t.ink2)
}

/// A tool with no id is known by its place.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum ToolId {
    Named(String),
    Row(usize),
}

fn tool_id(id: Option<&str>, n: usize) -> ToolId {
    id.filter(|id| !id.is_empty()).map_or(ToolId::Row(n), |id| ToolId::Named(id.to_string()))
}

/// What a tool's own line shows.
fn first_line(what: &str) -> &str {
    what.lines().next().unwrap_or("")
}

impl HasRequest for ChatPage {
    fn form(&mut self) -> &mut Option<RequestForm> {
        &mut self.request
    }
}

impl Render for ChatPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.here(cx) {
            self.hide();
            return div().p(px(16.)).child("The home changed. Close this tab and reopen the chat.").into_any_element();
        }
        if crate::wake::drawing(window) {
            self.show(cx);
        }
        let t = Theme::get(cx);
        if self.terminal.is_some() {
            self.live_question(window, cx);
        }
        let input = self.text_box(window, cx);
        let focused = input.focus_handle(cx).is_focused(window);
        self.foryou.update(cx, |f, cx| f.home = Some(input.focus_handle(cx)));
        self.finding.at.take();
        self.find_sync(cx);
        let bar = self.finds(cx);
        let top = self.find.as_ref().map_or(0., |f| f.2);
        if let Some(b) = &bar {
            let home = input.focus_handle(cx);
            b.update(cx, |b, _| b.home = Some(home));
        }
        // Header, indexed messages, then live questions and the outbox. Bottom alignment follows
        // new rows until the reader scrolls away. Keep the last row after every append.
        let count = self.page.row_count() + 2;
        let had = self.list.item_count();
        if std::mem::take(&mut self.to_end) || had < 2 || count < had {
            self.list.reset(count);
        } else if count > had {
            self.list.splice(had - 1..had - 1, count - had);
        }
        if !self.hidden && self.here(cx) && self.older_error.is_none() {
            let jump = self.foryou.read(cx).reminder_target(&self.chat(), &self.page, cx);
            match jump {
                Some(Ok(n)) => {
                    self.list.scroll_to(gpui::ListOffset { item_ix: n + 1, offset_in_item: px(0.) });
                }
                Some(Err(())) if !self.reading_older => self.read_older(cx),
                _ => {}
            }
        }
        if self.finding.bring
            && let Some((&part, _)) = self.finding.marks.iter().find(|(_, m)| m.iter().any(|m| m.2))
        {
            let ix = (part / PARTS) as usize + 1;
            self.finding.bring = false;
            self.list.scroll_to(gpui::ListOffset { item_ix: ix, offset_in_item: px(0.) });
            let me = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = me.update(cx, |p, cx| p.bring(ix, cx));
            });
        }
        let rest = self.rest.clone();
        // (no conversation to show: the last screen the tab had)
        let unread = self.unread();
        let screen = rest.as_ref().and_then(|r| r.screen.clone()).filter(|_| unread);
        let body = gpui::list(
            self.list.clone(),
            cx.processor(|this, ix: usize, _, cx| {
                if ix == 0
                    && let Some(before) = this.page.before()
                    && this.auto_before != Some(before)
                    && !this.reading_older
                {
                    this.auto_before = Some(before);
                    let me = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |p, cx| {
                            if !p.hidden && p.page.before() == Some(before) {
                                p.read_older(cx);
                            }
                        });
                    });
                }
                let t = Theme::get(cx);
                div().w_full().flex().justify_center().child(this.message_row(ix, &t, cx)).into_any_element()
            }),
        )
        .size_full();
        div()
            .id("chat-page")
            .role(gpui::Role::Group)
            .aria_label("Chat messages and reply")
            .key_context("ChatPage")
            .on_action(|_: &crate::view::FocusNext, window, cx| {
                if window.context_stack().iter().any(|c| c.contains("confirming")) {
                    cx.propagate();
                } else {
                    window.focus_next(cx);
                }
            })
            .on_action(|_: &crate::view::FocusPrev, window, cx| {
                if window.context_stack().iter().any(|c| c.contains("confirming")) {
                    cx.propagate();
                } else {
                    window.focus_prev(cx);
                }
            })
            .on_drop(cx.listener(|p, paths: &gpui::ExternalPaths, _, cx| {
                cx.stop_propagation();
                p.attach(paths.paths().to_vec(), cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            // (a sleeping chat's tab draws its own list and line)
            .when(rest.is_none(), |d| {
                let tight = window.viewport_size().width <= px(crate::foryou::TIGHT);
                d.child(self.head(&t, tight, cx))
                    .children(self.agent_panel.as_ref().map(|a| self.agent_view(&t, a, cx)))
                    .child(self.foryou_line.clone())
                    .children(self.changes.clone())
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .map(|d| match screen {
                        Some(s) => d.child(div().relative().size_full().child(s)),
                        None => d.child(
                            div()
                                .id("chat-body")
                                .flex_1()
                                .min_h_0()
                                .relative()
                                .overflow_hidden()
                                .when(bar.is_some(), |d| d.pt(px(UNDER_BAR)))
                                .child(body)
                                .child(ui::scrollbar(&self.list)),
                        ),
                    })
                    .children(rest.map(|r| r.over))
                    .children(bar.map(|b| div().absolute().top(px(top + 8.)).right(px(14.)).child(b))),
            )
            .child(self.composer(&t, &input, focused, cx))
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui::TestAppContext;

    pub(crate) type Reads = Box<dyn FnMut(Option<u64>) -> Result<talk::ApiTranscript, CoreError>>;
    thread_local! {
        /// Stands for the chat's file when a test types into its terminal.
        pub(crate) static READS: RefCell<Option<Reads>> = const { RefCell::new(None) };
    }

    #[gpui::test]
    fn a_call_that_never_answers_is_given_up(cx: &mut TestAppContext) {
        let ask = |cx: &mut TestAppContext| {
            cx.spawn(|cx| async move { ChatPage::within(TYPED_FOR, std::future::pending::<()>(), &cx).await })
        };
        let hung = ask(cx);
        cx.executor().advance_clock(TYPED_FOR - Duration::from_secs(1));
        cx.run_until_parked();
        assert!(!hung.is_ready());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(hung.is_ready());
        let quick = cx.spawn(|cx| async move { ChatPage::within(TYPED_FOR, async { 7 }, &cx).await });
        cx.run_until_parked();
        assert!(quick.is_ready());
    }

    #[gpui::test]
    fn a_request_without_an_answer_says_so_once_and_goes_on(cx: &mut TestAppContext) {
        let (answer, call) = smol::channel::bounded::<u8>(1);
        let told = std::rc::Rc::new(std::cell::Cell::new(0));
        let t = told.clone();
        let sent = cx.spawn(|cx| async move {
            ChatPage::said_late(QUIET_AFTER, async move { call.recv().await }, || t.set(t.get() + 1), &cx).await
        });
        cx.executor().advance_clock(QUIET_AFTER - Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(told.get(), 0);
        cx.executor().advance_clock(Duration::from_secs(40));
        cx.run_until_parked();
        assert!(told.get() == 1 && !sent.is_ready());
        answer.try_send(7).unwrap();
        cx.run_until_parked();
        assert!(told.get() == 1 && sent.is_ready());
    }

    #[test]
    fn menus_need_terminal_but_arguments_and_file_names_can_be_messages() {
        for text in [" /model ", "/permissions", "/login", "!command", "/resume"] {
            assert!(needs_terminal(text));
        }
        for text in ["/model default", "Read @notes.txt", "Use /login later", "/review"] {
            assert!(!needs_terminal(text));
        }
    }

    #[test]
    fn interrupt_uses_the_advertised_control_then_the_old_terminal_rule() {
        assert!(interrupt_in_terminal(Agent::Claude, Some(false)));
        assert!(interrupt_in_terminal(Agent::Codex, None));
        for agent in [Agent::Claude, Agent::Antigravity, Agent::OpenCode, Agent::Copilot] {
            assert!(!interrupt_in_terminal(agent, None));
        }
    }

    #[test]
    fn copy_code_preserves_text_and_skips_incomplete_fences() {
        let reply = "Intro\n````rust\n  café\r\n```\n````\n~~~\nsecond\n~~~\n```\npartial";
        assert_eq!(fenced_blocks(reply), ["  café\r\n```\n", "second\n"]);
        assert!(fenced_blocks("inline ```x```\n    ~~~\nbody\n~~~").is_empty());
    }

    /// The page of a chat on Studio, over a board that says this of the computer and the chat. No server answers.
    fn page(online: bool, status: &str, cx: &mut TestAppContext) -> Entity<ChatPage> {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": online,
                "sessions": [{"sid": "a", "title": "One", "agent": "antigravity", "account": "antigravity",
                              "kind": "background", "status": status, "active": 1791782300}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        cx.new(|cx| ChatPage::new(app, "studio".into(), "a".into(), cx))
    }

    #[gpui::test]
    fn expanded_output_follows_an_unnamed_tool_when_older_rows_arrive(cx: &mut TestAppContext) {
        page(true, "idle", cx).update(cx, |p, _| {
            p.open.insert(tool_id(None, 2));
            p.open.insert(tool_id(Some("#2"), 4));
            p.prepend_rows(5);
            assert!(!p.open.contains(&tool_id(None, 2)));
            assert!(p.open.contains(&tool_id(None, 7)));
            assert!(p.open.contains(&tool_id(Some("#2"), 9)));
        });
    }

    #[gpui::test]
    fn an_open_subagent_panel_keeps_its_close_control_without_a_board_row(cx: &mut TestAppContext) {
        page(true, "idle", cx).update(cx, |p, cx| {
            p.app.update(cx, |a, _| a.snap.machines.clear());
            assert!(!p.show_agents_toggle(cx));
            p.agent_panel = Some(AgentPanel::Loading);
            assert!(p.show_agents_toggle(cx));
        });
    }

    #[gpui::test]
    fn retrying_earlier_messages_preserves_the_send_error(cx: &mut TestAppContext) {
        page(true, "idle", cx).update(cx, |p, cx| {
            p.take_transcript(
                None,
                serde_json::from_value(serde_json::json!({
                    "start":10, "end":40, "more":true, "items":[{"k":"text","text":"reply"}]
                }))
                .unwrap(),
            );
            p.error = Some("Send failed".into());
            p.older_error = Some("Offline".into());
            p.find_go(true, cx);
            assert!(p.older_error.is_none());
            p.older_error = Some("Offline".into());
            p.read_older(cx);
            assert!(p.reading_older && p.older_error.is_none());
            assert_eq!(p.error.as_deref(), Some("Send failed"));
        });
    }

    #[gpui::test]
    fn file_listing_shows_progress_until_the_request_finishes(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, cx| {
            p.list_names(cx);
            assert!(p.listing);
        });
        cx.run_until_parked();
        p.read_with(cx, |p, _| assert!(!p.listing));
    }

    #[gpui::test]
    fn restoring_during_a_read_requests_one_fresh_transcript(cx: &mut TestAppContext) {
        let chat = page(true, "idle", cx);
        chat.update(cx, |p, cx| {
            p.typed = "draft".into();
            p.read(cx);
            p.hide();
            p.show(cx);
            assert!(p.refresh_after_read && p._tick.is_some());
            assert_eq!(p.typed(), "draft");
        });
        cx.run_until_parked();
        chat.read_with(cx, |p, _| assert!(!p.refresh_after_read && !p.reading));
    }

    #[gpui::test]
    fn a_hidden_page_has_no_timer(cx: &mut TestAppContext) {
        page(true, "idle", cx).update(cx, |p, _| {
            assert!(p._tick.is_some());
            p.hide();
            assert!(p._tick.is_none());
        });
    }

    #[gpui::test]
    fn a_route_change_and_late_pairing_keep_the_open_chat(cx: &mut TestAppContext) {
        page(true, "idle", cx).update(cx, |p, cx| {
            let chat = p.chat();
            let lan = "http://192.0.2.10:8130".to_string();
            let tail = "http://100.64.0.10:8130".to_string();
            p.app.update(cx, |a, _| a.chat_routes(vec![lan.clone(), tail.clone()]));
            p.typed = "hello".into();
            p.send(cx);
            let id = p.page.out()[0].id.clone();
            p.was_sent(&id, Outcome::Unsure, cx);
            p.app.update(cx, |a, cx| {
                a.typed_put(&chat, "next", cx);
                let key = a.storage_key(&chat);
                a.chat_uploads.entry(key).or_default().pending = 1;
            });
            for route in [tail, lan] {
                p.app.update(cx, |a, _| {
                    a.chat_routes(vec![route.clone()]);
                    a.paired_home(Some("first"));
                    assert_eq!(a.typed(&chat), Some("next"));
                    assert_eq!(a.unsent(&chat)[0].id, id);
                    assert_eq!(a.chat_uploads[&a.storage_key(&chat)].pending, 1);
                });
                assert!(p.here(cx));
                assert_eq!(p.core.servers(), vec![route]);
            }
            p.send_again(cx);
            assert_eq!(p.page.out()[0].id, id);
            assert_eq!(p.page.out()[0].state, talk::SendState::Going);
        });
    }

    #[gpui::test]
    fn old_settings_and_drafts_are_adopted_once(cx: &mut TestAppContext) {
        let dir = crate::testdir::path("old-chat-settings");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("typed.json");
        let draft = serde_json::json!({"studio:a":{"text":"next","at":AppState::now(),"in_chat":true}});
        std::fs::write(&file, draft.to_string()).unwrap();
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            a.settings = serde_json::from_str(
                r#"{"servers":["http://192.0.2.10:8130"],
                "unsent":[{"chat":"studio:a","text":"hello","id":"old","at":1}]}"#,
            )
            .unwrap();
            a.typed_at(file);
            a.restore_messages();
            a.paired_home(Some("first"));
            a.restore_messages();
            assert!(a.in_chat("studio:a"));
            assert_eq!(a.unsent("studio:a").len(), 1);
        });
        let p = cx.new(|cx| ChatPage::new(app, "studio".into(), "a".into(), cx));
        p.update(cx, |p, cx| {
            assert_eq!(p.typed(), "next");
            assert_eq!(p.page.out()[0].id, "old");
            p.app.update(cx, |a, _| {
                a.paired_home(Some("second"));
                a.restore_messages();
                assert!(a.typed("studio:a").is_none());
                assert!(a.unsent("studio:a").is_empty());
            });
        });
    }

    #[gpui::test]
    fn the_same_chat_key_in_two_homes_is_separate(cx: &mut TestAppContext) {
        page(true, "idle", cx).update(cx, |p, cx| {
            let chat = p.chat();
            let original = p.app.read(cx).chat_home();
            let message = Page::default().send("waiting").unwrap();
            p.app.update(cx, |a, cx| {
                a.typed_put(&chat, "draft", cx);
                let _ = a.unsent_put(chat.clone(), &message);
                a.paired_home(Some("first"));
                let key = a.storage_key(&chat);
                a.chat_uploads.entry(key).or_default().pending = 1;
                a.paired_home(Some("second"));
                assert!(!a.chat_uploads.contains_key(&a.storage_key(&chat)));
                assert!(a.typed(&chat).is_none());
                assert!(a.unsent(&chat).is_empty());
            });
            assert!(!p.here(cx));
            assert!(!p.can_send(cx));
            assert!(p.core.servers().is_empty());
            p.app.update(cx, |a, _| {
                a.paired_home(Some("first"));
                assert_eq!(a.chat_home(), original);
                assert!(Arc::ptr_eq(&a.page_core, &p.core));
                assert_eq!(a.chat_uploads[&a.storage_key(&chat)].pending, 1);
                assert_eq!(a.typed(&chat), Some("draft"));
                assert_eq!(a.unsent(&chat)[0].id, message.id);
            });
        });
    }

    #[gpui::test]
    fn reset_at_the_same_offsets_invalidates_search_and_older_reads(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, _| {
            let part = |reset, text: &str| -> talk::ApiTranscript {
                serde_json::from_value(serde_json::json!({
                    "reset":reset, "start":10, "end":40, "more":true,
                    "items":[{"k":"text","text":text}]
                }))
                .unwrap()
            };
            p.take_transcript(None, part(false, "before"));
            let generation = p.transcript_generation;
            let span = p.page.span();
            p.finding.span = Some(span);
            p.open.insert(tool_id(Some("tool"), 0));
            p.reading_older = true;
            p.take_transcript(Some(40), part(true, "after"));
            assert_eq!(p.page.span(), span);
            assert_ne!(p.transcript_generation, generation);
            assert!(!p.reading_older);
            assert!(p.open.is_empty());
            assert!(p.finding.span.is_none());
        });
    }

    #[gpui::test]
    fn composer_tab_reads_both_file_actions_and_returns_to_the_draft(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        cx.update(crate::view::bind_keys);
        let shown = p.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        p.update_in(cx, |p, window, cx| p.focus(window, cx));
        cx.run_until_parked();
        cx.simulate_input("draft");
        for label in ["Attach files", "Paste a file or image"] {
            cx.simulate_keystrokes("shift-tab");
            assert_eq!(ui::probe_name(|| cx.simulate_keystrokes("f12")), label);
        }
        cx.simulate_keystrokes("tab tab");
        p.update_in(cx, |p, window, cx| {
            assert!(p.at_box(window, cx));
            assert_eq!(p.typed(), "draft");
        });
    }

    #[gpui::test]
    fn a_match_in_folded_output_opens_it_and_older_messages_are_loaded_for_one_in_them(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        cx.update(crate::view::bind_keys);
        let said = |start: u64, more: bool, items: serde_json::Value| {
            serde_json::from_value(serde_json::json!({"ok": true, "items": items, "start": start, "end": 900,
                "more": more, "reset": false}))
            .unwrap()
        };
        let bar = p.update(cx, |p, cx| {
            p.page.take(
                None,
                said(
                    500,
                    true,
                    serde_json::json!([
                        {"k": "user", "text": "Look for the Needle, please", "o": 500},
                        {"k": "tool", "id": "t1", "verb": "Ran", "arg": "ls", "cmd": "ls", "o": 600},
                        {"k": "result", "id": "t1", "out": "a\nneedle.txt", "add": 1, "o": 700},
                    ]),
                ),
            );
            let bar = cx.new(|cx| FindBar::new(p.app.clone(), cx));
            let (machine, sid) = (p.machine.clone(), p.sid.clone());
            p.find =
                Some((bar.clone(), Some(Source { machine, sid, agent: "Antigravity", page: None, whole: false }), 0.));
            cx.subscribe(&bar, |p, _, ev: &crate::find::FindEvent, cx| {
                if let crate::find::FindEvent::Go { asked } = ev {
                    p.find_go(*asked, cx);
                }
            })
            .detach();
            cx.observe(&bar, |_, _, cx| cx.notify()).detach();
            bar
        });
        let shown = p.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Shown(shown));
        bar.update_in(cx, |b, window, cx| b.show(window, cx));
        cx.run_until_parked();
        cx.simulate_input("needle");
        cx.run_until_parked();
        let count = |cx: &gpui::VisualTestContext| bar.read_with(cx, |b, _| sb_core::find::count(&b.found));
        assert_eq!(count(cx), "2 of 2");
        p.read_with(cx, |p, _| {
            assert!(p.open.contains(&tool_id(Some("t1"), 1)), "the output is open");
            assert_eq!(p.finding.marks[&(PARTS + OUT)], [(2, 7, true)]);
            assert_eq!(p.finding.marks[&TEXT], [(13, 18, false)]);
            assert_eq!(p.typed, "", "nothing went into the box");
        });
        p.update(cx, |p, cx| {
            p.finding.at.take();
            let _ = p.message_row(2, &Theme::get(cx), cx);
            assert_eq!(p.finding.at.take().map(|(_, at)| at), Some(2), "the diff marks the match");
        });
        // closed and opened again, the bar still knows which part of the chat is on the page
        bar.read_with(cx, |b, _| assert_eq!(b.found.shown_from, Some(500)));
        bar.update_in(cx, |b, window, cx| b.close(false, window, cx));
        cx.run_until_parked();
        bar.update_in(cx, |b, window, cx| b.show(window, cx));
        cx.simulate_input("needle");
        cx.run_until_parked();
        bar.read_with(cx, |b, _| assert_eq!(b.found.shown_from, Some(500)));
        assert_eq!(count(cx), "2 of 2");
        // older ones come in above: the current match is the same words
        p.update(cx, |p, cx| {
            p.page
                .take_older(500, said(0, false, serde_json::json!([{"k": "text", "text": "No needle here", "o": 10}])));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(count(cx), "3 of 3");
        p.read_with(cx, |p, _| assert_eq!(p.finding.marks[&(PARTS * 2 + OUT)], [(2, 7, true)]));
    }

    struct Shown(Entity<ChatPage>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    fn ask(choices: &[&str]) -> ApiRequest {
        serde_json::from_value(serde_json::json!({"id": "q", "title": "Run it?", "choices": choices,
            "detail": [{"name": "Command", "value": "ls"}]}))
        .unwrap()
    }

    #[gpui::test]
    fn waiting_requires_both_sides_and_the_agent(cx: &mut TestAppContext) {
        let p = page(false, "stopped", cx);
        p.update(cx, |p, cx| {
            p.typed = "Later".into();
            p.app.update(cx, |a, _| {
                a.live = true;
                a.snap.features.push("wait_awake".into());
                a.snap.machines[0].features.push("wait_awake".into());
            });
            assert!(!p.can_wait(cx));
            p.app.update(cx, |a, _| a.snap.machines[0].features.push("acp_wait_awake".into()));
            assert!(!p.can_wait(cx));
            p.app.update(cx, |a, _| a.snap.machines[0].features.push("answer".into()));
            assert!(p.can_wait(cx));
            p.app.update(cx, |a, _| a.snap.features.clear());
            assert!(!p.can_wait(cx));
        });
    }

    #[gpui::test]
    fn upload_send_tracks_only_the_selected_draft(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, cx| {
            let key = p.app.read(cx).storage_key(&p.chat());
            p.app.update(cx, |a, _| a.chat_uploads.entry(key.clone()).or_default().pending = 1);
            assert!(p.can_defer(cx), "picture without a caption");
            p.typed = "describe".into();
            p.send(cx);
            assert_eq!(p.deferred.as_deref(), Some("describe"));
            p.typed = "changed".into();
            p.app.update(cx, |a, _| {
                a.chat_uploads.remove(&key);
            });
            p.send_deferred(cx);
            assert!(p.deferred.is_none() && p.page.out().is_empty());
        });
    }

    #[gpui::test]
    fn sleeping_agent_takes_two_distinct_messages_without_a_wake_prompt(cx: &mut TestAppContext) {
        let p = page(true, "stopped", cx);
        p.update(cx, |p, cx| {
            p.typed = "first".into();
            p.send(cx);
            p.send(cx);
            p.typed = "second".into();
            p.send(cx);
            assert_eq!(p.page.out().len(), 2);
            assert_ne!(p.page.out()[0].id, p.page.out()[1].id);
        });
    }

    #[gpui::test]
    fn a_second_window_cannot_send_while_the_first_waits(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, cx| {
            let pending = Page::default().send("first").unwrap();
            let chat = p.chat();
            let _ = p.app.update(cx, |a, _| a.unsent_put(chat, &pending));
            p.typed = "second".into();
            p.send_now(cx);
            assert_eq!(p.typed, "second");
            assert!(p.page.out().is_empty());
            p.app.update(cx, |a, cx| a.unsent_drop(&[pending.id], cx));
            assert!(p.can_send(cx));
        });
    }

    #[gpui::test]
    fn a_turn_finished_between_ticks_does_not_wait_for_the_quiet_poll(cx: &mut TestAppContext) {
        let chat = page(true, "idle", cx);
        cx.run_until_parked();
        chat.update(cx, |p, cx| {
            p.app.update(cx, |a, _| {
                let sessions = &mut a.snap.machines[0].sessions;
                let parent = sessions[0].clone();
                for n in 0..100 {
                    let mut child = parent.clone();
                    child.parent = Some(parent.key.clone());
                    child.sid = format!("child{n}");
                    child.key = format!("studio:child{n}");
                    child.active += 1.;
                    sessions.push(child);
                }
            });
            p.tick(cx);
            assert!(!p.reading, "a hundred other chats do not trigger a read");
            p.app.update(cx, |a, _| a.snap.machines[0].sessions[0].active += 1.);
            p.tick(cx);
            assert!(p.reading);
            assert_eq!(p.looks, 0);
        });
        cx.run_until_parked();
        chat.update(cx, |p, cx| {
            p.tick(cx);
            assert!(!p.reading, "one change should prompt just one read");
        });
    }

    #[gpui::test]
    fn a_quiet_uncertain_message_stays_visible_but_polls_slowly(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, cx| {
            p.page.hold("pending", "hello");
            p.hidden = false;
            p.reading = false;
            p.calm = CALM_LOOKS;
            p.looks = 0;
            p.tick(cx);
            assert_eq!(p.calm, CALM_LOOKS);
            assert!(!p.reading);
            assert!(!p.page.can_send());
        });
    }

    #[gpui::test]
    fn answered_card_needs_no_transcript_echo(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, cx| {
            p.typed = "Work".into();
            p.send(cx);
            let id = p.page.out()[0].id.clone();
            let job: sb_core::api::ApiJob = serde_json::from_str(r#"{"state":"done","answered":true}"#).unwrap();
            p.finish_message(&id, talk::job_outcome(&job).unwrap(), job.answered == Some(true), cx);
            assert!(p.page.out().is_empty());
            assert!(!p.mine.contains(&id));
        });
    }

    #[gpui::test]
    fn a_message_goes_out_once(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        p.update(cx, |p, cx| {
            p.typed = "hello".into();
            p.send(cx);
            p.send(cx); // (Enter twice)
            assert_eq!(p.page.out().len(), 1);
            let id = p.page.out()[0].id.clone();
            // no answer: it stays, and goes out again as the same message
            p.was_sent(&id, Outcome::Unsure, cx);
            assert_eq!(p.page.out()[0].state, talk::SendState::Unsure);
            p.send_again(cx);
            assert_eq!((p.page.out().len(), p.page.out()[0].id.as_str()), (1, id.as_str()));
            p.was_sent(&id, retry_outcome(true, Outcome::Refused("No.".into())), cx);
            assert_eq!(p.page.out()[0].state, SendState::Unsure);
            p.checked_receipts.insert(id.clone());
            p.back_to_box(cx);
            assert!(!p.checked_receipts.contains(&id));
            p.send(cx);
            let id = p.page.out()[0].id.clone();
            // A definite no on a fresh message restores it before later edits.
            p.typed = "more".into();
            p.was_sent(&id, Outcome::Refused("No.".into()), cx);
            assert!(!p.mine.contains(&id));
            assert!(p.page.out().is_empty());
            assert_eq!(
                (p.typed.as_str(), p.error.as_deref()),
                ("hello\n\nmore", Some("Your message wasn't sent. No. Check the message and try again."))
            );
        });
    }

    #[gpui::test]
    fn typed_answers_go_out_once_and_refusal_restores_the_draft(cx: &mut TestAppContext) {
        let p = page(true, "waiting", cx);
        p.update(cx, |p, cx| {
            p.asks = vec![ask(&["allow", "deny"])];
            p.typed = "Use another folder".into();
            assert_eq!(p.blocked(cx), None);
            p.send(cx);
            p.send(cx);
            assert_eq!(p.page.out().len(), 1);
            let id = p.page.out()[0].id.clone();
            assert!(!id.starts_with("wait-"));
            p.was_sent(&id, Outcome::Refused("Question changed".into()), cx);
            assert_eq!(p.typed, "Use another folder");
            assert!(p.error.as_deref().unwrap().contains("Question changed"));
        });
        let offline = page(false, "idle", cx);
        offline.update(cx, |p, cx| {
            p.typed = "hello".into();
            p.send(cx);
            assert_eq!(p.blocked(cx), Some(talk::computer_away("Studio")));
            assert!(p.page.out().is_empty());
            assert_eq!(p.typed, "hello");
            assert_eq!(p.deferred.as_deref(), Some("hello"));
            p.app.update(cx, |a, _| a.snap.machines[0].online = Some(true));
            p.send_deferred(cx);
            p.send_deferred(cx);
            assert_eq!(p.page.out().len(), 1);
        });
    }

    #[test]
    fn typed_terminal_answers_never_allow_commands() {
        let mut q = ask(&["allow", "deny"]);
        let r = ChatPage::typed_reply(&q, "yes").unwrap();
        assert_eq!(r.choice, Choice::Deny);
        assert_eq!(r.message.as_deref(), Some("yes"));
        q.choices = vec!["answer".into()];
        q.questions = vec![Default::default()];
        let r = ChatPage::typed_reply(&q, "blue").unwrap();
        assert_eq!(r.choice, Choice::Answer);
        assert_eq!(r.answers.unwrap()[0].text, "blue");
    }

    #[gpui::test]
    fn unchanged_polls_do_not_redraw_or_repeat_questions_for_each_page(cx: &mut TestAppContext) {
        let chat = page(true, "waiting", cx);
        chat.update(cx, |p, cx| {
            let part = |working| talk::ApiTranscript { end: 40, working: Some(working), ..Default::default() };
            assert!(p.take_transcript(None, part(true)));
            assert!(!p.take_transcript(Some(40), part(true)));
            assert!(p.take_transcript(Some(40), part(false)));
            let reply = || Ok(talk::ApiRequests { asks: vec![ask(&["deny"])], ..Default::default() });
            assert!(p.questions_read(reply(), vec![], cx));
            assert!(!p.questions_read(reply(), vec![], cx));
            assert!(p.questions_read(Err(CoreError::Timeout), vec![], cx));
            assert!(p.questions_read(reply(), vec![], cx));
            p.reading_asks = false;
            p.reading = false;
            p.read_transcript(cx);
            assert!(p.reading && !p.reading_asks);
        });
    }

    #[gpui::test]
    fn questions_refresh_while_the_transcript_is_busy(cx: &mut TestAppContext) {
        let p = page(true, "waiting", cx);
        p.update(cx, |p, cx| {
            p.reading_asks = false;
            p.asks = vec![ask(&["deny"])];
            p.answers.insert("q".into(), Answer::Unsure);
            assert!(p.reading);
            p.read(cx);
            assert!(p.reading_asks);
            p.questions_read(Err(CoreError::Timeout), vec![], cx);
            assert!(p.asks_unknown && p.asks.len() == 1 && p.asks_why.is_some());
            let sub = ApiRequest { by: Some("switchboard".into()), ..ask(&["deny"]) };
            let only_sub = talk::ApiRequests { asks: vec![sub], ..Default::default() };
            p.questions_read(Ok(only_sub), vec![], cx);
            assert_eq!(p.asks.len(), 1);
            p.questions_read(Ok(Default::default()), vec!["old".into()], cx);
            assert_eq!(p.asks[0].id, "q");
            assert!(matches!(p.answers.get("q"), Some(Answer::Unsure)));
            let reply = talk::ApiRequests { asks: vec![ask(&["deny"])], ..Default::default() };
            p.questions_read(Ok(reply), vec![], cx);
            assert!(!p.asks_unknown && p.asks_why.is_none() && p.asks.len() == 1);
            assert!(matches!(p.answers.get("q"), Some(Answer::Unsure)));
        });
    }

    #[gpui::test]
    fn a_partial_read_keeps_the_question_still_on_the_board(cx: &mut TestAppContext) {
        let p = page(true, "waiting", cx);
        p.update(cx, |p, cx| {
            p.asks = vec![ask(&["deny"])];
            p.app.update(cx, |s, _| s.snap.machines[0].sessions[0].requests = vec![ask(&["deny"])]);
            let other = ApiRequest { id: "other".into(), ..ask(&["deny"]) };
            let reply = talk::ApiRequests { asks: vec![other], ..Default::default() };
            p.questions_read(Ok(reply), vec!["q".into()], cx);
            assert_eq!(p.asks.len(), 2);
            assert!(p.asks.iter().any(|a| a.id == "q"));
        });
    }

    #[gpui::test]
    fn a_timeout_leaves_the_last_question_answerable(cx: &mut TestAppContext) {
        let p = page(true, "waiting", cx);
        p.update(cx, |p, cx| {
            p.asks = vec![ask(&["deny"])];
            p.questions_read(Err(CoreError::Timeout), vec![], cx);
            p.answer("q".into(), Choice::Deny, cx);
            assert!(matches!(p.answers.get("q"), Some(Answer::Going)));
            p.questions_read(Ok(Default::default()), vec![], cx);
            assert!(p.asks.is_empty());
        });
    }

    #[gpui::test]
    fn only_an_answer_the_agent_offers_goes_out_and_once(cx: &mut TestAppContext) {
        let p = page(true, "waiting", cx);
        p.update(cx, |p, cx| {
            p.asks = vec![ask(&["deny"])];
            p.answer("q".into(), Choice::Allow, cx);
            assert!(p.answers.is_empty(), "it didn't offer that");
            p.answer("q".into(), Choice::Deny, cx);
            assert!(matches!(p.answers.get("q"), Some(Answer::Going)));
            p.answers.insert("q".into(), Answer::Gone(Choice::Deny));
            p.answer("q".into(), Choice::Deny, cx);
            assert!(matches!(p.answers.get("q"), Some(Answer::Gone(Choice::Deny))), "answered already");
        });
    }

    #[gpui::test]
    fn a_double_click_or_fresh_swap_answers_at_most_one_question_on_the_allow_card(cx: &mut TestAppContext) {
        let p = page(true, "waiting", cx);
        p.update(cx, |p, cx| {
            let mut q1 = ask(&["allow", "deny"]);
            q1.id = "q1".into();
            let mut q2 = ask(&["allow", "deny"]);
            q2.id = "q2".into();
            // Card just swapped in: click_answer is blocked until the quiet window passes.
            p.quiet.see(vec!["q1".into()]);
            p.asks = vec![q1];
            p.click_answer("q1".into(), Choice::Allow, None, cx);
            assert!(p.answers.is_empty(), "a fresh card ignores an immediate click");
            // Once settled, a single click answers q1.
            p.quiet.wake();
            p.click_answer("q1".into(), Choice::Allow, None, cx);
            assert!(matches!(p.answers.get("q1"), Some(Answer::Going)));
            // q2 swaps into its place: a quick second click must not answer q2.
            p.quiet.see(vec!["q2".into()]);
            p.asks = vec![q2];
            p.click_answer("q2".into(), Choice::Allow, None, cx);
            assert!(!p.answers.contains_key("q2"), "second click after swap must not answer q2");
            // Even after settling, a double-click event (click_count == 2) is rejected.
            p.quiet.wake();
            let dbl = ClickEvent::Mouse(gpui::MouseClickEvent {
                down: gpui::MouseDownEvent { click_count: 2, ..Default::default() },
                up: gpui::MouseUpEvent { click_count: 2, ..Default::default() },
            });
            p.click_answer("q2".into(), Choice::Allow, Some(&dbl), cx);
            assert!(!p.answers.contains_key("q2"), "double click must not answer");
        });
    }

    #[gpui::test]
    fn a_refused_message_is_on_disk_at_once(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        let file = crate::testdir::path("sb-refused").join("typed.json");
        p.update(cx, |p, cx| {
            p.app.update(cx, |a, _| a.typed_at(file.clone()));
            p.typed = "hello".into();
            p.send(cx);
            let id = p.page.out()[0].id.clone();
            p.was_sent(&id, Outcome::Refused("No.".into()), cx);
        });
        // (the test's clock stands still, so no pause has passed)
        crate::save::wait(std::time::Duration::from_secs(20));
        let kept = crate::typed::Typed::load(Some(file), AppState::now());
        let key = p.update(cx, |p, cx| p.app.read(cx).storage_key("studio:a"));
        assert_eq!(kept.get(&key), Some("hello"));
    }

    #[gpui::test]
    fn a_message_in_doubt_outlives_its_page(cx: &mut TestAppContext) {
        let p = page(true, "idle", cx);
        let app = p.update(cx, |p, _| p.app.clone());
        let id = p.update(cx, |p, cx| {
            p.typed = "hello".into();
            p.send(cx);
            p.page.out()[0].id.clone()
        });
        drop(p);
        cx.update(|_| {});
        let open = |cx: &mut TestAppContext| {
            let app = app.clone();
            cx.new(|cx| ChatPage::new(app, "studio".into(), "a".into(), cx))
        };
        // the tab again: the same message, the same id, and typing it anew sends nothing
        let p = open(cx);
        p.update(cx, |p, cx| {
            assert_eq!((p.page.out()[0].id.as_str(), p.page.out()[0].state), (id.as_str(), SendState::Unsure));
            p.typed = "hello".into();
            p.send(cx);
            assert_eq!(p.page.out().len(), 1);
            p.typed.clear();
        });
        // the no comes for the page that is gone: this one gives the text back and says why, once
        app.update(cx, |a, cx| a.unsent_is(&id, &Outcome::Refused("No.".into()), cx));
        cx.run_until_parked();
        p.update(cx, |p, _| {
            assert!(p.page.out().is_empty());
            assert_eq!(
                (p.typed.as_str(), p.error.as_deref()),
                ("hello", Some("Your message wasn't sent. No. Check the message and try again."))
            );
        });
        assert!(app.update(cx, |a, _| a.settings.unsent.is_empty()));
        // so long ago that the computer may take the id again: it goes back to the box
        app.update(cx, |a, cx| {
            a.typed_put("studio:a", "", cx);
            let (chat, id, text) = (a.storage_key("studio:a"), "b".into(), "hello".into());
            a.settings.unsent.push(talk::Unsent { chat, id, text, at: 1000., from: None, why: None });
        });
        open(cx).update(cx, |p, cx| {
            p.send_again(cx);
            assert!(p.page.out().is_empty());
            assert_eq!((p.typed.as_str(), p.error.as_deref()), ("hello", Some(talk::TOO_OLD)));
        });
    }

    #[gpui::test]
    fn reopening_during_delivery_cannot_retry_or_restore(cx: &mut TestAppContext) {
        let first = page(true, "idle", cx);
        let (app, id) = first.update(cx, |p, cx| {
            p.typed = "hello".into();
            p.send(cx);
            (p.app.clone(), p.page.out()[0].id.clone())
        });
        let other = cx.new(|cx| ChatPage::new(app, "studio".into(), "a".into(), cx));
        other.update(cx, |p, cx| {
            p.send_again(cx);
            assert_eq!(p.page.out()[0].state, SendState::Unsure);
            p.back_to_box(cx);
            assert!(p.typed.is_empty());
            assert_eq!(p.page.out().len(), 1);
        });
        first.update(cx, |p, cx| p.was_sent(&id, Outcome::Unsure, cx));
        other.update(cx, |p, cx| {
            p.back_to_box(cx);
            assert_eq!(p.typed, "hello");
        });
    }

    #[gpui::test]
    fn a_second_window_leaves_the_first_ones_message_alone(cx: &mut TestAppContext) {
        let a = page(true, "idle", cx);
        let app = a.update(cx, |p, _| p.app.clone());
        let open = |cx: &mut TestAppContext| {
            let app = app.clone();
            cx.new(|cx| ChatPage::new(app, "studio".into(), "a".into(), cx))
        };
        let kept = |cx: &mut TestAppContext| app.update(cx, |a, _| a.settings.unsent.len());
        let state =
            |p: &Entity<ChatPage>, cx: &mut TestAppContext| p.update(cx, |p, _| p.page.out().first().map(|s| s.state));
        let b = open(cx);
        let id = a.update(cx, |p, cx| {
            p.typed = "hello".into();
            p.send(cx);
            p.page.out()[0].id.clone()
        });
        // the other window reads the chat while it's on its way, and while it's in doubt
        b.update(cx, |p, cx| p.drop_settled(cx));
        assert_eq!((kept(cx), state(&a, cx)), (1, Some(SendState::Going)));
        a.update(cx, |p, cx| p.was_sent(&id, Outcome::Unsure, cx));
        b.update(cx, |p, cx| p.drop_settled(cx));
        cx.run_until_parked();
        assert_eq!((kept(cx), state(&a, cx)), (1, Some(SendState::Unsure)));
        // a third one takes it over and puts the text in its box: the first shows it no longer, and never as sent
        let c = open(cx);
        c.update(cx, |p, cx| p.back_to_box(cx));
        // Even a click before the observer runs must not resurrect the removed request.
        a.update(cx, |p, cx| p.send_again(cx));
        assert_eq!(kept(cx), 0);
        cx.run_until_parked();
        assert_eq!((kept(cx), state(&a, cx)), (0, None));
        // (the chat has one text that isn't sent, and every window shows it)
        for p in [&a, &b, &c] {
            p.update(cx, |p, _| assert_eq!(p.typed, "hello"));
        }
        a.update(cx, |p, _| assert_eq!(p.error, None));
    }
}
