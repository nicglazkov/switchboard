//! The top right of a chat (#628): the model it runs on, and what can be done from there. Keep going, switch to
//! another model, or start a sub-chat (#627). A model of the same provider keeps the whole chat. Another
//! provider's gets it handed over, and the panel shows what goes along before anything happens. What it lists is
//! sb_core::handover.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use gpui::{
    Anchor, AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, TextareaState};
use sb_core::accounts::{Agent, Runs};
use sb_core::actions::ModelChoice;
use sb_core::api::{ApiChatRef, ApiModels};
use sb_core::board;
use sb_core::handover::{self, Fix, Group, HandoverRequest, Preview, provider};
use sb_core::net::{CodexOptions, NewRequest};
use sb_core::talk::{self, Outcome};
use sb_core::{CoreError, Session};

use crate::acct_ui as au;
use crate::modelcard::with_card_at;
use crate::state::{AppEvent, AppState};
use crate::theme::{NUM, Theme};
use crate::ui;

const W: f32 = 400.;
const MAX_H: f32 = 780.;

/// Another provider's model was picked: what goes over, and the person's own words.
struct Hand {
    agent: Agent,
    account: Option<String>,
    model: Option<String>,
    /// As picked ("" is Default). What goes out is `effort`.
    effort: String,
    name: String,
    /// None: it is still being read.
    view: Option<Result<Preview, String>>,
    note: Entity<TextareaState>,
    /// The note as the person left it the last time, for when the server's own comes.
    kept: Option<String>,
    /// "summary" or "whole". Filled from preview.default_mode() once preview arrives.
    mode: Option<String>,
    pick: ui::Drop,
}

/// A sub-chat, before it starts.
struct Sub {
    agent: Agent,
    model: Option<String>,
    effort: String,
    name: String,
    /// The accounts the person picked. Without one, the server takes this chat's, or the other provider's default.
    acct: HashMap<Agent, String>,
    pick: ui::Drop,
}

const HANDOVER_SAYS: &str = "This chat is asking something. Answer it first.";

/// One press of the button, and what came of it.
struct Press {
    /// The id it goes out under. The same one again gets the first answer, so it never makes two chats.
    once: String,
    submitted: Option<(serde_json::Value, std::time::Instant)>,
    /// Don't wait for the reply going on now.
    now: bool,
    next_only: bool,
    sending: bool,
    recovering: bool,
    error: Option<String>,
    /// The folder another agent was never let into, to ask about, and what its own settings have to do with it.
    trust: Option<(String, Option<String>)>,
    /// The chat that works in the folder now, which is what stopped the switch.
    other: Option<String>,
}

impl Press {
    fn new() -> Press {
        Press {
            once: talk::new_id(),
            submitted: None,
            now: false,
            next_only: false,
            sending: false,
            recovering: false,
            error: None,
            trust: None,
            other: None,
        }
    }

    // The server caches only by id. Never take an earlier choice's receipt
    // for a different selection, or silently retry outside its retention window.
    fn bind(&mut self, req: &impl serde::Serialize) -> bool {
        let Ok(body) = serde_json::to_value(req) else {
            self.error = Some("Could not prepare the request. Nothing sent.".into());
            return false;
        };
        if let Some((old, at)) = &self.submitted {
            if old != &body || at.elapsed().as_secs() >= 14 * 60 {
                self.error =
                    Some("The earlier request may have arrived. Check the chat before sending a new request.".into());
                self.once = talk::new_id();
                self.submitted = None;
                self.now = false;
                return false;
            }
        } else {
            self.submitted = Some((body, std::time::Instant::now()));
        }
        true
    }

    fn recovered(&mut self, id: &str, result: Result<(), CoreError>) {
        if self.recovering && self.once == id {
            self.recovering = false;
            self.sending = false;
            self.error = result.err().map(|e| e.to_string());
        }
    }

    fn timing(&self) -> &'static str {
        if self.next_only {
            "once"
        } else if self.now {
            "now"
        } else {
            "idle"
        }
    }

    /// It didn't go. A new id only when it's sure that nothing was made.
    fn failed(&mut self, e: CoreError) {
        self.sending = false;
        if !matches!(talk::outcome::<()>(&Err(e.clone())), Outcome::Unsure) {
            self.once = talk::new_id();
            self.submitted = None;
        }
        match e {
            CoreError::Trust { folder_shown, own, .. } => self.trust = Some((folder_shown, own)),
            e => {
                self.error = Some(e.to_string());
                if let CoreError::OtherChat { key, .. } = e {
                    self.other = Some(key);
                }
            }
        }
    }
}

/// The pages where something is typed.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Hand(Agent),
    Sub,
}

/// A page that was left: what was typed there, and the press that may still be on its way.
struct Draft {
    agent: Agent,
    account: Option<String>,
    model: Option<String>,
    effort: String,
    name: String,
    acct: HashMap<Agent, String>,
    say: String,
    note: Option<String>,
    mode: Option<String>,
    press: Press,
}

enum Step {
    List,
    Hand(Box<Hand>),
    Sub(Sub),
    /// The chat is open in a terminal Switchboard can't restart: what to run there.
    Command {
        command: String,
        why: String,
    },
}

pub struct ModelSwitch {
    app: Entity<AppState>,
    key: Option<String>,
    /// The bar's own colors: a terminal's can be dark in a light app.
    bar: Option<Theme>,
    /// No room for the way back beside the button.
    tight: bool,
    open: bool,
    step: Step,
    lists: handover::Lists,
    list_epoch: u64,
    list_home: String,
    asked: HashSet<(Agent, String)>,
    /// The account picked for a provider, where there's more than one.
    acct: HashMap<Agent, String>,
    pick: ui::Drop,
    /// What the arrows walk, from top to bottom: as many as were drawn, and the row of the model it runs on.
    walk: RefCell<Vec<FocusHandle>>,
    drawn: Cell<usize>,
    home: Cell<usize>,
    /// Which row of the scrolling part each of them is in.
    rows: RefCell<HashMap<usize, usize>>,
    /// Providers whose older models show.
    more: HashSet<Agent>,
    /// What to do next, or what the sub-chat is for.
    say: Option<Entity<TextareaState>>,
    press: Press,
    /// Which reading of the handover is the last one asked for.
    looks: u64,
    /// Pages that were left, by chat. Nothing typed is lost to Escape, Back or a closed panel.
    drafts: HashMap<(String, Kind), Draft>,
    pending: HashMap<String, ((String, Kind), Draft)>,
    /// The page a chat's panel was closed on. It opens there again.
    last: HashMap<String, Kind>,
    /// The chat whose own model is being changed from here.
    relaunched: Option<String>,
    waiting_job: Option<String>,
    /// When a click outside closed the list: the same click on the button doesn't open it again.
    shut: Option<std::time::Instant>,
    focus: FocusHandle,
    before: Option<FocusHandle>,
    scroll: ScrollHandle,
    typing: Vec<Subscription>,
    _sub: Vec<Subscription>,
}

impl ModelSwitch {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> ModelSwitch {
        let subs = vec![
            // Settling the receipt can notify before the terminal command is delivered.
            // Only the actual answer can retire this sheet's request.
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.subscribe(&app, |this, _, ev: &AppEvent, cx| {
                // Hidden pickers may not have rendered since the home changed.
                if this.list_home != this.app.read(cx).settings.chat_scope {
                    return;
                }
                if let AppEvent::Relaunching { key } | AppEvent::ModelRefused { key, .. } = ev {
                    this.relaunched.take_if(|k| *k == *key);
                }
                if let AppEvent::Relaunching { key } = ev
                    && this.open
                    && this.key.as_ref() == Some(key)
                    && this.press.sending
                    && this.on_list()
                {
                    this.waiting_job = this.app.read(cx).job_for(key).map(|j| j.id.clone());
                    cx.notify();
                }
                if let AppEvent::JobDone { id, .. } = ev {
                    this.pending.remove(id);
                }
                if let AppEvent::JobFailed { id, error } = ev
                    && let Some((page, mut draft)) = this.pending.remove(id)
                    && this.app.read(cx).jobs.iter().any(|j| j.id == *id && j.need.is_some())
                    && !this.drafts.contains_key(&page)
                    && !(this.open && this.key.as_ref() == Some(&page.0) && this.kind() == Some(page.1))
                {
                    // Recheck the question on the next press. Never carry a previous yes or stop.
                    draft.press = Press::new();
                    draft.press.error = Some(error.clone());
                    this.last.insert(page.0.clone(), page.1);
                    this.drafts.insert(page, draft);
                    cx.notify();
                }
                if let AppEvent::JobFailed { id, error } = ev
                    && this.waiting_job.as_ref() == Some(id)
                    && this.on_list()
                {
                    this.waiting_job = None;
                    this.press.submitted = None;
                    this.press.once = talk::new_id();
                    this.press.now = false;
                    this.press.sending = false;
                    this.press.error = Some(error.clone());
                    cx.notify();
                }
                if let AppEvent::JobDone { id, .. } = ev
                    && this.waiting_job.as_ref() == Some(id)
                {
                    this.waiting_job = None;
                    cx.notify();
                }
                if let AppEvent::ModelRefused { key, error, uncertain } = ev
                    && this.open
                    && this.key.as_ref() == Some(key)
                    && this.press.sending
                    && this.on_list()
                {
                    if !*uncertain {
                        this.press.once = talk::new_id();
                        this.press.submitted = None;
                    }
                    this.press.sending = false;
                    this.press.now = false;
                    this.press.error = Some(error.clone());
                    cx.notify();
                }
                if let AppEvent::RelaunchCmd { key, command, error } = ev
                    && this.relaunched.take_if(|k| *k == *key).is_some()
                {
                    if this.open && this.key.as_ref() == Some(key) && this.press.sending && this.on_list() {
                        this.press.sending = false;
                        this.step = Step::Command { command: command.clone(), why: error.clone() };
                        cx.notify();
                    } else {
                        let (why, run) = (error.clone(), command.clone());
                        this.app.update(cx, |a, cx| a.toast(why, Some(run), true, cx));
                    }
                }
            }),
        ];
        ModelSwitch {
            list_home: app.read(cx).chat_home(),
            app,
            key: None,
            bar: None,
            tight: false,
            open: false,
            step: Step::List,
            lists: HashMap::new(),
            list_epoch: 0,
            asked: HashSet::new(),
            acct: HashMap::new(),
            pick: ui::Drop::default(),
            walk: RefCell::default(),
            drawn: Cell::new(0),
            home: Cell::new(0),
            rows: RefCell::default(),
            more: HashSet::new(),
            say: None,
            press: Press::new(),
            looks: 0,
            drafts: HashMap::new(),
            pending: HashMap::new(),
            last: HashMap::new(),
            relaunched: None,
            waiting_job: None,
            shut: None,
            focus: cx.focus_handle(),
            before: None,
            scroll: ScrollHandle::new(),
            typing: Vec::new(),
            _sub: subs,
        }
    }

    /// The chat it is for, and how the bar around it looks. Said on every frame of that bar.
    pub fn set(&mut self, key: Option<&str>, bar: Option<Theme>, tight: bool, cx: &App) {
        let changed = self.list_home != self.app.read(cx).settings.chat_scope;
        if changed || self.key.as_deref() != key {
            if changed {
                self.list_home = self.app.read(cx).chat_home();
                self.drafts.clear();
                self.last.clear();
                self.pending.clear();
                self.relaunched = None;
            } else {
                self.keep(cx);
            }
            self.key = key.map(str::to_string);
            self.open = false;
            self.acct.clear();
            self.list_epoch += 1;
            self.lists.clear();
            self.start_over();
        }
        (self.bar, self.tight) = (bar, tight);
    }

