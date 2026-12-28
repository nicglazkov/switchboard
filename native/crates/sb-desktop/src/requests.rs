//! Claude asks for a permission, has a question or a plan, and the person answers it here, without the terminal (#231,
//! sb_core::request). The board's card has it in short; the details have the whole text and the boxes to type in.
//!
//! It comes and goes with the list, so an answer on another device takes it away here too. Every answer names the
//! request it was given for. Nothing is picked beforehand, nothing goes by itself, and an answer in doubt stays in doubt
//! until the person or the list says otherwise.

use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, WindowId, div, prelude::*, px,
    relative,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::Session;
use sb_core::accounts::Agent;
use sb_core::ask::Ask;
use sb_core::fmt;
use sb_core::request::{self, Prompt, Reply};
use sb_core::startask::Sent;
use sb_core::talk::{ApiRequest, Choice, Outcome, outcome};
use std::collections::{HashMap, HashSet};

use crate::askcard::{btn, field, label, section};
use crate::state::AppState;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// A look for a request's whole text that failed, or came back without it, is tried again after this many seconds.
const AGAIN: f64 = 8.;

/// What this app knows about the open requests, by their ids.
#[derive(Default)]
pub struct Requests {
    home: Option<String>,
    full: HashMap<String, ApiRequest>,
    /// Chats whose requests are being read, and when a look failed last and why.
    reading: HashSet<String>,
    failed: HashMap<String, (f64, String)>,
    sent: HashMap<String, Sent>,
    /// The open ones, and which of them are here in full: the buttons stay dead for a moment after that changed.
    quiet: ui::Quiet<Vec<String>>,
}

/// What a waiting chat's card is.
pub enum Stand<'a> {
    /// Not at a prompt that can be told from here (or a computer too old for it).
    Other,
    /// The request to answer now, and how many wait behind it.
    Card(&'a ApiRequest, usize),
    /// Answered here; the list doesn't know yet.
    Sent,
    Terminal {
        why: String,
        open: bool,
        /// Answering is off for that computer, and Settings has the switch.
        switch: bool,
    },
}

