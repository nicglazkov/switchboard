//! The page of a chat that has no terminal (Antigravity, #95): its messages and tools, the questions it asks with
//! exactly the answers it offers, a box to write in, and Stop. It sits in a tab as a terminal does (term/mod.rs
//! `page`), so tabs, windows and the floating sheet work the same. What it may say and do is sb_core::talk.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, WindowId, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, TextareaState};
use sb_core::CoreError;
use sb_core::model::Lamp;
use sb_core::talk::{self, ApiRequest, Choice, Outcome, Page, Row, SendState, ToolState};

use crate::state::{AppEvent, AppState};
use crate::theme::{NUM, Theme};
use crate::ui;

/// Between looks while something moves; a quiet chat is read on every fifth.
const FAST: Duration = Duration::from_millis(1000);
const SLOW_LOOKS: u32 = 5;
/// Looks at a quiet chat after which a message its computer took no longer shows as on its way.
const CALM_LOOKS: u32 = 8;
/// How many times a message's job is asked about before nobody can say what became of it.
const JOB_LOOKS: u32 = 150;
const COLUMN: f32 = 760.;
/// Said over a box with more than is written down (typed.rs), as soon as it has.
const TOO_LONG: &str = "This text is too long to be kept. It's lost if you quit Switchboard before you send it.";
/// While a sleeping chat starts.
const STARTING: &str = "It's starting. What you type goes into its box when it's awake.";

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

pub struct ChatPage {
    /// It shows a sleeping chat.
    pub rest: Option<Rest>,
    /// What the empty box says.
    hint: Option<&'static str>,
    app: Entity<AppState>,
    pub machine: String,
    pub sid: String,
    page: Page,
    asks: Vec<ApiRequest>,
    /// Why its question can't be answered from here.
    asks_why: Option<String>,
    answers: HashMap<String, Answer>,
    /// The text box belongs to a window; what is typed moves along (`typed`).
    input: Option<(WindowId, Entity<TextareaState>, Subscription)>,
    typed: String,
    /// Something was written here since the page opened (not only kept from before).
    wrote: bool,
    /// Text for the box, put there on the next frame.
    put: Option<String>,
    /// Why the last message, or Stop, didn't go.
    error: Option<String>,
    read_error: Option<String>,
    reading: bool,
    reading_older: bool,
    stopping: bool,
    /// Tools whose output is open.
    open: HashSet<String>,
    scroll: ScrollHandle,
    /// Go to the end on the next frame, wherever the person was.
    to_end: bool,
    hidden: bool,
    /// Ids this page sent or took over. Another window may have the same chat open and wait for others.
    mine: HashSet<String>,
    looks: u32,
    calm: u32,
    pub switch: Entity<crate::modelswitch::ModelSwitch>,
    /// What its agent needs from the person (#652), and the line for it under the bar.
    pub foryou: Entity<crate::foryou::ForYou>,
    foryou_line: Entity<crate::foryou::Line>,
    _tick: gpui::Task<()>,
    _sub: Subscription,
    _same: Subscription,
}