    fn session<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        self.app.read(cx).snap.session(self.key.as_deref()?)
    }

    fn start_over(&mut self) {
        self.step = Step::List;
        self.waiting_job = None;
        self.press = Press::new();
        self.looks += 1;
        self.say = None;
        self.pick.close();
        self.typing.clear();
    }

    fn kind(&self) -> Option<Kind> {
        match &self.step {
            Step::Hand(h) => Some(Kind::Hand(h.agent)),
            Step::Sub(_) => Some(Kind::Sub),
            _ => None,
        }
    }

    /// Puts the page away before it goes: what was typed, and a press that's still on its way.
    fn keep(&mut self, cx: &App) {
        let (Some(key), Some(kind)) = (self.key.clone(), self.kind()) else { return };
        let (say, note) = (self.said(cx), self.own_note(cx));
        let mut press = std::mem::replace(&mut self.press, Press::new());
        press.now = false;
        let (agent, account, model, name, acct, mode) = match &self.step {
            Step::Hand(h) => {
                (h.agent, h.account.clone(), h.model.clone(), h.name.clone(), HashMap::new(), h.mode.clone())
            }
            Step::Sub(s) => (s.agent, None, s.model.clone(), s.name.clone(), s.acct.clone(), None),
            _ => return,
        };
        let effort = self.picked_effort().to_string();
        // (an error with nothing typed isn't worth coming back to, but its id is while nobody knows if it went)
        if !say.is_empty() || note.is_some() || press.sending || press.error.is_some() || press.trust.is_some() {
            self.last.insert(key.clone(), kind);
            self.drafts
                .insert((key, kind), Draft { agent, account, model, effort, name, acct, say, note, mode, press });
        }
    }

    /// The note, when it isn't the server's own any more.
    fn own_note(&self, cx: &App) -> Option<String> {
        let Step::Hand(h) = &self.step else { return None };
        let Some(Ok(p)) = &h.view else { return h.kept.clone() };
        let typed = h.note.read(cx).value().to_string();
        (p.note.trim() != typed.trim()).then_some(typed)
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_over();
        self.open = true;
        self.more.clear();
        self.list_epoch += 1;
        self.asked.clear();
        self.lists.retain(|_, l| l.is_some()); // (one that failed is asked for again)
        self.before = window.focused(cx);
        self.focus.focus(window, cx);
        self.load(cx);
        // back to the page it was closed on, when something is still there
        let last = self.key.as_ref().and_then(|k| Some((k.clone(), self.last.remove(k)?)));
        if let Some(at) = last.filter(|at| self.drafts.contains_key(at)) {
            match (at.1, self.drafts.get(&at)) {
                (Kind::Sub, _) if self.takes_subs(cx) => self.start_sub(window, cx),
                (Kind::Hand(agent), Some(d)) => {
                    let (account, model, name) = (d.account.clone(), d.model.clone(), d.name.clone());
                    self.hand_to(agent, account, model, name, window, cx)
                }
                _ => {}
            }
        }
        cx.notify();
    }

    /// The keys' way in and out.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open { self.close(window, cx) } else { self.show(window, cx) }
    }

    /// The next thing the arrows can reach. The first press lands on the model it runs on.
    fn step_to(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.drawn.get();
        if n == 0 || !self.on_list() {
            return;
        }
        let walk = self.walk.borrow();
        let to = match walk.iter().take(n).position(|f| f.is_focused(window)) {
            Some(i) => (i as isize + by).rem_euclid(n as isize) as usize,
            None => self.home.get().min(n - 1),
        };
        walk[to].focus(window, cx);
        if let Some(row) = self.rows.borrow().get(&to) {
            self.scroll.scroll_to_item(*row);
        }
        cx.notify();
    }

    /// The focus of the next thing in the walk, from top to bottom.
    fn stop(&self, cx: &App) -> FocusHandle {
        let i = self.drawn.get();
        self.drawn.set(i + 1);
        let mut walk = self.walk.borrow_mut();
        while walk.len() <= i {
            walk.push(cx.focus_handle().tab_index(0).tab_stop(true));
        }
        walk[i].clone()
    }

    /// The same for something in a row of the part that scrolls.
    fn stop_in(&self, row: usize, cx: &App) -> FocusHandle {
        self.rows.borrow_mut().insert(self.drawn.get(), row);
        self.stop(cx)
    }

    fn on_list(&self) -> bool {
        matches!(self.step, Step::List)
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.keep(cx);
        self.start_over();
        if let Some(f) = self.before.take() {
            f.focus(window, cx);
        }
        cx.notify();
    }

    /// Escape goes one step back, then closes.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let menu = match &mut self.step {
            Step::Hand(h) => &mut h.pick,
            Step::Sub(s) => &mut s.pick,
            _ => &mut self.pick,
        };
        if menu.any_open() {
            menu.close();
            cx.notify();
        } else if self.press.sending {
        } else if matches!(self.step, Step::List) {
            self.close(window, cx);
        } else {
            self.keep(cx);
            self.last.remove(self.key.as_deref().unwrap_or_default());
            self.start_over();
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Asks for each list the panel needs and doesn't have. It shows at once, and each group fills in by itself.
    fn load(&mut self, cx: &mut Context<Self>) {
        let claude = handover::list_key(Agent::Claude, None);
        let mut need: Vec<_> = self
            .groups(cx)
            .iter()
            .filter(|g| g.loading || (g.why.is_none() && g.note.is_none() && g.agent != Agent::Silk))
            .map(|g| handover::list_key(g.agent, g.account.as_deref()))
            .collect();
        need.push(claude); // (what the app had may be old)
        for key in need {
            if !self.asked.insert(key.clone()) {
                continue;
            }
            let core = self.app.read(cx).page_core.clone();
            let machine = self.session(cx).map(|s| s.machine.clone()).unwrap_or_default();
            let there = machine.clone();
            let epoch = self.list_epoch;
            let home = self.app.read(cx).chat_home();
            cx.spawn(async move |this, cx| {
                let (agent, account) = key.clone();
                let ask = cx.background_executor().spawn(async move {
                    match agent {
                        Agent::Codex if !account.is_empty() => core.models_of_on(&account, &machine),
                        a => core.models_for(a.key(), &machine),
                    }
                });
                let got = ask.await;
                let _ = this.update(cx, |s, cx| {
                    if epoch != s.list_epoch
                        || home != s.app.read(cx).chat_home()
                        || s.session(cx).is_none_or(|c| c.machine != there)
                    {
                        return; // (another chat shows by now, and this is about the other one's computer)
                    }
                    s.got_list(key, got);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// A list came, or failed (None). One that was there before stays when a new look fails.
    fn got_list(&mut self, key: (Agent, String), got: Option<ApiModels>) {
        if got.is_none() {
            self.asked.remove(&key); // (asked for again the next time it's needed)
        }
        if got.is_some() || !self.lists.contains_key(&key) {
            self.lists.insert(key, got);
        }
    }

    /// What the panel lists for this chat.
    fn groups(&self, cx: &App) -> Vec<Group> {
        let app = self.app.read(cx);
        let Some(s) = self.session(cx) else { return Vec::new() };
        let Some(m) = app.snap.machine(&s.machine) else { return Vec::new() };
        let (accts, now) = (app.accounts(), AppState::now());
        match &self.step {
            Step::Sub(sub) => handover::sub_groups(m, s, &accts, &self.lists, &sub.acct, now),
            // (the account this page switches to, whatever was picked in the list since)
            Step::Hand(h) if h.account.is_some() => {
                let mut picked = self.acct.clone();
                if let Some(a) = &h.account {
                    picked.insert(h.agent, a.clone());
                }
                handover::groups(m, s, &accts, &self.lists, &picked, now)
            }
            _ => handover::groups(m, s, &accts, &self.lists, &self.acct, now),
        }
    }

    /// An older server or helper would start a plain chat.
    fn takes_subs(&self, cx: &App) -> bool {
        let snap = &self.app.read(cx).snap;
        self.session(cx).and_then(|s| snap.machine(&s.machine)).is_some_and(|m| handover::takes_subs(&snap.features, m))
    }

    /// A box to write in. It belongs to this window, so it is made when its step opens.
    fn field(
        &mut self,
        ph: &'static str,
        rows: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let f = cx.new(|cx| TextareaState::new(window, cx).placeholder(ph).auto_grow(rows.0, rows.1));
        self.typing.push(cx.subscribe(&f, |this, _, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                this.press.error = None;
                cx.notify();
            }
        }));
        f
    }

    fn pick(&mut self, g: &Group, m: &ModelChoice, window: &mut Window, cx: &mut Context<Self>) {
        if self.key.is_none() || self.press.sending {
            return;
        }
        if g.same && m.id.is_empty() {
            self.press.error = Some("The model list is unavailable. Reopen this panel to try again.".into());
            cx.notify();
            return;
        }
        if self.session(cx).is_some_and(|s| g.is_on(m, s)) {
            return self.close(window, cx);
        }
        if !g.same && self.press.next_only {
            self.press.error = Some("One message works within this account. Choose After reply to hand over.".into());
            cx.notify();
            return;
        }
        if !g.same {
            return self.hand(g, m, window, cx);
        }
        self.go_on(g.agent, m.id.clone(), None, cx);
    }

    /// The same chat goes on with another model of its provider, or with another effort.
    fn go_on(&mut self, agent: Agent, model: String, effort: Option<String>, cx: &mut Context<Self>) {
        if self.press.sending || self.list_home != self.app.read(cx).settings.chat_scope || self.session(cx).is_none() {
            return;
        }
        if !agent.is_acp()
            && !self.press.now
            && self.session(cx).is_some_and(|s| s.status.as_deref() == Some("waiting"))
        {
            self.press.error = Some(HANDOVER_SAYS.into());
            cx.notify();
            return;
        }
        let Some(key) = self.key.clone() else { return };
        let Some((machine, sid)) = key.split_once(':') else { return };
        if self.app.read(cx).busy.contains(&format!("{key}:relaunch")) {
            self.press.error = Some("A change is already on its way. Check waiting work.".into());
            return cx.notify();
        }
        if matches!(agent, Agent::Claude | Agent::Silk) {
            let mut edit = serde_json::json!({"edit":{"model":[model]}});
            if let Some(level) = effort {
                edit["edit"]["effort"] = serde_json::json!([level]);
            }
            self.press.error = None;
            self.press.sending = true;
            self.relaunched = Some(key.clone());
            let when = self.press.timing();
            self.app.update(cx, |s, cx| s.relaunch(&key, edit, Some(when), cx));
            return cx.notify();
        }
        let req = HandoverRequest {
            same_only: true,
            machine: machine.into(),
            sid: sid.into(),
            agent: agent.key().into(),
            model: Some(model),
            effort,
            when: Some(self.press.timing().into()),
            ..Default::default()
        };
        if !self.press.bind(&req) {
            cx.notify();
            return;
        }
        let id = self.press.once.clone();
        self.press.error = None;
        self.press.sending = true;
        self.relaunched = Some(key.clone());
        self.app.update(cx, |s, cx| s.other_model(&key, req, id, cx));
        cx.notify();
    }

    /// Another effort for the model this chat goes on with.
    fn own_effort(&mut self, effort: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.press.sending {
            return;
        }
        let group = self.groups(cx).into_iter().find(|g| g.same);
        let choice = group.as_ref().and_then(|g| g.next(self.session(cx)?));
        let Some(m) = choice.filter(|m| m.efforts.contains(&effort)) else {
            self.press.error = Some("The model changed. Choose an effort again.".into());
            return cx.notify();
        };
        let (Some(g), Some(s)) = (group.as_ref(), self.session(cx)) else { return };
        if s.flags.effort.as_ref() == Some(&effort) {
            return self.close(window, cx);
        }
        self.go_on(g.agent, m.id.clone(), Some(effort), cx)
    }

    fn picked_effort(&self) -> &str {
        match &self.step {
            Step::Hand(h) => &h.effort,
            Step::Sub(s) => &s.effort,
            _ => "",
        }
    }

    /// The efforts of the model on this page. None when it has none to pick.
    fn efforts(&self, cx: &App) -> Vec<String> {
        let (agent, model) = match &self.step {
            Step::Hand(h) => (h.agent, &h.model),
            Step::Sub(s) => (s.agent, &s.model),
            _ => return Vec::new(),
        };
        let g = self.groups(cx).into_iter().find(|g| g.agent == agent);
        let m = g.and_then(|g| g.models.into_iter().find(|m| Some(&m.id) == model.as_ref()));
        m.map(|m| m.efforts).unwrap_or_default()
    }

    /// The effort this page sends: only one that the model on it has.
    fn effort(&self, cx: &App) -> Option<String> {
        self.efforts(cx).into_iter().find(|e| e == self.picked_effort())
    }

    fn use_effort(&mut self, effort: String, _: &mut Window, cx: &mut Context<Self>) {
        match &mut self.step {
            _ if self.press.sending => return,
            Step::Hand(h) => h.effort = effort,
            Step::Sub(s) => s.effort = effort,
            _ => return,
        }
        self.press = Press::new(); // (another request)
        cx.notify();
    }

    fn hand(&mut self, g: &Group, m: &ModelChoice, window: &mut Window, cx: &mut Context<Self>) {
        let model = Some(m.id.clone()).filter(|v| !v.is_empty());
        // "Default" says nothing about whose
        let name = if model.is_some() { m.name.clone() } else { provider(g.agent).to_string() };
        self.hand_to(g.agent, g.account.clone(), model, name, window, cx)
    }

    /// The page of a switch, with what was typed there before. One that's still on its way shows as it was sent.
    fn hand_to(
        &mut self,
        agent: Agent,
        account: Option<String>,
        model: Option<String>,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_over();
        let mut to = (account, model, name);
        let draft = self.key.clone().and_then(|k| self.drafts.remove(&(k, Kind::Hand(agent))));
        let (mut said, mut kept, mut effort, mut mode) = (String::new(), None, String::new(), None);
        if let Some(d) = draft {
            (said, kept, mode) = (d.say, d.note, d.mode);
            if d.press.sending {
                to = (d.account.clone(), d.model.clone(), d.name);
            }
            if to.1 == d.model {
                effort = d.effort;
            }
            if (&to.0, &to.1) == (&d.account, &d.model) {
                self.press = d.press;
            }
        }
        let note = self.field("What the new agent needs to know", (4, 9), window, cx);
        let say = self.field("What should the new chat do next?", (2, 6), window, cx);
        if !said.is_empty() {
            say.update(cx, |f, cx| f.set_value(said, window, cx));
        }
        self.say = Some(say);
        let (account, model, name) = to;
        let pick = ui::Drop::default();
        self.step =
            Step::Hand(Box::new(Hand { agent, account, model, effort, name, view: None, note, kept, mode, pick }));
        self.look(window, cx);
    }

    /// Asks what would go over. Nothing starts.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut req) = self.request(cx) else { return };
        (req.preview, req.note, req.when) = (true, None, None);
        req.say.clear();
        if let Step::Hand(h) = &mut self.step {
            h.view = None;
        }
        // (the page has nothing to type in until the note comes: without this, Escape would go nowhere)
        self.focus.focus(window, cx);
        self.looks += 1;
        let look = self.looks;
        let core = self.app.read(cx).core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.handover_preview(&req) }).await;
            let _ = this.update_in(cx, |s, window, cx| {
                if s.looks != look {
                    return; // (went back, or picked another)
                }
                if let Step::Hand(h) = &mut s.step {
                    if let Ok(p) = &res {
                        let note = h.kept.take().unwrap_or_else(|| p.note.clone());
                        h.note.update(cx, |n, cx| n.set_value(note, window, cx));
                        if h.mode.is_none()
                            || !p.choices.iter().any(|c| Some(&c.mode) == h.mode.as_ref() && c.available)
                        {
                            h.mode = Some(p.default_mode());
                        }
                    }
                    let came = res.is_ok();
                    h.view = Some(res.map_err(|e| e.to_string()));
                    if let Some(say) = s.say.as_ref().filter(|_| came && s.focus.is_focused(window)) {
                        say.read(cx).focus_handle(cx).focus(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn said(&self, cx: &App) -> String {
        self.say.as_ref().map(|f| f.read(cx).value().trim().to_string()).unwrap_or_default()
    }

    fn use_mode(&mut self, mode: String, cx: &mut Context<Self>) {
        if self.press.sending {
            return;
        }
        if let Step::Hand(h) = &mut self.step {
            h.mode = Some(mode);
            self.press = Press::new();
            cx.notify();
        }
    }

    fn request(&self, cx: &App) -> Option<HandoverRequest> {
        let (machine, sid) = self.key.as_deref()?.split_once(':')?;
        let Step::Hand(h) = &self.step else { return None };
        let whole = h.mode.as_deref() == Some("whole");
        Some(HandoverRequest {
            machine: machine.into(),
            sid: sid.into(),
            agent: h.agent.key().into(),
            account: h.account.clone(),
            model: h.model.clone(),
            effort: self.effort(cx),
            say: self.said(cx),
            // only a note the person changed: the server's own may be newer by the time it goes
            note: (!whole).then(|| self.own_note(cx)).flatten(),
            when: Some(if self.press.now { "now" } else { "idle" }.into()),
            mode: h.mode.clone(),
            ..Default::default()
        })
    }

    /// Another account for a provider. Its own models are read. A page that is open keeps what was typed.
    fn use_account(&mut self, agent: Agent, id: String, cx: &mut Context<Self>) {
        self.pick.close();
        let sending = self.press.sending;
        match &mut self.step {
            // (what's on its way goes as it was: another account would be a second press)
            Step::Sub(Sub { pick, .. }) if sending => return pick.close(),
            Step::Hand(h) if sending => return h.pick.close(),
            Step::Sub(s) => {
                s.pick.close();
                s.acct.insert(agent, id);
                self.press = Press::new();
            }
            Step::Hand(h) => {
                h.pick.close();
                h.account = Some(id.clone());
                self.acct.insert(agent, id);
                self.press = Press::new();
            }
            _ => {
                self.acct.insert(agent, id);
            }
        }
        self.load(cx);
        cx.notify();
    }

    /// Why the model on this page can't be used on the account picked there: Ok while it can. True: asking again may
    /// help.
    fn lists_it(&self, cx: &App) -> Result<(), (String, bool)> {
        let (agent, model, name, how) = match &self.step {
            Step::Hand(h) => (h.agent, &h.model, &h.name, "Go back to pick another model."),
            Step::Sub(s) => (s.agent, &s.model, &s.name, "Pick another model."),
            _ => return Ok(()),
        };
        let Some(g) = self.groups(cx).into_iter().find(|g| g.agent == agent) else { return Ok(()) };
        // (signed out or removed since: never quietly on another one than the page shows)
        let gone = match &self.step {
            Step::Hand(h) => h.account.is_some() && h.account != g.account,
            Step::Sub(s) => s.acct.get(&agent).is_some_and(|a| g.account.as_ref() != Some(a)),
            _ => false,
        };
        if gone {
            return Err((
                "This account is unavailable on the selected computer. Choose another account.".into(),
                false,
            ));
        }
        let Some(model) = model else { return Ok(()) };
        if g.loading {
            return Err(("Loading models for this account".into(), false));
        }
        if g.models.iter().any(|m| m.id == *model) {
            return Ok(());
        }
        let on = g.login().map_or(provider(g.agent), |a| &a.name);
        if g.failed {
            return Err((format!("Couldn't load models for {on}. Reload the list or choose another account."), true));
        }
        Err((format!("{name} isn't available with {on}. {how}"), false))
    }

    /// Reads the lists again that didn't come.
    fn again(&mut self, cx: &mut Context<Self>) {
        self.lists.retain(|_, l| l.is_some());
        self.load(cx);
        cx.notify();
    }

    fn asks(&self, cx: &App, now: f64) -> bool {
        self.session(cx).is_some_and(|s| s.lamp(now) == sb_core::model::Lamp::Wait && !s.starts_only)
    }

    fn send_hand(&mut self, trust: bool, now: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.press.sending || self.lists_it(cx).is_err() {
            return;
        }
        // The keyboard shortcut uses the same rule as the button.
        if self.asks(cx, AppState::now()) {
            return;
        }
        // chosen with this press. "Yes, go on" is still the same one.
        self.press.now = now || (trust && self.press.now);
        let Some(mut req) = self.request(cx) else { return };
        let (Some(s), Some(kind)) = (self.session(cx), self.kind()) else { return };
        let (label, title) = (s.machine_label.clone(), s.topic.clone());
        if let Some(why) = too_long(&req.say, req.note.as_deref()) {
            self.press.error = Some(why);
            return cx.notify();
        }
        req.trust = trust;
        if !self.press.bind(&req) {
            return cx.notify();
        }
        self.press.sending = true;
        self.press.error = None;
        self.press.trust = None;
        self.press.other = None;
        let (once, key, talks) = (
            self.press.once.clone(),
            self.key.clone().unwrap_or_default(),
            Agent::known(Some(&req.agent)).filter(|a| a.is_acp()),
        );
        let (me, win, machine) = (cx.entity().downgrade(), window.window_handle(), req.machine.clone());
        let id = once.clone();
        self.app.update(cx, |a, cx| {
            a.hand_over(
                req,
                once,
                move |res, app, cx| {
                    let went = res.as_ref().map(|_| ()).map_err(|e| e.clone());
                    if let Ok(Some(job)) = &res {
                        let _ = me.update(cx, |s, cx| {
                            let page = (key.clone(), kind);
                            if s.press.once == id && s.key.as_ref() == Some(&key) && s.kind() == Some(kind) {
                                s.keep(cx);
                                s.press.once = id.clone();
                            }
                            if s.drafts.get(&page).is_some_and(|d| d.press.once == id)
                                && let Some(draft) = s.drafts.remove(&page)
                            {
                                s.pending.insert(job.clone(), (page, draft));
                            }
                        });
                    }
                    let at = answered(&me, win, (key.clone(), kind), &id, went, cx);
                    app.update(cx, |a, cx| match res {
                        Ok(Some(job)) => a.handed_over(job, key, machine, label, title, talks, at == Landed::Here, cx),
                        Ok(None) => a.toast("Sent", None, false, cx),
                        Err(e) if at != Landed::Here => {
                            let unsure = matches!(talk::outcome(&Err::<(), _>(e.clone())), talk::Outcome::Unsure);
                            let head = if unsure {
                                format!("Couldn't confirm the switch for {title}.")
                            } else {
                                format!("Couldn't switch {title}.")
                            };
                            let detail = if unsure {
                                format!("{} Check the board before trying again.", told(&e, at))
                            } else {
                                told(&e, at)
                            };
                            a.toast(head, Some(detail), true, cx)
                        }
                        Err(_) => {}
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    /// What came of a press. It only touches the page it was pressed on: the one that shows, or the one that
    /// was left. What was typed stays when it didn't go.
    fn landed(
        &mut self,
        page: (String, Kind),
        once: &str,
        res: Result<(), CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Landed {
        if self.open && self.press.once == once && self.key.as_ref() == Some(&page.0) && self.kind() == Some(page.1) {
            match res {
                Ok(()) => {
                    if page.1 != Kind::Sub {
                        self.before = None; // (the new chat's tab has the keyboard now)
                    }
                    self.start_over();
                    self.close(window, cx);
                }
                Err(e) => self.press.failed(e),
            }
            cx.notify();
            return Landed::Here;
        }
        if self.drafts.get(&page).is_none_or(|d| d.press.once != once) {
            return Landed::Gone;
        }
        match res {
            Ok(()) => {
                self.drafts.remove(&page);
            }
            Err(e) => {
                if let Some(d) = self.drafts.get_mut(&page) {
                    d.press.failed(e);
                }
            }
        }
        Landed::Left
    }

    pub(crate) fn start_sub(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_over();
        let Some(s) = self.session(cx) else { return };
        let (running, own) = (s.model.clone(), handover::agent_of(s, &self.app.read(cx).accounts()));
        let draft = self.key.clone().and_then(|k| self.drafts.remove(&(k, Kind::Sub)));
        // on this chat's own account, whatever was looked at in the list
        let mut acct = self.acct.clone();
        acct.remove(&own);
        let mut said = String::new();
        let mut sub = Sub {
            agent: own,
            model: None,
            effort: String::new(),
            name: String::new(),
            acct,
            pick: ui::Drop::default(),
        };
        let fresh = draft.is_none();
        if let Some(d) = draft {
            (sub.agent, sub.model, sub.effort, sub.name, sub.acct) = (d.agent, d.model, d.effort, d.name, d.acct);
            (said, self.press) = (d.say, d.press);
        }
        self.step = Step::Sub(sub);
        if fresh {
            let groups = self.groups(cx);
            let Some(g) = groups.iter().find(|g| g.agent == own) else { return self.start_over() };
            let m = g.models.iter().find(|m| handover::is_running(m, &running)).or(g.models.first());
            if let (Step::Sub(sub), Some(m)) = (&mut self.step, m) {
                (sub.model, sub.name) = (Some(m.id.clone()).filter(|v| !v.is_empty()), m.name.clone());
            }
        }
        let say = self.field("What should the sub-chat do?", (3, 8), window, cx);
        if !said.is_empty() {
            say.update(cx, |f, cx| f.set_value(said, window, cx));
        }
        say.read(cx).focus_handle(cx).focus(window, cx);
        self.say = Some(say);
        self.load(cx);
        cx.notify();
    }

    fn sub_request(&self, cx: &App) -> Option<NewRequest> {
        let s = self.session(cx)?;
        let Step::Sub(sub) = &self.step else { return None };
        let codex = sub.agent == Agent::Codex;
        // The account the page shows. This chat's own is left out: the server stays on it, and says so if it can't.
        let g = self.groups(cx).into_iter().find(|g| g.agent == sub.agent)?;
        let account = g.account.filter(|a| !g.own || sub.acct.get(&sub.agent) == Some(a));
        Some(NewRequest {
            machine: s.machine.clone(),
            folder: s.folder_addr.clone(),
            prompt: self.said(cx),
            mode: "normal".into(),
            model: sub.model.clone().filter(|_| !codex),
            effort: self.effort(cx).filter(|_| !codex),
            account,
            agent: (codex || sub.agent.is_acp()).then(|| sub.agent.key().to_string()),
            codex: codex.then(|| CodexOptions {
                model: sub.model.clone(),
                effort: self.effort(cx),
                ..Default::default()
            }),
            parent: Some(ApiChatRef { machine: Some(s.machine.clone()), sid: Some(s.sid.clone()) }),
            ..Default::default()
        })
    }

    fn send_sub(&mut self, trust: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.press.sending || self.lists_it(cx).is_err() {
            return;
        }
        let Some(mut req) = self.sub_request(cx).filter(|r| !r.prompt.is_empty()) else { return };
        let Some((label, key)) = self.session(cx).map(|s| (s.machine_label.clone(), s.key.clone())) else { return };
        if let Some(why) = too_long(&req.prompt, None) {
            self.press.error = Some(why);
            return cx.notify();
        }
        req.trust = trust;
        if !self.press.bind(&req) {
            return cx.notify();
        }
        self.press.sending = true;
        self.press.error = None;
        self.press.trust = None;
        self.press.other = None;
        let name: String = req.prompt.lines().next().unwrap_or("").chars().take(60).collect();
        let (me, once, win) = (cx.entity().downgrade(), self.press.once.clone(), window.window_handle());
        let (id, app) = (once.clone(), self.app.clone());
        self.app.update(cx, |a, cx| {
            a.start_new(
                req,
                label,
                name,
                (once, Vec::new()),
                move |res, cx| {
                    let went = res.as_ref().map(|_| ()).map_err(|e| e.clone());
                    let at = answered(&me, win, (key, Kind::Sub), &id, went, cx);
                    if let Err(e) = res.as_ref()
                        && at != Landed::Here
                    {
                        app.update(cx, |a, cx| {
                            let unsure = matches!(talk::outcome(&Err::<(), _>(e.clone())), talk::Outcome::Unsure);
                            let head = if unsure {
                                "Couldn't confirm that the sub-chat started."
                            } else {
                                "Couldn't start the sub-chat."
                            };
                            let detail = if unsure {
                                format!("{} Check the board before trying again.", told(e, at))
                            } else {
                                told(e, at)
                            };
                            a.toast(head, Some(detail), true, cx)
                        });
                    }
                },
                cx,
            )
        });
        cx.notify();
    }

    fn fix(&mut self, agent: Agent, fix: Fix, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.session(cx).map(|s| s.machine.clone()) else { return };
        self.close(window, cx); // (first, so what opens now can take the keyboard)
        let run = match fix {
            Fix::Install => talk::AgyRun::Install,
            Fix::Update => talk::AgyRun::Update,
            Fix::SignIn => talk::AgyRun::SignIn,
        };
        match (agent, fix) {
            (a, _) if a.is_acp() => self.app.update(cx, |s, cx| s.acp_open(m, a, run, cx)),
            (_, Fix::SignIn) => cx.defer(move |cx| crate::accounts::open(None, cx)),
            (_, f) => {
                let op = if f == Fix::Install { sb_core::setup::Op::Install } else { sb_core::setup::Op::Update };
                self.app.update(cx, |s, cx| s.setup_run(m, agent, op, false, cx));
            }
        }
    }

    fn go(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.before = None;
        self.close(window, cx);
        self.app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key, resume: false }));
    }

    /// Screenshots: the panel open, at a provider's handover or the sub-chat's step.
    pub fn shot(&mut self, step: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.show(window, cx);
        }
        // (antigravity/low: with that effort. sub/antigravity: a sub-chat on that provider's first model)
        let (step, more) = step.split_once('/').unwrap_or((step, ""));
        match step {
            "" => {}
            "sub" => {
                self.start_sub(window, cx);
                let g = self.groups(cx).into_iter().find(|g| g.agent.key() == more);
                if let (Step::Sub(s), Some((agent, m))) =
                    (&mut self.step, g.and_then(|g| Some((g.agent, g.models.first()?.clone()))))
                {
                    (s.agent, s.model, s.name) = (agent, Some(m.id), m.name);
                }
            }
            a => {
                let g = self.groups(cx).into_iter().find(|g| g.agent.key() == a);
                if let Some((g, m)) = g.and_then(|g| g.models.first().cloned().map(|m| (g, m))) {
                    self.pick(&g, &m, window, cx);
                    self.use_effort(more.into(), window, cx);
                }
            }
        }
    }

    fn recover(&mut self, machine: String, sid: String, op: &'static str, cx: &mut Context<Self>) {
        if self.press.sending {
            return;
        }
        let core = self.app.read(cx).core.clone();
        let id = self.press.once.clone();
        self.press.sending = true;
        self.press.recovering = true;
        self.press.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor().spawn(async move { core.model_switch_action(&machine, &sid, op) }).await;
            let _ = this.update(cx, |v, cx| {
                v.press.recovered(&id, result);
                v.app.update(cx, |a, cx| a.refresh_in(std::time::Duration::from_millis(200), cx));
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- drawing ----------

    /// Where this chat belongs or came from: what to say, and the chat to go to when it's still in the list.
    fn ties(&self, cx: &App) -> Vec<(&'static str, String, Option<String>)> {
        let snap = &self.app.read(cx).snap;
        let Some(s) = self.session(cx) else { return Vec::new() };
        let known = |k: &Option<String>| {
            let k = k.as_deref()?;
            match snap.session(k) {
                Some(s) => Some((s.topic.clone(), Some(k.to_string()))),
                None => {
                    snap.machines.iter().flat_map(|m| &m.replaced).find(|r| r.key == k).map(|r| (r.topic.clone(), None))
                }
            }
        };
        [("Sub-chat of", &s.parent), ("Continued from", &s.from), ("Continued in", &s.went_to)]
            .into_iter()
            .filter_map(|(word, k)| known(k).map(|(name, key)| (word, name, key)))
            .collect()
    }

    /// Whose name and icon a provider's part of the panel shows: this chat's own, or that provider's.
    fn whose(&self, agent: Agent, cx: &App) -> (String, Runs) {
        let app = self.app.read(cx);
        let accts = app.accounts();
        match self.session(cx).filter(|s| handover::agent_of(s, &accts) == agent) {
            // (the groups offer models of providers the app knows, whatever the chat itself runs on)
            Some(s) if !matches!(app.runs(s), Runs::Unknown(_)) => {
                let runs = app.runs(s);
                (handover::name_of(s, &runs, &accts), runs)
            }
            _ => (provider(agent).to_string(), agent.into()),
        }
    }

    fn head(&self, t: &Theme, mark: Option<Agent>, title: String, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                ui::icon_btn(t, "ms-back", "back", 26.)
                    .role(Role::Button)
                    .aria_label("Back")
                    .tooltip(ui::tip_text("Back"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.back(window, cx))),
            )
            .children(mark.map(|a| au::outline_mark(t, self.whose(a, cx).1, 17., t.ink2)))
            .child(
                ui::line(title)
                    .flex_1()
                    .text_size(crate::ui::font(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink),
            )
    }

    /// The first page in three parts: the model it runs on, the models (they scroll), and the sub-chat.
    fn list(&self, t: &Theme, cx: &Context<Self>) -> (Div, Vec<AnyElement>, Option<Div>) {
        let Some(s) = self.session(cx) else { return (div(), vec![], None) };
        let app = self.app.read(cx);
        let now = handover::agent_of(s, &app.accounts());
        let old = app.snap.machine(&s.machine).and_then(handover::too_old);
        let hover = t.hover;
        self.drawn.set(0);
        self.rows.borrow_mut().clear();
        let working = s.working(AppState::now());
        let ties = self.ties(cx).into_iter().enumerate().map(|(i, (word, name, key))| {
            let row = ui::ghost(t, ("ms-tie", i), None, Some("back"))
                .role(Role::Button)
                .aria_label(format!("{word} {name}"))
                .track_focus(&self.stop(cx))
                .w_full()
                .text_size(crate::ui::font(12.5))
                .child(ui::line(format!("{word} {name}")));
            match key {
                Some(k) => {
                    row.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.go(k.clone(), window, cx)))
                }
                None => row.cursor_default().tooltip(ui::tip_text("This chat is in History.")),
            }
        });
        let ties: Vec<_> = ties.collect();
        let groups = self.groups(cx);
        let mine = groups.iter().find(|g| g.agent == now).and_then(|g| {
            let id = s.account.as_deref().unwrap_or("default");
            g.accounts.iter().find(|a| a.id == id).map(|a| (a.clone(), g.accounts.len() > 1))
        });
        let spent = mine.as_ref().is_some_and(|(a, _)| a.spent.is_some());
        let on_now = match mine {
            _ if s.model.trim().is_empty() || s.model == sb_core::fmt::model("") => {
                if s.flags.model.as_deref().is_some_and(|m| !m.trim().is_empty()) {
                    "Selected model".into()
                } else {
                    "Model not reported".into()
                }
            }
            Some((a, many)) => {
                let on = if many { format!("Using {}", a.name) } else { "Current model".into() };
                a.spent.map(|w| format!("{on}. {w}")).unwrap_or(on)
            }
            None => "Current model".into(),
        };
        let runs = app.runs(s);
        let name = handover::model_name(s, &runs, &app.accounts());
        let whose = SharedString::from(runs.name().to_string());
        let current = div()
            .px(px(8.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(au::outline_mark(t, runs, 22., t.ink2).id("ms-whose").tooltip(ui::tip_text(whose)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::line(name.clone())
                            .text_size(crate::ui::font(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink),
                    )
                    .child(ui::line(on_now).text_size(crate::ui::font(12.)).text_color(if spent {
                        t.bad
                    } else {
                        t.dim
                    })),
            )
            .child(
                ui::line_btn(t, "ms-keep", 30.)
                    .role(Role::Button)
                    .aria_label(format!("Continue with {name}"))
                    .track_focus(&self.stop(cx))
                    .px(px(12.))
                    .child("Continue this chat")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx))),
            );
        let mut rows: Vec<AnyElement> = Vec::new();
        let machine = app.snap.machine(&s.machine);
        let status = if let Some(away) = app.away() {
            Some(away.reason().to_string())
        } else if machine.is_some_and(|m| m.is_offline()) {
            Some(format!("{} is offline. Changes need a connection.", s.machine_label))
        } else if !s.alive && !now.is_acp() {
            Some("Changing the model or effort can restart this chat.".into())
        } else {
            None
        };
        if let Some(text) = status {
            rows.push(ui::wrap(text).px(px(8.)).text_color(t.dim).into_any_element());
        }
        if self.press.sending {
            rows.push(
                ui::wrap("Waiting for the change. You can close this panel.")
                    .px(px(8.))
                    .text_color(t.dim)
                    .into_any_element(),
            );
        }
        if let Some(error) = self.press.error.clone() {
            rows.push(ui::wrap(error).px(px(8.)).text_color(t.bad).into_any_element());
        }
        if let Some(sw) = s.model_switch.clone() {
            let interrupted = sw.state == "interrupted";
            let (m1, sid1) = (s.machine.clone(), s.sid.clone());
            let (m2, sid2) = (s.machine.clone(), s.sid.clone());
            let mut box_el = div()
                .mx(px(4.))
                .mb(px(4.))
                .p(px(8.))
                .rounded(px(ui::R_ITEM))
                .bg(t.panel2)
                .border_1()
                .border_color(if interrupted { t.cold } else { t.line2 })
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(ui::wrap(sw.note.clone()).text_size(crate::ui::font(12.)).text_color(if interrupted {
                    t.cold
                } else {
                    t.dim
                }));
            if interrupted {
                box_el = box_el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            ui::line_btn(t, "ms-finish-interrupted", 26.)
                                .px(px(8.))
                                .text_size(crate::ui::font(12.))
                                .aria_label("Finish switch")
                                .child("Finish switch")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.recover(m1.clone(), sid1.clone(), "finish", cx);
                                })),
                        )
                        .child(
                            ui::ghost(t, "ms-dismiss-interrupted", Some("Dismiss"), None)
                                .h(crate::ui::font(26.))
                                .text_size(crate::ui::font(12.))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.recover(m2.clone(), sid2.clone(), "dismiss", cx);
                                })),
                        ),
                );
            }
            rows.push(box_el.into_any_element());
        }
        // "Next message only" works across ACP, Claude, and Codex chats when advertised (#176).
        let once = app.snap.supports_model_once(s);
        let asking = s.status.as_deref() == Some("waiting") && !now.is_acp();
        if working || asking || once {
            let mut timing = div().flex().flex_wrap().gap(px(4.)).mt(px(6.));
            let now_label = if asking { "Drop question and switch now" } else { "Stop reply now" };
            for (id, label) in [("idle", "After reply"), ("now", now_label), ("once", "Next message only")] {
                if (id == "once" && !once) || (id == "now" && !working && !asking) {
                    continue;
                }
                let on = id == self.press.timing();
                timing = timing.child(
                    ui::ghost(t, id, Some(label), None)
                        .aria_label(label)
                        .track_focus(&self.stop(cx))
                        .when(on, |b| b.bg(t.press))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.press.sending {
                                this.press.now = id == "now";
                                this.press.next_only = id == "once";
                                this.press.error = None;
                                cx.notify();
                            }
                        })),
                );
            }
            rows.push(timing.into_any_element());
            if asking && self.press.now {
                rows.push(
                    ui::wrap("Switching now restarts the chat and drops the open question.")
                        .px(px(8.))
                        .text_size(crate::ui::font(12.))
                        .text_color(t.need)
                        .into_any_element(),
                );
            }
        }
        if !now.is_acp() {
            let cost = reread_cost(s.cost_line(AppState::now()), s.ctx);
            rows.push(ui::wrap(cost).px(px(8.)).text_size(crate::ui::font(12.)).text_color(t.dim).into_any_element());
        }
        for g in groups {
            let (name, runs) = self.whose(g.agent, cx);
            // (Claude's own models need nothing new on the computer)
            let relaunches = g.same && matches!(g.agent, Agent::Claude | Agent::Silk);
            let why = g.why.clone().or_else(|| old.clone().filter(|_| !relaunches));
            let word = if why.is_some() { "" } else { keeps(&g) };
            rows.push(
                div()
                    .mt(px(10.))
                    .px(px(8.))
                    .h(crate::ui::font(24.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(au::outline_mark(t, runs.clone(), 15., t.dim))
                    .child(
                        div()
                            .text_size(crate::ui::font(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink2)
                            .child(name.clone()),
                    )
                    .child(
                        div().flex_1().min_w_0().children(
                            (g.accounts.len() > 1 && why.is_none())
                                .then(|| self.account_pick(t, &g, &self.pick, Some(rows.len()), cx)),
                        ),
                    )
                    .child(
                        div()
                            .text_size(crate::ui::font(12.))
                            .text_color(if g.same { t.warm } else { t.dim })
                            .child(word),
                    )
                    .into_any_element(),
            );
            if let Some(why) = why {
                let agent = g.agent;
                rows.push(
                    div()
                        .pl(px(31.))
                        .pr(px(8.))
                        .min_h(crate::ui::font(30.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            ui::wrap(why)
                                .flex_1()
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.35))
                                .text_color(t.dim),
                        )
                        .when_some(g.fix, |d, f| {
                            d.child(
                                ui::line_btn(t, SharedString::from(format!("ms-fix-{}", agent.key())), 26.)
                                    .role(Role::Button)
                                    .aria_label(format!("{} {name}", f.label()))
                                    .track_focus(&self.stop_in(rows.len(), cx))
                                    .child(f.label())
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.fix(agent, f, window, cx)
                                    })),
                            )
                        })
                        .into_any_element(),
                );
                continue;
            }
            if let Some(w) = g.login().and_then(|a| a.spent.as_ref().map(|w| format!("{}: {w}", a.name))) {
                let w = ui::line(w).text_size(crate::ui::font(12.)).text_color(t.bad);
                rows.push(div().pl(px(31.)).pb(px(2.)).child(w).into_any_element());
            }
            if g.loading {
                let w = ui::line("Loading").text_size(crate::ui::font(12.5)).text_color(t.dim);
                rows.push(div().h(crate::ui::font(30.)).pl(px(31.)).flex().items_center().child(w).into_any_element());
                continue;
            }
            if let Some(d) = self.only_default(t, &g, Some(rows.len()), cx) {
                rows.push(d.pl(px(31.)).pr(px(8.)).py(px(3.)).into_any_element());
            }
            // Every button shares one provider list, including the models hidden under More.
            let g = std::rc::Rc::new(g);
            let selected = g.next(s).filter(|_| g.same);
            if g.same {
                let note = match g.agent {
                    Agent::OpenCode | Agent::Copilot => {
                        Some("Switchboard can’t change effort or permission mode for this agent.")
                    }
                    Agent::Antigravity => Some("Switchboard can’t change permission mode for this agent."),
                    Agent::Codex => Some("Use Terminal to answer Codex questions and permission requests."),
                    _ => None,
                };
                if let Some(text) = note {
                    rows.push(
                        ui::wrap(text).pl(px(31.)).text_size(crate::ui::font(12.)).text_color(t.dim).into_any_element(),
                    );
                }
                if !matches!(g.agent, Agent::OpenCode | Agent::Copilot)
                    && selected.is_some_and(|m| !m.id.is_empty() && m.efforts.is_empty())
                {
                    rows.push(
                        ui::wrap("No effort choices were reported for this model.")
                            .pl(px(31.))
                            .text_size(crate::ui::font(12.))
                            .text_color(t.dim)
                            .into_any_element(),
                    );
                }
            }
            let next = selected.filter(|m| !m.efforts.is_empty()).map(|m| &m.id);
            let open = self.more.contains(&g.agent);
            for (i, m) in
                g.models.iter().enumerate().filter(|(_, m)| open || !m.more || selected.is_some_and(|n| n.id == m.id))
            {
                let on = selected.is_some_and(|n| n.id == m.id);
                // (picked, and nothing was written to it since)
                let soon = on && g.agent.is_acp() && !handover::is_running(m, &s.model);
                let id = SharedString::from(format!("ms-{}-{i}", g.agent.key()));
                let row = model_button(t, id.clone(), &m.name, on, soon).pl(px(31.)).aria_label(match on {
                    true if soon => format!("{}, {name}. Next message", m.name),
                    true if s.model.trim().is_empty() || s.model == sb_core::fmt::model("") => {
                        format!("{}, {name}. Selected model", m.name)
                    }
                    true => format!("{}, {name}. Current model", m.name),
                    false => format!("{}, {name}. {word}", m.name),
                });
                let g2 = g.clone();
                let row = if self.press.sending && !on {
                    row.opacity(ui::OFF)
                } else {
                    ui::focusable_flat(row, t).cursor_pointer().on_click(
                        cx.listener(move |this, _: &ClickEvent, window, cx| this.pick(&g2, &g2.models[i], window, cx)),
                    )
                };
                let at = self.stop_in(rows.len(), cx);
                if on {
                    self.home.set(self.drawn.get() - 1);
                }
                let card = SharedString::from(format!("{id}-card"));
                rows.push(with_card_at(row, card, &m.name, runs.clone(), m.about.as_ref(), Some(at)));
                if next == Some(&m.id) {
                    let (n, cur) = (rows.len(), s.flags.effort.as_deref().unwrap_or_default());
                    let stop = || Some(self.stop_in(n, cx));
                    let off = self.press.sending;
                    let seg =
                        ui::effort_seg(t, cx, "ms-own-effort", &m.efforts, false, cur, off, stop, Self::own_effort);
                    let word = div().flex_none().text_size(crate::ui::font(12.5)).text_color(t.dim).child("Effort");
                    let row = div().pl(px(31.)).pr(px(8.)).py(px(3.)).flex().items_center().gap(px(10.));
                    rows.push(row.child(word).child(seg).into_any_element());
                } else if g.same && !m.efforts.is_empty() && !on {
                    let (agent, model) = (g.agent, m.id.clone());
                    let choices = effort_buttons(
                        t,
                        cx,
                        &id,
                        &m.name,
                        &m.efforts,
                        None,
                        self.press.sending,
                        || Some(self.stop_in(rows.len(), cx)),
                        move |this, effort, cx| this.go_on(agent, model.clone(), Some(effort), cx),
                    );
                    rows.push(choices.into_any_element());
                }
            }
            if g.models.iter().any(|m| m.more && selected.is_none_or(|n| n.id != m.id)) {
                let agent = g.agent;
                let word = if open { "Fewer models" } else { "More models" };
                rows.push(
                    ui::ghost(t, SharedString::from(format!("ms-more-{}", agent.key())), Some(word), None)
                        .role(Role::Button)
                        .aria_label(format!("{word}, {name}"))
                        .track_focus(&self.stop_in(rows.len(), cx))
                        .ml(px(25.))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.more.remove(&agent) {
                                this.more.insert(agent);
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        let app = self.app.read(cx);
        let subs = board::subs_of(&app.snap, AppState::now(), &app.hidden_set(), &s.key);
        let have = (!subs.is_empty()).then(|| {
            let (need, run, parked) = board::subs_count(subs.iter().copied(), AppState::now());
            let line = board::subs_line(subs.len(), need, run, parked);
            let row = div()
                .id("ms-subs")
                .role(Role::Button)
                .aria_label(line.clone())
                .h(crate::ui::font(32.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_ITEM))
                .child(ui::icon("list", 15., t.ink2))
                .child(ui::line(line).flex_1().text_size(crate::ui::font(13.5)).text_color(t.ink))
                .child(ui::icon("chev", 11., t.dim).flex_none());
            let key = s.key.clone();
            ui::focusable_flat(row, t)
                .track_focus(&self.stop(cx))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(|d| d.opacity(0.8))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let key = key.clone();
                    this.before = None;
                    this.close(window, cx);
                    this.app.update(cx, |_, cx| cx.emit(AppEvent::Subs(key)));
                }))
        });
        let sub = self.takes_subs(cx).then(|| {
            let row = div()
                .id("ms-sub")
                .role(Role::Button)
                .aria_label("Start a sub-chat. Runs alongside this chat and appears below it on the board")
                .px(px(8.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_ITEM))
                .child(ui::icon("plus", 15., t.ink2))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(crate::ui::font(13.5)).text_color(t.ink).child("Start a sub-chat"))
                        .child(
                            ui::wrap("Runs alongside this chat and appears below it on the board.")
                                .text_size(crate::ui::font(12.))
                                .text_color(t.dim),
                        ),
                );
            ui::focusable_flat(row, t)
                .track_focus(&self.stop(cx))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(|d| d.opacity(0.8))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.start_sub(window, cx)))
        });
        let line = || div().h(px(1.)).mx(px(8.)).bg(t.line);
        let head = div().p(px(8.)).pb_0().flex().flex_col().children(ties).child(current).child(line().mt(px(6.)));
        let upgrade = (sub.is_none() && self.session(cx).is_some()).then(|| {
            ui::wrap("Update Switchboard on this computer and at home to start sub-chats.")
                .text_size(crate::ui::font(12.))
                .text_color(t.dim)
        });
        let foot = have.is_some() || sub.is_some() || upgrade.is_some();
        let foot = foot.then(|| {
            div().px(px(8.)).pb(px(8.)).child(line().mb(px(8.))).children(have).children(sub).children(upgrade)
        });
        (head, rows, foot)
    }

    /// Which account a provider's models run on: its name, and a menu of the others.
    /// `row`: small, in that row of the list. None: on the page of a switch.
    fn account_pick(&self, t: &Theme, g: &Group, drop: &ui::Drop, row: Option<usize>, cx: &Context<Self>) -> Div {
        let id = SharedString::from(format!("ms-acct-{}", g.agent.key()));
        let agent = g.agent;
        let open = drop.is_open(&id);
        let name = g.login().map(|a| a.name.clone()).unwrap_or_default();
        let toggle = {
            let id = id.clone();
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                match &mut this.step {
                    Step::Hand(h) => h.pick.toggle(&id),
                    Step::Sub(s) => s.pick.toggle(&id),
                    _ => this.pick.toggle(&id),
                }
                cx.notify();
            })
        };
        let said = format!("{} account, {name}", self.whose(agent, cx).0);
        let trigger = if let Some(row) = row {
            ui::ghost(t, id.clone(), None, None)
                .track_focus(&self.stop_in(row, cx))
                .child(ui::line(name))
                .child(ui::icon(if open { "up" } else { "down" }, 9., t.dim))
                .role(Role::Button)
                .aria_label(said)
                .aria_expanded(open)
                .on_click(toggle)
        } else {
            ui::dropdown(t, id.clone(), None, name, open)
                .role(Role::Button)
                .aria_label(said)
                .aria_expanded(open)
                .on_click(toggle)
        };
        // (on the page of a switch, the chat's own account would be no switch at all)
        let own = self.session(cx).filter(|_| g.own);
        let own = own
            .map(|s| s.account.clone().unwrap_or_else(|| "default".into()))
            .filter(|_| matches!(self.step, Step::Hand(_)));
        let menu = open.then(|| {
            let rows = g.accounts.iter().filter(|a| Some(&a.id) != own.as_ref());
            let items = rows.map(|a| {
                let id = a.id.clone();
                ui::DropItem {
                    label: a.name.clone().into(),
                    on: g.account.as_ref() == Some(&a.id),
                    off: false,
                    sub: a.spent.clone().map(Into::into),
                    fold: None,
                    about: None,
                    icon: None,
                    pick: Box::new(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.use_account(agent, id.clone(), cx)),
                    ),
                }
            });
            let shut = cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                match &mut this.step {
                    Step::Hand(h) => h.pick.close_out(),
                    Step::Sub(s) => s.pick.close_out(),
                    _ => this.pick.close_out(),
                }
                cx.notify();
            });
            ui::drop_menu(t, &id, items.collect(), Some(&drop.scroll), shut)
        });
        div().relative().flex().child(trigger).children(menu)
    }

    /// A label over a box to write in.
    fn boxed(&self, t: &Theme, label: &'static str, f: &Entity<TextareaState>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .text_size(crate::ui::font(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink2)
                    .child(label),
            )
            .child(
                div()
                    .id(label)
                    .role(Role::Group)
                    .aria_label(label)
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.bg)
                    .text_size(crate::ui::font(13.))
                    .line_height(relative(1.45))
                    .text_color(t.ink)
                    .child(gpui_base::Textarea::new(f)),
            )
    }

    /// Why a provider has only its default to pick. `row`: in that row of the list.
    fn only_default(&self, t: &Theme, g: &Group, row: Option<usize>, cx: &Context<Self>) -> Option<Div> {
        let note = g.note.clone()?;
        let again = g.failed.then(|| {
            let b = ui::line_btn(t, SharedString::from(format!("ms-read-{}", g.agent.key())), 26.);
            let b = match row {
                Some(r) => b.track_focus(&self.stop_in(r, cx)),
                None => b,
            };
            b.role(Role::Button)
                .aria_label(format!("Reload {} models", self.whose(g.agent, cx).0))
                .child("Reload models")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.again(cx)))
        });
        let say =
            ui::wrap(note).flex_1().text_size(crate::ui::font(12.5)).line_height(relative(1.35)).text_color(t.dim);
        Some(div().flex().items_center().gap(px(10.)).child(say).children(again))
    }

    /// The efforts of the model on this page, under the word `label`.
    fn effort_row(&self, t: &Theme, label: Div, cx: &Context<Self>) -> Option<Div> {
        let levels = self.efforts(cx);
        let seg = |cx| {
            let off = self.press.sending;
            ui::effort_seg(t, cx, "ms-effort", &levels, true, self.picked_effort(), off, || None, Self::use_effort)
        };
        (!levels.is_empty()).then(|| div().flex().items_center().gap(px(10.)).child(label).child(seg(cx)))
    }

    /// The foot of a step: what stands in the way, and the one button.
    fn foot(
        &self,
        t: &Theme,
        label: String,
        ready: bool,
        wait: Option<&'static str>,
        go: fn(&mut Self, bool, bool, &mut Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let step = match &self.step {
            Step::Hand(h) => h.agent,
            Step::Sub(s) => s.agent,
            _ => Agent::Claude,
        };
        let (who, _) = self.whose(step, cx);
        let on = self.session(cx).map(|s| s.machine_label.clone()).unwrap_or_default();
        let ask = self.press.trust.as_ref().map(|(f, own)| match step {
            a if Agent::ACP.contains(&a) => {
                format!("Allow {who} to work in {f}? {}", crate::trust::acp_says(a, &on, own.as_deref()))
            }
            _ => format!("Allow {who} to read and change files and run commands in {f}?"),
        });
        let trust = ask.is_some();
        let say = |text: String, ink| {
            crate::trust::lines(&text).text_size(crate::ui::font(12.5)).line_height(relative(1.4)).text_color(ink)
        };
        let word = match (self.press.sending, trust) {
            (true, _) => "Checking folder access".to_string(),
            (_, true) => "Allow access and continue".to_string(),
            _ => label,
        };
        let b = ui::primary_btn(t, "ms-go", 34.).px(px(16.)).role(Role::Button).aria_label(word.clone()).child(word);
        let b = if self.press.sending || !ready {
            b.opacity(ui::OFF)
        } else {
            b.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| go(this, trust, false, window, cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(ask.map(|a| say(a, t.ink)))
            .children(self.press.error.clone().map(|e| say(e, t.bad)))
            .children(self.press.other.clone().map(|k| {
                div().flex().child(
                    ui::line_btn(t, "ms-other", 30.)
                        .role(Role::Button)
                        .aria_label("Open the new chat")
                        .px(px(12.))
                        .child("Open the new chat")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.go(k.clone(), window, cx))),
                )
            }))
            .children(wait.filter(|_| !self.press.sending).map(|w| {
                div().flex().flex_col().items_start().child(say(w.to_string(), t.dim)).children(ready.then(|| {
                    ui::ghost(t, "ms-now", Some("Stop this reply and start the new chat"), None)
                        .role(Role::Button)
                        .aria_label("Stop this reply and start the new chat")
                        .ml(px(-6.))
                        .underline()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            go(this, trust, true, window, cx);
                        }))
                }))
            }))
            .child(div().flex().justify_end().child(b))
    }

    fn hand_step(&self, t: &Theme, h: &Hand, cx: &Context<Self>) -> Div {
        let small = |text: String| {
            ui::wrap(text).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.ink2)
        };
        let group = self.groups(cx).into_iter().find(|g| g.agent == h.agent);
        let only = group.as_ref().filter(|_| h.model.is_none()).and_then(|g| self.only_default(t, g, None, cx));
        let group = group.filter(|g| g.accounts.len() > 1);
        let spent = group.as_ref().and_then(|g| g.login()?.spent.clone());
        let bold = |w: &'static str| {
            div().text_size(crate::ui::font(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink2).child(w)
        };
        let body = match &h.view {
            None => div().h(px(60.)).flex().items_center().child(small("Preparing the handoff".into())),
            Some(Err(why)) => {
                div().flex().flex_col().items_start().gap(px(8.)).child(small(why.clone()).text_color(t.bad)).child(
                    ui::line_btn(t, "ms-again", 30.)
                        .role(Role::Button)
                        .aria_label("Try again")
                        .child("Try again")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.look(window, cx))),
                )
            }
            Some(Ok(p)) => {
                let list = |head: &'static str, points: &[String]| {
                    (!points.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(crate::ui::font(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink2)
                                    .child(head),
                            )
                            .children(points.iter().map(|p| small(p.clone()).text_color(t.dim)))
                    })
                };
                let picked = h.mode.as_deref().unwrap_or("summary");
                let whole = picked == "whole";
                let choices_ui = (!p.choices.is_empty()).then(|| {
                    div().flex().flex_col().gap(px(6.)).children(p.choices.iter().enumerate().map(|(i, ch)| {
                        let on = ch.available && ch.mode == picked;
                        let mode_val = ch.mode.clone();
                        let card = div()
                            .id(SharedString::from(format!("ms-mode-{i}")))
                            .role(gpui::Role::RadioButton)
                            .aria_selected(on)
                            .aria_label(ch.label.clone())
                            .p(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .border_1()
                            .border_color(if on { t.accent } else { t.line2 })
                            .bg(if on { t.bg } else { t.panel2 })
                            .when(!ch.available, |d| d.opacity(ui::OFF))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(crate::ui::font(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink)
                                            .child(ch.label.clone()),
                                    )
                                    .when(p.recommended_mode() == Some(ch.mode.as_str()), |d| {
                                        d.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(99.))
                                                .bg(t.accent.alpha(0.16))
                                                .text_size(crate::ui::font(11.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.accent)
                                                .child("Recommended"),
                                        )
                                    })
                                    .child(div().flex_1())
                                    .when(on, |d| d.child(ui::icon("check", 13., t.accent))),
                            )
                            .child(
                                ui::wrap(ch.line.clone())
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.35))
                                    .text_color(t.dim),
                            )
                            .children(ch.reason.as_ref().filter(|_| !ch.available).map(|why| {
                                ui::wrap(why.clone())
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.35))
                                    .text_color(t.bad)
                            }));
                        if ch.available && !self.press.sending {
                            card.cursor_pointer().on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| this.use_mode(mode_val.clone(), cx)),
                            )
                        } else {
                            card
                        }
                    }))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(group.map(|g| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(crate::ui::font(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink2)
                                    .child("Account"),
                            )
                            .child(self.account_pick(t, &g, &h.pick, None, cx))
                            .children(spent.map(|w| ui::line(w).flex_1().text_size(crate::ui::font(12.)).text_color(t.bad)))
                    }))
                    .children(only)
                    .children(self.effort_row(t, bold("Effort"), cx))
                    .children(choices_ui)
                    .when(p.choices.is_empty(), |d| d.child(small(p.line(&h.name))))
                    .when(!whole, |d| d.child(self.boxed(t, "Handoff note", &h.note)))
                    .children(self.say.as_ref().map(|f| self.boxed(t, "What to do next", f)))
                    .children(list("What the new chat won't have", &p.lost))
                    .children(list("What the new chat receives", &p.carries))
                    .child(
                        small(
                            "Your original chat stays in History. Its current reply may stop if you switch immediately. You can return to it later."
                                .into(),
                        )
                        .text_color(t.dim),
                    )
            }
        };
        div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(self.head(t, Some(h.agent), format!("Continue with {} in a new chat", h.name), cx).ml(px(-6.)))
            .child(body)
    }

    fn sub_step(&self, t: &Theme, sub: &Sub, cx: &Context<Self>) -> Div {
        let Some(s) = self.session(cx) else { return div() };
        let open = sub.pick.is_open("ms-sub-model");
        let menu = open.then(|| {
            let mut items = Vec::new();
            for g in self.groups(cx).into_iter().filter(|g| g.why.is_none()) {
                let (who, runs) = self.whose(g.agent, cx);
                for m in g.models.iter().filter(|m| !m.more) {
                    let id = Some(m.id.clone()).filter(|v| !v.is_empty());
                    let (agent, name) = (g.agent, m.name.clone());
                    items.push(ui::DropItem {
                        label: m.name.clone().into(),
                        on: sub.agent == g.agent && sub.model == id,
                        off: false,
                        sub: Some(match g.login().filter(|_| g.accounts.len() > 1) {
                            Some(a) => format!("{who}, {}", a.name).into(),
                            None => who.clone().into(),
                        }),
                        fold: None,
                        about: m.about.clone().map(|a| (runs.clone(), a)),
                        icon: crate::provider_icons::maker(&m.name, t.dark, 14.),
                        pick: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Step::Sub(s) = &mut this.step {
                                s.pick.close();
                                if !this.press.sending {
                                    (s.agent, s.model, s.name) = (agent, id.clone(), name.clone());
                                    this.press = Press::new();
                                }
                            }
                            cx.notify();
                        })),
                    });
                }
            }
            let shut = cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                if let Step::Sub(s) = &mut this.step {
                    s.pick.close_out();
                }
                cx.notify();
            });
            ui::drop_menu(t, "ms-sub-model", items, Some(&sub.pick.scroll), shut)
        });
        let model = if sub.model.is_some() { sub.name.clone() } else { self.whose(sub.agent, cx).0 };
        let said = format!("Model: {model}, {}", self.whose(sub.agent, cx).0);
        let trigger = ui::dropdown(t, "ms-sub-model", None, model, open)
            .role(Role::Button)
            .aria_label(said)
            .aria_expanded(open)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Step::Sub(s) = &mut this.step {
                    s.pick.toggle("ms-sub-model");
                }
                cx.notify();
            }));
        let place = format!("Runs on {} in {}.", s.machine_label, s.folder);
        // (under a chat paid per use also a single account: both can have a model of the same name)
        let sure = handover::agent_of(s, &self.app.read(cx).accounts()) != Agent::Silk
            && self.app.read(cx).snap.machine(&s.machine).is_some_and(|m| handover::is_known(m, s));
        let least = if sure { 1 } else { 0 };
        let group = self.groups(cx).into_iter().find(|g| g.agent == sub.agent);
        let only = group.as_ref().filter(|_| sub.model.is_none()).and_then(|g| self.only_default(t, g, None, cx));
        let group = group.filter(|g| g.accounts.len() > least);
        let spent = group.as_ref().and_then(|g| g.login()?.spent.clone());
        // (as wide as the longer one, so the two boxes line up)
        let word = |w: &'static str| {
            let d = div().w(px(56.)).flex_none().text_size(crate::ui::font(12.5));
            d.font_weight(FontWeight::SEMIBOLD).text_color(t.ink2).child(w)
        };
        div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.head(t, None, "Start a sub-chat".into(), cx).ml(px(-6.)))
            .children(self.say.as_ref().map(|f| self.boxed(t, "Task for the sub-chat", f)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(word("Model"))
                    .child(div().relative().flex_none().child(trigger).children(menu)),
            )
            .children(only)
            .children(self.effort_row(t, word("Effort"), cx))
            .children(group.map(|g| {
                let pick = self.account_pick(t, &g, &sub.pick, None, cx);
                let row = div().flex().items_center().gap(px(10.)).child(word("Account")).child(pick);
                row.children(spent.map(|w| ui::line(w).flex_1().text_size(crate::ui::font(12.)).text_color(t.bad)))
            }))
            .child(
                ui::wrap(format!(
                    "{place} The sub-chat starts with your task in the same folder. It doesn't receive this chat's conversation. It can read files and instructions available to the selected agent."
                ))
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.45))
                    .text_color(t.dim),
            )
    }

    fn command_step(&self, t: &Theme, command: &str, why: &str, cx: &Context<Self>) -> Div {
        let copy = command.to_string();
        div()
            .p(px(14.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .child(self.head(t, None, "Change the model in the chat's terminal".into(), cx).ml(px(-6.)))
            .child(
                ui::wrap(why.to_string())
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.45))
                    .text_color(t.ink2),
            )
            .child(
                ui::wrap(command.to_string())
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.bg)
                    .font_family(NUM)
                    .text_size(crate::ui::font(12.))
                    .text_color(t.ink),
            )
            .child(
                ui::line_btn(t, "ms-copy", 30.)
                    .role(Role::Button)
                    .aria_label("Copy command")
                    .child(ui::icon("copy", 12., t.dim))
                    .child("Copy command")
                    .on_click(move |_: &ClickEvent, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))
                    }),
            )
    }

    fn panel(&self, win_h: f32, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let (s, now) = (self.session(cx), AppState::now());
        let working = s.is_some_and(|s| s.working(now));
        // (what the server asks about another chat is no question of this one)
        let asks = self.asks(cx, now);
        let unlisted = self.lists_it(cx).err();
        // the button stays in sight, however long the note is
        let foot = match &self.step {
            Step::Hand(h) if matches!(h.view, Some(Ok(_))) => Some(self.foot(
                &t,
                format!("Start new chat with {}", h.name),
                !asks && unlisted.is_none(),
                if unlisted.is_some() {
                    None
                } else if asks {
                    Some("Answer the current question before switching.")
                } else {
                    working.then_some("The new chat will start after this reply finishes.")
                },
                |this, trust, now, window, cx| this.send_hand(trust, now, window, cx),
                cx,
            )),
            Step::Sub(_) => Some(self.foot(
                &t,
                "Start sub-chat".into(),
                !self.said(cx).is_empty() && unlisted.is_none(),
                None,
                |this, trust, _, window, cx| this.send_sub(trust, window, cx),
                cx,
            )),
            _ => None,
        };
        // (nothing to scroll in the sub-chat's step, and its model list has to reach past the panel)
        let scrolls = !matches!(self.step, Step::Sub(_));
        let (mut head, mut sub) = (None, None);
        let body = match &self.step {
            Step::List => {
                let (top, rows, last) = self.list(&t, cx);
                (head, sub) = (Some(top), last);
                rows
            }
            Step::Hand(h) => vec![self.hand_step(&t, h, cx).into_any_element()],
            Step::Sub(s) => vec![self.sub_step(&t, s, cx).into_any_element()],
            Step::Command { command, why } => vec![self.command_step(&t, command, why, cx).into_any_element()],
        };
        let mut shadow = t.drop();
        shadow.push(Theme::ring(t.line2));
        let list = matches!(self.step, Step::List);
        let panel =
            div()
                .id("ms-panel")
                .role(Role::Dialog)
                .aria_label("Models and sub-chats")
                .track_focus(&self.focus)
                .key_context("Board ModelSwitch")
                .on_action(cx.listener(|this, _: &crate::view::Next, window, cx| this.step_to(1, window, cx)))
                .on_action(cx.listener(|this, _: &crate::view::Prev, window, cx| this.step_to(-1, window, cx)))
                .on_action(cx.listener(|this, _: &crate::view::FocusNext, window, cx| {
                    if this.on_list() { this.step_to(1, window, cx) } else { window.focus_next(cx) }
                }))
                .on_action(cx.listener(|this, _: &crate::view::FocusPrev, window, cx| {
                    if this.on_list() { this.step_to(-1, window, cx) } else { window.focus_prev(cx) }
                }))
                .on_action(cx.listener(|this, _: &crate::view::StartNew, window, cx| match &this.step {
                    Step::Hand(h) if matches!(h.view, Some(Ok(_))) => {
                        this.send_hand(this.press.trust.is_some(), false, window, cx)
                    }
                    Step::Sub(_) => this.send_sub(this.press.trust.is_some(), window, cx),
                    _ => {}
                }))
                .on_action(cx.listener(|this, _: &crate::view::Escape, window, cx| this.back(window, cx)))
                .w(px(W))
                .max_h(px((win_h - 100.).clamp(200., MAX_H)))
                .flex()
                .flex_col()
                .rounded(px(ui::R_POP))
                .bg(t.panel2)
                .shadow(shadow)
                .occlude()
                // a click outside closes the list, but never throws away something typed
                .when(list, |d| {
                    d.on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                        this.shut = Some(std::time::Instant::now());
                        this.close(window, cx)
                    }))
                })
                .children(head.map(|d| d.flex_none()))
                .child(
                    div()
                        .id("ms-body")
                        .when(list, |d| d.px(px(8.)).pb(px(8.)))
                        .flex_shrink(1.)
                        .min_h_0()
                        .when(scrolls, |d| d.overflow_y_scroll().track_scroll(&self.scroll))
                        .children(body),
                )
                .children(sub.map(|d| d.flex_none()))
                .children(unlisted.map(|(w, again)| {
                    div()
                        .flex_none()
                        .px(px(14.))
                        .pt(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::wrap(w).flex_1().text_size(crate::ui::font(12.5)).text_color(t.ink2))
                        .when(again, |d| {
                            d.child(
                                ui::line_btn(&t, "ms-lists", 26.)
                                    .role(Role::Button)
                                    .aria_label("Try again")
                                    .child("Try again")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.again(cx))),
                            )
                        })
                }))
                .children(foot.map(|f| {
                    let f = f.flex_none().px(px(14.)).pb(px(14.));
                    if scrolls { f.pt(px(10.)).border_t_1().border_color(t.line) } else { f }
                }));
        let place = gpui::anchored()
            .anchor(Anchor::TopRight)
            .offset(gpui::point(px(0.), px(6.)))
            .snap_to_window_with_margin(px(8.))
            .child(panel);
        div().absolute().top_full().right_0().child(gpui::deferred(place).with_priority(1)).into_any_element()
    }
}

