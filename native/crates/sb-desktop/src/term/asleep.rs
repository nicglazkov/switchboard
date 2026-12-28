//! A sleeping chat in its tab (#645). It opens at once as a page to read (chatpage.rs), and the server is asked
//! meanwhile what it offers. When it says the chat is asleep, a small card asks whether to start it, the recommended
//! way first in line for Enter. Escape puts the card away; the chat stays to read, with a quiet Start beside the box.
//! A message sent to it waits for the answer: it stays in the box, and the card asks. What is offered and why is the
//! server's (sb_core::asleep).

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::Line;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyBinding, KeyDownEvent, MouseButton, NoAction, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, actions, div, prelude::*, px, relative,
};
use sb_core::CoreError;
use sb_core::asleep::{self, Answer, ApiWake, Card, Way};
use sb_core::talk::Unsent;
use sb_core::term::{Need, keys, textbox};
use std::rc::Rc;
use std::time::Duration;

use super::upload::{UpState, Wrote};
use super::{Phase, REVIVE_LIMIT, REVIVE_LOOK, REVIVE_SETTLE, STOPPED_AUTO, TermTab, ensure_stop};
use crate::chatpage::{ChatPage, PageEvent, Rest};
use crate::state::{AppEvent, AppState};
use crate::theme::Theme;
use crate::ui;

actions!(asleep, [NotNow, NextStop, PrevStop]);

/// An older server takes no messages for a Codex chat; a newer one says that it does.
const NO_MESSAGE: &str = "Resume this Codex chat before sending a message.";
const CARD_W: f32 = 420.;
/// The open list with the gaps on both its sides.
const LIST_W: f32 = crate::foryou::W + 14. + 12.;
/// Narrower than this, the list's button would lie on the conversation.
const BESIDE: f32 = 980.;
/// Why the text from the box isn't in the terminal yet.
const ASKS: &str = "The chat needs an answer first. Switchboard will send your message afterward.";
const NOT_READY: &str = "The chat isn't ready yet. Switchboard will send your message when it is.";
const UNSURE: &str = "Switchboard is checking whether the chat can accept your message. Your text is still waiting.";
const SHELL: &str = "Your text begins with an exclamation mark. The terminal would run it as a command. Edit or copy the text before closing this message. Closing it discards the text.";
/// How long the chat's computer has to say whether the chat asks something, and when it is asked again.
const SAYS_LIMIT: Duration = Duration::from_secs(5);
const SAYS_AGAIN: Duration = Duration::from_secs(10);
/// How long until a chat whose computer couldn't check whether it runs is asked about again.
const WAKE_AGAIN: Duration = Duration::from_secs(20);
const NOT_UP: &str = "The chat started and then stopped. Check its terminal before trying again.";

/// Enter stays with the focused button.
pub fn bind_keys(cx: &mut App) {
    let k = Some("Asleep");
    cx.bind_keys([
        KeyBinding::new("escape", NotNow, k),
        KeyBinding::new("tab", NextStop, k),
        KeyBinding::new("shift-tab", PrevStop, k),
        KeyBinding::new("enter", NoAction, k),
        KeyBinding::new("space", NoAction, k),
    ]);
}

impl Asleep {
    pub(crate) fn shown_page(&self) -> Option<Entity<ChatPage>> {
        self.page.as_ref().map(|(p, _)| p.clone())
    }
}

#[derive(Default)]
pub struct Asleep {
    /// Agent of an archived/asleep chat (e.g. Codex from History) when it is no longer on the live board.
    pub(super) agent: Option<sb_core::accounts::Agent>,
    /// Kept from the first frame until the chat's terminal is open.
    page: Option<(Entity<ChatPage>, Subscription)>,
    over: Option<Entity<Over>>,
    /// What the server offers, once it has said.
    card: Option<Card>,
    asking: bool,
    /// The current empty-offers card stays shown while the server is asked again.
    stale: bool,
    /// Timer to ask `/api/wake` again when the computer couldn't check whether the chat runs.
    retry: Option<gpui::Task<()>>,
    /// The server couldn't be reached: asked again when the list next changes, not on the next frame.
    no_answer: bool,
    /// The question shows (as soon as there is one to show).
    open: bool,
    /// The person put it away: it stays away until they ask for the chat again.
    put_away: bool,
    /// The keyboard goes to the card's main button on the next frame.
    grab: bool,
    /// A message waits in the box for the answer.
    send: bool,
    /// The last frame showed a start that went wrong.
    failed: bool,
    /// The job of its start: the page says how it goes, so no notice does.
    job: Option<String>,
    /// The start that is on its way, or went wrong.
    tried: Option<Way>,
    /// The summary's chat is there and only has to open.
    made: bool,
    /// The server said it is running, and it wasn't: not believed twice.
    not_up: bool,
    /// Its computer was away when the list was last looked at.
    away: bool,
    /// The list has had it as not running, so "running" is news.
    down: bool,
    /// The keyboard was in here on the last frame: the terminal that takes its place gets it.
    focused: bool,
    main: Option<FocusHandle>,
    /// The person asked for the question themselves: it gets the keyboard from any button of the tab.
    asked: bool,
    /// What was ticked and answered on this chat's list waits for the answer, and for the chat to be up.
    answers: bool,
    /// The keyboard was in that list, or in its line, on the last frame.
    listed: bool,
    /// A key pressed at the card right after the keyboard came to it was meant for what had it before.
    quiet: ui::Quiet<()>,
}

/// Text on its way from the box into the terminal.
pub(super) struct Hand {
    /// The chat it is kept for.
    chat: String,
    epoch: u64,
    at: HandAt,
    /// What went to the hub, and the right to send it (`typed_hold`).
    text: String,
    hold: Option<Rc<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HandAt {
    /// For the prompt to be ready.
    Waits,
    /// It went to the hub, which hasn't said yet that it has all of it.
    Sent,
    /// The link went before that: a card shows it, and it doesn't go in again.
    Cut,
}

/// What lies over the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Face {
    Quiet,
    Ask(Card),
    Going(&'static str),
    Failed(String),
}

impl TermTab {
    /// The tab shows the sleeping chat's page, not a terminal.
    pub(crate) fn sleeping(&self) -> bool {
        let on_its_way = self.phase.connecting() || matches!(self.phase, Phase::Failed(_));
        self.local.is_none()
            && self.login.is_none()
            && self.talk.is_none()
            && (self.stopped() || (self.asleep.page.is_some() && on_its_way))
    }

    /// It is asleep, or its start came to nothing: only then does a click start anything.
    pub(super) fn can_start(&self) -> bool {
        self.stopped() || (self.sleeping() && matches!(self.phase, Phase::Failed(_)))
    }

    /// The tab's chat is asleep. `ask`: the card comes up when the server has answered.
    pub(super) fn rest(&mut self, ask: bool, cx: &mut Context<Self>) {
        self.phase = Phase::Need { need: Need::Resume, message: STOPPED_AUTO.into() };
        self.asleep_again();
        self.asleep.open = ask;
        self.asleep.asked = false;
        self.asleep.grab = ask;
        cx.notify();
    }

    /// What was known of it is old: the server is asked again.
    pub(super) fn asleep_again(&mut self) {
        self.asleep.card = None;
        self.asleep.stale = false;
        self.asleep.retry = None;
        self.asleep.down = false;
    }

    fn is_acp(&self, cx: &App) -> bool {
        self.chat(cx).is_some_and(|s| s.is_acp())
    }

    /// The person asked for this chat (the board, History, a notice), and it is asleep: the question again.
    pub fn ask_asleep(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.stop_reconnect();
        self.drop_conn();
        self.ended_at = None;
        self.asleep.tried = None;
        self.asleep.put_away = false;
        self.asleep.answers = false;
        self.rest(true, cx);
        self.changed(cx);
    }

    /// The chat's page, made when it is first needed.
    pub(crate) fn asleep_page(&mut self, cx: &mut Context<Self>) -> Entity<ChatPage> {
        let sid = self.sid.clone().unwrap_or_default();
        if let Some((p, _)) = &self.asleep.page {
            // (a start from a summary has moved the tab on to the new chat: the old one stays in view until then)
            if !self.stopped() || p.read(cx).sid == sid {
                return p.clone();
            }
        }
        let (app, machine) = (self.app.clone(), self.machine.clone());
        if let Some((old, _)) = &self.asleep.page
            && self.same_home(cx)
        {
            // what is in the box goes along to the chat that this tab holds now
            let (from, to) = (old.read(cx).chat(), format!("{machine}:{sid}"));
            app.update(cx, |a, cx| a.typed_carry(&from, &to, cx));
        }
        let agent = self
            .chat(cx)
            .and_then(|s| sb_core::accounts::Agent::known(s.agent.as_deref()))
            .or(self.asleep.agent)
            .or(Some(sb_core::accounts::Agent::Claude));
        let page = cx.new(|cx| ChatPage::new_for(app, machine, sid, agent, cx));
        let sub = cx.subscribe(&page, |t, _, ev: &PageEvent, cx| match ev {
            PageEvent::Start => t.start_clicked(cx),
            PageEvent::Ask => {
                if matches!(t.face(cx), Face::Failed(_)) {
                    // the choice is made: the keyboard goes to Try again, which starts that and nothing else
                    t.asleep.grab = true;
                } else {
                    t.ask_again();
                    t.asleep.send = true;
                }
                cx.notify();
            }
        });
        self.asleep.page = Some((page.clone(), sub));
        page
    }