impl AppState {
    pub fn stand<'a>(&self, s: &'a Session) -> Stand<'a> {
        let has = |f: &str| self.snap.machine(&s.machine).is_some_and(|m| m.features.iter().any(|x| x == f));
        match s.prompt(has("answer")) {
            None => Stand::Other,
            Some(Prompt::Terminal { why, open }) => {
                let off = s.asks_why.as_deref() == Some("off") && !s.is_codex();
                Stand::Terminal { why, open, switch: off && has("claude_answers") }
            }
            Some(Prompt::Card(_)) => {
                let open: Vec<_> =
                    s.requests.iter().filter(|r| self.requests.sent.get(&r.id) != Some(&Sent::Done)).collect();
                open.first().map_or(Stand::Sent, |r| Stand::Card(r, open.len() - 1))
            }
        }
    }

    /// What a waiting chat asks in its own words, answered by typing. Never while it stands at a prompt that has a card or
    /// belongs to its terminal: Enter there could say yes to it.
    pub fn ask_of(&self, s: &Session, now: f64) -> Option<Ask> {
        matches!(self.stand(s), Stand::Other).then(|| s.ask_now(now)).flatten()
    }

    pub(crate) fn request_click(&self, ev: &ClickEvent) -> bool {
        !self.requests.quiet.dead(Some(ev))
    }

    pub(crate) fn request_status(&self, id: &str) -> Option<&Sent> {
        self.requests.sent.get(id)
    }

    /// The whole text of a request, once it was read.
    pub fn request_text(&self, id: &str) -> Option<&ApiRequest> {
        self.requests.full.get(id)
    }

    /// After a new list or an answer: forgets what is gone, says what became of an answer that was in doubt, and reads
    /// the whole text of what is new.
    pub fn settle_requests(&mut self, cx: &mut Context<Self>) {
        let home = self.chat_home();
        if self.requests.home.as_ref().is_some_and(|previous| previous != &home) {
            self.requests = Requests::default();
        }
        self.requests.home = Some(home);
        let mut open: Vec<String> = Vec::new();
        let mut want = Vec::new();
        for s in self.snap.sessions() {
            open.extend(s.requests.iter().map(|r| r.id.clone()));
            let away = self.snap.machine(&s.machine).is_some_and(|m| m.is_offline());
            if !away && s.requests.iter().any(|r| !self.requests.full.contains_key(&r.id)) {
                want.push((s.key.clone(), s.machine.clone(), s.sid.clone()));
            }
        }
        let q = &mut self.requests;
        q.full.retain(|id, _| open.contains(id));
        q.failed.retain(|key, _| want.iter().any(|w| w.0 == *key));
        let mut news = Vec::new();
        q.sent.retain(|id, how| {
            if open.contains(id) || *how == Sent::Going {
                return true;
            }
            match how {
                Sent::Unsure => news.push((
                    "Switchboard couldn't confirm your answer.",
                    "The question has closed. Open the chat to see what happened.".to_string(),
                )),
                Sent::Refused(why) => news
                    .push(("The chat rejected your answer.", format!("{why} Check the chat before answering again."))),
                _ => {}
            }
            false
        });
        open.retain(|id| q.sent.get(id) != Some(&Sent::Done));
        open.extend(q.full.keys().map(|id| format!("{id} in full")));
        open.sort();
        q.quiet.see(open);
        for (title, why) in news {
            self.toast(title, Some(why), true, cx);
        }
        let now = Self::now();
        for (key, m, sid) in want {
            let soon = self.requests.failed.get(&key).is_some_and(|(at, _)| now - at < AGAIN);
            if soon || !self.requests.reading.insert(key.clone()) {
                continue;
            }
            let home = self.chat_home();
            let core = self.page_core.clone();
            self.call(
                cx,
                move |_| core.requests(&m, &sid),
                move |st, res, cx| {
                    if st.chat_home() != home {
                        return;
                    }
                    st.requests.reading.remove(&key);
                    match res {
                        Ok(r) => st.requests_read(key, r.asks),
                        Err(e) => {
                            st.requests.failed.insert(key, (AppState::now(), e.to_string()));
                        }
                    }
                    st.settle_requests(cx);
                    cx.notify();
                },
            );
        }
    }

    fn requests_read(&mut self, key: String, asks: Vec<ApiRequest>) {
        let own = asks.into_iter().filter(|a| a.by.as_deref() != Some("switchboard"));
        self.requests.full.extend(own.map(|a| (a.id.clone(), a)));
        // Closed there, and still in the list here: the next list says so. Asking again at once would never stop.
        let full = &self.requests.full;
        if self.snap.session(&key).is_some_and(|s| s.requests.iter().any(|r| !full.contains_key(&r.id))) {
            self.requests.failed.insert(
                key,
                (Self::now(), "The question may have closed. Check the chat for its latest status.".into()),
            );
        } else {
            self.requests.failed.remove(&key);
        }
    }

    /// The person's answer to one request. One click is one answer, whichever window it comes from, and only one that the
    /// text on screen offers. `seen`: the form of the request the button stood beside.
    pub fn answer_request(&mut self, key: &str, seen: &ApiRequest, reply: Reply, cx: &mut Context<Self>) {
        let id = seen.id.clone();
        if self.requests.home.as_ref() != Some(&self.chat_home())
            || self.requests.quiet.dead(None)
            || matches!(self.requests.sent.get(&id), Some(Sent::Going | Sent::Done))
            // An answer to a closed question can turn into a new message on the server.
            || (self.requests.sent.get(&id) == Some(&Sent::Unsure) && reply.has_text())
            || !seen.fits(&reply)
            || self.needs_home(cx)
        {
            return;
        }
        // (the question may have gone under the click)
        let Some(s) = self.snap.session(key).filter(|s| s.requests.iter().any(|r| r.id == id)) else { return };
        let (m, sid) = (s.machine.clone(), s.sid.clone());
        self.requests.sent.insert(id.clone(), Sent::Going);
        let id2 = id.clone();
        let core = self.page_core.clone();
        let home = self.chat_home();
        self.call(
            cx,
            move |_| core.answer_request(&m, &sid, &id2, &reply),
            move |st, res, cx| {
                if st.chat_home() != home {
                    return;
                }
                let how = match outcome(&res) {
                    Outcome::Done => Sent::Done,
                    Outcome::Unsure => Sent::Unsure,
                    Outcome::Refused(why) => Sent::Refused(why),
                };
                st.requests.sent.insert(id, how);
                st.settle_requests(cx);
                st.refresh(cx);
                cx.notify();
            },
        );
        cx.notify();
    }
}