/// Where the answer to a press went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Landed {
    /// To the page it was pressed on, which still shows.
    Here,
    /// To that page's draft: it's there when the panel opens again.
    Left,
    /// Nowhere: the tab or its window is gone.
    Gone,
}

/// Tells the panel what came of a press, when it's still there.
fn answered(
    me: &gpui::WeakEntity<ModelSwitch>,
    win: gpui::AnyWindowHandle,
    page: (String, Kind),
    once: &str,
    res: Result<(), CoreError>,
    cx: &mut App,
) -> Landed {
    win.update(cx, |_, window, cx| me.update(cx, |s, cx| s.landed(page, once, res, window, cx)).unwrap_or(Landed::Gone))
        .unwrap_or(Landed::Gone)
}

/// A failure in a notice, away from the page that could show the question.
fn told(e: &CoreError, at: Landed) -> String {
    let (first, then) = match e {
        CoreError::Trust { folder_shown, .. } => (
            format!("Permission is needed to work in {folder_shown}."),
            "Reopen Models and sub-chats to review the request.",
        ),
        e => (e.to_string(), "Your draft is still in the panel. Reopen it to review or retry."),
    };
    if at == Landed::Left { format!("{first} {then}") } else { first }
}

fn too_long(say: &str, note: Option<&str>) -> Option<String> {
    let over = |v: &str, max: usize| v.chars().count() > max;
    if over(say, handover::SAY_MAX) {
        Some("Shorten your message to 18,000 characters or fewer.".into())
    } else if note.is_some_and(|n| over(n, handover::NOTE_MAX)) {
        Some("Shorten the handoff note to 100,000 characters or fewer.".into())
    } else {
        None
    }
}