impl ChatPage {
    pub fn new(app: Entity<AppState>, machine: String, sid: String, cx: &mut Context<Self>) -> ChatPage {
        let sub = cx.observe(&app, |p, _, cx| {
            p.settle(cx);
            cx.notify();
        });
        let same = cx.subscribe(&app, |p, _, ev: &AppEvent, cx| {
            if matches!(ev, AppEvent::Typed(chat) if *chat == p.chat()) {
                p.same(cx);
            }
        });
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FAST).await;
                if this.update(cx, |p, cx| p.tick(cx)).is_err() {
                    break;
                }
            }
        });
        let switch = cx.new(|cx| crate::modelswitch::ModelSwitch::new(app.clone(), cx));
        switch.update(cx, |s, cx| s.set(Some(&format!("{machine}:{sid}")), None, false, cx));
        let foryou = cx.new(|cx| crate::foryou::ForYou::new(app.clone(), cx));
        let list = crate::foryou::Scope::Chat(format!("{machine}:{sid}"));
        foryou.update(cx, |f, _| f.set(Some(list), None));
        let foryou_line = cx.new(|cx| crate::foryou::Line::new(&foryou, cx));
        let mut p = ChatPage {
            rest: None,
            hint: None,
            app,
            machine,
            sid,
            page: Page::default(),
            asks: Vec::new(),
            asks_why: None,
            answers: HashMap::new(),
            input: None,
            typed: String::new(),
            wrote: false,
            put: None,
            error: None,
            read_error: None,
            reading: false,
            reading_older: false,
            stopping: false,
            open: HashSet::new(),
            scroll: ScrollHandle::new(),
            to_end: true,
            hidden: false,
            mine: HashSet::new(),
            looks: 0,
            calm: 0,
            switch,
            foryou,
            foryou_line,
            _tick: tick,
            _sub: sub,
            _same: same,
        };
        if let Some(text) = p.app.read(cx).typed(&p.chat()).map(str::to_string) {
            (p.typed, p.put) = (text.clone(), Some(text));
        }
        for u in p.app.read(cx).unsent(&p.chat()) {
            p.page.hold(&u.id, &u.text);
            p.mine.insert(u.id);
        }
        p.settle(cx);
        p.read(cx);
        p
    }

    pub fn chat(&self) -> String {
        format!("{}:{}", self.machine, self.sid)
    }

    /// What is in the box stays the chat's, whatever becomes of this page (typed.rs).
    fn keep(&self, cx: &mut Context<Self>) {
        self.app.update(cx, |a, cx| a.typed_put(&self.chat(), &self.typed, cx));
    }

    /// The chat has one text, in whichever tab it's written.
    fn same(&mut self, cx: &mut Context<Self>) {
        let now = self.app.read(cx).typed(&self.chat()).unwrap_or_default();
        if self.typed != now && !(now.is_empty() && self.typed.trim().is_empty()) {
            self.typed = now.to_string();
            self.put = Some(self.typed.clone());
            cx.notify();
        }
    }

    /// Messages whose end became known without this page: it was closed and opened again while they were on their way,
    /// or another window has the chat too. One that isn't kept any more may have arrived or be in the other's box.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let kept = self.app.read(cx).unsent(&self.chat());
        let open: Vec<String> =
            self.page.out().iter().filter(|s| s.state != SendState::Taken).map(|s| s.id.clone()).collect();
        for id in open {
            match kept.iter().find(|u| u.id == id) {
                None => {
                    self.page.settled_elsewhere(&id);
                    self.read(cx);
                }
                Some(talk::Unsent { why: Some(why), .. }) => self.was_sent(&id, Outcome::Refused(why.clone()), cx),
                Some(_) => {}
            }
        }
    }

    /// What this page waited for and no longer does is not kept either.
    fn drop_settled(&mut self, cx: &mut Context<Self>) {
        let out = self.page.out();
        let gone = |u: &talk::Unsent| {
            self.mine.contains(&u.id) && !out.iter().any(|s| s.id == u.id && s.state != SendState::Taken)
        };
        let ids: Vec<String> = self.app.read(cx).unsent(&self.chat()).into_iter().filter(gone).map(|u| u.id).collect();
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

    /// It asks something that has to be answered here first. (What's on its list doesn't stop a message.)
    fn asking(&self, cx: &App) -> bool {
        let listed = |s: &sb_core::Session| s.ask.as_ref().is_some_and(|a| a.todo.is_some());
        // (the server's question about a sub-chat is no question of its own: it has its own card above the page)
        self.lamp(cx) == Some(Lamp::Wait) && !self.session(cx).is_some_and(|s| s.starts_only || listed(s))
    }

    /// Why nothing can be written now, when nothing can.
    fn blocked(&self, cx: &App) -> Option<String> {
        let app = self.app.read(cx);
        if app.away().is_some() {
            return Some(talk::AWAY.into());
        }
        if app.snap.machine(&self.machine).is_some_and(|m| m.is_offline()) {
            return Some(talk::computer_away(&self.label(cx)));
        }
        if let Some(r) = &self.rest {
            return if r.going { Some(STARTING.into()) } else { r.no_message.map(str::to_string) };
        }
        if !self.asks.is_empty() || self.asking(cx) {
            return Some("Answer its question first.".into());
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
    }

    /// What is in the box.
    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// It holds something the person wrote on this page.
    pub fn writing(&self) -> bool {
        self.wrote && !self.typed.trim().is_empty()
    }

    /// No message is on its way or in doubt, so another can go.
    pub fn can_send(&self) -> bool {
        self.page.can_send()
    }

    /// A message is on its way (`only`: its computer hasn't taken it yet).
    pub fn sending(&self, only: bool) -> bool {
        self.page.out().iter().any(|s| s.state == SendState::Going || (!only && s.state == SendState::Taken))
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

    fn tick(&mut self, cx: &mut Context<Self>) {
        // (a message on its way is followed even off screen, by its own job)
        if self.hidden {
            return;
        }
        let queued = self.session(cx).map_or(0, |s| s.queued);
        let working = self.working(cx);
        if working || queued > 0 {
            self.calm = 0;
        } else if !self.page.out().is_empty() {
            self.calm += 1;
            if self.calm >= CALM_LOOKS {
                self.page.quiet();
                cx.notify();
            }
        }
        self.looks += 1;
        let moving = working || self.asking(cx) || !self.page.out().is_empty() || !self.asks.is_empty();
        if moving || self.looks >= SLOW_LOOKS {
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        self.reading = true;
        self.looks = 0;
        let core = self.app.read(cx).core.clone();
        let after = self.page.after();
        let ask = self.asking(cx) || !self.asks.is_empty();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let (res, asks) = cx
                .background_executor()
                .spawn(async move { (core.transcript(&m, &sid, after, None), ask.then(|| core.requests(&m, &sid))) })
                .await;
            let _ = this.update(cx, |p, cx| {
                p.reading = false;
                let mut again = false;
                match res {
                    Ok(t) => {
                        again = t.newer == Some(true) && after != Some(t.end);
                        p.read_error = None;
                        p.page.take(after, t);
                        p.drop_settled(cx);
                    }
                    Err(e) => p.read_error = Some(e.to_string()),
                }
                if let Some(Ok(r)) = asks {
                    p.asked(r);
                }
                if again {
                    p.read(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn asked(&mut self, mut r: talk::ApiRequests) {
        r.asks.retain(|a| a.by.as_deref() != Some("switchboard"));
        self.answers.retain(|id, _| r.asks.iter().any(|a| a.id == *id));
        self.asks_why = r.says.or(r.why).filter(|_| r.asks.is_empty());
        self.asks = r.asks;
    }

    fn read_older(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.page.before().filter(|_| !self.reading_older) else { return };
        self.reading_older = true;
        let core = self.app.read(cx).core.clone();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.transcript(&m, &sid, None, Some(at)) }).await;
            let _ = this.update(cx, |p, cx| {
                p.reading_older = false;
                match res {
                    Ok(t) => p.page.take_older(at, t),
                    Err(e) => p.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---------- writing ----------

    pub(crate) fn send(&mut self, cx: &mut Context<Self>) {
        // (`blocked` is on screen already)
        if self.blocked(cx).is_some() {
            return;
        }
        if self.typed.trim().chars().count() > talk::SAY_MAX {
            self.error = Some(format!("This message is too long. {} characters is the most.", talk::SAY_MAX));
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

    /// Sends what is in the box; a sleeping chat wakes up with it.
    pub fn send_now(&mut self, cx: &mut Context<Self>) {
        let text = self.typed.clone();
        let Some(s) = self.page.send(&text) else { return };
        self.typed.clear();
        self.put = Some(String::new());
        self.to_end = true;
        self.post(s, cx);
        // (kept as a message on its way from here on)
        self.keep(cx);
    }

    /// Wakes the chat so that it hears what was ticked and answered: the server puts that with any message (todo.py,
    /// `attach`). What is in the box stays there.
    pub fn send_answers(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.page.send("I went through your checklist.") else { return };
        self.to_end = true;
        self.post(s, cx);
        self.keep(cx);
    }

    /// The one that may not have arrived, again: the same message with the same id.
    fn send_again(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.page.send_again() else { return };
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
        app.update(cx, |a, _| a.unsent_put(chat, &s));
        self.mine.insert(s.id.clone());
        let core = app.read(cx).core.clone();
        let (m, sid, id) = (self.machine.clone(), self.sid.clone(), s.id.clone());
        cx.spawn(async move |this, cx| {
            let c = core.clone();
            let res = cx.background_executor().spawn(async move { c.message(&m, &sid, &s.text, &s.id) }).await;
            let how = match res {
                Ok(Some(job)) => Self::follow(core, job, cx).await,
                other => talk::outcome(&other),
            };
            // (the page may be closed by now: what became of it is kept for the next one)
            if this.update(cx, |p, cx| p.was_sent(&id, how.clone(), cx)).is_err() {
                app.update(cx, |a, cx| a.unsent_is(&id, &how, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// What became of a message's job. A look that fails says nothing about the message.
    async fn follow(core: std::sync::Arc<sb_core::Core>, job: String, cx: &mut gpui::AsyncApp) -> Outcome {
        for _ in 0..JOB_LOOKS {
            let (c, id) = (core.clone(), job.clone());
            match cx.background_executor().spawn(async move { c.poll_job(&id) }).await {
                Ok(j) => {
                    if let Some(how) = talk::job_outcome(&j) {
                        return how;
                    }
                }
                // the server started again and knows no such job
                Err(CoreError::Server { status: 404, .. }) => return Outcome::Unsure,
                Err(_) => {}
            }
            cx.background_executor().timer(Duration::from_millis(800)).await;
        }
        Outcome::Unsure
    }

    fn was_sent(&mut self, id: &str, how: Outcome, cx: &mut Context<Self>) {
        if let Some((text, why)) = self.page.sent(id, how) {
            self.give_back(&text, cx);
            self.error = Some(format!("Not sent. {why}"));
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
        if self.stopping {
            return;
        }
        self.stopping = true;
        self.error = None;
        let core = self.app.read(cx).core.clone();
        let (m, sid) = (self.machine.clone(), self.sid.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.interrupt(&m, &sid) }).await;
            let _ = this.update(cx, |p, cx| {
                p.stopping = false;
                match talk::outcome(&res) {
                    Outcome::Done => {}
                    Outcome::Refused(why) => p.error = Some(why),
                    Outcome::Unsure => p.error = Some("Switchboard can't tell if it stopped.".into()),
                }
                p.read(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn answer(&mut self, id: String, choice: Choice, cx: &mut Context<Self>) {
        if matches!(self.answers.get(&id), Some(Answer::Going | Answer::Gone(_))) {
            return;
        }
        // (the card may have changed under the click)
        if !self.asks.iter().any(|a| a.id == id && a.buttons().contains(&choice)) {
            return;
        }
        self.answers.insert(id.clone(), Answer::Going);
        let core = self.app.read(cx).core.clone();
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
            let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8).submit_on_enter(true));
            self.hint = None;
            let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Change => {
                    let now = input.read(cx).value().to_string();
                    if this.typed != now && this.put.is_none() {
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
            None => "Write to Antigravity",
        };
        if self.hint.replace(hint) != Some(hint) {
            input.update(cx, |i, cx| i.set_placeholder(hint, window, cx));
        }
        input
    }

    /// The bar on top: what it is doing, and Stop while there is something to stop.
    fn head(&self, t: &Theme, tight: bool, cx: &Context<Self>) -> Div {
        let (work, ask) = (self.working(cx), self.asking(cx) || !self.asks.is_empty());
        let (word, ink) = if ask || self.lamp(cx) == Some(Lamp::Wait) {
            ("Needs you", t.need)
        } else if work {
            ("Working", t.run)
        } else {
            ("Ready", t.dim)
        };
        div()
            .flex_none()
            .h(px(44.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.line)
            .child(crate::acct_ui::outline_mark(t, sb_core::accounts::Agent::Antigravity, 18., t.dim))
            .child(ui::line(format!("Antigravity on {}", self.label(cx))).flex_1().text_size(px(13.)).text_color(t.dim))
            .when(!tight || ink == t.need, |d| {
                d.child(div().flex_none().text_size(px(12.5)).text_color(ink).child(word))
            })
            .when(work || ask, |d| {
                let word = if self.stopping { "Stopping" } else { "Stop" };
                let b = ui::line_btn(t, "chat-stop", 28.)
                    .role(gpui::Role::Button)
                    .aria_label(word)
                    .child(ui::icon("stop", 12., t.dim))
                    .when(!tight, |d| d.child(word));
                d.child(if self.stopping {
                    b.opacity(ui::OFF)
                } else {
                    b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx)))
                })
            })
            .child(self.foryou.clone())
            .child(self.switch.clone())
    }

    fn you(&self, t: &Theme, text: &str) -> Div {
        div().w_full().flex().justify_end().child(
            ui::wrap(text.to_string())
                .max_w(relative(0.82))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(ui::R_CARD))
                .bg(t.sel)
                .text_size(px(13.5))
                .line_height(relative(1.5))
                .text_color(t.ink),
        )
    }

    fn tool(&self, t: &Theme, n: usize, row: &Row, cx: &Context<Self>) -> Option<Div> {
        let Row::Tool { id, verb, what, cmd, out, state } = row else { return None };
        // (a tool with no id is known by its place)
        let id = id.map(str::to_string).unwrap_or_else(|| format!("#{n}"));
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
            .min_h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(ui::R_ITEM))
            .text_size(px(12.5))
            .text_color(t.dim)
            .child(
                div()
                    .flex_none()
                    .w(px(12.))
                    .when(more, |d| d.child(ui::icon(if open { "down" } else { "chev" }, 11., t.dim))),
            )
            .child(div().flex_none().text_color(t.ink2).child(verb.to_string()))
            .child(ui::line(what.lines().next().unwrap_or("").to_string()).flex_1())
            .when(!word.is_empty(), |d| d.child(div().flex_none().text_color(ink).child(word)))
            .when(more, |d| {
                d.cursor_pointer().hover(move |s| s.bg(hover)).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        if !this.open.remove(&id) {
                            this.open.insert(id.clone());
                        }
                        cx.notify();
                    },
                ))
            });
        Some(div().w_full().flex().flex_col().child(line).when(open, |d| {
            d.child(
                code(t)
                    .ml(px(28.))
                    .when_some(*cmd, |d, c| d.child(ui::wrap(c.to_string()).text_color(t.ink)))
                    .when_some(*out, |d, o| d.child(ui::wrap(o.to_string()))),
            )
        }))
    }

    fn note(&self, t: &Theme, text: &str, sign_in: bool, answers: bool, cx: &Context<Self>) -> Div {
        let on = self.app.read(cx).snap.machine(&self.machine);
        // (nothing is known of the sign-in there, so no button)
        let held = on.is_some_and(|m| talk::agy_held_back(m.os.as_deref()));
        let agy = on.and_then(|m| m.antigravity.clone());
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
            .child(ui::wrap(text.to_string()).w_full().text_size(px(13.)).line_height(relative(1.5)).text_color(t.ink2))
            .when(signed_out && held, |d| d.child(small(t, "Sign in to Antigravity on that computer.")))
            .when(signed_out && can && !held, |d| {
                let busy = self.app.read(cx).agy_signing(&self.machine);
                let b = ui::line_btn(t, "chat-sign-in", 30.).child(if busy { "Signing in" } else { "Sign in" });
                d.child(if busy {
                    b.opacity(ui::OFF)
                } else {
                    b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        let m = this.machine.clone();
                        this.app.update(cx, |s, cx| s.agy_open(m, talk::AgyRun::SignIn, cx));
                    }))
                })
            })
            .when(signed_out && !can && !held, |d| d.child(small(t, talk::NO_SIGN_IN)))
            // (it only leads there: turning it on is a click on the switch itself)
            .when(answers, |d| {
                d.child(ui::line_btn(t, "chat-answers", 30.).child("Open Settings").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| crate::settings::open_answers(this.machine.clone(), cx)),
                ))
            })
    }

    /// One question, its whole text, and exactly the answers it offers.
    fn card(&self, t: &Theme, r: &ApiRequest, cx: &Context<Self>) -> Div {
        let how = self.answers.get(&r.id);
        let title = r.title.clone().or_else(|| r.line.clone()).unwrap_or_else(|| "Antigravity asks".into());
        let buttons = r.buttons();
        let mut row = div().flex().flex_wrap().items_center().gap(px(8.));
        match how {
            Some(Answer::Going) => row = row.child(small(t, "Sending your answer")),
            Some(Answer::Gone(c)) => row = row.child(small(t, format!("Answered: {}", c.label()))),
            _ => {
                for c in &buttons {
                    let (id, c) = (r.id.clone(), *c);
                    let el = SharedString::from(format!("chat-{}-{}", c.key(), r.id));
                    let b = if c == Choice::Allow { ui::primary_btn(t, el, 32.) } else { ui::line_btn(t, el, 32.) };
                    row = row.child(
                        b.text_size(px(13.))
                            .child(c.label())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer(id.clone(), c, cx))),
                    );
                }
                if buttons.is_empty() {
                    row = row.child(small(t, "This version can't answer it. Update Switchboard here."));
                }
            }
        }
        let trouble = match how {
            Some(Answer::Unsure) => {
                Some("Switchboard can't tell if your answer arrived. The same answer again counts once.".to_string())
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
                    .text_size(px(13.5))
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
            .child(row)
            .children(trouble.map(|w| small(t, w).text_color(t.bad)))
    }

    /// What this window sent and the chat doesn't show yet.
    fn on_its_way(&self, t: &Theme, s: &talk::Sending, cx: &Context<Self>) -> Div {
        let word = match s.state {
            SendState::Going => "Sending",
            SendState::Taken if self.working(cx) => "Waits until this answer is done",
            SendState::Taken => "Sent",
            SendState::Unsure => "This message may not have arrived.",
        };
        let unsure = s.state == SendState::Unsure;
        div().w_full().flex().flex_col().gap(px(4.)).child(self.you(t, &s.text).opacity(0.7)).child(
            div()
                .flex()
                .justify_end()
                .items_center()
                .gap(px(6.))
                .child(small(t, word).when(unsure, |d| d.text_color(t.bad)))
                .when(unsure, |d| {
                    d.child(
                        ui::ghost(t, "chat-again", Some("Try again"), None)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send_again(cx))),
                    )
                    .child(
                        ui::ghost(t, "chat-back", Some("Put it back in the box"), None)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back_to_box(cx))),
                    )
                }),
        )
    }

    fn messages(&self, t: &Theme, cx: &Context<Self>) -> Div {
        let mut col = div().w_full().max_w(px(COLUMN)).px(px(20.)).py(px(18.)).flex().flex_col().gap(px(14.));
        if self.page.before().is_some() {
            let b = ui::ghost(t, "chat-older", Some(if self.reading_older { "Loading" } else { "Show earlier" }), None);
            col = col.child(
                div()
                    .flex()
                    .justify_center()
                    .child(b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.read_older(cx)))),
            );
        }
        let rows = self.page.rows();
        for (n, row) in rows.iter().enumerate() {
            col = match row {
                Row::You(text) => col.child(self.you(t, text)),
                Row::Said(text) => {
                    let copy = text.to_string();
                    col.child(
                        div()
                            .w_full()
                            .group("said")
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .child(
                                ui::wrap(text.to_string())
                                    .flex_1()
                                    .text_size(px(13.5))
                                    .line_height(relative(1.55))
                                    .text_color(t.ink),
                            )
                            .child(
                                ui::icon_btn(t, SharedString::from(format!("chat-copy-{n}")), "copy", 24.)
                                    .opacity(0.)
                                    .group_hover("said", |s| s.opacity(1.))
                                    .tooltip(ui::tip_text("Copy"))
                                    .on_click(move |_: &ClickEvent, _, cx| crate::state::copy_text(cx, copy.clone())),
                            ),
                    )
                }
                Row::Thought(text) => col.child(small(t, text.to_string()).italic()),
                // (only the last thing in the chat offers to sign in: an older one is past)
                Row::Note { text, sign_in, answers } => {
                    let last = !rows[n + 1..].iter().any(|r| matches!(r, Row::Note { answers: true, .. }));
                    col.child(self.note(t, text, *sign_in && n + 1 == rows.len(), *answers && last, cx))
                }
                Row::Tool { .. } => col.children(self.tool(t, n, row, cx)),
            };
        }
        for r in &self.asks {
            col = col.child(self.card(t, r, cx));
        }
        if self.asks.is_empty() && self.asking(cx) {
            col = col.child(small(t, self.asks_why.clone().unwrap_or_else(|| "It asks something. Loading it.".into())));
        }
        for s in self.page.out().iter().filter(|s| !s.seen) {
            col = col.child(self.on_its_way(t, s, cx));
        }
        if self.page.is_empty() {
            let word = match &self.read_error {
                _ if self.page.loaded => "Nothing here yet. Write to it below.".to_string(),
                Some(e) => e.clone(),
                None => "Loading the chat".to_string(),
            };
            col = col.child(small(t, word));
        }
        col
    }

    fn composer(&self, t: &Theme, input: &Entity<TextareaState>, focused: bool, cx: &Context<Self>) -> Div {
        let blocked = self.blocked(cx);
        let can = blocked.is_none() && self.page.can_send() && !self.typed.trim().is_empty();
        // What is wrong now comes before what went wrong; with neither, what a message would do.
        let line = match (&blocked, &self.error, &self.read_error) {
            (_, Some(e), _) => Some((e.clone(), t.bad)),
            (Some(b), _, _) => Some((b.clone(), t.dim)),
            (_, _, Some(e)) if self.page.loaded => Some((e.clone(), t.bad)),
            _ if self.working(cx) => {
                Some(("What you send waits until this answer is done. Stop ends it first.".to_string(), t.dim))
            }
            _ => None,
        };
        // A sleeping chat: what stands in a message's way is said once there is one, and with none the button starts it.
        let empty = self.typed.trim().is_empty();
        let line = line.filter(|_| self.rest.is_none() || !empty || self.error.is_some() || self.away(cx));
        let start = self.rest.as_ref().is_some_and(|r| r.start && (empty || r.no_message.is_some()));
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
                .gap(px(8.))
                .children((self.typed.len() > crate::typed::MAX).then(|| small(t, TOO_LONG).text_color(t.bad)))
                .children(line.map(|(l, c)| small(t, l).text_color(c)))
                .children(crate::foryou::along(&self.foryou, cx).map(|l| small(t, l)))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.))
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
                                .text_size(px(13.5))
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
    ui::wrap(text).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.dim)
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
        .text_size(px(12.))
        .line_height(relative(1.5))
        .text_color(t.ink2)
}

impl Render for ChatPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.hidden) {
            self.read(cx);
        }
        let t = Theme::get(cx);
        let input = self.text_box(window, cx);
        let focused = input.focus_handle(cx).is_focused(window);
        self.foryou.update(cx, |f, cx| f.home = Some(input.focus_handle(cx)));
        // New messages are followed only while the person is at the end (as the last frame had it).
        let left = f32::from(self.scroll.max_offset().y) + f32::from(self.scroll.offset().y);
        if std::mem::take(&mut self.to_end) || left <= 24. {
            self.scroll.scroll_to_bottom();
        }
        let rest = self.rest.clone();
        // (no conversation to show: the last screen the tab had)
        let unread = self.page.is_empty() && self.read_error.is_some();
        let screen = rest.as_ref().and_then(|r| r.screen.clone()).filter(|_| unread);
        let body: AnyElement = self.messages(&t, cx).into_any_element();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            // (a sleeping chat's tab draws its own list and line)
            .when(rest.is_none(), |d| {
                let tight = window.viewport_size().width <= px(crate::foryou::TIGHT);
                d.child(self.head(&t, tight, cx)).child(self.foryou_line.clone())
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
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(body),
                        ),
                    })
                    .children(rest.map(|r| r.over)),
            )
            .child(self.composer(&t, &input, focused, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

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

    fn ask(choices: &[&str]) -> ApiRequest {
        serde_json::from_value(serde_json::json!({"id": "q", "title": "Run it?", "choices": choices,
            "detail": [{"name": "Command", "value": "ls"}]}))
        .unwrap()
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
            // a no: the text is back in the box, before what was typed since
            p.typed = "more".into();
            p.was_sent(&id, Outcome::Refused("No.".into()), cx);
            assert!(p.page.out().is_empty());
            assert_eq!((p.typed.as_str(), p.error.as_deref()), ("hello\n\nmore", Some("Not sent. No.")));
        });
    }

    #[gpui::test]
    fn nothing_goes_to_a_computer_that_is_away_or_past_a_question(cx: &mut TestAppContext) {
        for (online, status, why) in
            [(false, "idle", talk::computer_away("Studio")), (true, "waiting", "Answer its question first.".into())]
        {
            let p = page(online, status, cx);
            p.update(cx, |p, cx| {
                assert_eq!(p.blocked(cx), Some(why));
                p.typed = "hello".into();
                p.send(cx);
                assert!(p.page.out().is_empty());
                assert_eq!(p.typed, "hello", "it stays in the box");
            });
        }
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
        assert!(kept.get("studio:a") == Some("hello"));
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
            assert_eq!((p.typed.as_str(), p.error.as_deref()), ("hello", Some("Not sent. No.")));
        });
        assert!(app.update(cx, |a, _| a.settings.unsent.is_empty()));
        // so long ago that the computer may take the id again: it goes back to the box
        app.update(cx, |a, cx| {
            a.typed_put("studio:a", "", cx);
            let (chat, id, text) = ("studio:a".into(), "b".into(), "hello".into());
            a.settings.unsent.push(talk::Unsent { chat, id, text, at: 1000., why: None });
        });
        open(cx).update(cx, |p, cx| {
            p.send_again(cx);
            assert!(p.page.out().is_empty());
            assert_eq!((p.typed.as_str(), p.error.as_deref()), ("hello", Some(talk::TOO_OLD)));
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
        cx.run_until_parked();
        assert_eq!((kept(cx), state(&a, cx)), (0, None));
        // (the chat has one text that isn't sent, and every window shows it)
        for p in [&a, &b, &c] {
            p.update(cx, |p, _| assert_eq!(p.typed, "hello"));
        }
        a.update(cx, |p, _| assert_eq!(p.error, None));
    }
}