    /// Asks the server what it offers, once there is a server to ask.
    fn ask_wake(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.sid.clone() else { return };
        if !self.same_home(cx)
            || self.asleep.asking
            || self.asleep.no_answer
            || (self.asleep.card.is_some() && !self.asleep.stale)
            || self.unchecked
            || !self.app.read(cx).live
        {
            return;
        }
        self.asleep.asking = true;
        self.asleep.stale = false;
        self.asleep.retry = None;
        #[cfg(test)]
        if let Some(res) = tests::NEXT_WAKE.with(|w| w.borrow_mut().take()) {
            let of = sid;
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |t, cx| {
                    t.asleep.asking = false;
                    if t.same_home(cx) && t.sid.as_deref() == Some(of.as_str()) {
                        t.took_offer(res, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let app = self.app.read(cx);
        let core = app.page_core.clone();
        let m = self.machine.clone();
        let of = sid.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.ask_wake(&m, &sid) }).await;
            let _ = this.update(cx, |t, cx| {
                t.asleep.asking = false;
                if t.same_home(cx) && t.sid.as_deref() == Some(of.as_str()) {
                    t.took_offer(res, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_wake_retry(&mut self, cx: &mut Context<Self>) {
        let sid = self.sid.clone();
        self.asleep.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAKE_AGAIN).await;
            let _ = this.update(cx, |t, cx| {
                t.asleep.retry = None;
                if t.stopped()
                    && t.sid == sid
                    && t.asleep.card.as_ref().is_some_and(|c| c.offers.is_empty() && !c.message_starts(t.is_acp(cx)))
                {
                    t.asleep.stale = true;
                    t.ask_wake(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn took_offer(&mut self, res: Result<ApiWake, CoreError>, cx: &mut Context<Self>) {
        if !self.stopped() {
            return; // started, or up by itself, meanwhile
        }
        let answer = match res {
            Ok(w) => Answer::from(w),
            // (asked again when the server is back)
            Err(CoreError::Unreachable | CoreError::Timeout) => {
                self.asleep.no_answer = true;
                self.asleep.stale = self.asleep.card.is_some();
                return;
            }
            Err(e) => {
                if !asleep::unknown(&e) {
                    log::warn!("terminal {}: asking what a sleeping chat offers failed: {e}", self.log_name());
                }
                Answer::Asleep(self.older_card(cx))
            }
        };
        match answer {
            Answer::Awake(_) if self.asleep.not_up => {
                self.asleep.retry = None;
                self.asleep.card = Some(self.older_card(cx));
            }
            Answer::Awake(job) => {
                self.asleep.retry = None;
                self.asleep.not_up = true;
                let Some(job) = job else { return self.connect(cx) };
                self.follow_start(job, cx);
            }
            Answer::Asleep(c) => {
                let retry = c.offers.is_empty() && !c.message_starts(self.is_acp(cx));
                // written to while the server was thinking: the question waits until the message is sent
                let writing = self.asleep.page.as_ref().is_some_and(|(p, _)| p.read(cx).writing());
                if writing && !self.asleep.send && !self.asleep.answers {
                    self.asleep.open = false;
                }
                self.asleep.grab = self.asleep.open;
                self.asleep.card = Some(c);
                if retry {
                    self.schedule_wake_retry(cx);
                } else {
                    self.asleep.retry = None;
                }
            }
        }
    }

    fn older_card(&self, cx: &App) -> Card {
        let app = self.app.read(cx);
        asleep::older(self.chat(cx), &app.snap, AppState::now())
    }

    /// Another device is starting it already: this tab waits for the same job.
    fn follow_start(&mut self, job: String, cx: &mut Context<Self>) {
        let (key, label, title) = (self.key.clone(), self.label.clone(), self.title.clone());
        let known = self.app.read(cx).jobs.iter().find(|j| j.id == job).map(|j| j.state);
        if known.is_some_and(|s| !matches!(s, sb_core::JobState::Queued | sb_core::JobState::Running)) {
            return self.connect(cx);
        }
        self.follow_job(job.clone(), cx);
        self.app.update(cx, |s, cx| {
            s.start_job(&job, sb_core::JobKind::Resume, key, &label, &label, Some(title), None, cx)
        });
    }

    /// A start is on its way. True: through the server's own question.
    pub(super) fn starting(&mut self, way: Way) -> bool {
        self.asleep.tried = Some(way);
        self.asleep.made = false;
        self.asleep.open = false;
        self.asleep.stale = false;
        self.asleep.retry = None;
        // (if it fails at once, the keyboard is still on the button that was pressed)
        self.asleep.asked = true;
        self.asleep.card.as_ref().is_some_and(|c| c.told)
    }

    /// Its job is done. A summary went into a new chat, which this tab holds from now on.
    pub(super) fn asleep_started(&mut self, sid: Option<&str>) {
        let old = self.sid.clone();
        if self.asleep.tried == Some(Way::Summary)
            && let (Some(old), Some(new)) = (old, sid)
            && old != new
        {
            self.earlier = Some(crate::state::Asleep {
                machine: self.machine.clone(),
                sid: old,
                title: self.title.clone(),
                label: self.label.clone(),
                agent: self.asleep.agent.map(|a| a.key().to_string()),
            });
            // (the summary is made: if its chat doesn't open, Try again starts that chat, not a summary of it)
            self.asleep.made = true;
        }
    }

    /// The terminal is there: what is left in the box goes into it, not sent.
    pub(super) fn asleep_opened(&mut self, cx: &mut Context<Self>) {
        let (focused, job) = (self.asleep.focused, self.asleep.job.take());
        let answers = self.asleep.answers;
        let was = std::mem::replace(&mut self.asleep, Asleep { focused, job, answers, ..Default::default() });
        self.answers_in(cx);
        self.tell_unsettled(cx);
        let Some(chat) = self.key.clone() else { return };
        if let Some((p, _)) = was.page {
            let from = p.read(cx).chat();
            self.app.update(cx, |a, cx| a.typed_carry(&from, &chat, cx));
            // Showing the page again doesn't settle a paste the hub never confirmed.
            let app = self.app.read(cx);
            let _ = self.hand.take_if(|h| {
                h.chat != chat || h.at == HandAt::Waits || app.settings.chat_views.contains(&chat) || app.in_chat(&chat)
            });
            self.wrote_gone(&Wrote::Box(chat.clone()));
        }
        let app = self.app.read(cx);
        if !app.settings.chat_views.contains(&chat) && !app.in_chat(&chat) {
            self.hand_in(chat, cx);
        }
    }

    /// Puts what was typed for this chat into its terminal's prompt, not sent, once that reads it: a prompt that
    /// takes a paste of several lines as one, no reply on its way that it would be sent with, and no permission or menu
    /// in its place. It stays kept until the hub has all of it.
    fn hand_in(&mut self, chat: String, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        if self.hand.as_ref().is_some_and(|h| h.epoch == epoch && h.at == HandAt::Sent) {
            return;
        }
        let was = self.hand.take().filter(|h| h.chat == chat);
        if let Some(h) = was.filter(|h| matches!(h.at, HandAt::Sent | HandAt::Cut)) {
            self.paste_cut &= h.at == HandAt::Cut;
            let text = h.text.clone();
            self.hand = Some(Hand { epoch, at: HandAt::Cut, ..h });
            let why = "Check the chat for missing text before sending it again.";
            return self.wrote_note(
                Wrote::Box(chat),
                "The connection dropped while sending your text.",
                why.into(),
                text,
                cx,
            );
        }
        if self.box_text(&chat, cx).is_none() {
            // (sent or emptied in another tab while the link was away)
            self.wrote_gone(&Wrote::Box(chat));
            return;
        }
        self.hand = Some(Hand { chat, epoch, at: HandAt::Waits, text: String::new(), hold: None });
        cx.spawn(async move |this, cx| {
            let (mut ready, mut waited, mut next) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
            let mut told = None;
            loop {
                cx.background_executor().timer(REVIVE_LOOK).await;
                let look = this.update(cx, |t, cx| {
                    let (chat, text) = t.box_due(epoch, cx)?;
                    if keys::is_command(&text) {
                        ready = Duration::ZERO;
                        t.box_waits(chat, SHELL, text, &mut told, cx);
                        return Some(None);
                    }
                    if t.replies > 0 || !t.ready() {
                        ready = Duration::ZERO;
                        return Some(None);
                    }
                    waited += REVIVE_LOOK;
                    let asks = t.asks(&chat, cx);
                    ready = if !asks && t.at_box(cx) { ready + REVIVE_LOOK } else { Duration::ZERO };
                    if ready >= REVIVE_SETTLE && waited >= next {
                        return Some(Some(t.asks_now(&chat, cx)));
                    }
                    if ready.is_zero() && (asks || waited >= REVIVE_LIMIT) {
                        t.box_waits(chat, if asks { ASKS } else { NOT_READY }, text, &mut told, cx);
                    }
                    Some(None)
                });
                let Ok(Some(ask)) = look else { return };
                let Some(ask) = ask else { continue };
                let late = cx.background_executor().timer(SAYS_LIMIT);
                let says = smol::future::or(ask, async move {
                    late.await;
                    None
                })
                .await;
                if !matches!(this.update(cx, |t, cx| t.box_in(epoch, says, &mut told, cx)), Ok(true)) {
                    return;
                }
                (ready, next) = (Duration::ZERO, waited + SAYS_AGAIN);
            }
        })
        .detach();
    }

    /// The chat and its text, if that still waits for this connection's prompt.
    fn box_due(&mut self, epoch: u64, cx: &App) -> Option<(String, String)> {
        let ours = |h: &&Hand| h.epoch == epoch && self.epoch == epoch && h.at == HandAt::Waits;
        let chat = self.hand.as_ref().filter(ours)?.chat.clone();
        // (sent or emptied in another tab meanwhile)
        let text = self.box_text(&chat, cx).filter(|_| {
            let app = self.app.read(cx);
            self.live() && !app.in_chat(&chat) && !app.settings.chat_views.contains(&chat)
        });
        if text.is_none() {
            self.hand = None;
            self.wrote_gone(&Wrote::Box(chat.clone()));
        }
        Some((chat, text?))
    }

    /// The chat's computer has said whether it asks something (None: it couldn't say). The text goes in only if
    /// nothing speaks against it at this moment. True: go on waiting.
    fn box_in(&mut self, epoch: u64, says: Option<bool>, told: &mut Option<String>, cx: &mut Context<Self>) -> bool {
        let Some((chat, text)) = self.box_due(epoch, cx) else { return false };
        if says != Some(false) {
            self.box_waits(chat, if says.is_some() { ASKS } else { UNSURE }, text, told, cx);
            return true;
        }
        if keys::is_command(&text) || self.replies > 0 || !self.ready() || self.asks(&chat, cx) || !self.at_box(cx) {
            return true;
        }
        // (another tab with this chat puts it in)
        let Some(hold) = self.app.update(cx, |a, _| a.typed_hold(&chat)) else { return true };
        let before = self.pasting;
        self.pasted(&text, true, cx);
        if self.pasting == before {
            return true;
        }
        self.wrote_gone(&Wrote::Box(chat.clone()));
        self.hand = Some(Hand { chat, epoch, at: HandAt::Sent, text, hold: Some(hold) });
        false
    }

    /// Once for each text (`told`: the last one), so that a closed card stays closed and one that is open is not out of
    /// date.
    fn box_waits(&mut self, chat: String, why: &str, text: String, told: &mut Option<String>, cx: &mut Context<Self>) {
        if told.as_ref() != Some(&text) {
            *told = Some(text.clone());
            self.wrote_note(Wrote::Box(chat), "Your message is waiting to be sent", why.into(), text, cx);
        }
    }

    /// The list has it stopped at a prompt. (A turn that ended with a question is "idle": the text may be its answer.)
    fn asks(&self, chat: &str, cx: &App) -> bool {
        let s = self.app.read(cx).snap.session(chat);
        s.is_some_and(|s| s.alive && s.status.as_deref() == Some("waiting"))
    }

    /// The same, asked of the chat's computer now, because the list can be behind. Nobody can say it for a Codex
    /// chat: there only the list and the screen tell.
    pub(super) fn asks_now(&self, chat: &str, cx: &App) -> gpui::Task<Option<bool>> {
        #[cfg(test)]
        if let Some(says) = tests::SAYS.get() {
            return gpui::Task::ready(says);
        }
        let app = self.app.read(cx);
        if app.snap.session(chat).is_some_and(|s| s.is_codex()) {
            return gpui::Task::ready(Some(false));
        }
        let Some((machine, sid)) = chat.split_once(':') else { return gpui::Task::ready(None) };
        let (core, machine, sid) = (app.page_core.clone(), machine.to_string(), sid.to_string());
        cx.background_executor()
            .spawn(async move { core.requests(&machine, &sid).ok().map(|r| !r.asks.is_empty() || r.why.is_some()) })
    }

    /// The screen shows a text box with the keyboard in it, not a permission or a menu.
    /// (No while the list doesn't have the chat: whose box it would be isn't known.)
    pub(super) fn at_box(&self, cx: &App) -> bool {
        let Some(codex) = self.chat(cx).filter(|s| !s.is_acp()).map(|s| s.is_codex()) else { return false };
        if !self.takes_input() || !self.pending.is_empty() {
            return false;
        }
        let grid = self.term.grid();
        let row = |l: i32| (&grid[Line(l)]).into_iter().map(|c| c.c).collect::<String>();
        textbox::has_box(&(0..grid.screen_lines() as i32).map(row).collect::<Vec<_>>(), codex)
    }

    fn box_text(&self, chat: &str, cx: &App) -> Option<String> {
        if !self.same_home(cx) {
            return None;
        }
        self.app.read(cx).typed(chat).map(str::to_string)
    }

    /// The hub has all of a paste: text from the box is the terminal's from now on.
    pub(super) fn box_taken(&mut self, cx: &mut Context<Self>) {
        if self.pasting == 0
            && let Some(h) = self.hand.take_if(|h| h.at == HandAt::Sent)
        {
            self.box_done(h, cx);
        }
    }

    /// Text that was cut off, or that never goes in, is settled once its card is closed. Text that still waits for the
    /// prompt goes on waiting, and so does what was typed in another tab since the card (`shown`) was written.
    pub(super) fn box_card_closed(&mut self, shown: &str, cx: &mut Context<Self>) {
        if let Some(h) = self.hand.take_if(|h| h.at == HandAt::Cut) {
            return self.box_done(h, cx);
        }
        let Some(chat) = self.hand.as_ref().map(|h| h.chat.clone()) else { return };
        if keys::is_command(shown) && self.box_text(&chat, cx).as_deref() == Some(shown) {
            self.hand = None;
            self.app.update(cx, |a, cx| a.typed_taken(&chat, shown, cx));
        }
    }

    /// Only what went in is dropped. What was written in another tab since is next.
    fn box_done(&mut self, h: Hand, cx: &mut Context<Self>) {
        if !self.same_home(cx) {
            return;
        }
        let Hand { chat, text, hold, .. } = h;
        self.app.update(cx, |a, cx| a.typed_taken(&chat, &text, cx));
        drop(hold);
        self.hand_in(chat, cx);
    }

    /// Messages to this chat that didn't arrive, or may not have. A sleeping chat's page shows them itself; over a
    /// terminal each has a card until it is settled or closed.
    pub(super) fn tell_unsettled(&mut self, cx: &mut Context<Self>) {
        let mut open: Vec<Unsent> = vec![];
        if self.live() {
            let app = self.app.read(cx);
            let earlier = self.earlier.as_ref().map(|c| format!("{}:{}", c.machine, c.sid));
            open.extend(self.key.iter().chain(&earlier).flat_map(|k| app.unsent(k)));
        }
        self.uploads.retain(|u| match &u.state {
            UpState::Wrote(Wrote::Message(id), title, ..) => {
                open.iter().any(|u| u.id == *id && unsettled(u).0 == *title)
            }
            _ => true,
        });
        for u in open {
            let has =
                |x: &super::upload::Upload| matches!(&x.state, UpState::Wrote(Wrote::Message(id), ..) if *id == u.id);
            if !self.uploads.iter().any(has) {
                let (title, why) = unsettled(&u);
                self.wrote_note(Wrote::Message(u.id), title, why, u.text, cx);
            }
        }
    }

    pub(super) fn asleep_hidden(&mut self, cx: &mut Context<Self>) {
        self.asleep.retry = None;
        if let Some((p, _)) = &self.asleep.page {
            p.update(cx, |p, _| p.hide());
        }
        if self.stopped() && !self.asleep.put_away {
            // the tab clicked again is the chat clicked again
            (self.asleep.open, self.asleep.grab) = (true, true);
            self.forget_empty();
        }
        self.asleep.focused = false;
    }

    /// The list changed: the chat may be up, by a message or from another device.
    pub(super) fn asleep_list(&mut self, cx: &mut Context<Self>) {
        self.answers_in(cx);
        self.asleep.no_answer = false;
        if !self.can_start() {
            return;
        }
        let away = self.app.read(cx).snap.machine(&self.machine).is_some_and(|m| m.is_offline());
        if std::mem::replace(&mut self.asleep.away, away) && !away {
            self.forget_empty();
        }
        cx.notify();
        let Some((alive, _)) = self.listed(cx) else { return };
        if !alive {
            self.asleep.down = true;
            return;
        }
        let by_list = matches!(&self.phase, Phase::Need { message, .. } if message == STOPPED_AUTO);
        // (a message the server hasn't taken yet can still come back into the box)
        let sending = self.asleep.page.as_ref().is_some_and(|(p, _)| p.read(cx).sending(true));
        if self.unchecked || sending || !(by_list || self.asleep.down) {
            return;
        }
        if self.hidden_since.is_some() {
            self.phase = Phase::Parked;
            return self.changed(cx);
        }
        self.asleep.tried = None;
        self.connect(cx);
    }

    fn start_clicked(&mut self, cx: &mut Context<Self>) {
        if !self.can_start() {
            return;
        }
        match self.asleep.card.as_ref().map(|c| c.offers.as_slice()) {
            Some([one]) => {
                let way = one.way;
                self.start_way(way, cx)
            }
            _ => {
                self.ask_again();
            }
        }
        cx.notify();
    }

    /// An answer that offered nothing holds only for the moment it was given: the server is asked anew.
    fn forget_empty(&mut self) {
        if self.asleep.card.take_if(|c| c.offers.is_empty()).is_some() {
            self.asleep.stale = false;
            self.asleep.retry = None;
        }
    }

    /// "Send now" on this chat's list. The agent only hears it when it runs, so a sleeping chat asks first.
    pub(crate) fn send_answers(&mut self, cx: &mut Context<Self>) {
        if self.stopped() || self.can_start() {
            self.ask_again();
            self.asleep.quiet.pause();
        } else if self.ended() {
            self.ask_asleep(cx);
            self.asleep.asked = true;
            self.asleep.quiet.pause();
        }
        self.asleep.answers = true;
        self.answers_in(cx);
        cx.notify();
    }

    /// The chat is up: what waited goes to it.
    fn answers_in(&mut self, cx: &mut Context<Self>) {
        if !self.asleep.answers || !matches!(self.phase, Phase::Open) || self.listed(cx).is_none_or(|(up, _)| !up) {
            return;
        }
        self.asleep.answers = false;
        if let Some(key) = self.key.clone() {
            self.foryou.update(cx, |f, cx| f.send_all(&key, cx));
        }
    }

    fn ask_again(&mut self) {
        self.asleep.asked = true;
        self.asleep.tried = None;
        self.forget_empty();
        (self.asleep.open, self.asleep.grab, self.asleep.put_away) = (true, true, false);
    }

    /// The person's answer. A message that waited for it wakes the whole chat by itself; into a new chat, or one that
    /// a message can't wake, it goes as text in the box, not sent.
    fn choose(&mut self, way: Way, cx: &mut Context<Self>) {
        if !self.asleep.open || !self.can_start() {
            return;
        }
        let wakes = self.asleep.card.as_ref().and_then(|c| c.message_wakes).unwrap_or(!self.is_codex(cx));
        let sends = std::mem::take(&mut self.asleep.send) && way == Way::Whole && wakes;
        let page = self.asleep_page(cx);
        // (with a message in doubt no other can go: the chat starts, and this one waits in its prompt)
        let p = page.read(cx);
        let can = p.can_send(cx) && self.sid.as_ref() == Some(&p.sid);
        if sends && can && !p.typed().trim().is_empty() {
            self.asleep.open = false;
            self.asleep.answers = false; // (they go along with it)
            page.update(cx, |p, cx| p.send_now(cx));
            return cx.notify();
        }
        if self.asleep.answers && way == Way::Whole && wakes && can {
            self.asleep.open = false;
            self.asleep.answers = false;
            page.update(cx, |p, cx| p.send_answers(cx));
            return cx.notify();
        }
        self.start_way(way, cx);
    }

    /// The tab's own page tells how this job goes.
    pub fn tells_job(&self, id: &str) -> bool {
        self.asleep.job.as_deref() == Some(id)
    }

    fn try_again(&mut self, cx: &mut Context<Self>) {
        match self.asleep.tried {
            Some(way) => self.start_way(if self.asleep.made { Way::Whole } else { way }, cx),
            None => self.connect(cx),
        }
    }

    /// Escape, or a click beside the card: the chat stays asleep.
    fn not_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.face(cx) {
            Face::Ask(_) | Face::Failed(_) => {}
            _ => return cx.propagate(),
        }
        if !self.stopped() {
            self.rest(false, cx);
            self.changed(cx);
        }
        self.asleep.tried = None;
        self.asleep.send = false;
        self.asleep.answers = false;
        (self.asleep.open, self.asleep.grab, self.asleep.put_away) = (false, false, true);
        let page = self.asleep_page(cx);
        page.update(cx, |p, cx| p.focus(window, cx));
        cx.notify();
    }

    fn face(&self, cx: &App) -> Face {
        let sent = self.asleep.page.as_ref().is_some_and(|(p, _)| p.read(cx).sending(false));
        match &self.phase {
            Phase::Failed(why) => Face::Failed(ensure_stop(why)),
            p if p.connecting() => Face::Going(self.asleep.tried.map_or("Opening this chat", Way::starting)),
            _ if self.asleep.tried.is_some() => Face::Failed(NOT_UP.into()),
            _ if sent => Face::Going(Way::Whole.starting()),
            _ => match &self.asleep.card {
                Some(c) if self.asleep.open && c.shows_for(self.is_acp(cx)) => Face::Ask(c.clone()),
                _ => Face::Quiet,
            },
        }
    }

    /// A letter typed at the question is the start of a message.
    fn typed_at_card(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let text =
            k.key_char.as_deref().filter(|c| !k.modifiers.platform && !k.modifiers.control && !c.trim().is_empty());
        let (Some(text), Face::Ask(_)) = (text, self.face(cx)) else { return };
        if text.chars().any(char::is_control) || !self.asleep.main.as_ref().is_some_and(|m| m.is_focused(window)) {
            return;
        }
        self.asleep.open = false;
        self.asleep.answers = false; // (they go along with the message)
        self.asleep_page(cx).update(cx, |p, cx| {
            p.add_text(text, cx);
            p.focus(window, cx);
        });
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn asleep_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.stopped() {
            self.ask_wake(cx);
        }
        if let Phase::Job(j) = &self.phase {
            self.asleep.job = Some(j.clone());
        }
        let page = self.asleep_page(cx);
        let me = cx.entity();
        let over = self.asleep.over.get_or_insert_with(|| cx.new(|_| Over(me.downgrade()))).clone();
        let main = self.asleep.main.get_or_insert_with(|| cx.focus_handle()).clone();
        let face = self.face(cx);
        let card = self.asleep.card.as_ref();
        let acp = self.is_acp(cx);
        let rest = Rest {
            going: matches!(face, Face::Going(_)),
            // (after a start that went wrong too: a message never starts the chat another way than was chosen)
            ask: !self.stopped() || self.asleep.tried.is_some() || card.is_none_or(|c| !c.message_starts(acp)),
            start: face == Face::Quiet && card.is_some_and(|c| !c.offers.is_empty()),
            no_message: (self.is_codex(cx) && card.is_some_and(|c| c.message_wakes != Some(true)))
                .then_some(NO_MESSAGE),
            over: over.into(),
            screen: self.has_output.then(|| self.grid_view.clone().into()),
        };
        let source = self.find_source(cx);
        // (below the list's button, where that has the same corner)
        let beside = f32::from(window.viewport_size().width) >= BESIDE;
        let top = if beside && self.foryou.read(cx).shows(cx) { 34. } else { 0. };
        page.update(cx, |p, _| {
            p.rest = Some(rest);
            p.find = Some((self.find.clone(), source, top));
        });
        if page.read(cx).unread() {
            // the last screen stands in for the conversation
            self.find_sync(Theme::get(cx), cx);
        }

        let failed = matches!(face, Face::Failed(_));
        if failed && !std::mem::replace(&mut self.asleep.failed, failed) {
            // (Enter tries again, unless a message is being written)
            self.asleep.grab = page.read(cx).typed().trim().is_empty();
        }
        self.asleep.failed = failed;
        let inside = self.focus.contains_focused(window, cx);
        self.asleep.focused = inside;
        let asks = matches!(face, Face::Ask(_) | Face::Failed(_));
        if matches!(face, Face::Going(_)) {
            self.asleep.asked = false;
        }
        let (key, home) = (self.chat(cx).map(|s| s.key.clone()), self.focus.clone());
        let listed = self.foryou.update(cx, |f, cx| {
            f.set(key.map(crate::foryou::Scope::Chat), None);
            // (from there the keyboard goes on to the card, or to the box)
            f.home = Some(home);
            f.asleep = true;
            // (two questions with a Yes at once: this one first, unless the other is being answered)
            f.hushed = asks && !f.in_line(window, cx);
            f.has_keys(window, cx)
        });
        if std::mem::replace(&mut self.asleep.listed, listed) && !listed {
            self.asleep.quiet.pause();
        }
        // The card waits for whoever is at the list, its line or a question's button: Enter there isn't for it.
        let free = !listed
            && !self.find.read(cx).has_keys(window, cx)
            && (self.asleep.asked
                || self.focus.is_focused(window)
                || main.is_focused(window)
                || page.read(cx).at_box(window, cx));
        if asks && inside && free && (std::mem::take(&mut self.asleep.grab) || self.focus.is_focused(window)) {
            self.asleep.asked = false;
            window.focus(&main, cx);
        } else if !asks && (self.focus.is_focused(window) || main.is_focused(window)) {
            page.update(cx, |p, cx| p.focus(window, cx));
        }
        if inside && self.bell {
            self.bell = false;
            cx.emit(super::TermEvent::Changed);
        }

        self.show_changes(None, cx);
        let t = Theme::get(cx);
        let w = f32::from(window.viewport_size().width);
        let wide = w >= 1100.;
        let cont = self.continue_keys(&t, wide, cx);
        // Beside the conversation the list's button has room of its own only in a wide window.
        let above = w < BESIDE && self.foryou.read(cx).shows(cx);
        div()
            .id("term-tab")
            .key_context("Asleep")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NotNow, window, cx| this.not_now(window, cx)))
            .on_action(|_: &NextStop, window, cx| window.focus_next(cx))
            .on_action(|_: &PrevStop, window, cx| window.focus_prev(cx))
            .on_key_down(cx.listener(Self::typed_at_card))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            // (above the page, so the card doesn't cover it)
            .children(self.question(&t, cx))
            .child(self.foryou_line.clone())
            .child(self.changes.clone())
            .child(
                div()
                    .id("asleep-body")
                    .debug_selector(|| "asleep-body".into())
                    .group("term-drop")
                    .relative()
                    .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                        this.send_files(paths.paths().to_vec(), cx)
                    }))
                    .flex_1()
                    .min_h_0()
                    .when(above, |d| d.pt(px(42.)))
                    .child(page)
                    .child(div().absolute().top(px(8.)).right(px(14.)).child(self.foryou.clone()))
                    .children(self.uploads_el(&t, cx))
                    .child(self.drop_hint(&t)),
            )
            .child(self.strip(&t, wide, cont, div().into_any_element(), cx))
            .into_any_element()
    }

    /// The keyboard has only just come to the card from something else, and this was a key.
    fn too_soon(&self, ev: &ClickEvent) -> bool {
        matches!(ev, ClickEvent::Keyboard(_)) && self.asleep.quiet.dead(None)
    }

    /// A question in front of the tab is gone, and the keyboard is back here: a quick second Enter was for that one.
    pub(crate) fn pause_keys(&mut self, cx: &mut Context<Self>) {
        self.asleep.quiet.pause();
        self.for_you(cx).update(cx, |l, _| l.pause());
    }

    /// The terminal has taken the page's place: the keyboard, if it was in there, goes on in it.
    pub(super) fn asleep_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asleep.listed = false;
        // (the open list stays open over the terminal, and keeps it; so does the find bar)
        let open = self.foryou.read(cx).focus().contains_focused(window, cx) || self.find.read(cx).has_keys(window, cx);
        if std::mem::take(&mut self.asleep.focused) && !open {
            window.focus(&self.focus, cx);
        }
    }

    /// The quiet way back to the chat this one's summary is of.
    pub(super) fn earlier_btn(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let chat = self.earlier.clone()?;
        Some(
            ui::ghost(t, "term-earlier", Some("Earlier chat"), Some("history"))
                .role(Role::Button)
                .aria_label("Open the earlier chat")
                .tooltip(ui::tip_text("Open the original chat"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let chat = chat.clone();
                    this.app.update(cx, |_, cx| cx.emit(AppEvent::OpenAsleep(chat)));
                }))
                .into_any_element(),
        )
    }

    fn over(&mut self, w: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.foryou.read(cx).is_open();
        // The open list takes the right side: the card moves over if they'd overlap and there is room, and yields
        // in narrower windows so the list never covers the card. Closing the list brings the card back.
        let aside = open && (CARD_W + LIST_W + 12. ..CARD_W + 2. * LIST_W).contains(&w);
        let t = Theme::get(cx);
        let face = self.face(cx);
        let card = match &face {
            Face::Quiet => return None,
            Face::Going(line) => return Some(going(&t, line)),
            Face::Ask(_) | Face::Failed(_) if open && w > 0. && w < CARD_W + LIST_W + 12. => return None,
            Face::Ask(c) => self.ask_card(&t, c, cx),
            Face::Failed(why) => self.failed_card(&t, why, cx),
        };
        Some(
            div()
                .id("asleep-over")
                .absolute()
                .inset_0()
                .p(px(12.))
                .when(aside, |d| d.pr(px(LIST_W)))
                .flex()
                .items_center()
                .justify_center()
                .bg(t.bg.opacity(0.55))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.prevent_default();
                        this.not_now(window, cx);
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    fn ask_card(&self, t: &Theme, c: &Card, cx: &Context<Self>) -> AnyElement {
        let main = c.main().map(|o| o.way);
        let ask = (!c.offers.is_empty() && !c.ask.is_empty()).then(|| c.ask.clone());
        let mut buttons = div().mt(px(6.)).flex().flex_col().gap(px(8.));
        for o in &c.offers {
            let (way, first) = (o.way, Some(o.way) == main);
            let id = SharedString::from(format!("asleep-{}", way.how()));
            let (ink, dim) = if first { (t.on_accent, t.on_accent.opacity(0.85)) } else { (t.ink, t.dim) };
            let b = if first { ui::primary_btn(t, id, 0.) } else { ui::line_btn(t, id, 0.) };
            let mut said = o.label.clone();
            if o.best {
                said.push_str(", recommended");
            }
            buttons =
                buttons.child(
                    b.h_auto()
                        .w_full()
                        .px(px(14.))
                        .py(px(10.))
                        .font_weight(FontWeight::NORMAL)
                        .role(Role::Button)
                        .aria_label(said)
                        .when_some(o.why.clone(), |b, w| b.aria_description(w))
                        .when_some(self.asleep.main.as_ref().filter(|_| first), |b, f| b.track_focus(f))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            if !this.too_soon(ev) {
                                this.choose(way, cx)
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_x(px(8.))
                                        .text_size(px(13.5))
                                        .text_color(ink)
                                        .child(div().font_weight(FontWeight::SEMIBOLD).child(o.label.clone()))
                                        .when(o.best, |d| {
                                            d.child(div().text_size(px(12.)).text_color(dim).child("Recommended"))
                                        }),
                                )
                                .children(o.why.clone().map(|w| {
                                    ui::wrap(w).text_size(px(12.5)).line_height(relative(1.4)).text_color(dim)
                                })),
                        )
                        .when(first && !self.asleep.listed, |b| {
                            b.child(ui::kbd_in("↵", t.on_accent, t.on_accent.alpha(0.5)))
                        }),
                );
        }
        let say = [Some(c.title.clone()), ask.clone(), c.why.clone()].into_iter().flatten().collect::<Vec<_>>();
        self.sheet(t, &c.title, say.join(" "), cx)
            .children(ask.map(|a| body(t, a).text_color(t.ink2)))
            .children(c.why.clone().map(|w| body(t, w)))
            .when(!c.offers.is_empty(), |d| d.child(buttons))
            .into_any_element()
    }

    fn failed_card(&self, t: &Theme, why: &str, cx: &Context<Self>) -> AnyElement {
        let title = match self.asleep.tried {
            Some(Way::Summary) => "Couldn't start a new chat from the summary",
            _ => "Couldn't resume the chat",
        };
        self.sheet(t, title, format!("{title}. {why}"), cx)
            .child(body(t, why.to_string()))
            .child(
                div().mt(px(6.)).flex().child(
                    ui::primary_btn(t, "asleep-again", 34.)
                        .role(Role::Button)
                        .aria_label("Try again")
                        .when_some(self.asleep.main.as_ref(), |b, f| b.track_focus(f))
                        .child("Try again")
                        .when(!self.asleep.listed, |b| b.child(ui::kbd_in("↵", t.on_accent, t.on_accent.alpha(0.5))))
                        .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                            if !this.too_soon(ev) {
                                this.try_again(cx)
                            }
                        })),
                ),
            )
            .into_any_element()
    }

    fn sheet(&self, t: &Theme, title: &str, say: String, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("asleep-card")
            .debug_selector(|| "asleep-card".into())
            .role(Role::Group)
            .aria_label(say)
            .w(px(CARD_W))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .p(px(20.))
            .rounded(px(ui::R_SHEET))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        ui::wrap(title.to_string())
                            .flex_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink),
                    )
                    .child(
                        ui::icon_btn(t, "asleep-close", "x", 24.)
                            .role(Role::Button)
                            .aria_label("Keep chat asleep")
                            .tooltip(ui::tip_text("Keep chat asleep"))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.not_now(window, cx))),
                    ),
            )
    }
}