impl Render for ModelSwitch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.bar.unwrap_or_else(|| Theme::get(cx));
        let win_h = f32::from(window.viewport_size().height);
        let Some(s) = self.session(cx) else {
            return div().when(self.key.is_some() && !self.tight, |d| {
                d.text_size(crate::ui::font(12.)).text_color(t.dim).child("Models need a chat on the board.")
            });
        };
        let app = self.app.read(cx);
        let runs = app.runs(s);
        let name = handover::model_name(s, &runs, &app.accounts());
        let tip = format!("Runs on {}. Change the model or agent, or start a sub-chat", runs.name());
        let busy = self.key.as_ref().is_some_and(|k| app.busy.contains(&format!("{k}:relaunch")));
        if self.open
            && self.press.sending
            && !self.press.recovering
            && matches!(self.step, Step::List)
            && !busy
            && self.relaunched.is_none()
            && self.waiting_job.is_none()
        {
            // The job is done. A refusal leaves the panel open with the reason.
            (self.open, self.press.sending) = (false, false);
        }
        let up = self.ties(cx).into_iter().find_map(|(w, name, k)| Some((w, name, k?))).filter(|_| !self.tight);
        let hover = t.hover;
        let open = self.open;
        let button = ui::focusable(div().id("ms-open"), &t)
            .flex_none()
            .h(crate::ui::font(26.))
            .px(px(9.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(t.line2)
            .bg(if open { t.press } else { t.panel2 })
            .text_size(crate::ui::font(13.))
            .text_color(t.ink)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(format!("Model: {name}. Change the model or agent, or start a sub-chat"))
            .aria_expanded(open)
            .hover(move |s| s.bg(hover))
            .active(|d| d.opacity(0.8))
            .child(au::outline_mark(&t, runs, 15., t.ink2))
            .child(ui::line(name).max_w(px(if window.viewport_size().width <= px(crate::foryou::TIGHT) {
                96.
            } else {
                170.
            })))
            .child(ui::icon(if open { "up" } else { "down" }, 10., t.dim))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(!open, |d| d.tooltip(ui::tip_text(tip)))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let just = this.shut.take().is_some_and(|at| at.elapsed().as_millis() < 400);
                if this.open {
                    this.close(window, cx)
                } else if !just {
                    this.show(window, cx)
                }
            }));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .children(up.map(|(word, name, k)| {
                ui::ghost(&t, "ms-up", None, Some("back"))
                    .role(Role::Button)
                    .aria_label(format!("{word} {name}"))
                    .max_w(px(220.))
                    .tooltip(ui::tip_text(format!("{word} {name}")))
                    .child(ui::line(name))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.go(k.clone(), window, cx)))
            }))
            .child(div().relative().child(button).when(open, |d| d.child(self.panel(win_h, cx))))
    }
}