/// What is picked and typed for one request, in the window that shows the details. Text fields belong to a window; what
/// was typed moves along.
pub struct RequestForm {
    pub(crate) id: String,
    win: WindowId,
    pub(crate) picks: Vec<Vec<usize>>,
    pub(crate) typed: Vec<Entity<InputState>>,
    pub(crate) say: Entity<InputState>,
    _subs: Vec<Subscription>,
}

fn small(t: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    ui::wrap(text).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.dim)
}

fn heading(t: &Theme, text: String, size: f32) -> gpui::Div {
    ui::wrap(text)
        .text_size(crate::ui::font(size))
        .line_height(relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.ink)
}

/// Text exactly as it is: line breaks included, and no characters joined into one the way this font does with "--" or "!=".
fn exact(t: &Theme, text: String) -> gpui::Div {
    ui::wrap(text)
        .w_full()
        .px(px(9.))
        .py(px(7.))
        .rounded(px(ui::R_CTRL))
        .bg(t.bg2)
        .font_family(crate::theme::NUM)
        .font_features(ui::no_ligatures())
        .text_size(crate::ui::font(12.))
        .line_height(relative(1.5))
        .text_color(t.ink)
}

impl BoardView {
    /// Makes (or keeps) the fields for the request that the details of chat `key` show in this window.
    pub fn request_inputs(&mut self, key: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = key else { return };
        let req = {
            let app = self.app.read(cx);
            app.snap.session(key).and_then(|s| match app.stand(s) {
                Stand::Card(r, _) => app.request_text(&r.id).cloned(),
                _ => None,
            })
        };
        let Some(r) = req else {
            if self.request.is_some() {
                self.ask_focus = false;
            }
            return;
        };
        self.prepare_form(r, window, cx);
    }