/// What the card over the terminal says of a message that isn't settled.
fn unsettled(u: &Unsent) -> (&'static str, String) {
    match &u.why {
        Some(why) => ("Your message wasn't sent", ensure_stop(why)),
        None => ("Switchboard couldn't confirm delivery", "Look in the chat before you send it again.".into()),
    }
}

fn body(t: &Theme, text: String) -> gpui::Div {
    ui::wrap(text).text_size(px(13.)).line_height(relative(1.5)).text_color(t.dim)
}

/// The one calm line while it starts.
fn going(t: &Theme, line: &'static str) -> AnyElement {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(16.))
        .flex()
        .justify_center()
        .child(
            div()
                .id("asleep-going")
                .role(Role::Group)
                .aria_label(line)
                .h(px(36.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(t.line2)
                .bg(t.panel2)
                .shadow(t.drop())
                .text_size(px(13.))
                .text_color(t.ink2)
                .child(ui::spinner("asleep-spin", 14., t.accent))
                .child(line),
        )
        .into_any_element()
}

/// What lies over the conversation, drawn by the page in its own place.
struct Over(gpui::WeakEntity<TermTab>);

impl Render for Over {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = f32::from(window.viewport_size().width);
        let el = self.0.update(cx, |t, cx| t.over(w, cx)).ok().flatten();
        // (no box of its own when there is nothing, so the conversation scrolls and is clicked as ever)
        el.unwrap_or_else(|| div().absolute().into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Start;
    use gpui::{Focusable, TestAppContext, VisualTestContext};
    use sb_core::term::ws::{FromHub, ToHub};
    use serde_json::json;

    fn board(app: &Entity<AppState>, status: &str, agent: &str, cx: &mut TestAppContext) {
        board_of(true, app, status, agent, cx);
    }

    fn board_of(online: bool, app: &Entity<AppState>, status: &str, agent: &str, cx: &mut TestAppContext) {
        let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": online, "sessions": [
            {"sid": "a", "title": "One", "agent": agent, "kind": "background", "status": status,
             "active": 1791782300}]}]});
        app.update(cx, |a, cx| {
            a.live = true;
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// The tab of a sleeping chat, with the keyboard in it. The server's answer is the test's to give.
    fn asleep_tab<'a>(
        agent: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<TermTab>, Entity<AppState>, &'a mut VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::term::bind_keys);
        board(&app, "stopped", agent, cx);
        let (tab, cx) = cx.add_window_view(|window, cx| {
            let mut t = TermTab::new(Start::Stopped("studio:a".into()), cx);
            t.asleep.asking = true;
            window.focus(&t.focus, cx);
            t
        });
        cx.run_until_parked();
        (tab, app, cx)
    }

    fn says(tab: &Entity<TermTab>, res: Result<serde_json::Value, CoreError>, cx: &mut VisualTestContext) {
        tab.update(cx, |t, cx| {
            t.took_offer(res.map(|v| serde_json::from_value(v).unwrap()), cx);
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn offers(best: &str, hows: &[&str]) -> Result<serde_json::Value, CoreError> {
        let offers: Vec<_> = hows.iter().map(|h| json!({"how": h, "label": h, "recommended": *h == best})).collect();
        Ok(json!({"asleep": true, "question": "This chat is asleep. Do you want to start it?", "why": "Why.",
            "offers": offers}))
    }

    fn old() -> Result<serde_json::Value, CoreError> {
        Err(CoreError::Server { status: 404, message: "not found".into() })
    }

    fn face(tab: &Entity<TermTab>, cx: &mut VisualTestContext) -> Face {
        tab.update(cx, |t, cx| t.face(cx))
    }

    /// Down and up: a focused button is pressed when the key comes back up.
    fn press_enter(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        cx.run_until_parked();
    }

    /// Whether the keyboard is on the card's main button, or in the text box.
    fn at_main(tab: &Entity<TermTab>, cx: &mut VisualTestContext) -> bool {
        tab.update_in(cx, |t, window, _| t.asleep.main.as_ref().is_some_and(|m| m.is_focused(window)))
    }

    fn ways(tab: &Entity<TermTab>, cx: &mut VisualTestContext) -> Vec<Way> {
        match face(tab, cx) {
            Face::Ask(c) => c.offers.iter().map(|o| o.way).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[gpui::test]
    fn it_opens_to_read_and_asks_when_the_server_has_answered(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        tab.read_with(cx, |t, _| assert!(t.sleeping() && t.asleep.page.is_some(), "the conversation is there at once"));
        assert_eq!(face(&tab, cx), Face::Quiet);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        assert_eq!(ways(&tab, cx), [Way::Whole, Way::Summary]);
        assert!(at_main(&tab, cx));
        press_enter(cx);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, Some(Way::Summary), "Enter starts the recommended one"));
    }

    #[gpui::test]
    fn another_model_leaves_the_chats_page_alone(cx: &mut TestAppContext) {
        for (agent, follows) in [("antigravity", false), ("opencode", false), ("claude", true)] {
            let (tab, _, cx) = asleep_tab(agent, cx);
            tab.update(cx, |t, cx| {
                t.follow_job("j1".into(), cx);
                assert_eq!(matches!(t.phase, Phase::Job(_)), follows, "{agent}");
            });
        }
    }

    #[gpui::test]
    fn finding_text_keeps_the_question_and_starts_nothing(cx: &mut TestAppContext) {
        for asked_first in [true, false] {
            let (tab, _, cx) = asleep_tab("claude", cx);
            cx.update(|_, cx| crate::find::bind_keys(cx));
            if asked_first {
                says(&tab, offers("summary", &["whole", "summary"]), cx);
                assert!(at_main(&tab, cx));
            }
            tab.update_in(cx, |t, window, cx| t.find_in(window, cx));
            cx.run_until_parked();
            if !asked_first {
                says(&tab, offers("summary", &["whole", "summary"]), cx);
            }
            assert!(matches!(face(&tab, cx), Face::Ask(_)), "{asked_first}");
            cx.simulate_keystrokes("a b enter shift-enter");
            press_enter(cx);
            tab.update_in(cx, |t, window, cx| {
                assert!(t.find.read(cx).has_keys(window, cx), "{asked_first}");
                assert_eq!((t.asleep.tried, t.sleeping()), (None, true));
                assert_eq!(t.asleep_page(cx).read(cx).typed(), "", "nothing went into the message");
            });
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            tab.update_in(cx, |t, _, cx| {
                assert!(!t.find.read(cx).is_open());
                assert!(matches!(t.face(cx), Face::Ask(_)), "the question stays available");
            });
        }
    }

    #[gpui::test]
    fn a_server_that_is_away_is_not_asked_on_every_frame(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        tab.update(cx, |t, cx| {
            t.took_offer(Err(CoreError::Unreachable), cx);
            assert!(t.asleep.no_answer && t.asleep.card.is_none());
        });
        // the list has news: asked again
        board(&app, "stopped", "claude", cx);
        tab.read_with(cx, |t, _| assert!(!t.asleep.no_answer));
    }

    #[gpui::test]
    fn an_older_server_offers_yes_and_todays_start_fresh(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, old(), cx);
        assert_eq!(ways(&tab, cx), [Way::Whole, Way::Summary]);
        let Face::Ask(c) = face(&tab, cx) else { panic!() };
        assert!(c.why.is_none() && !c.told && c.offers.iter().all(|o| !o.best));
        press_enter(cx);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, Some(Way::Whole)));
    }

    #[gpui::test]
    fn with_one_offer_start_needs_no_question(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole"]), cx);
        assert_eq!(ways(&tab, cx), [Way::Whole]);
        cx.simulate_keystrokes("escape");
        assert_eq!(face(&tab, cx), Face::Quiet);
        tab.update(cx, |t, cx| {
            assert!(t.stopped(), "it sleeps on");
            t.start_clicked(cx);
            assert_eq!(t.face(cx), Face::Going("Resuming this chat"));
        });
    }

    #[gpui::test]
    fn escape_leaves_it_asleep_and_start_asks_again(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole", "summary"]), cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(face(&tab, cx), Face::Quiet);
        // the keyboard is in the box: what is typed is a message
        cx.simulate_input("hi");
        tab.read_with(cx, |t, cx| assert_eq!(t.asleep.page.as_ref().unwrap().0.read(cx).typed(), "hi"));
        // another tab and back: put away is put away
        tab.update(cx, |t, cx| t.hide(cx));
        cx.run_until_parked();
        assert_eq!(face(&tab, cx), Face::Quiet);
        tab.update(cx, |t, cx| t.start_clicked(cx));
        assert_eq!(ways(&tab, cx).len(), 2);
    }

    const KEY: &str = "studio:a";

    /// The sleeping chat's agent asks one thing, and `asks` is what the server asks about it.
    fn needy(
        tab: &Entity<TermTab>,
        asks: serde_json::Value,
        cx: &mut VisualTestContext,
    ) -> Entity<crate::foryou::ForYou> {
        cx.update(|_, cx| crate::view::bind_keys(cx));
        let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
            {"sid": "a", "title": "One", "agent": "claude", "kind": "background", "status": "stopped",
             "active": 1791782300, "todo": {"open": 1, "rev": 1}, "asks": asks}]}]});
        let (app, list) = tab.read_with(cx, |t, cx| (t.app.clone(), t.for_you(cx)));
        app.update(cx, |a, cx| {
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            cx.notify();
        });
        cx.run_until_parked();
        list.update(cx, |l, cx| {
            l.fill(KEY, json!([{"id": "yes", "text": "May it go up?", "answer": "yesno", "at": 1}]), cx)
        });
        cx.run_until_parked();
        list
    }

    fn in_list(list: &Entity<crate::foryou::ForYou>, cx: &mut VisualTestContext) -> bool {
        list.update_in(cx, |l, window, cx| l.has_keys(window, cx))
    }

    #[gpui::test]
    fn the_list_opens_over_a_sleeping_chat_and_escape_closes_only_it(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        let list = needy(&tab, json!([]), cx);
        says(&tab, offers("whole", &["whole"]), cx);
        assert!(at_main(&tab, cx));
        list.update_in(cx, |l, window, cx| l.toggle(window, cx));
        cx.run_until_parked();
        assert!(in_list(&list, cx) && !at_main(&tab, cx), "the keyboard is in the list, and only there");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!list.read_with(cx, |l, _| l.is_open()));
        assert!(matches!(face(&tab, cx), Face::Ask(_)), "the card is still there");
        assert!(at_main(&tab, cx), "with the keyboard");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(face(&tab, cx), Face::Quiet);
    }

    #[gpui::test]
    fn in_a_small_window_the_open_list_and_the_card_stand_side_by_side(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        cx.simulate_resize(gpui::size(px(900.), px(600.)));
        let list = needy(&tab, json!([]), cx);
        says(&tab, offers("whole", &["whole"]), cx);
        let card = |cx: &mut VisualTestContext| cx.debug_bounds("asleep-card").unwrap();
        let before = card(cx);
        list.update_in(cx, |l, window, cx| l.toggle(window, cx));
        cx.run_until_parked();
        let (now, panel) = (card(cx), cx.debug_bounds("fy-panel").unwrap());
        assert!(before.right() > panel.left(), "it would be under the list");
        assert!(now.right() <= panel.left() && now.left() >= px(0.) && now.size.width == px(CARD_W), "{now:?}");
        cx.simulate_resize(gpui::size(px(1440.), px(900.)));
        cx.run_until_parked();
        assert_eq!(card(cx).center().x, px(720.), "with room for both it stays in the middle");
    }

    #[gpui::test]
    fn what_blocks_waits_until_the_card_is_gone(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        let list = needy(&tab, json!([]), cx);
        let one = json!([{"id": "yes", "text": "May it go up?", "answer": "yesno", "blocks": true, "at": 1}]);
        list.update(cx, |l, cx| l.fill(KEY, one, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("fy-line").is_some());
        says(&tab, offers("whole", &["whole"]), cx);
        assert!(matches!(face(&tab, cx), Face::Ask(_)));
        assert!(cx.debug_bounds("fy-line").is_none(), "one question at a time");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("fy-line").is_some());
    }

    #[gpui::test]
    fn the_card_waits_while_the_list_has_the_keyboard(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        let list = needy(&tab, json!([]), cx);
        list.update_in(cx, |l, window, cx| l.toggle(window, cx));
        cx.run_until_parked();
        assert!(in_list(&list, cx));
        says(&tab, offers("whole", &["whole"]), cx);
        assert!(matches!(face(&tab, cx), Face::Ask(_)));
        assert!(in_list(&list, cx) && !at_main(&tab, cx), "the card doesn't take it");
        // Enter is an answer to the agent, and starts nothing
        list.update(cx, |l, _| l.wake());
        let n = list.read_with(cx, |l, cx| l.went(KEY, cx));
        press_enter(cx);
        assert_eq!(list.read_with(cx, |l, cx| l.went(KEY, cx)), n + 1);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, None));
        // the list closes: the card has the keyboard, and a quick Enter was still for the list
        list.update_in(cx, |l, window, cx| l.toggle(window, cx));
        cx.run_until_parked();
        assert!(at_main(&tab, cx));
        press_enter(cx);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, None));
        assert!(matches!(face(&tab, cx), Face::Ask(_)));
        tab.update(cx, |t, _| t.asleep.quiet.wake());
        press_enter(cx);
        assert!(!matches!(face(&tab, cx), Face::Ask(_)), "a moment later it is meant");
    }

    #[gpui::test]
    fn a_question_about_a_sub_chat_shows_over_a_sleeping_chat(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        let top = |cx: &mut VisualTestContext| cx.debug_bounds("asleep-body").unwrap().origin.y;
        assert_eq!(top(cx), px(0.));
        let ask = json!([{"id": "q-1", "by": "switchboard", "about": {"do": "start", "agent": "codex", "on": "Studio",
            "why": [{"text": "Rules.", "items": []}]}}]);
        needy(&tab, ask, cx);
        let app = tab.read_with(cx, |t, _| t.app.clone());
        app.read_with(cx, |a, _| assert_eq!(a.open_starts(a.snap.session(KEY).unwrap()).len(), 1));
        says(&tab, offers("whole", &["whole"]), cx);
        assert!(top(cx) > px(60.), "it stands above the page, and the card doesn't cover it");
    }

    #[gpui::test]
    fn send_now_asks_before_it_starts_a_sleeping_chat(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        let list = needy(&tab, json!([]), cx);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        let send = |cx: &mut VisualTestContext| {
            list.update_in(cx, |l, window, cx| {
                l.show(window, cx);
                l.send(&[KEY.to_string()], window, cx)
            });
            cx.run_until_parked();
        };
        let waits = |cx: &mut VisualTestContext| tab.read_with(cx, |t, _| (t.asleep.answers, t.asleep.tried));
        send(cx);
        assert!(matches!(face(&tab, cx), Face::Ask(_)) && at_main(&tab, cx), "the question, with the keyboard");
        assert!(!list.read_with(cx, |l, _| l.is_open()));
        assert_eq!(waits(cx), (true, None), "nothing started");
        press_enter(cx);
        assert_eq!(waits(cx), (true, None), "nor by the second press of a double Enter");
        // no: it sleeps on, and nothing goes out later
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!((face(&tab, cx), waits(cx)), (Face::Quiet, (false, None)));
        // yes, whole: the message that wakes it takes them along, and what is in the box stays
        let page = page_of(&tab, cx);
        send(cx);
        page.update(cx, |p, cx| p.add_text("later", cx));
        tab.update(cx, |t, cx| t.choose(Way::Whole, cx));
        assert_eq!(waits(cx), (false, None));
        page.read_with(cx, |p, _| assert!(p.sending(false) && p.typed() == "later"));
    }

    #[gpui::test]
    fn answers_wait_until_a_chat_from_a_summary_is_up(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        needy(&tab, json!([]), cx);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        tab.update(cx, |t, cx| t.send_answers(cx));
        cx.run_until_parked();
        tab.update(cx, |t, cx| {
            t.choose(Way::Summary, cx);
            assert_eq!((t.asleep.tried, t.asleep.answers), (Some(Way::Summary), true));
            (t.phase, t.key, t.sid) = (Phase::Open, Some("studio:b".into()), Some("b".into()));
            t.asleep_opened(cx);
            assert!(t.asleep.answers, "the list doesn't have it as running yet");
            let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "b", "title": "One", "agent": "claude", "kind": "background", "status": "idle"}]}]});
            t.app.update(cx, |a, _| {
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
            });
            t.asleep_list(cx);
            assert!(!t.asleep.answers, "now they went");
        });
    }

    /// A chat's list has its sub-chats' things too: the question is about the chat that sleeps.
    #[gpui::test]
    fn send_now_for_a_sleeping_sub_chat_asks_about_that_one(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::term::bind_keys);
        let (v, cx) = cx.add_window_view(|window, cx| crate::view::BoardView::new(None, window, cx));
        for (up, sheet) in [(true, false), (false, false), (true, true), (false, true)] {
            let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "a", "title": "One", "kind": "background", "status": if up { "idle" } else { "stopped" }},
                {"sid": "b", "title": "Two", "kind": "background", "status": "stopped",
                 "parent": {"machine": "studio", "sid": "a"},
                 "todo": {"open": 0, "unsent": 1, "rev": 1}}]}]});
            app.update(cx, |a, _| {
                a.live = true;
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            });
            let first = cx.update(|_, cx| cx.new(|cx| TermTab::new(Start::Stopped(KEY.into()), cx)));
            first.update(cx, |t, _| {
                t.asleep.asking = true;
                if up {
                    t.phase = Phase::Open;
                }
            });
            v.update(cx, |v, cx| {
                (v.tabs, v.tab, v.float) = (vec![], 0, None);
                if sheet {
                    v.place(first.clone(), crate::place::Place::Float, cx);
                } else {
                    (v.tabs, v.tab) = (vec![first.clone()], 1);
                }
            });
            assert_eq!(v.read_with(cx, |v, _| v.float.is_some()), sheet);
            let list = first.read_with(cx, |t, cx| t.for_you(cx));
            let sub = app.read_with(cx, |a, _| a.snap.session("studio:b").unwrap().parent.clone());
            assert_eq!(sub.as_deref(), Some(KEY));
            list.update_in(cx, |l, window, cx| l.send(&["studio:b".to_string()], window, cx));
            cx.run_until_parked();
            first.read_with(cx, |t, _| assert!(!t.asleep.answers && t.asleep.tried.is_none(), "not this one ({up})"));
            let (tabs, at) = v.read_with(cx, |v, _| (v.tabs.clone(), v.tab));
            assert_eq!((tabs.len(), at), (2, 2), "the sub-chat opens in front ({up})");
            assert!(v.read_with(cx, |v, _| v.float.is_none()), "nothing lies over the question");
            tabs[1].read_with(cx, |t, _| {
                assert_eq!(t.key.as_deref(), Some("studio:b"));
                assert!(t.sleeping() && t.asleep.open && t.asleep.answers, "it asks ({up})");
                assert_eq!(t.asleep.tried, None);
            });
        }
    }

    #[gpui::test]
    fn send_now_asks_each_sleeping_chat_once(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::term::bind_keys);
        app.update(cx, |a, _| {
            a.live = true;
            let raw = json!({"machines":[{"name":"work", "label":"Work", "online":true,
                "sessions":[{"sid":"a","agent":"claude","active":1791782300,"status":"stopped","kind":"background","title":"One"},
                            {"sid":"b","agent":"claude","active":1791782300,"status":"stopped","kind":"background","title":"Two"}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        let (v, cx) = cx.add_window_view(|window, cx| crate::view::BoardView::new(None, window, cx));
        cx.run_until_parked();
        let list = v.read_with(cx, |v, _| v.foryou.clone());
        list.update_in(cx, |l, window, cx| l.send(&["work:a".into(), "work:b".into(), "work:a".into()], window, cx));
        cx.run_until_parked();
        v.read_with(cx, |v, cx| {
            assert_eq!(v.tabs.len(), 2);
            for tab in &v.tabs {
                let t = tab.read(cx);
                assert!(t.asleep.answers && t.asleep.open && t.asleep.tried.is_none());
            }
        });
    }

    #[gpui::test]
    fn send_now_on_the_board_opens_the_chat_with_the_question(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::term::bind_keys);
        board(&app, "stopped", "claude", cx);
        let (v, cx) = cx.add_window_view(|window, cx| crate::view::BoardView::new(None, window, cx));
        cx.run_until_parked();
        let list = v.read_with(cx, |v, _| v.foryou.clone());
        list.update_in(cx, |l, window, cx| l.send(&[KEY.to_string()], window, cx));
        cx.run_until_parked();
        let tab = v.read_with(cx, |v, _| v.tabs[0].clone());
        tab.read_with(cx, |t, _| {
            assert!(t.sleeping() && t.asleep.open && t.asleep.answers);
            assert_eq!(t.asleep.tried, None);
        });
    }

    #[gpui::test]
    fn a_letter_at_the_question_starts_a_message(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole"]), cx);
        cx.simulate_keystrokes("h");
        assert_eq!(face(&tab, cx), Face::Quiet);
        cx.simulate_input("i");
        tab.read_with(cx, |t, cx| assert_eq!(t.asleep.page.as_ref().unwrap().0.read(cx).typed(), "hi"));
        // sent, it stays in the box and the question is back: nothing wakes silently
        press_enter(cx);
        assert_eq!(ways(&tab, cx), [Way::Whole]);
        let page = tab.read_with(cx, |t, _| t.asleep.page.as_ref().unwrap().0.clone());
        page.read_with(cx, |p, _| assert!(p.typed() == "hi" && !p.sending(false)));
        // the answer sends it
        press_enter(cx);
        assert!(!matches!(face(&tab, cx), Face::Ask(_)));
        page.read_with(cx, |p, _| assert_eq!(p.typed(), ""));
    }

    #[gpui::test]
    fn a_message_for_a_summary_goes_along_unsent(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        // written in the box while the card is open: both stay
        let page = tab.read_with(cx, |t, _| t.asleep.page.as_ref().unwrap().0.clone());
        page.update_in(cx, |p, window, cx| p.focus(window, cx));
        cx.simulate_input("go on");
        assert_eq!(ways(&tab, cx).len(), 2);
        press_enter(cx);
        page.read_with(cx, |p, _| assert_eq!(p.typed(), "go on"));
        assert!(at_main(&tab, cx));
        press_enter(cx);
        page.read_with(cx, |p, _| assert!(p.typed() == "go on" && !p.sending(false)));
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, Some(Way::Summary)));
    }

    #[gpui::test]
    fn two_clicks_start_it_once(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole", "summary"]), cx);
        tab.update(cx, |t, cx| {
            t.start_way(Way::Whole, cx);
            let first = t.epoch;
            t.start_way(Way::Whole, cx);
            t.start_way(Way::Summary, cx);
            t.start_clicked(cx);
            assert_eq!((t.epoch, t.asleep.tried), (first, Some(Way::Whole)));
            // nor once the server has taken it
            t.phase = Phase::Job("j".into());
            t.start_way(Way::Summary, cx);
            assert!(t.follows_job("j"));
        });
    }

    #[gpui::test]
    fn a_failed_start_says_why_and_can_be_tried_again(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        let fail = |cx: &mut VisualTestContext| {
            tab.update(cx, |t, cx| {
                t.start_way(Way::Summary, cx);
                assert_eq!(t.face(cx), Face::Going("Starting a new chat from a summary"));
                t.epoch += 1; // (the test's server never answers)
                t.phase = Phase::Job("j".into());
                t.on_app(&AppEvent::JobFailed { id: "j".into(), error: "Studio is full".into() }, cx);
            });
            cx.run_until_parked();
        };
        fail(cx);
        assert_eq!(face(&tab, cx), Face::Failed("Studio is full.".into()));
        press_enter(cx);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, Some(Way::Summary)));
        fail(cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(face(&tab, cx), Face::Quiet);
        tab.read_with(cx, |t, _| assert!(t.stopped()));
    }

    #[gpui::test]
    fn a_chat_that_wakes_by_itself_closes_the_question(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole"]), cx);
        assert_eq!(ways(&tab, cx).len(), 1);
        tab.update(cx, |t, _| t.asleep.down = true);
        board(&app, "idle", "claude", cx);
        tab.update(cx, |t, cx| {
            assert!(!t.stopped() && !matches!(t.face(cx), Face::Ask(_)));
            t.opened(cx);
            cx.notify();
            assert!(!t.sleeping() && t.asleep.page.is_none());
        });
        cx.run_until_parked();
        tab.update_in(cx, |t, window, _| assert!(t.focus.is_focused(window), "the keyboard is the terminal's"));
    }

    #[gpui::test]
    fn what_the_server_says_runs_is_not_asked_about(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        tab.update(cx, |t, cx| {
            let on_its_way = json!({"asleep": false, "offers": [], "job": "j", "job_machine": "server"});
            t.took_offer(Ok(serde_json::from_value(on_its_way).unwrap()), cx);
            assert!(t.follows_job("j"));
            // it wasn't running after all: the second time it is asked about
            t.rest(true, cx);
            t.took_offer(Ok(serde_json::from_value(json!({"asleep": false})).unwrap()), cx);
            assert!(matches!(t.face(cx), Face::Ask(_)));
        });
    }

    #[gpui::test]
    fn a_codex_chat_says_a_message_cannot_wake_it(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("codex", cx);
        says(&tab, offers("whole", &["whole"]), cx);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        tab.read_with(cx, |t, cx| {
            let r = t.asleep.page.as_ref().unwrap().0.read(cx).rest.clone().unwrap();
            assert_eq!((r.no_message, r.start), (Some(NO_MESSAGE), true));
        });
        // a server that can: the box is there to write in
        let mut can = offers("whole", &["whole"]).unwrap();
        can["message_wakes"] = json!(true);
        tab.update(cx, |t, cx| t.rest(true, cx));
        says(&tab, Ok(can), cx);
        assert_eq!(ways(&tab, cx), [Way::Whole], "it still asks");
        tab.read_with(cx, |t, cx| {
            assert!(t.asleep.page.as_ref().unwrap().0.read(cx).rest.as_ref().unwrap().no_message.is_none());
        });
    }

    #[gpui::test]
    fn a_summary_opens_in_the_same_tab_with_a_way_back(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        tab.update(cx, |t, cx| {
            t.start_way(Way::Summary, cx);
            t.phase = Phase::Job("j".into());
            let done =
                AppEvent::JobDone { id: "j".into(), machine: Some("studio".into()), sid: Some("b".into()), bg: None };
            t.on_app(&done, cx);
            assert_eq!(t.key.as_deref(), Some("studio:b"));
            assert_eq!(t.earlier.as_ref().map(|c| c.sid.as_str()), Some("a"));
        });
    }

    #[gpui::test]
    fn a_chat_put_to_sleep_under_the_tab_in_front_asks_nothing(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        tab.update(cx, |t, cx| t.stopped_under(cx));
        says(&tab, offers("whole", &["whole"]), cx);
        assert_eq!(face(&tab, cx), Face::Quiet);
        tab.update(cx, |t, cx| t.hide(cx));
        assert_eq!(ways(&tab, cx).len(), 1, "looked at again: now it asks");
        tab.read_with(cx, |t, cx| assert!(t.focus_handle(cx) == t.focus));
    }

    fn page_of(tab: &Entity<TermTab>, cx: &mut VisualTestContext) -> Entity<ChatPage> {
        tab.update(cx, |t, cx| t.asleep_page(cx))
    }

    /// The chat's terminal opens, with nothing on its screen yet. What it sends to the hub.
    fn attach(tab: &Entity<TermTab>, cx: &mut VisualTestContext) -> smol::channel::Receiver<ToHub> {
        let (tx, rx) = smol::channel::unbounded();
        tab.update(cx, |t, cx| {
            t.epoch += 1;
            (t.conn, t.phase, t.fresh) = (Some(tx), Phase::Hub, true);
            t.opened(cx);
            cx.notify();
        });
        cx.run_until_parked();
        rx
    }

    /// Claude Code asks for bracketed pastes and draws its prompt.
    fn prompt(tab: &Entity<TermTab>, cx: &mut VisualTestContext) {
        tab.update(cx, |t, cx| t.on_hub(t.epoch, vec![FromHub::Data(BOX.into())], cx));
    }

    const BOX: &str = "\x1b[?2004h\x1b[2J\x1b[H* Done.\r\n────────────\r\n❯ \r\n────────────\r\n  ? for shortcuts";
    const PERMISSION: &str = "\x1b[2J\x1b[H────────────\r\n Bash command\r\n   ls\r\n Do you want to proceed?\r\n \
        ❯ 1. Yes\r\n   2. No\r\n\r\n Esc to cancel";

    thread_local! {
        /// What the chat's computer says when it is asked whether the chat asks something. The outer None: it is asked.
        pub(super) static SAYS: std::cell::Cell<Option<Option<bool>>> = const { std::cell::Cell::new(Some(Some(false))) };
        /// The next `/api/wake` reply when a test exercises an automatic retry.
        pub(super) static NEXT_WAKE: std::cell::RefCell<Option<Result<ApiWake, CoreError>>> = const { std::cell::RefCell::new(None) };
    }

    fn draws(tab: &Entity<TermTab>, screen: &str, cx: &mut VisualTestContext) {
        tab.update(cx, |t, cx| t.on_hub(t.epoch, vec![FromHub::Data(screen.into())], cx));
    }

    #[gpui::test]
    fn what_blocks_shows_when_the_chat_comes_up_under_the_card(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        let list = needy(&tab, json!([]), cx);
        says(&tab, offers("whole", &["whole"]), cx);
        assert!(list.read_with(cx, |l, _| l.hushed), "the card is up");
        // started from another device, with no frame in between
        let _rx = attach(&tab, cx);
        assert!(!list.read_with(cx, |l, _| l.hushed));
    }

    #[gpui::test]
    fn text_never_goes_into_a_permission_that_the_list_does_not_know_yet(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("y", cx));
        tab.update(cx, |t, _| t.asleep.down = true);
        board(&app, "idle", "claude", cx);
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        // the chat's computer knows of it, or can't say
        for says in [Some(true), None] {
            SAYS.set(Some(says));
            wait(REVIVE_LIMIT, cx);
            assert_eq!(sent(&rx), "");
            assert_eq!(cards(&tab, cx).len(), 1);
        }
        // the screen has it, also when it came while the computer was asked
        SAYS.set(Some(Some(false)));
        draws(&tab, PERMISSION, cx);
        tab.update(cx, |t, cx| assert!(t.box_in(t.epoch, Some(false), &mut None, cx)));
        wait(REVIVE_LIMIT, cx);
        assert_eq!(sent(&rx), "");
        assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some("y"));
        draws(&tab, BOX, cx);
        wait(REVIVE_LIMIT, cx);
        assert_eq!(sent(&rx), "\x1b[200~y\x1b[201~");
        assert!(cards(&tab, cx).is_empty());
    }

    #[gpui::test]
    fn text_that_would_be_a_command_stays_on_its_card(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("!ls", cx));
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(REVIVE_LIMIT * 2, cx);
        assert_eq!(sent(&rx), "");
        let card = cards(&tab, cx);
        assert_eq!(card.iter().map(|c| c.2.as_str()).collect::<Vec<_>>(), ["!ls"], "to copy");
        assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some("!ls"));
        // it would never go in, so closing the card is the end of it
        tab.update(cx, |t, cx| t.close_card(card[0].0, cx));
        assert_eq!(kept(&app, "studio:a", cx), None);
        wait(REVIVE_LIMIT, cx);
        assert_eq!((sent(&rx).as_str(), cards(&tab, cx).len()), ("", 0));
    }

    #[gpui::test]
    fn closing_a_card_never_drops_text_it_did_not_show(cx: &mut TestAppContext) {
        for (was, is) in [("go on", "!ls"), ("!ls", "!ls and more"), ("!ls", "go on")] {
            let (tab, app, cx) = asleep_tab("claude", cx);
            page_of(&tab, cx).update(cx, |p, cx| p.add_text(was, cx));
            let rx = attach(&tab, cx);
            wait(REVIVE_LIMIT, cx);
            let card = cards(&tab, cx);
            assert_eq!(card[0].2, was);
            // changed in another tab, and this card closed before it says so
            app.update(cx, |a, cx| a.typed_put("studio:a", is, cx));
            tab.update(cx, |t, cx| t.close_card(card[0].0, cx));
            assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some(is));
            wait(REVIVE_LIMIT, cx);
            let card = cards(&tab, cx);
            assert_eq!(card.iter().map(|c| c.2.as_str()).collect::<Vec<_>>(), [is], "a card for the new text");
            assert_eq!(sent(&rx), "");
        }
    }

    #[gpui::test]
    fn only_a_first_mark_makes_it_a_command(cx: &mut TestAppContext) {
        // (tried with the real agents: after a space or an empty line it is text, and / waits for Enter)
        for text in [" !ls", "\n!ls", "/status"] {
            assert!(!keys::is_command(text), "{text:?}");
        }
        assert!(keys::is_command("\x1b!ls"), "the escape is gone once it is pasted");
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("!ls", cx));
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(REVIVE_LIMIT, cx);
        // changed in another tab: now it goes in
        app.update(cx, |a, cx| a.typed_put("studio:a", "/status", cx));
        wait(REVIVE_LIMIT, cx);
        assert_eq!(sent(&rx), "\x1b[200~/status\x1b[201~");
        assert!(cards(&tab, cx).is_empty());
    }

    #[gpui::test]
    fn with_the_chat_in_two_tabs_its_text_goes_in_once_and_none_is_dropped(cx: &mut TestAppContext) {
        let (one, app, cx) = asleep_tab("claude", cx);
        let two = cx.update(|_, cx| cx.new(|cx| TermTab::new(Start::Stopped("studio:a".into()), cx)));
        page_of(&one, cx).update(cx, |p, cx| p.add_text("go", cx));
        cx.run_until_parked();
        page_of(&two, cx).update(cx, |p, cx| {
            assert_eq!(p.typed(), "go", "one text, whichever tab it's in");
            p.add_text("on", cx);
        });
        cx.run_until_parked();
        let all = kept(&app, "studio:a", cx).unwrap();
        assert!(all.starts_with("go") && all.ends_with("on"));
        page_of(&one, cx).read_with(cx, |p, _| assert_eq!(p.typed(), all));
        let (a, b) = (attach(&one, cx), attach(&two, cx));
        prompt(&one, cx);
        prompt(&two, cx);
        wait(REVIVE_LIMIT, cx);
        let (a, b) = if a.is_empty() { (b, a) } else { (a, b) };
        assert_eq!((sent(&a).matches("go").count(), sent(&b).as_str()), (1, ""), "only one of them puts it in");
        // more is written before the hub has it
        app.update(cx, |s, cx| s.typed_put("studio:a", &format!("{all} now"), cx));
        for tab in [&one, &two] {
            tab.update(cx, |t, cx| t.on_hub(t.epoch, vec![FromHub::Pasted], cx));
        }
        assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some(" now"));
        wait(REVIVE_LIMIT, cx);
        assert_eq!(sent(&a) + &sent(&b), "\x1b[200~ now\x1b[201~");
    }

    fn wait(by: Duration, cx: &mut VisualTestContext) {
        for _ in 0..by.as_millis() / REVIVE_LOOK.as_millis() {
            cx.executor().advance_clock(REVIVE_LOOK);
            cx.run_until_parked();
        }
    }

    fn sent(rx: &smol::channel::Receiver<ToHub>) -> String {
        let bytes = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|m| match m {
            ToHub::Input(b) | ToHub::Paste(b) => Some(b),
            _ => None,
        });
        String::from_utf8(bytes.flatten().collect()).unwrap()
    }

    fn kept(app: &Entity<AppState>, chat: &str, cx: &mut VisualTestContext) -> Option<String> {
        app.read_with(cx, |a, _| a.typed(chat).map(str::to_string))
    }

    /// The cards over the terminal with text the person wrote: which, and the text.
    fn cards(tab: &Entity<TermTab>, cx: &mut VisualTestContext) -> Vec<(u64, &'static str, String)> {
        tab.read_with(cx, |t, _| {
            let card = |u: &crate::term::upload::Upload| match &u.state {
                UpState::Wrote(_, title, _, text) => Some((u.id, *title, text.clone())),
                _ => None,
            };
            t.uploads.iter().filter_map(card).collect()
        })
    }

    #[gpui::test]
    fn enter_after_a_failed_start_never_starts_it_another_way(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("summary", &["whole", "summary"]), cx);
        let page = page_of(&tab, cx);
        page.update_in(cx, |p, window, cx| p.focus(window, cx));
        cx.simulate_input("go on");
        press_enter(cx);
        let fail = |cx: &mut VisualTestContext| {
            tab.update(cx, |t, cx| {
                t.epoch += 1; // (the test's server never answers)
                t.phase = Phase::Job("j".into());
                t.on_app(&AppEvent::JobFailed { id: "j".into(), error: "Studio is full".into() }, cx);
            });
            cx.run_until_parked();
        };
        press_enter(cx);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, Some(Way::Summary)));
        fail(cx);
        // the keyboard is with the text: Enter there goes to Try again and sends nothing
        assert!(!at_main(&tab, cx));
        press_enter(cx);
        assert_eq!(face(&tab, cx), Face::Failed("Studio is full.".into()));
        page.read_with(cx, |p, _| assert!(p.typed() == "go on" && !p.sending(false)));
        assert!(at_main(&tab, cx));
        press_enter(cx);
        tab.read_with(cx, |t, _| assert_eq!(t.asleep.tried, Some(Way::Summary)));
        page.read_with(cx, |p, _| assert!(p.typed() == "go on" && !p.sending(false)));
        // the summary is made, and its chat doesn't open: the page is still the old chat's
        tab.update(cx, |t, cx| {
            t.epoch += 1;
            t.phase = Phase::Job("j".into());
            let done =
                AppEvent::JobDone { id: "j".into(), machine: Some("studio".into()), sid: Some("b".into()), bg: None };
            t.on_app(&done, cx);
            t.epoch += 1;
            t.phase = Phase::Failed("No terminal".into());
            cx.notify();
        });
        cx.run_until_parked();
        page.update(cx, |p, cx| p.send(cx));
        cx.run_until_parked();
        page.read_with(cx, |p, _| assert!(p.typed() == "go on" && !p.sending(false), "not to the old chat"));
        tab.update(cx, |t, cx| {
            t.try_again(cx);
            assert_eq!((t.sid.as_deref(), t.asleep.tried), (Some("b"), Some(Way::Whole)), "no summary of a summary");
        });
    }

    #[gpui::test]
    fn a_reply_goes_in_alone_and_the_box_text_after_it(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("hm", cx));
        tab.update(cx, |t, cx| t.reply_when_open("Yes".into(), |_, _| {}, cx));
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(Duration::from_secs(6), cx);
        assert_eq!(sent(&rx), "\x1b[200~Yes\x1b[201~\r\x1b[200~hm\x1b[201~");
        // kept until the hub has it
        assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some("hm"));
        tab.update(cx, |t, cx| t.on_hub(t.epoch, vec![FromHub::Pasted], cx));
        assert_eq!(kept(&app, "studio:a", cx), None);
    }

    #[gpui::test]
    fn several_lines_go_in_as_one_text_also_when_another_device_wakes_it(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("a\nb", cx));
        tab.update(cx, |t, _| t.asleep.down = true);
        board(&app, "idle", "claude", cx);
        let rx = attach(&tab, cx);
        // the hub says "open" long before the prompt is there
        wait(REVIVE_LIMIT + REVIVE_SETTLE, cx);
        assert_eq!(sent(&rx), "", "a line break would send the first line");
        assert_eq!(cards(&tab, cx).iter().map(|c| c.2.as_str()).collect::<Vec<_>>(), ["a\nb"], "and it's said");
        let card = cards(&tab, cx)[0].0;
        tab.update(cx, |t, cx| t.close_card(card, cx));
        assert!(kept(&app, "studio:a", cx).is_some(), "closing the card throws nothing away");
        prompt(&tab, cx);
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "\x1b[200~a\rb\x1b[201~");
        assert!(cards(&tab, cx).is_empty());
    }

    #[gpui::test]
    fn box_text_waits_while_the_chat_asks_something(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("go on", cx));
        tab.update(cx, |t, _| t.asleep.down = true);
        board(&app, "waiting", "claude", cx);
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(REVIVE_LIMIT + REVIVE_SETTLE, cx);
        assert_eq!(sent(&rx), "", "a permission has no place for it");
        assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some("go on"));
        assert_eq!(cards(&tab, cx).iter().map(|c| c.2.as_str()).collect::<Vec<_>>(), ["go on"]);
        board(&app, "idle", "claude", cx);
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "\x1b[200~go on\x1b[201~");
        assert!(cards(&tab, cx).is_empty());
    }

    #[gpui::test]
    fn a_waiting_card_goes_once_its_text_was_settled_while_the_link_was_away(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("go on", cx));
        attach(&tab, cx);
        draws(&tab, PERMISSION, cx);
        wait(REVIVE_LIMIT + REVIVE_SETTLE, cx);
        assert_eq!(cards(&tab, cx).len(), 1);
        tab.update(cx, |t, _| (t.conn, t.phase) = (None, Phase::Dial));
        app.update(cx, |a, cx| a.typed_put("studio:a", "", cx));
        let rx = attach(&tab, cx);
        assert!(cards(&tab, cx).is_empty());
        prompt(&tab, cx);
        wait(REVIVE_LIMIT, cx);
        assert_eq!(sent(&rx), "");
    }

    #[gpui::test]
    fn box_text_cut_off_by_a_lost_link_is_shown_and_not_pasted_twice(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("a\nb", cx));
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "\x1b[200~a\rb\x1b[201~");
        for _ in 0..2 {
            // the link went before the hub had all of it
            let rx = attach(&tab, cx);
            prompt(&tab, cx);
            wait(REVIVE_SETTLE * 2, cx);
            assert_eq!(sent(&rx), "");
            assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some("a\nb"));
        }
        let shown = cards(&tab, cx);
        assert_eq!((shown.len(), shown[0].1), (1, "The connection dropped while sending your text."));
        tab.update(cx, |t, cx| t.close_card(shown[0].0, cx));
        assert_eq!(kept(&app, "studio:a", cx), None);
    }

    #[gpui::test]
    fn showing_the_sleeping_page_does_not_repeat_an_unconfirmed_paste(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("go on", cx));
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "\x1b[200~go on\x1b[201~");
        tab.update(cx, |t, cx| {
            t.asleep.asking = true;
            t.ask_asleep(cx);
            let _ = t.asleep_page(cx);
        });
        let rx = attach(&tab, cx);
        prompt(&tab, cx);
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "");
        assert_eq!(cards(&tab, cx)[0].1, "The connection dropped while sending your text.");
    }

    #[gpui::test]
    fn what_is_typed_outlives_the_tab(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole", "summary"]), cx);
        let page = page_of(&tab, cx);
        page.update_in(cx, |p, window, cx| p.focus(window, cx));
        cx.simulate_input("go on");
        press_enter(cx);
        assert_eq!(kept(&app, "studio:a", cx).as_deref(), Some("go on"), "while it waits for the answer too");
        tab.update(cx, |t, cx| t.closed(cx));
        // the chat again: the text is in the box, and the question is asked all the same
        let again = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                cx.new(|cx| {
                    let mut t = TermTab::new(Start::Stopped("studio:a".into()), cx);
                    t.asleep.asking = true;
                    t
                })
            })
        };
        let two = again(cx);
        page_of(&two, cx).read_with(cx, |p, _| assert_eq!(p.typed(), "go on"));
        says(&two, offers("whole", &["whole", "summary"]), cx);
        assert_eq!(ways(&two, cx).len(), 2);
        // a summary's chat takes over in the tab: the text goes along
        two.update(cx, |t, cx| {
            (t.sid, t.key) = (Some("b".into()), Some("studio:b".into()));
            assert_eq!(t.asleep_page(cx).read(cx).typed(), "go on");
        });
        assert_eq!((kept(&app, "studio:a", cx), kept(&app, "studio:b", cx).as_deref()), (None, Some("go on")));
        // emptied by hand
        page.update_in(cx, |p, window, cx| p.focus(window, cx));
        cx.simulate_input("x");
        assert!(kept(&app, "studio:a", cx).is_some());
        cx.simulate_keystrokes("backspace backspace backspace backspace backspace backspace");
        assert_eq!(kept(&app, "studio:a", cx), None);
        // running by the time it is opened: the terminal gets it
        let rx = attach(&two, cx);
        prompt(&two, cx);
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "", "the list doesn't have the new chat yet, so whose box it is isn't known");
        app.update(cx, |a, _| {
            let list = &mut a.snap.machines[0].sessions;
            let mut b = list[0].clone();
            (b.sid, b.key) = ("b".into(), "studio:b".into());
            list.push(b);
        });
        wait(REVIVE_SETTLE * 2, cx);
        assert_eq!(sent(&rx), "\x1b[200~go on\x1b[201~");
    }

    #[gpui::test]
    fn a_message_in_doubt_stays_in_view_over_the_terminal(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        app.update(cx, |a, _| {
            let (chat, id, text) = (a.storage_key("studio:a"), "m".into(), "deploy it".into());
            a.settings.unsent.push(Unsent { chat, id, text, at: AppState::now(), why: None });
        });
        tab.update(cx, |t, _| t.asleep.page = None); // (opened again)
        says(&tab, offers("whole", &["whole", "summary"]), cx);
        page_of(&tab, cx).update(cx, |p, cx| p.add_text("and then", cx));
        // no second message can go, so Yes starts the chat and keeps the text
        tab.update(cx, |t, cx| {
            (t.asleep.open, t.asleep.send) = (true, true);
            t.choose(Way::Whole, cx);
            assert_eq!(t.face(cx), Face::Going("Resuming this chat"));
            assert_eq!(t.asleep_page(cx).read(cx).typed(), "and then");
        });
        let _rx = attach(&tab, cx);
        let shown = cards(&tab, cx);
        assert_eq!(
            shown.iter().map(|c| (c.1, c.2.as_str())).collect::<Vec<_>>(),
            [("Switchboard couldn't confirm delivery", "deploy it")]
        );
        // it is known now, and it was a no
        let no = sb_core::talk::Outcome::Refused("Studio is full".into());
        app.update(cx, |a, cx| a.unsent_is("m", &no, cx));
        cx.run_until_parked();
        let shown = cards(&tab, cx);
        assert_eq!((shown.len(), shown[0].1), (1, "Your message wasn't sent"));
        tab.update(cx, |t, cx| t.close_card(shown[0].0, cx));
        cx.run_until_parked();
        assert!(cards(&tab, cx).is_empty() && app.read_with(cx, |a, _| a.settings.unsent.is_empty()));
    }

    #[gpui::test]
    fn cant_be_reached_goes_away_once_the_computer_is_back(cx: &mut TestAppContext) {
        let (tab, app, cx) = asleep_tab("claude", cx);
        let gone = || {
            Ok(json!({"asleep": true, "question": "Studio can't be reached right now.", "why": "Later.",
            "offers": []}))
        };
        board_of(false, &app, "stopped", "claude", cx);
        says(&tab, gone(), cx);
        assert!(ways(&tab, cx).is_empty());
        tab.update(cx, |t, _| t.asleep.asking = true);
        board(&app, "stopped", "claude", cx);
        tab.read_with(cx, |t, _| assert!(t.asleep.card.is_none(), "asked anew"));
        says(&tab, offers("whole", &["whole"]), cx);
        assert_eq!(ways(&tab, cx), [Way::Whole]);
        // the list never said it was away: asked again when the question comes up again
        tab.update(cx, |t, cx| t.rest(true, cx));
        says(&tab, gone(), cx);
        cx.simulate_keystrokes("escape");
        tab.update(cx, |t, cx| {
            t.asleep.asking = true;
            t.hide(cx);
            t.start_clicked(cx);
            assert!(t.asleep.card.is_none() && t.asleep.open);
        });
    }

    #[gpui::test]
    fn cant_tell_shows_reason_holds_message_and_asks_again(cx: &mut TestAppContext) {
        let why = "Studio can't tell right now if this chat is running. Try again in a minute.";
        // Test both the new server (`message_wakes: false`) and an older server (`message_wakes: true`).
        for wakes in [false, true] {
            let (tab, _, cx) = asleep_tab("claude", cx);
            tab.update(cx, |t, _| t.asleep.asking = false);
            says(
                &tab,
                Ok(json!({
                    "asleep": true,
                    "question": "Can't check this chat right now.",
                    "why": why,
                    "offers": [],
                    "message_wakes": wakes,
                })),
                cx,
            );
            match face(&tab, cx) {
                Face::Ask(c) => {
                    assert_eq!(c.title, "Can't check this chat right now.");
                    assert_eq!(c.why.as_deref(), Some(why));
                    assert!(c.offers.is_empty());
                }
                other => panic!("expected Ask card with reason for wakes={wakes}, got {other:?}"),
            }
            tab.read_with(cx, |t, cx| {
                let r = t.asleep.page.as_ref().unwrap().0.read(cx).rest.clone().unwrap();
                assert!(r.ask, "message must be held while chat state is unknown (wakes={wakes})");
            });
            // After WAKE_AGAIN the tab asks the server again on its own and updates to the new offers.
            let next = serde_json::from_value(offers("whole", &["whole", "summary"]).unwrap()).unwrap();
            NEXT_WAKE.with(|w| *w.borrow_mut() = Some(Ok(next)));
            cx.background_executor.advance_clock(WAKE_AGAIN);
            cx.run_until_parked();
            assert_eq!(ways(&tab, cx), [Way::Whole, Way::Summary]);
        }
    }

    #[gpui::test]
    fn open_list_hides_asleep_card_in_narrow_window_and_restores_it(cx: &mut TestAppContext) {
        let (tab, _, cx) = asleep_tab("claude", cx);
        says(&tab, offers("whole", &["whole", "summary"]), cx);
        tab.update(cx, |t, cx| {
            assert!(t.over(600., cx).is_some(), "visible when the list is closed");
        });
        let foryou = tab.read_with(cx, |t, _| t.foryou.clone());
        foryou.update_in(cx, |f, window, cx| f.show(window, cx));
        cx.run_until_parked();
        tab.update(cx, |t, cx| {
            assert!(t.over(600., cx).is_none(), "narrow window yields so the open list never covers the card");
            assert!(t.over(900., cx).is_some(), "wider window shifts the card aside instead");
            assert!(matches!(t.face(cx), Face::Ask(_)), "the ask itself is not dismissed");
        });
        foryou.update_in(cx, |f, window, cx| f.close(window, cx));
        cx.run_until_parked();
        tab.update(cx, |t, cx| {
            assert!(t.over(600., cx).is_some(), "closing the list restores the card immediately");
        });
    }
}