/// The start box and the chat panel use the same model and effort controls.
pub(crate) fn model_button(t: &Theme, id: SharedString, label: &str, on: bool, soon: bool) -> gpui::Stateful<Div> {
    let hover = t.hover;
    ui::focusable_flat(div().id(id), t)
        .min_h(crate::ui::font(30.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(ui::R_ITEM))
        .text_size(crate::ui::font(13.5))
        .text_color(t.ink)
        .role(Role::Button)
        .aria_label(label.to_string())
        .aria_selected(on)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(|d| d.opacity(0.8))
        .children(crate::provider_icons::maker(label, t.dark, 14.))
        .child(ui::wrap(label.to_string()).flex_1().min_w_0().when(on, |d| d.font_weight(FontWeight::SEMIBOLD)))
        .when(soon, |d| d.child(ui::line("Next message").text_size(crate::ui::font(12.)).text_color(t.dim)))
        .when(on, |d| d.child(ui::icon("check", 13., t.accent)))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn effort_buttons<V: 'static>(
    t: &Theme,
    cx: &Context<V>,
    id: &str,
    name: &str,
    levels: &[String],
    current: Option<&str>,
    off: bool,
    stop: impl Fn() -> Option<FocusHandle>,
    choose: impl Fn(&mut V, String, &mut Context<V>) + Clone + 'static,
) -> Div {
    let mut choices = div().flex().flex_wrap().gap(px(3.)).pl(px(31.)).pr(px(8.));
    for e in levels {
        let word = sb_core::actions::effort_word(e);
        let (effort, pick) = (e.clone(), choose.clone());
        let button = ui::ghost(t, SharedString::from(format!("{id}-effort-{e}")), Some(&word), None)
            .role(Role::Button)
            .aria_label(format!("{name} with {word} effort"))
            .aria_selected(current == Some(e.as_str()))
            .when(current == Some(e.as_str()), |d| d.bg(t.press))
            .when_some(stop(), |d, f| d.track_focus(&f));
        choices = choices.child(if off {
            button.opacity(ui::OFF)
        } else {
            button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| pick(this, effort.clone(), cx)))
        });
    }
    choices
}