    /// One button of a request. Its id has the request's, so a press that began on another one's button is no click here.
    #[allow(clippy::too_many_arguments)]
    fn request_btn(
        &self,
        c: &Ctx,
        s: &Session,
        r: &ApiRequest,
        choice: Choice,
        reply: Option<Reply>,
        word: &str,
        at: &str,
    ) -> AnyElement {
        let t = c.t;
        let going = c.app.requests.sent.get(&r.id) == Some(&Sent::Going);
        let unsure = c.app.requests.sent.get(&r.id) == Some(&Sent::Unsure);
        let off = going
            || reply.is_none()
            || c.app.away().is_some()
            || (unsure && reply.as_ref().is_some_and(Reply::has_text));
        let (key, seen) = (s.key.clone(), r.clone());
        btn(&t, SharedString::from(format!("req-{}-{at}-{}", choice.key(), r.id)), false, false)
            .when(at == "b", |d| d.min_h(crate::ui::font(28.)).py(px(3.)).text_size(crate::ui::font(12.5)))
            .role(Role::Button)
            .aria_label(format!("{word}. {}", r.heading()))
            .child(label(word.to_string()))
            .when(off, |d| d.opacity(ui::OFF).cursor_default())
            .on_click(c.cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let Some(reply) = reply.clone() else { return };
                if let Some(form) = this.request.as_ref().filter(|f| f.id == seen.id)
                    && !reply.matches_note(&form.say.read(cx).value())
                {
                    cx.notify();
                    return;
                }
                this.app.update(cx, |st, cx| {
                    if !st.requests.quiet.dead(Some(ev)) {
                        st.answer_request(&key, &seen, reply, cx);
                    }
                });
            }))
            .into_any_element()
    }

    /// How an answer stands, under the buttons.
    fn request_news(&self, c: &Ctx, r: &ApiRequest) -> Option<AnyElement> {
        let t = c.t;
        let (text, bad) = match c.app.requests.sent.get(&r.id)? {
            Sent::Going => ("Sending your answer".to_string(), false),
            Sent::Done => return None,
            Sent::Unsure => ("Not sure your answer arrived. Check Terminal before answering again.".to_string(), true),
            Sent::Refused(why) => (why.clone(), true),
        };
        Some(small(&t, text).when(bad, |d| d.text_color(t.bad)).into_any_element())
    }

    fn open_terminal_btn(&self, c: &Ctx, s: &Session, at: &str) -> AnyElement {
        let key = s.key.clone();
        btn(&c.t, SharedString::from(format!("req-term-{at}-{}", s.key)), false, false)
            .when(at == "b", |d| d.min_h(crate::ui::font(28.)).py(px(3.)).text_size(crate::ui::font(12.5)))
            .role(Role::Button)
            .aria_label("Open the terminal")
            .child(label("Open the terminal"))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.enter(key.clone(), cx)
            }))
            .into_any_element()
    }

    /// On the chat's card in Needs you: what it wants in one line, and the answers that line is enough for. The rest is in
    /// the details. `open`: they show it already.
    pub fn request_quick(&self, c: &Ctx, s: &Session, open: bool) -> Option<AnyElement> {
        let t = c.t;
        let col = div().w_full().min_w_0().flex().flex_col().gap(px(6.));
        let (r, more) = match c.app.stand(s) {
            Stand::Other => return None,
            Stand::Sent => return Some(small(&t, "Answer sent.").into_any_element()),
            Stand::Terminal { why, open: can, .. } => {
                let what =
                    s.needs.clone().map(|n| ui::wrap(n).text_size(crate::ui::font(12.5)).line_clamp(2).text_ellipsis());
                return Some(
                    col.children(what.map(|w| w.text_color(t.ink2)))
                        .when(!open, |d| {
                            d.child(small(&t, why))
                                .when(can, |d| d.child(div().flex().child(self.open_terminal_btn(c, s, "b"))))
                        })
                        .into_any_element(),
                );
            }
            Stand::Card(r, more) => (r, more),
        };
        let head = heading(&t, r.heading(), 12.5);
        if open {
            return Some(col.child(head).into_any_element());
        }
        let offers = r.offers();
        // A short form without its yes, or a question: the whole of it is one click away.
        let whole = !offers.iter().any(|c| matches!(c, Choice::Allow | Choice::Approve));
        let key = s.key.clone();
        let word = if r.kind.as_deref() == Some("question") { "Answer question" } else { "Review full request" };
        let line = r.line.clone().filter(|l| !l.trim().is_empty());
        let mono = r.kind.as_deref() == Some("permission");
        Some(
            col.child(head)
                .children(line.map(|l| {
                    // (a line that a yes is offered beside is never cut)
                    let l = if mono {
                        exact(&t, l)
                    } else {
                        ui::wrap(l).text_size(crate::ui::font(12.5)).text_color(t.ink2)
                    };
                    l.when(whole, |d| d.line_clamp(3).text_ellipsis())
                }))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .when(whole, |d| {
                            d.child(
                                btn(&t, SharedString::from(format!("req-more-{}", r.id)), true, false)
                                    .min_h(crate::ui::font(28.))
                                    .py(px(3.))
                                    .text_size(crate::ui::font(12.5))
                                    .role(Role::Button)
                                    .aria_label(word.to_string())
                                    .child(label(word))
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.select(Some(key.clone()), cx)
                                    })),
                            )
                        })
                        .children(
                            offers.iter().map(|x| self.request_btn(c, s, r, *x, Some(Reply::just(*x)), x.label(), "b")),
                        ),
                )
                .children(self.request_news(c, r))
                .children(waiting(&t, more))
                .into_any_element(),
        )
    }

    /// At the top of the details: the whole text, the choices, and the boxes to type in.
    pub fn request_card(&self, c: &Ctx, s: &Session, offline: bool) -> Option<AnyElement> {
        let t = c.t;
        let card = div()
            .id(SharedString::from(format!("req-card-{}", s.key)))
            .mt(px(12.))
            .w_full()
            .min_w_0()
            .p(px(ui::PAD_CARD))
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .shadow(vec![Theme::ring(t.need.alpha(0.55))])
            .flex()
            .flex_col()
            .gap(px(10.));
        let (short, more) = match c.app.stand(s) {
            Stand::Other => return None,
            Stand::Sent => return Some(card.child(small(&t, "Answer sent.")).into_any_element()),
            Stand::Terminal { why, open, switch } => {
                let on = s.machine.clone();
                let label_on = s.machine_label.clone();
                return Some(
                    card.child(
                        heading(
                            &t,
                            s.needs.clone().unwrap_or_else(|| "The chat is waiting for your answer.".into()),
                            13.5,
                        ),
                    )
                        .child(small(&t, why).text_color(t.ink2))
                        .when(switch, |d| {
                            d.child(small(
                                &t,
                                format!(
                                    "To answer future questions here, turn on \u{201c}Answer Claude Code questions\u{201d} for {label_on}."
                                ),
                            ))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(8.))
                                .when(open, |d| d.child(self.open_terminal_btn(c, s, "d")))
                                // (it only leads there: turning it on is a click on the switch itself)
                                .when(switch, |d| {
                                    d.child(
                                        btn(&t, SharedString::from(format!("req-switch-{}", s.key)), false, false)
                                            .role(Role::Button)
                                            .aria_label("Open Settings")
                                            .child(label("Open Settings"))
                                            .on_click(c.cx.listener(move |_, _: &ClickEvent, _, cx| {
                                                crate::settings::open_answers(on.clone(), Agent::Claude, cx)
                                            })),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            Stand::Card(r, more) => (r, more),
        };
        let full = c.app.request_text(&short.id);
        let r = full.unwrap_or(short);
        let mut card = card.role(Role::Group).aria_label(r.heading()).child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .child(heading(&t, r.heading(), 13.5))
                .child(
                    small(&t, format!("Waiting {}", fmt::mins((c.now - s.active).max(60.) as u64))).text_color(t.need),
                ),
        );
        if full.is_none() {
            let failed = c.app.requests.failed.get(&s.key).map(|f| {
                format!(
                    "Couldn't load the full request. {} Open the terminal to review it, or wait for Switchboard to try again.",
                    f.1
                )
            });
            card = card
                .children(r.line.clone().map(|l| exact(&t, l)))
                .child(small(&t, failed.unwrap_or_else(|| "Loading the full request".into())));
        }
        for d in r.detail.iter().flatten() {
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(small(&t, request::input_name(&d.name).to_string()))
                    .child(exact(&t, d.value.clone())),
            );
        }
        card = card
            .children(r.note.clone().map(|n| small(&t, n).text_color(t.ink2)))
            .children(r.no_yes().map(|w| small(&t, w).text_color(t.cold)));
        let form = self.request.as_ref().filter(|f| f.id == r.id && full.is_some());
        if let Some(f) = form {
            for (qi, _) in r.questions.iter().enumerate() {
                card = card.child(self.question(c.t, c.cx, r, f, qi));
            }
        }
        let offers = r.offers();
        let no = |x: &Choice| matches!(x, Choice::Deny | Choice::Keep);
        let words = form.map(|f| f.say.read(c.cx).value().trim().to_string()).unwrap_or_default();
        let says = offers.iter().find(|x| no(x)).copied();
        if let (Some(f), Some(n)) = (form, says) {
            card = card.child(section(&t).child(field(&t, &f.say)).when(!words.is_empty(), |d| {
                d.child(small(
                    &t,
                    if words.chars().count() > request::SAY_MAX {
                        request::TOO_LONG.to_string()
                    } else {
                        format!("Your message will be sent with \u{201c}{}\u{201d}. Clear the message to approve the request.", n.label())
                    },
                ))
            }));
        }
        let mut row = div().w_full().min_w_0().flex().flex_wrap().gap(px(8.));
        for x in &offers {
            let reply = match x {
                Choice::Answer => form.and_then(|f| {
                    let typed: Vec<String> = f.typed.iter().map(|e| e.read(c.cx).value().to_string()).collect();
                    r.answered(&f.picks, &typed)
                }),
                x => r.with_note(*x, &words),
            };
            let n = r.questions.len();
            let word = if *x == Choice::Answer && n > 1 { format!("Send {n} answers") } else { x.label().to_string() };
            row = row.child(self.request_btn(c, s, r, *x, reply.filter(|_| !offline), &word, "d"));
        }
        if s.background() {
            row = row.child(self.open_terminal_btn(c, s, "d"));
        }
        Some(
            card.child(row)
                .when(offline, |d| {
                    d.child(small(&t, format!("{} is offline. Reconnect it to send your answer.", s.machine_label)))
                })
                .children(self.request_news(c, r))
                .children(waiting(&t, more))
                .into_any_element(),
        )
    }
}

pub(crate) trait HasRequest: Sized + 'static {
    fn form(&mut self) -> &mut Option<RequestForm>;

    fn form_event(&mut self, _: &InputEvent, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn reset_form_focus(&mut self) {}

    fn prepare_form(&mut self, r: ApiRequest, window: &mut Window, cx: &mut Context<Self>) {
        let win = window.window_handle().window_id();
        if self.form().as_ref().is_some_and(|f| f.id == r.id && f.win == win) {
            return;
        }
        let carry = self.form().take().filter(|f| f.id == r.id);
        let mut subs = Vec::new();
        let mut make = |text: String, hint: &'static str, cx: &mut Context<Self>| {
            let e = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            if !text.is_empty() {
                e.update(cx, |n, cx| n.set_value(text, window, cx));
            }
            subs.push(cx.subscribe_in(&e, window, |this, _, ev: &InputEvent, _, cx| this.form_event(ev, cx)));
            e
        };
        let old = |e: Option<&Entity<InputState>>, cx: &Context<Self>| {
            e.map(|e| e.read(cx).value().to_string()).unwrap_or_default()
        };
        let mut typed = Vec::new();
        for (i, q) in r.questions.iter().enumerate() {
            let was = old(carry.as_ref().and_then(|f| f.typed.get(i)), cx);
            typed.push(make(
                was,
                if q.multi == Some(true) { "Add another answer" } else { "Type your own answer" },
                cx,
            ));
        }
        let was = old(carry.as_ref().map(|f| &f.say), cx);
        let say = make(was, "Tell the agent what to do instead (optional)", cx);
        self.reset_form_focus();
        let picks = carry.map_or_else(|| vec![Vec::new(); r.questions.len()], |f| f.picks);
        *self.form() = Some(RequestForm { id: r.id, win, picks, typed, say, _subs: subs });
    }

    /// One question with its options, and the box for an answer of one's own.
    fn question(&self, t: Theme, cx: &Context<Self>, r: &ApiRequest, f: &RequestForm, qi: usize) -> gpui::Div {
        let q = &r.questions[qi];
        let multi = q.multi == Some(true);
        let own = f.typed.get(qi).map(|e| e.read(cx).value().to_string()).unwrap_or_default();
        let mut opts = div().w_full().min_w_0().flex().flex_col().gap(px(6.));
        for (oi, o) in q.options.iter().enumerate() {
            // (words typed take the place of a single pick, and that shows)
            let on = f.picks[qi].contains(&oi) && (multi || own.trim().is_empty());
            let id = r.id.clone();
            opts = opts.child(
                btn(&t, SharedString::from(format!("req-q{qi}-{oi}-{}", r.id)), false, on)
                    .w_full()
                    .role(if multi { Role::CheckBox } else { Role::RadioButton })
                    .aria_label(o.label.clone())
                    .child(
                        div().flex_1().min_w_0().flex().flex_col().child(label(o.label.clone())).children(
                            o.description
                                .clone()
                                .filter(|d| !d.trim().is_empty())
                                .map(|d| small(&t, d).font_weight(FontWeight::NORMAL)),
                        ),
                    )
                    .when(on, |d| d.child(ui::icon("check", 13., t.accent)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let Some(f) = this.form().as_mut().filter(|f| f.id == id) else { return };
                        let p = &mut f.picks[qi];
                        if multi {
                            if p.contains(&oi) { p.retain(|x| *x != oi) } else { p.push(oi) }
                        } else {
                            *p = if on { Vec::new() } else { vec![oi] };
                            // a pick takes the place of words in turn
                            f.typed[qi].clone().update(cx, |e, cx| e.set_value("", window, cx));
                        }
                        cx.notify();
                    })),
            );
        }
        let block = if qi == 0 { div().w_full().min_w_0().flex().flex_col().gap(px(6.)) } else { section(&t) };
        block
            .children(q.header.clone().filter(|h| !h.trim().is_empty()).map(|h| small(&t, h)))
            .child(heading(&t, q.question.clone(), 13.))
            .when(multi, |d| d.child(small(&t, "Choose one or more answers.")))
            .child(opts)
            .children(f.typed.get(qi).map(|e| field(&t, e)))
            .when(own.chars().count() > request::SAY_MAX, |d| d.child(small(&t, request::TOO_LONG).text_color(t.bad)))
    }
}

impl HasRequest for BoardView {
    fn form(&mut self) -> &mut Option<RequestForm> {
        &mut self.request
    }

    fn form_event(&mut self, ev: &InputEvent, cx: &mut Context<Self>) {
        self.ask_event(ev, cx);
    }

    fn reset_form_focus(&mut self) {
        self.ask_focus = false;
    }
}

fn waiting(t: &Theme, more: usize) -> Option<gpui::Div> {
    match more {
        0 => None,
        1 => Some(small(t, "One question left after this.")),
        n => Some(small(t, format!("{n} questions left after this."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use serde_json::json;

    fn board(ids: &[&str]) -> sb_core::Snapshot {
        let asks: Vec<_> = ids
            .iter()
            .map(|id| {
                json!({"id": id, "kind": "permission", "title": "Run a command", "line": "ls", "choices": ["allow", "deny"]})
            })
            .collect();
        let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "features": ["answer"],
            "sessions": [{"sid": "a", "title": "One", "kind": "background", "status": if ids.is_empty() { "busy" } else { "waiting" },
                "activity": if ids.is_empty() { "working" } else { "needs" }, "active": 1791782300, "asks": asks}]}]});
        sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
    }

    fn show(s: &mut AppState, ids: &[&str], cx: &mut Context<AppState>) {
        s.snap = board(ids);
        s.settle_requests(cx);
    }

    fn click(s: &mut AppState, id: &str, choice: Choice, cx: &mut Context<AppState>) {
        let seen = board(&[id]).sessions()[0].requests[0].clone();
        s.answer_request("studio:a", &seen, Reply::just(choice), cx);
    }

    #[gpui::test]
    fn another_home_does_not_inherit_an_answer(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, cx| {
            show(s, &["q-1"], cx);
            s.requests.sent.insert("q-1".into(), Sent::Done);
            s.paired_home(Some("first"));
            s.paired_home(Some("second"));
            show(s, &["q-1"], cx);
            assert!(!s.requests.sent.contains_key("q-1"));
        });
    }

    #[gpui::test]
    fn a_late_or_second_click_answers_nothing(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, cx| {
            show(s, &["q-1", "q-2"], cx);
            click(s, "q-1", Choice::Allow, cx);
            assert_eq!(s.requests.sent.get("q-1"), None, "it just came up");
            s.requests.quiet.wake();
            click(s, "q-1", Choice::Approve, cx);
            assert_eq!(s.requests.sent.get("q-1"), None, "it isn't offered");
            // The whole text came, and with it more buttons: a press aimed at what stood there before is none.
            let whole = s.snap.sessions()[0].requests[0].clone();
            s.requests.full.insert("q-1".into(), whole);
            s.settle_requests(cx);
            click(s, "q-1", Choice::Allow, cx);
            assert_eq!(s.requests.sent.get("q-1"), None);
            s.requests.quiet.wake();
            click(s, "q-1", Choice::Allow, cx);
            assert_eq!(s.requests.sent.get("q-1"), Some(&Sent::Going));
            // It went in, and the next one stands in its place.
            s.requests.sent.insert("q-1".into(), Sent::Done);
            s.settle_requests(cx);
            assert!(matches!(s.stand(s.snap.session("studio:a").unwrap()), Stand::Card(r, 0) if r.id == "q-2"));
            click(s, "q-2", Choice::Allow, cx);
            assert_eq!(s.requests.sent.get("q-2"), None, "the second press of a double click");
            s.requests.quiet.wake();
            click(s, "q-1", Choice::Deny, cx);
            assert_eq!(s.requests.sent.get("q-1"), Some(&Sent::Done), "it was answered");
            // Answered on another device: the card goes, and a click that was on its way does nothing.
            show(s, &[], cx);
            s.requests.quiet.wake();
            click(s, "q-2", Choice::Allow, cx);
            assert!(s.requests.sent.is_empty());
            assert!(matches!(s.stand(s.snap.session("studio:a").unwrap()), Stand::Other));
        });
    }

    #[gpui::test]
    fn a_question_closed_elsewhere_is_not_asked_for_over_and_over(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, cx| {
            s.snap = board(&["q-1"]);
            let key = s.snap.sessions()[0].key.clone();
            s.requests_read(key.clone(), vec![]);
            s.settle_requests(cx);
            assert!(s.requests.reading.is_empty(), "it waits first");
            s.requests.failed.get_mut(&key).unwrap().0 -= AGAIN;
            s.settle_requests(cx);
            assert!(s.requests.reading.contains(&key), "then it looks again");
            let whole = s.snap.sessions()[0].requests[0].clone();
            s.requests_read(key, vec![whole]);
            assert!(s.requests.failed.is_empty());
        });
    }

    #[gpui::test]
    fn an_answer_in_doubt_is_said_and_never_sent_again(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, cx| {
            show(s, &["q-1"], cx);
            s.requests.sent.insert("q-1".into(), Sent::Unsure);
            show(s, &["q-1"], cx);
            assert_eq!(s.requests.sent.get("q-1"), Some(&Sent::Unsure), "nothing went again by itself");
            assert!(s.toasts.is_empty(), "the card says it");
            show(s, &[], cx);
            assert!(s.toasts.iter().any(|t| t.bad && t.title.contains("couldn't confirm")));
            assert!(s.requests.sent.is_empty());
        });
    }

    #[gpui::test]
    fn nothing_is_typed_at_a_prompt(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, _| {
            s.snap = board(&["q-1"]);
            assert!(s.ask_of(s.snap.session("studio:a").unwrap(), AppState::now()).is_none());
            for (has, link) in [(vec!["answer"], false), (vec!["answer", "claude_answers"], true)] {
                let m = &mut s.snap.machines[0];
                m.features = has.iter().map(|f| f.to_string()).collect();
                m.sessions[0].requests.clear();
                m.sessions[0].asks_why = Some("off".into());
                let at = s.stand(s.snap.session("studio:a").unwrap());
                assert!(matches!(at, Stand::Terminal { switch, open: true, .. } if switch == link));
            }
            for m in &mut s.snap.machines {
                m.features.clear();
                m.sessions[0].requests.clear();
            }
            assert!(s.ask_of(s.snap.session("studio:a").unwrap(), AppState::now()).is_some(), "too old for the card");
        });
    }
}