/// What happens to the chat when a model of this group is picked.
fn keeps(g: &Group) -> &'static str {
    if !g.same {
        "Starts a new chat with a note"
    } else if g.agent.is_acp() {
        "No restart"
    } else {
        "Restarts this chat"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn interrupted_switch_replies_stay_on_their_own_page(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            let id = s.press.once.clone();
            s.press.sending = true;
            s.press.recovering = true;
            let _ = s.render(window, cx);
            assert!(s.open && s.press.sending);
            s.press.recovered(&id, Err(refused()));
            assert_eq!(s.press.error.as_deref(), Some("No."));
            assert!(!s.press.sending);
            s.start_sub(window, cx);
            s.press.sending = true;
            s.press.recovered(&id, Err(refused()));
            assert!(s.press.sending && s.press.error.is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_long_model_list_builds_every_row(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, _, cx| {
            with_agy(s, cx);
            let count = s.list(&Theme::dark(), cx).1.len();
            let rows: Vec<_> = (0..500).map(|i| serde_json::json!({"id": format!("gemini-{i}")})).collect();
            let models = serde_json::json!({"agent": "antigravity", "models": rows});
            s.got_list((Agent::Antigravity, String::new()), Some(serde_json::from_value(models).unwrap()));
            s.more.insert(Agent::Antigravity);
            assert_eq!(s.list(&Theme::dark(), cx).1.len(), count - 2 + 500);
        })
        .unwrap();
    }

    #[test]
    fn a_model_receipt_only_belongs_to_one_selection() {
        let mut press = Press::new();
        let mut req = HandoverRequest { model: Some("one".into()), ..Default::default() };
        assert!(press.bind(&req));
        assert!(press.bind(&req));
        req.model = Some("two".into());
        assert!(!press.bind(&req));
        assert!(press.error.is_some());
    }

    #[test]
    fn editing_a_sub_chat_after_a_timeout_never_replays_the_old_receipt() {
        let mut press = Press::new();
        let mut req = NewRequest { prompt: "First".into(), ..Default::default() };
        let original = press.once.clone();
        assert!(press.bind(&req));
        press.failed(CoreError::Timeout);
        assert!(press.bind(&req));
        assert_eq!(press.once, original);
        req.prompt = "Second".into();
        assert!(!press.bind(&req));
        assert_ne!(press.once, original);
    }

    #[test]
    fn timing_defaults_to_waiting_and_never_combines_stop_and_once() {
        let mut press = Press::new();
        assert_eq!(press.timing(), "idle");
        press.now = true;
        assert_eq!(press.timing(), "now");
        press.next_only = true;
        assert_eq!(press.timing(), "once");
    }

    /// The switch over one idle chat on Studio, with Codex signed in there and `more` on the chat's row.
    fn open(more: serde_json::Value, cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<ModelSwitch> {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let mut chat = serde_json::json!({"sid": "a1", "title": "Fix the search", "model": "claude-opus-5-5",
                "folder": "code/site", "status": "idle"});
            chat.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let raw = serde_json::json!({"features": ["sub_chats"], "machines": [{"name": "studio", "label": "Studio", "online": true,
                "features": ["codex", "handover", "sub_chats"], "sessions": [{"sid": "p1", "title": "The parent", "status": "idle"}, chat],
                "accounts": [{"id": "codex", "name": "Codex", "agent": "codex", "signed_in": true, "default": true}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        let w = cx.add_window(|_, cx| {
            let mut s = ModelSwitch::new(app, cx);
            s.set(Some("studio:a1"), None, false, cx);
            s
        });
        w.update(cx, |s, window, cx| s.show(window, cx)).unwrap();
        cx.run_until_parked(); // (no server here: the lists that were asked for have failed)
        w.update(cx, |s, _, _| {
            let claude = serde_json::json!({"models": [{"id": "haiku"}, {"id": "opus", "version": "claude-opus-5-5"}]});
            s.got_list((Agent::Claude, String::new()), Some(serde_json::from_value(claude).unwrap()));
            s.got_list((Agent::Codex, "codex".into()), Some(codex_list(&["gpt-6.3-astra", "gpt-6-luna"])))
        })
        .unwrap();
        w
    }

    fn codex_list(ids: &[&str]) -> ApiModels {
        let rows: Vec<_> = ids.iter().map(|id| serde_json::json!({"id": id})).collect();
        serde_json::from_value(serde_json::json!({"models": rows, "agent": "codex"})).unwrap()
    }

    fn to_codex(s: &mut ModelSwitch, window: &mut Window, cx: &mut Context<ModelSwitch>) {
        let g = s.groups(cx).into_iter().find(|g| g.agent == Agent::Codex).unwrap();
        let m = g.models[0].clone();
        s.pick(&g, &m, window, cx);
    }

    /// Antigravity on Studio, with what it lists: Neon thinks as hard as told, Helium doesn't ask.
    fn with_agy(s: &mut ModelSwitch, cx: &mut Context<ModelSwitch>) {
        s.app.update(cx, |a, _| {
            let m = a.snap.machines.iter_mut().find(|m| m.name == "studio").unwrap();
            m.features.push(handover::AGY_MODEL.into());
            m.antigravity =
                Some(serde_json::from_value(serde_json::json!({"state": "ok", "signed_in": true})).unwrap());
        });
        let l = serde_json::json!({"agent": "antigravity", "models": [
            {"id": "gemini-4-neon", "label": "Gemini 4 Neon", "efforts": ["low", "high"]},
            {"id": "gemini-helium", "label": "Gemini Helium", "efforts": []}]});
        s.got_list((Agent::Antigravity, String::new()), Some(serde_json::from_value(l).unwrap()));
    }

    fn agy_group(s: &ModelSwitch, cx: &App) -> Group {
        s.groups(cx).into_iter().find(|g| g.agent == Agent::Antigravity).unwrap()
    }

    #[gpui::test]
    fn the_effort_goes_along_when_the_model_has_it(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            with_agy(s, cx);
            let g = agy_group(s, cx);
            s.pick(&g, &g.models[0], window, cx);
            let ask = |s: &ModelSwitch, cx: &App| {
                let r = s.request(cx).unwrap();
                (r.model.unwrap(), r.effort)
            };
            assert_eq!(ask(s, cx), ("gemini-4-neon".into(), None));
            let once = s.press.once.clone();
            s.use_effort("low".into(), window, cx);
            assert_ne!(s.press.once, once, "another effort is another request");
            assert_eq!(ask(s, cx), ("gemini-4-neon".into(), Some("low".into())));
            // what was typed comes back with its effort, and on another model without
            typed(s, "Go on", window, cx);
            s.back(window, cx);
            s.pick(&g, &g.models[0], window, cx);
            assert_eq!(ask(s, cx).1.as_deref(), Some("low"));
            s.back(window, cx);
            s.pick(&g, &g.models[1], window, cx);
            assert_eq!(ask(s, cx), ("gemini-helium".into(), None));
            // on its way it stays as it was sent
            s.press.sending = true;
            s.use_effort("high".into(), window, cx);
            assert_eq!(s.picked_effort(), "");
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_sub_chat_takes_an_effort(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            with_agy(s, cx);
            s.start_sub(window, cx);
            typed(s, "Write the tests", window, cx);
            assert_eq!(s.sub_request(cx).unwrap().effort, None);
            let Step::Sub(sub) = &mut s.step else { panic!() };
            (sub.agent, sub.model) = (Agent::Antigravity, Some("gemini-4-neon".into()));
            s.use_effort("high".into(), window, cx);
            let r = s.sub_request(cx).unwrap();
            assert_eq!((r.model.as_deref(), r.effort.as_deref()), (Some("gemini-4-neon"), Some("high")));
        })
        .unwrap();
    }

    #[gpui::test]
    fn opencode_gets_its_own_model_and_no_effort(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            with_agy(s, cx);
            s.app.update(cx, |a, _| {
                let m = a.snap.machines.iter_mut().find(|m| m.name == "studio").unwrap();
                m.features.push(handover::OPENCODE_MODEL.into());
                m.opencode =
                    Some(serde_json::from_value(serde_json::json!({"state": "ok", "signed_in": true})).unwrap());
            });
            let l = serde_json::json!({"agent": "opencode", "models": [
                {"id": "opencode/big-pickle", "label": "Big Pickle", "efforts": ["low", "high"]}]});
            s.got_list((Agent::OpenCode, String::new()), Some(serde_json::from_value(l).unwrap()));
            let g = s.groups(cx).into_iter().find(|g| g.agent == Agent::OpenCode).unwrap();
            assert_eq!(g.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["opencode/big-pickle"]);
            s.pick(&g, &g.models[0], window, cx);
            s.use_effort("high".into(), window, cx);
            assert!(s.efforts(cx).is_empty() && s.effort(cx).is_none(), "the helper refuses one");
        })
        .unwrap();
    }

    #[gpui::test]
    fn an_antigravity_chat_takes_another_effort(cx: &mut gpui::TestAppContext) {
        let agy = serde_json::json!({"agent": "antigravity", "account": "antigravity", "model": "Gemini Helium",
            "flags": {"model": "gemini-4-neon", "effort": "low"}});
        let w = open(agy, cx);
        w.update(cx, |s, window, cx| {
            with_agy(s, cx);
            let chat = s.session(cx).cloned().unwrap();
            assert_eq!(agy_group(s, cx).next(&chat).unwrap().id, "gemini-4-neon", "what the next message goes to");
            // Neon counts from the next message: a click on it changes nothing, one on Helium takes it back
            let g = agy_group(s, cx);
            assert_eq!(g.models.iter().map(|m| g.is_on(m, &chat)).collect::<Vec<_>>(), [true, false]);
            s.pick(&g, &g.models[0], window, cx);
            assert!(!s.open && !s.press.sending);
            s.show(window, cx);
            s.pick(&g, &g.models[1], window, cx);
            assert!(s.press.sending && s.on_list());
            let body = &s.press.submitted.as_ref().unwrap().0;
            assert_eq!(body["model"], "gemini-helium");
            assert_eq!(body["same_only"], true);
            s.press = Press::new();
            s.own_effort("max".into(), window, cx);
            assert!(!s.press.sending, "one it doesn't have");
            s.own_effort("high".into(), window, cx);
            assert!(!s.press.sending);
            assert!(s.press.error.as_deref().unwrap().contains("already"));
            s.app.update(cx, |a, _| {
                a.busy.remove("studio:a1:relaunch");
            });
            s.own_effort("high".into(), window, cx);
            assert!(s.press.sending);
            let body = &s.press.submitted.as_ref().unwrap().0;
            assert_eq!(body["sid"], "a1");
            assert_eq!(body["machine"], "studio");
            assert_eq!(body["same_only"], true);
            assert_eq!(body["model"], "gemini-4-neon");
            assert_eq!(body["effort"], "high");
            // Once the helper reports the running model the pending override disappears.
            s.app.update(cx, |a, _| {
                let row = a.snap.machines[0].sessions.iter_mut().find(|r| r.sid == "a1").unwrap();
                row.model = "Gemini 4 Neon".into();
                row.flags.model = None;
                row.flags.effort = Some("high".into());
            });
            let updated = s.session(cx).unwrap();
            assert_eq!(updated.key, chat.key);
            assert_eq!(agy_group(s, cx).next(updated).unwrap().id, "gemini-4-neon");
        })
        .unwrap();
    }

    #[gpui::test]
    fn only_a_note_the_person_changed_goes_along(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            let Step::Hand(h) = &mut s.step else { panic!("another provider is a handover") };
            h.view = Some(Ok(Preview { note: "Goal: ship".into(), ..Default::default() }));
            let note = h.note.clone();
            note.update(cx, |n, cx| n.set_value("Goal: ship", window, cx));
            let req = s.request(cx).unwrap();
            assert_eq!((req.agent.as_str(), req.account.as_deref()), ("codex", Some("codex")));
            assert_eq!((req.note, req.when.as_deref(), req.preview), (None, Some("idle"), false));
            note.update(cx, |n, cx| n.set_value("Goal: ship it today", window, cx));
            assert_eq!(s.request(cx).unwrap().note.as_deref(), Some("Goal: ship it today"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn an_answer_that_got_lost_is_asked_for_again_not_made_twice(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            let first = s.press.once.clone();
            s.press.failed(CoreError::Timeout);
            assert_eq!(s.press.once, first, "nobody knows if it arrived: the same id");
            assert!(
                s.open && !s.press.sending && s.press.error.is_some() && matches!(s.step, Step::Hand(_)),
                "all still there"
            );
            s.press.failed(refused());
            assert_ne!(s.press.once, first, "refused: the next press is a new try");
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_sub_chat_starts_under_this_chat_in_its_folder(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            s.start_sub(window, cx);
            s.say.clone().unwrap().update(cx, |f, cx| f.set_value("Write the tests", window, cx));
            let r = serde_json::to_value(s.sub_request(cx).unwrap()).unwrap();
            assert_eq!(r["parent"], serde_json::json!({"machine": "studio", "sid": "a1"}));
            assert_eq!((r["folder"].as_str(), r["prompt"].as_str()), (Some("code/site"), Some("Write the tests")));
            assert!(r["account"].is_null(), "nobody picked one, so the server takes this chat's: {r}");
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_claude_sub_chat_of_a_chat_paid_per_use_leaves_that_account(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({"account": "silk"}), cx);
        w.update(cx, |s, window, cx| {
            let row = |v| serde_json::from_value(v).unwrap();
            let silk =
                row(serde_json::json!({"id": "silk", "name": "Silk Compute", "agent": "claude", "signed_in": true,
                "metered": true, "endpoint": {"preset": "silk"}, "models": [{"id": "opus", "name": "Opus"}]}));
            s.app.update(cx, |a, _| a.snap.machines[0].accounts.push(silk));
            s.start_sub(window, cx);
            typed(s, "Write the tests", window, cx);
            let on = |s: &mut ModelSwitch, agent: Agent, cx: &App| {
                let Step::Sub(sub) = &mut s.step else { panic!() };
                sub.agent = agent;
                s.sub_request(cx).unwrap().account
            };
            assert_eq!(on(s, Agent::Silk, cx), None, "its own account, which the server knows");
            assert_eq!(on(s, Agent::Claude, cx).as_deref(), Some("default"), "said, or it would be paid per use");
            assert_eq!(on(s, Agent::Codex, cx).as_deref(), Some("codex"));
            let work = row(serde_json::json!({"id": "work", "name": "Work", "agent": "claude", "signed_in": true}));
            s.app.update(cx, |a, _| a.snap.machines[0].accounts.push(work));
            assert_eq!(on(s, Agent::Claude, cx).as_deref(), Some("default"), "nobody picked another");
            s.use_account(Agent::Claude, "work".into(), cx);
            assert_eq!(on(s, Agent::Claude, cx).as_deref(), Some("work"));
            // signed out since: it doesn't go out on another one
            s.app.update(cx, |a, _| a.snap.machines[0].accounts.retain(|x| x.id != "work"));
            assert!(s.lists_it(cx).unwrap_err().0.starts_with("This account is unavailable"));
            // a switch says the account too
            s.back(window, cx);
            let g = s.groups(cx).into_iter().find(|g| g.agent == Agent::Claude).unwrap();
            assert!(!g.same);
            s.pick(&g, &g.models[0], window, cx);
            let r = s.request(cx).unwrap();
            assert_eq!((r.agent.as_str(), r.account.as_deref()), ("claude", Some("default")));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_chat_on_a_plan_is_never_offered_an_account_paid_per_use(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({"account": "default"}), cx);
        w.update(cx, |s, window, cx| {
            let silk = serde_json::json!({"id": "silk", "name": "Silk Compute", "agent": "claude", "signed_in": true,
                "metered": true, "endpoint": {"preset": "silk"}, "models": [{"id": "opus", "name": "Opus"}]});
            s.app.update(cx, |a, _| a.snap.machines[0].accounts.push(serde_json::from_value(silk).unwrap()));
            let paid = |s: &ModelSwitch, cx: &App| {
                s.groups(cx).iter().any(|g| g.agent == Agent::Silk || g.accounts.iter().any(|a| a.id == "silk"))
            };
            assert!(!paid(s, cx));
            s.start_sub(window, cx);
            typed(s, "Write the tests", window, cx);
            assert!(!paid(s, cx));
            assert_eq!(s.sub_request(cx).unwrap().account, None, "the plan account of this chat");
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_chat_whose_account_is_gone_reads_the_transcript_first(cx: &mut gpui::TestAppContext) {
        for (chat, word) in [
            (serde_json::json!({}), "Restarts this chat"),
            (serde_json::json!({"account": "gone"}), "Starts a new chat with a note"),
            (serde_json::json!({"agent": "newagent"}), "Starts a new chat with a note"),
        ] {
            let w = open(chat, cx);
            w.update(cx, |s, window, cx| {
                let g = s.groups(cx).into_iter().find(|g| g.agent == Agent::Claude).unwrap();
                assert_eq!(keeps(&g), word);
                s.pick(&g, &g.models[0], window, cx);
                // the page with the note, and it leaves the account that's gone
                assert_eq!(matches!(s.step, Step::Hand(_)), !g.same);
                if !g.same {
                    assert_eq!(s.request(cx).unwrap().account.as_deref(), Some("default"));
                    s.back(window, cx);
                    s.start_sub(window, cx);
                    typed(s, "Write the tests", window, cx);
                    assert_eq!(s.sub_request(cx).unwrap().account.as_deref(), Some("default"));
                }
            })
            .unwrap();
        }
    }

    #[gpui::test]
    fn a_refusal_does_not_drop_the_note_that_is_being_read(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            let look = s.looks;
            s.press.failed(refused());
            assert_eq!(s.looks, look, "the answer is still for this page");
        })
        .unwrap();
        cx.run_until_parked(); // (no server here: it couldn't be read)
        w.update(cx, |s, _, _| assert!(matches!(&s.step, Step::Hand(h) if h.view.is_some()))).unwrap();
    }

    #[gpui::test]
    fn a_sub_chat_has_a_way_back_to_its_parent(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({"parent": {"machine": "studio", "sid": "p1"}}), cx);
        w.update(cx, |s, _, cx| {
            let want = ("Sub-chat of", "The parent".to_string(), Some("studio:p1".to_string()));
            assert_eq!(s.ties(cx), [want]);
        })
        .unwrap();
    }

    #[gpui::test]
    fn arrows_walk_the_list_enter_picks_and_escape_goes_back_one_page(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({"account": "default"}), cx);
        cx.update(crate::view::bind_keys);
        let hand =
            |cx: &mut gpui::TestAppContext| w.update(cx, |s, _, _| (s.open, matches!(s.step, Step::Hand(_)))).unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(w.into(), "down");
        w.update(cx, |s, window, _| {
            let at = s.walk.borrow().iter().position(|f| f.is_focused(window));
            assert_eq!(at, Some(s.home.get()), "the first press lands on the model it runs on");
            assert!(s.home.get() > 0);
        })
        .unwrap();
        // up from there: Keep going is the first, and Start a sub-chat before it is the last
        cx.simulate_keystrokes(w.into(), "down");
        for _ in 0..40 {
            let codex = w.update(cx, |s, window, cx| {
                let n =
                    s.groups(cx).iter().take_while(|g| g.agent != Agent::Codex).map(|g| g.models.len()).sum::<usize>();
                s.walk.borrow().iter().position(|f| f.is_focused(window)) == Some(n + 1)
            });
            if codex.unwrap() {
                break;
            }
            cx.simulate_keystrokes(w.into(), "down");
        }
        cx.update_window(w.into(), |_, window, cx| {
            // (a focused button is pressed when Enter comes back up)
            let k = gpui::Keystroke::parse("enter").unwrap();
            window.dispatch_keystroke(k.clone(), cx);
            window.dispatch_event(gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: k }), cx);
        })
        .unwrap();
        assert_eq!(hand(cx), (true, true));
        cx.simulate_keystrokes(w.into(), "escape");
        assert_eq!(hand(cx), (true, false), "one page back");
        cx.simulate_keystrokes(w.into(), "escape");
        assert_eq!(hand(cx), (false, false));
    }

    #[gpui::test]
    fn a_model_the_other_account_does_not_list_is_not_sent(cx: &mut gpui::TestAppContext) {
        let acct = |id: &str| serde_json::json!({"id": id, "name": id, "agent": "codex", "signed_in": true});
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            s.app.update(cx, |a, _| {
                let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
                    "features": ["codex", "handover"], "accounts": [acct("codex"), acct("codex-2")],
                    "sessions": [{"sid": "a1", "title": "Fix the search", "status": "idle"}]}]});
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            });
            s.acct.insert(Agent::Codex, "codex".into());
            to_codex(s, window, cx);
            let ok = |s: &ModelSwitch, cx: &App| s.lists_it(cx).map_err(|e| e.0);
            assert_eq!(ok(s, cx), Ok(()));
            s.use_account(Agent::Codex, "codex-2".into(), cx);
            assert!(ok(s, cx).unwrap_err().starts_with("Loading models"), "its list is on the way");
            s.got_list((Agent::Codex, "codex-2".into()), Some(codex_list(&["gpt-6-luna"])));
            assert!(ok(s, cx).unwrap_err().contains("isn't available with codex-2"));
            s.lists.insert((Agent::Codex, "codex-2".into()), None);
            assert!(s.lists_it(cx).unwrap_err().1, "nobody knows what it has: that can be asked again");
            s.got_list((Agent::Codex, "codex-2".into()), Some(codex_list(&["gpt-6-luna"])));
            // a late answer for the first account changes nothing here
            s.got_list((Agent::Codex, "codex".into()), Some(codex_list(&["gpt-6.2-sol"])));
            assert!(ok(s, cx).is_err());
            s.got_list((Agent::Codex, "codex-2".into()), Some(codex_list(&["gpt-6.3-astra"])));
            assert_eq!(ok(s, cx), Ok(()));
        })
        .unwrap();
    }

    fn refused() -> CoreError {
        CoreError::Server { status: 409, message: "No.".into() }
    }

    fn typed(s: &ModelSwitch, text: &'static str, window: &mut Window, cx: &mut Context<ModelSwitch>) {
        s.say.clone().unwrap().update(cx, |f, cx| f.set_value(text, window, cx));
    }

    #[gpui::test]
    fn a_late_answer_leaves_what_shows_now_alone(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            let sub = ("studio:a1".to_string(), Kind::Sub);
            s.start_sub(window, cx);
            typed(s, "First", window, cx);
            s.press.sending = true;
            let first = s.press.once.clone();
            s.close(window, cx);
            // opened again: the same press, still on its way
            s.show(window, cx);
            assert!(s.press.sending && s.press.once == first && s.said(cx) == "First");
            s.close(window, cx);
            // a switch is being written when the answer comes
            s.last.clear();
            s.show(window, cx);
            to_codex(s, window, cx);
            typed(s, "Second", window, cx);
            assert_eq!(s.landed(sub.clone(), &first, Err(refused()), window, cx), Landed::Left, "told in a notice");
            assert!(s.open && s.press.error.is_none() && s.said(cx) == "Second");
            // the refusal and the text are on the page it was sent from
            s.back(window, cx);
            s.start_sub(window, cx);
            assert_eq!((s.said(cx).as_str(), s.press.error.as_deref()), ("First", Some("No.")));
            // it's sent again, and it works while the other page shows
            let again = s.press.once.clone();
            assert_ne!(again, first);
            s.press.sending = true;
            s.close(window, cx);
            s.last.clear();
            s.show(window, cx);
            to_codex(s, window, cx);
            assert_eq!(s.said(cx), "Second");
            assert_eq!(s.landed(sub.clone(), &again, Ok(()), window, cx), Landed::Left);
            let gone = s.landed(sub, &again, Err(refused()), window, cx);
            assert_eq!(gone, Landed::Gone);
            assert_eq!(
                (told(&refused(), Landed::Left), told(&refused(), gone)),
                ("No. Your draft is still in the panel. Reopen it to review or retry.".into(), "No.".into())
            );
            assert!(s.open && s.said(cx) == "Second");
            s.back(window, cx);
            s.start_sub(window, cx);
            assert_eq!(s.said(cx), "", "what went is done with");
        })
        .unwrap();
    }

    #[gpui::test]
    fn an_answer_for_another_chat_leaves_this_one_alone(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            s.start_sub(window, cx);
            typed(s, "For a1", window, cx);
            s.press.sending = true;
            let once = s.press.once.clone();
            s.set(Some("studio:p1"), None, false, cx);
            s.show(window, cx);
            s.start_sub(window, cx);
            typed(s, "For p1", window, cx);
            assert_eq!(s.landed(("studio:a1".into(), Kind::Sub), &once, Err(refused()), window, cx), Landed::Left);
            assert_eq!((s.said(cx).as_str(), s.press.error.as_deref()), ("For p1", None));
            s.set(Some("studio:a1"), None, false, cx);
            s.show(window, cx);
            assert_eq!((s.said(cx).as_str(), s.press.error.as_deref()), ("For a1", Some("No.")));
        })
        .unwrap();
    }

    #[gpui::test]
    fn typed_text_survives_escape_and_a_closed_panel(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            typed(s, "Finish the parser", window, cx);
            let note = |s: &mut ModelSwitch| {
                let Step::Hand(h) = &mut s.step else { panic!() };
                h.view = Some(Ok(Preview { note: "Goal: ship".into(), ..Default::default() }));
                h.note.clone()
            };
            note(s).update(cx, |n, cx| n.set_value("Goal: ship today", window, cx));
            s.back(window, cx);
            assert!(s.open && s.on_list());
            to_codex(s, window, cx);
            assert_eq!(s.said(cx), "Finish the parser");
            assert_eq!(s.request(cx).unwrap().note.as_deref(), Some("Goal: ship today"));
            s.close(window, cx);
            s.show(window, cx);
            assert!(matches!(s.step, Step::Hand(_)), "it opens on the page it was closed on");
            assert_eq!(s.said(cx), "Finish the parser");
            assert_eq!(s.own_note(cx).as_deref(), Some("Goal: ship today"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn an_unavailable_default_stays_open(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            let g = s.groups(cx).into_iter().find(|g| g.same).unwrap();
            let mut m = g.models[0].clone();
            m.id.clear();
            s.pick(&g, &m, window, cx);
            assert!(s.open && s.press.error.is_some() && !s.press.sending);
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_job_question_brings_back_the_note_without_consent(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        let app = w
            .update(cx, |s, window, cx| {
                to_codex(s, window, cx);
                typed(s, "Finish the parser", window, cx);
                s.press.now = true;
                s.press.trust = Some(("Work".into(), None));
                let page = (s.key.clone().unwrap(), s.kind().unwrap());
                s.close(window, cx);
                let draft = s.drafts.remove(&page).unwrap();
                s.pending.insert("job".into(), (page, draft));
                s.app.clone()
            })
            .unwrap();
        app.update(cx, |a, cx| {
            let mut job = sb_core::Job::new("job", sb_core::JobKind::Switch, None, "", "", None, None, 0.);
            job.need = Some("trust".into());
            a.jobs.push(job);
            cx.emit(AppEvent::JobFailed { id: "job".into(), error: "Check the folder.".into() });
        });
        cx.run_until_parked();
        w.update(cx, |s, window, cx| {
            s.show(window, cx);
            assert_eq!(s.said(cx), "Finish the parser");
            assert!(!s.press.now && s.press.trust.is_none() && !s.press.sending);
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_panel_keeps_the_reason_for_a_failed_change(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        let app = w
            .update(cx, |s, _, _| {
                s.press.sending = true;
                s.waiting_job = Some("job".into());
                s.app.clone()
            })
            .unwrap();
        app.update(cx, |_, cx| cx.emit(AppEvent::JobFailed { id: "job".into(), error: "Model unavailable".into() }));
        cx.run_until_parked();
        w.update(cx, |s, _, _| {
            assert!(s.open && !s.press.sending);
            assert_eq!(s.press.error.as_deref(), Some("Model unavailable"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_hidden_picker_ignores_another_homes_command(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        let app = w
            .update(cx, |s, _, _| {
                s.press.sending = true;
                s.relaunched = s.key.clone();
                s.app.clone()
            })
            .unwrap();
        app.update(cx, |a, cx| {
            a.settings.chat_scope.push_str("-other");
            cx.emit(AppEvent::RelaunchCmd { key: "studio:a1".into(), command: "other".into(), error: String::new() });
        });
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            assert!(s.on_list() && s.relaunched.is_some());
            s.press.sending = false;
            s.go_on(Agent::Claude, "haiku".into(), None, cx);
            assert!(!s.press.sending);
        })
        .unwrap();
    }

    #[gpui::test]
    fn cancelling_a_busy_restart_releases_the_picker(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        let app = w
            .update(cx, |s, _, _| {
                s.press.sending = true;
                s.relaunched = s.key.clone();
                s.app.clone()
            })
            .unwrap();
        app.update(cx, |a, cx| {
            a.busy_ask = Some(crate::state::BusyAsk {
                what: "Restart",
                message: String::new(),
                busy: Vec::new(),
                retry: crate::state::BusyRetry::Relaunch { key: "studio:a1".into(), body: serde_json::json!({}) },
            });
            a.answer_busy(None, cx);
        });
        cx.run_until_parked();
        w.update(cx, |s, _, _| assert!(!s.press.sending && s.relaunched.is_none())).unwrap();
    }

    #[gpui::test]
    fn the_terminal_command_can_be_left(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        let news = |cx: &mut gpui::TestAppContext| {
            let app = w.update(cx, |s, _, _| s.app.clone()).unwrap();
            let (key, command, error) = ("studio:a1".into(), "claude --model x".into(), "It's open there.".into());
            app.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            app.update(cx, |_, cx| cx.emit(AppEvent::RelaunchCmd { key, command, error }));
            cx.run_until_parked();
        };
        let sent = |s: &mut ModelSwitch| (s.press.sending, s.relaunched) = (true, Some("studio:a1".into()));
        w.update(cx, |s, _, _| sent(s)).unwrap();
        news(cx);
        w.update(cx, |s, window, cx| {
            assert!(matches!(s.step, Step::Command { .. }) && !s.press.sending);
            s.back(window, cx);
            assert!(s.on_list() && s.open);
            // something else shows when it comes: that stays
            sent(s);
            s.start_sub(window, cx);
            typed(s, "Write the tests", window, cx);
        })
        .unwrap();
        news(cx);
        w.update(cx, |s, _, cx| assert!(matches!(s.step, Step::Sub(_)) && s.said(cx) == "Write the tests")).unwrap();
    }

    #[gpui::test]
    fn a_child_can_have_a_child(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({"parent":{"machine":"studio","sid":"p1"}}), cx);
        w.update(cx, |s, _, cx| {
            assert!(s.session(cx).unwrap().parent.is_some());
            assert!(s.takes_subs(cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_sub_chat_is_offered_only_where_one_can_start(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, _, cx| {
            assert!(s.takes_subs(cx));
            let old = s.app.update(cx, |a, _| std::mem::take(&mut a.snap.machines[0].features));
            assert!(!s.takes_subs(cx), "an older helper cannot start a sub-chat");
            s.app.update(cx, |a, _| {
                a.snap.machines[0].features = old;
                a.snap.features.clear();
            });
            assert!(!s.takes_subs(cx), "an older server would start a plain chat");
        })
        .unwrap();
    }

    #[gpui::test]
    fn handover_shortcut_waits_for_the_current_question(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            s.app.update(cx, |a, _| {
                let chat = a.snap.machines[0].sessions.iter_mut().find(|s| s.sid == "a1").unwrap();
                chat.activity = sb_core::model::Activity::Needs;
                chat.starts_only = false;
            });
            s.send_hand(false, false, window, cx);
            assert!(!s.press.sending && s.press.submitted.is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn stopping_the_reply_is_chosen_for_one_press(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            s.send_hand(false, true, window, cx);
            assert_eq!(s.request(cx).unwrap().when.as_deref(), Some("now"));
            s.press.failed(CoreError::Trust {
                folder_shown: "code/site".into(),
                message: "Asks".into(),
                declined: false,
                own: None,
            });
            s.send_hand(true, false, window, cx);
            assert_eq!(s.request(cx).unwrap().when.as_deref(), Some("now"), "yes to the question is the same press");
            s.press.failed(refused());
            s.send_hand(false, false, window, cx);
            assert_eq!(s.request(cx).unwrap().when.as_deref(), Some("idle"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_saved_trust_prompt_does_not_keep_permission_to_stop(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            s.press.now = true;
            s.press.trust = Some(("work".into(), None));
            s.keep(cx);
            assert!(s.drafts.values().any(|d| d.press.trust.is_some() && !d.press.now));
        })
        .unwrap();
    }

    #[gpui::test]
    fn switching_now_is_said_and_only_then(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            assert_eq!(s.request(cx).unwrap().when.as_deref(), Some("idle"));
            s.press.now = true;
            assert_eq!(s.request(cx).unwrap().when.as_deref(), Some("now"));
            to_codex(s, window, cx);
            assert_eq!(s.request(cx).unwrap().when.as_deref(), Some("idle"), "each switch asks again");
        })
        .unwrap();
    }

    #[gpui::test]
    fn another_chat_in_the_tab_starts_the_panel_over(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            to_codex(s, window, cx);
            s.set(Some("studio:a1"), None, false, cx);
            assert!(s.open && matches!(s.step, Step::Hand(_)));
            s.set(Some("studio:p1"), None, false, cx);
            assert!(!s.open && matches!(s.step, Step::List));
        })
        .unwrap();
    }

    #[gpui::test]
    fn stale_effort_explains_why_nothing_changed(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({}), cx);
        w.update(cx, |s, window, cx| {
            s.own_effort("no-longer-listed".into(), window, cx);
            assert!(!s.press.sending);
            assert!(s.press.error.as_deref().unwrap().contains("effort"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn switching_same_provider_model_while_asking_refuses_until_now(cx: &mut gpui::TestAppContext) {
        let w = open(serde_json::json!({"status": "waiting"}), cx);
        w.update(cx, |s, window, cx| {
            let g = s.groups(cx).into_iter().find(|g| g.same).unwrap();
            let other = g.models.iter().find(|m| !m.id.is_empty() && m.id != "opus").unwrap().clone();
            s.pick(&g, &other, window, cx);
            assert!(!s.press.sending, "must not restart while asking");
            assert_eq!(s.press.error.as_deref(), Some(HANDOVER_SAYS));
            // Same guard on go_on (Codex same-provider path)
            s.press.error = None;
            s.go_on(Agent::Codex, "gpt-5.4".into(), None, cx);
            assert!(!s.press.sending);
            assert_eq!(s.press.error.as_deref(), Some(HANDOVER_SAYS));
            // Explicit Now proceeds after telling the person the question drops
            s.press.now = true;
            s.go_on(Agent::Codex, "gpt-5.4".into(), None, cx);
            assert!(s.press.sending);
            let row = s.app.read(cx).outstanding().find(|w| w.action == "Change model").unwrap();
            assert_eq!(row.body["same_only"], true);
        })
        .unwrap();
    }
}

fn reread_cost(estimate: Option<String>, tokens: u64) -> String {
    estimate.unwrap_or_else(|| {
        if tokens > 0 {
            format!("Restarting may reread about {tokens} tokens.")
        } else {
            "Restarting may reread the chat. Token count unknown.".to_string()
        }
    })
}

#[test]
fn reread_estimate_comes_before_the_token_fallback() {
    assert_eq!(reread_cost(Some("About $1".into()), 42), "About $1");
    assert!(reread_cost(None, 42).contains("42 tokens"));
    assert!(reread_cost(None, 0).contains("unknown"));
}
