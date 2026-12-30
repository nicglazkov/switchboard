//! Setup's pages that have a list: the home computer's name, the agents and their accounts, the phones and tablets,
//! the other computers, and what setup has done so far with a way to undo each thing.
//!
//! A name is a field right in its row. It's saved when the field is left or Enter is pressed.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Entity, Focusable, Pixels, Subscription};
use gpui_base::input::{InputEvent, InputState};
use sb_core::setup::Op;

use super::*;
use crate::settings::Section;
use crate::state::{AppState, SignInState, Told, UNFINISHED};

fn home_notice(os: Os) -> &'static str {
    if os == Os::Windows {
        "The server is running on this PC. If you chose Cancel, Windows Firewall may block other devices. Only at home, go to Settings > Network & internet > your network > Private network. Then open Windows Security > Firewall & network protection > Allow an app through firewall. Allow Switchboard, its hub, node and bundled Python on Private only as they appear."
    } else {
        "The server is running on this computer. Try connecting your other computers and phones."
    }
}

#[test]
fn home_notice_does_not_assume_firewall_access() {
    let notice = home_notice(Os::Windows);
    assert!(notice.contains("Cancel") && notice.contains("Allow an app") && notice.contains("Private only"));
    assert!(!notice.contains("can now connect"));
    assert!(notice.contains("Only at home"));
    assert!(notice.find("Private network").unwrap() < notice.find("Allow an app").unwrap());
}

pub(super) fn device_notice(read: Option<bool>, had_list: bool) -> Option<&'static str> {
    match read {
        None => Some("Checking devices…"),
        Some(false) if had_list => Some("Couldn’t refresh devices. Showing the last list."),
        Some(false) => Some("Couldn’t load devices. Switchboard will try again."),
        Some(true) => None,
    }
}

#[test]
fn device_errors_distinguish_first_read_from_old_list() {
    assert_ne!(device_notice(Some(false), false), device_notice(Some(false), true));
    assert!(device_notice(Some(false), false).is_some());
    assert_eq!(device_notice(Some(true), true), None);
}

/// How to update the helper on a computer.
const HOW_TO_UPDATE: &str = "https://nicglazkov.github.io/switchboard/updates/#update-the-helper-on-a-computer";

/// What a name field is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Of {
    /// An account, by its id.
    Account(String),
    /// A computer, by its name in the list of computers.
    Computer(String),
}

pub(super) struct Field {
    of: Of,
    pub(super) input: Entity<InputState>,
    /// The name the server has.
    known: String,
    /// The name that was sent last, until the server has it.
    sent: Option<String>,
    _sub: Subscription,
}

/// A name that wasn't saved: it's in its field again when its page shows, with the reason.
pub(super) struct Wrong {
    of: Of,
    name: String,
    why: String,
}

/// A name setup changed.
pub(super) struct Renamed {
    pub(super) of: Of,
    was: String,
    now: String,
}

/// Something in a page that takes the keyboard, and where in the page it is, however far that's scrolled: Tab
/// scrolls to it.
pub(super) struct Sight {
    id: String,
    focus: FocusHandle,
    at: Rc<Cell<Bounds<Pixels>>>,
}

impl Setup {
    #[cfg(test)]
    pub(super) fn seen_at(&self, id: &str) -> Option<Bounds<Pixels>> {
        self.sight.borrow().iter().find(|x| x.id == id).map(|x| x.at.get() + self.scroll.offset())
    }
}

/// What an agent's button does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Next {
    /// Signs in an account that's there already.
    SignIn(Box<Account>),
    /// Makes one more account and signs it in.
    Add,
    /// The agent's program isn't on this computer. With the command that puts it there, if Switchboard can run it.
    Install(Option<String>),
    /// Switchboard doesn't run this agent on this kind of computer. There's no button.
    Never,
    /// Asks again whether the agent is on this computer. True: it's there, and didn't answer in time.
    Ask(bool),
    /// Nothing yet: this computer is being asked whether it's signed in.
    Look,
    /// Asks again. Nobody knows whether there's an account, so none is made.
    Unsure,
    /// Switchboard on this computer is too old for it.
    Update,
    /// The Accounts window, for anything else.
    Window,
}

/// The first of these that isn't taken, or the last with a number. A computer's accounts can't share a name.
fn free_name(taken: &[String]) -> String {
    let free = |n: &String| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    let all = ["Personal".to_string(), "Work".to_string()].into_iter().chain((2..).map(|n| format!("Work {n}")));
    all.into_iter().find(free).expect("there's always another number")
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

impl BoardView {
    // ------------------------------------------------------------------------------------------- what there is

    /// This computer's accounts with an agent, and how each is here. Claude Code's default account is there on every
    /// computer. The list leaves it out where it's the only one, so its state is what the computer itself said.
    pub(super) fn states(app: &AppState, agent: Agent) -> Vec<(Account, State)> {
        let Some(here) = Self::here_name(app) else { return vec![] };
        let all: Vec<Account> = app.accounts_told().into_iter().filter(|a| a.agent == agent).collect();
        let on = |a: &Account| a.machines.iter().find(|m| m.machine == here).map(|m| m.state.clone());
        let mut v: Vec<_> = all.iter().filter_map(|a| on(a).map(|s| (a.clone(), s))).collect();
        if agent == Agent::Claude && !v.iter().any(|(a, _)| a.default) {
            let known = all.into_iter().find(|a| a.default);
            let blank = || Account {
                name: "Default".into(),
                default: true,
                ..crate::accounts::blank(sb_core::accounts::DEFAULT_ID)
            };
            v.insert(0, (known.unwrap_or_else(blank), app.told_state(&here).unwrap_or(State::Unknown)));
        }
        v
    }

    /// The accounts to show. The default one counts once it's signed in or being signed in.
    pub(super) fn accounts_here(app: &AppState, agent: Agent) -> Vec<(Account, State)> {
        let here = Self::here_name(app).unwrap_or_default();
        let unused = |a: &Account, s: &State| {
            a.default
                && matches!(s, State::SignedOut | State::Unknown | State::NotInstalled)
                && !app.sign_in_waiting(&here, &a.id)
        };
        Self::states(app, agent).into_iter().filter(|(a, s)| !unused(a, s)).collect()
    }

    /// An account that a chat can use now.
    pub(super) fn ready(a: &Account, s: &State) -> bool {
        *s == State::SignedIn || (a.api_key && *s == State::Unknown)
    }

    /// What there is to do before an agent's accounts here. None: it's known to be on this computer.
    fn first(app: &AppState, agent: Agent) -> Option<Next> {
        let m = Self::here_name(app).and_then(|h| app.snap.machine(&h));
        if agent == Agent::Codex && m.is_some_and(sb_core::Machine::needs_windows_codex_update) {
            return Some(Next::Never); // (it installs there, for a terminal: Settings has that)
        }
        if let Some(of) = m.and_then(|m| m.agent_setup.as_ref()?.get(agent.key())) {
            return match of.action() {
                _ if of.slow() => Some(Next::Ask(true)),
                Some((Op::Install, cmd)) => Some(Next::Install(Some(cmd.to_string()))),
                _ => of.version.is_none().then_some(Next::Ask(false)),
            };
        }
        // The computer doesn't say, so its accounts do. Not for Claude Code: the helper goes on saying what it knew of
        // a sign-in when it can't ask.
        let mine = Self::states(app, agent);
        if mine.iter().any(|(_, s)| *s == State::NotInstalled) {
            return Some(Next::Install(None));
        }
        if agent == Agent::Codex && mine.iter().any(|(_, s)| *s == State::SignedIn) {
            return None;
        }
        let old = m.is_some_and(|m| !m.is_offline() && !Self::says_setup(m));
        Some(if old { Next::Update } else { Next::Ask(false) })
    }

    /// The helper there can say which agents it has.
    fn says_setup(m: &sb_core::Machine) -> bool {
        m.features.iter().any(|f| f == "agent_setup")
    }

    pub(super) fn next_account(app: &AppState, agent: Agent) -> Next {
        let Some(here) = Self::here_name(app) else { return Next::Window };
        let listed = app.accounts_list.as_ref().and_then(|l| l.machines.iter().find(|m| m.machine == here));
        let can = listed.and_then(|m| m.can);
        if can == Some(false) {
            return Next::Update;
        }
        // Before anything about accounts: one that's made now may never sign in.
        let first = Self::first(app, agent);
        if let Some(n @ (Next::Install(_) | Next::Never | Next::Ask(true))) = first {
            return n;
        }
        let ask = || if app.told.get(&here) == Some(&Told::Asking) { Next::Look } else { Next::Unsure };
        let mine = Self::states(app, agent);
        for (a, s) in &mine {
            match s {
                // (what the accounts say is older when the agent was just installed)
                State::NotInstalled => return ask(),
                State::SignedOut if a.default && !app.sign_in_waiting(&here, &a.id) => {
                    return Next::SignIn(Box::new(a.clone()));
                }
                _ => {}
            }
        }
        if mine.iter().any(|(a, s)| *s == State::Unknown && !a.api_key && !app.sign_in_waiting(&here, &a.id)) {
            return ask();
        }
        if let Some(n) = first {
            return n;
        }
        let codex = app.snap.machine(&here).is_some_and(|m| m.features.iter().any(|f| f == "codex"));
        match can {
            Some(_) if agent == Agent::Codex && !codex => Next::Update,
            Some(_) => Next::Add,
            None => Next::Window,
        }
    }

    /// The other computers, as the list of computers has them: name, label, and whether it's on.
    pub(super) fn others(app: &AppState) -> Vec<(String, String, bool)> {
        let mine = Self::here_name(app);
        let all = app.snap.machines.iter().filter(|m| mine.is_some() && Some(&m.name) != mine.as_ref());
        all.map(|m| (m.name.clone(), m.label.clone(), !m.is_offline())).collect()
    }

    // ------------------------------------------------------------------------------------------- the keyboard

    /// `el`, remembered with where it's drawn, so that Tab can bring it into sight.
    pub(super) fn seen(c: &Ctx, s: &Setup, id: &str, el: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
        let (focus, mark) = Self::sight(s, id, || c.cx.focus_handle().tab_stop(true));
        el.relative().track_focus(&focus).child(mark)
    }

    fn sight(s: &Setup, id: &str, focus: impl FnOnce() -> FocusHandle) -> (FocusHandle, AnyElement) {
        let mut all = s.sight.borrow_mut();
        if !all.iter().any(|x| x.id == id) {
            all.push(Sight { id: id.into(), focus: focus(), at: Default::default() });
        }
        let one = all.iter().find(|x| x.id == id).expect("it was just added");
        let (at, scroll) = (one.at.clone(), s.scroll.clone());
        let mark = canvas(move |b, _, _| at.set(b - scroll.offset()), |_, _, _, _| {}).absolute().inset_0();
        (one.focus.clone(), mark.into_any_element())
    }

    /// After Tab: what has the keyboard now is scrolled into sight.
    pub fn setup_follow(&self, window: &Window) {
        let Some(s) = &self.setup else { return };
        if s.rows.iter().any(|h| h.is_focused(window)) {
            // The strip's title is item 0.
            return s.scroll.scroll_to_item(1);
        }
        let all = s.sight.borrow();
        let Some(at) = all.iter().find(|x| x.focus.is_focused(window)).map(|x| x.at.get()) else { return };
        let (view, mut to, room) = (s.scroll.bounds(), s.scroll.offset(), px(8.));
        let at = at + to;
        if at.bottom() + room > view.bottom() {
            to.y -= at.bottom() + room - view.bottom();
        } else if at.top() - room < view.top() {
            to.y += view.top() - at.top() + room;
        }
        s.scroll.set_offset(to);
    }

    // ------------------------------------------------------------------------------------------- the name fields

    /// The names that can be changed on the page that shows.
    fn names_here(app: &AppState, s: &Setup) -> Vec<(Of, String)> {
        match s.page {
            Page::Home => {
                let here = Self::here_name(app).and_then(|n| app.snap.machine(&n));
                here.map(|m| (Of::Computer(m.name.clone()), m.label.clone())).into_iter().collect()
            }
            Page::Account => SIGN_IN
                .into_iter()
                .flat_map(|agent| Self::accounts_here(app, agent))
                .map(|(a, _)| (Of::Account(a.id), a.name))
                .collect(),
            Page::Computers => Self::others(app).into_iter().map(|(n, label, _)| (Of::Computer(n), label)).collect(),
            _ => vec![],
        }
    }

    /// Before a frame: a field for each name on the page, with what the server has in it unless it's being typed in.
    /// Also which switch has the keyboard, for the light on its flag.
    pub fn setup_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(s) = &self.setup else { return };
        let want = Self::names_here(app, s);
        let there = Self::here_name(app).map(|_| Self::others(app).into_iter().map(|o| setup_tag(&o.0)).collect());
        let Some(s) = &mut self.setup else { return };
        if s.page == Page::Connections && s.relay_field.is_none() {
            s.relay_field = Some(cx.new(|cx| InputState::new(window, cx).placeholder(keys::RELAY_PLACEHOLDER)));
        }
        if s.old_computers.is_none() {
            s.old_computers = there;
        }
        let keys = window.last_input_was_keyboard();
        // Tab in a name field is the field's own, so what has the keyboard is looked at here too.
        let has = s.sight.borrow().iter().find(|x| x.focus.is_focused(window)).map(|x| x.id.clone());
        let moved = keys && has.is_some() && has != s.has;
        s.has = has;
        let at = s.rows.iter().position(|h| keys && h.is_focused(window));
        s.at = at.and_then(|i| Some(s.choices.as_ref()?.rows.get(i)?.key.clone()));
        s.fields.retain(|f| want.iter().any(|w| w.0 == f.of));
        for (i, (of, name)) in want.into_iter().enumerate() {
            if let Some(f) = self.setup.as_mut().and_then(|s| s.fields.iter_mut().find(|f| f.of == of)) {
                if f.known != name {
                    f.known = name.clone();
                    f.sent = None;
                    if !f.input.read(cx).focus_handle(cx).is_focused(window) {
                        f.input.update(cx, |i, cx| i.set_value(name, window, cx));
                    }
                }
                continue;
            }
            // What was typed and not saved is still there.
            let typed = self.setup.as_ref().and_then(|s| s.wrong.iter().find(|w| w.of == of)).map(|w| w.name.clone());
            let typed = typed.unwrap_or_else(|| name.clone());
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(typed));
            let me = of.clone();
            let sub = cx.subscribe_in(&input, window, move |v, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Blur => v.name_left(&me, input, window, cx),
                InputEvent::PressEnter { .. } => {
                    // Enter explicitly retries an unchanged name after a failed save.
                    if let Some(s) = &mut v.setup {
                        s.wrong.retain(|w| w.of != me);
                    }
                    v.name_left(&me, input, window, cx);
                    if let Some(s) = &v.setup {
                        window.focus(&s.focus, cx);
                    }
                }
                _ => {}
            });
            let s = self.setup.as_mut().expect("it was there above");
            s.fields.insert(i.min(s.fields.len()), Field { of, input, known: name, sent: None, _sub: sub });
        }
        if moved {
            self.setup_follow(window);
        }
    }

    /// A field was left: its name is saved, or put back when nothing is in it.
    fn name_left(&mut self, of: &Of, input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        self.save_name(of, cx);
        let known = self.setup.as_ref().and_then(|s| s.fields.iter().find(|f| f.of == *of)).map(|f| f.known.clone());
        if let Some(known) = known.filter(|_| input.read(cx).value().trim().is_empty()) {
            input.update(cx, |i, cx| i.set_value(known, window, cx));
        }
    }

    /// Escape in a name field: the old name comes back and the page has the keyboard. False: no field has it.
    pub fn name_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(s) = &self.setup else { return false };
        let at = s.fields.iter().find(|f| f.input.read(cx).focus_handle(cx).is_focused(window));
        let Some((of, input, known)) = at.map(|f| (f.of.clone(), f.input.clone(), f.known.clone())) else {
            return false;
        };
        let page = s.focus.clone();
        if let Some(s) = &mut self.setup {
            s.wrong.retain(|w| w.of != of);
        }
        input.update(cx, |i, cx| i.set_value(known, window, cx));
        window.focus(&page, cx);
        true
    }

    /// Saves every name that was changed: the page is about to go.
    pub(super) fn save_names(&mut self, cx: &mut Context<Self>) {
        let all: Vec<Of> = self.setup.iter().flat_map(|s| s.fields.iter().map(|f| f.of.clone())).collect();
        all.iter().for_each(|of| self.save_name(of, cx));
    }

    fn save_name(&mut self, of: &Of, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        let Some(f) = s.fields.iter_mut().find(|f| f.of == *of) else { return };
        let name = f.input.read(cx).value().trim().to_string();
        if name.is_empty() || name == f.known {
            s.wrong.retain(|w| w.of != *of);
            return;
        }
        if s.wrong.iter().any(|w| w.of == *of && w.name == name) {
            return;
        }
        if f.sent.as_ref() != Some(&name) {
            f.sent = Some(name.clone());
            let was = f.known.clone();
            self.send_name(of, was, name, cx);
        }
    }

    /// Sends a new name. The answer can come when another page shows.
    fn send_name(&mut self, of: &Of, was: String, name: String, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        s.wrong.retain(|w| w.of != *of);
        s.err = None;
        if s.shot {
            return;
        }
        let me = cx.entity().downgrade();
        let session = s.session.clone();
        let base = s.base.clone();
        let (id, new) = (of.clone(), name.clone());
        let done = move |res: Result<(), String>, cx: &mut App| {
            let _ = me.update(cx, |v, cx| v.name_reply(&session, &id, &was, &new, res, cx));
        };
        match of {
            Of::Account(id) => {
                let app = self.app.read(cx);
                let on = |m: &str| app.snap.machine(m).is_some_and(|m| !m.is_offline());
                let all = app.accounts_told().into_iter().find(|a| a.id == *id).map(|a| a.machines).unwrap_or_default();
                let mut all: Vec<String> = all.into_iter().map(|m| m.machine).filter(|m| on(m)).collect();
                // (the list can leave out this computer's default account)
                if let Some(here) = Self::here_name(app).filter(|h| !all.contains(h)) {
                    all.push(here);
                }
                for m in all {
                    let body = serde_json::json!({"op": "set", "machine": m, "account": id, "name": name});
                    let done = done.clone();
                    self.app.update(cx, |a, cx| {
                        a.account_op(body, cx, move |res, cx| done(res.map(|_| ()).map_err(|e| e.to_string()), cx))
                    });
                }
            }
            Of::Computer(m) => {
                let body = serde_json::json!({"op": "rename", "machine": m, "label": name});
                let core = self.app.read(cx).core.clone();
                let app = self.app.clone();
                cx.spawn(async move |_, cx| {
                    let res = cx.background_executor().spawn(async move { core.machines_edit_at(&base, &body) }).await;
                    cx.update(|cx| {
                        if res.is_ok() {
                            app.update(cx, |a, cx| a.refresh_in(Duration::from_millis(300), cx));
                        }
                        done(res.map(|_| ()).map_err(|e| e.to_string()), cx)
                    });
                })
                .detach();
            }
        }
    }

    pub(super) fn name_reply(
        &mut self,
        session: &Arc<()>,
        of: &Of,
        was: &str,
        name: &str,
        res: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if self.setup.as_ref().is_some_and(|current| !Arc::ptr_eq(&current.session, session)) {
            return;
        }
        self.name_said(of, was, name, res, cx);
    }

    /// A name was saved, or not. One that wasn't stays in its field with the reason, and says so on another page.
    pub(super) fn name_said(
        &mut self,
        of: &Of,
        was: &str,
        name: &str,
        res: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let app = self.app.read(cx);
        let here = self.setup.as_ref().is_some_and(|s| Self::names_here(app, s).iter().any(|n| n.0 == *of));
        let failure = |e: &str| format!("Couldn't save the name \"{name}\". {e} Check the connection and try again.");
        let Some(s) = &mut self.setup else {
            if let Err(e) = res {
                self.app.update(cx, |a, cx| a.toast(failure(&e), None, true, cx));
            }
            return;
        };
        match res {
            Ok(()) => {
                if let Of::Computer(id) = of
                    && was != name
                {
                    // One step for each computer, from its first name to its last. Back to the first: nothing to undo.
                    let at = s.undo.iter().position(|c| matches!(c, undo::Change::Name { id: i, .. } if i == id));
                    let first = match at.map(|i| s.undo.remove(i)) {
                        Some(undo::Change::Name { was, .. }) => was,
                        _ => was.to_owned(),
                    };
                    if first != name {
                        s.undo.push(undo::Change::Name { id: id.clone(), was: first, now: name.into() });
                    }
                }
                match s.renamed.iter_mut().find(|r| r.of == *of) {
                    Some(r) => r.now = name.into(),
                    None => s.renamed.push(Renamed { of: of.clone(), was: was.into(), now: name.into() }),
                }
                s.renamed.retain(|r| r.was != r.now);
            }
            Err(e) => {
                let field = s.fields.iter_mut().find(|f| f.of == *of);
                // Another name was sent meanwhile.
                if field.as_ref().is_some_and(|f| f.sent.as_deref().is_some_and(|n| n != name)) {
                    return;
                }
                if let Some(f) = field {
                    f.sent = None;
                }
                let why = failure(&e);
                s.wrong.retain(|w| w.of != *of);
                s.wrong.push(Wrong { of: of.clone(), name: name.into(), why: why.clone() });
                self.app.update(cx, |a, cx| {
                    a.acct_err = None; // (the same reason)
                    if !here {
                        a.toast(why, None, true, cx);
                    }
                });
            }
        }
        cx.notify();
    }

    /// The field of a name, or the name itself until there is one. `label`: what a screen reader calls it.
    fn name_box(&self, c: &Ctx, s: &Setup, of: &Of, name: &str, label: String) -> AnyElement {
        let t = c.t;
        let f = s.fields.iter().find(|f| f.of == *of);
        let id = match of {
            Of::Account(id) => format!("setup-name-account-{id}"),
            Of::Computer(m) => format!("setup-name-computer-{m}"),
        };
        let mark = f.map(|f| Self::sight(s, &id, || f.input.read(c.cx).focus_handle(c.cx)).1);
        div()
            .id(gpui::ElementId::from(id))
            .relative()
            .children(mark)
            .role(Role::Group)
            .aria_label(label)
            .flex_1()
            .min_w(px(120.))
            .max_w(px(300.))
            .h(crate::ui::font(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .bg(t.panel)
            .shadow(vec![Theme::ring(t.line2)])
            .text_size(crate::ui::font(13.5))
            .text_color(t.ink)
            .map(|d| match f {
                Some(f) => d.child(gpui_base::Input::new(&f.input)),
                None => d.child(name.to_string()),
            })
            .into_any_element()
    }

    /// What went wrong on this page: a name that wasn't saved, a device that wasn't removed, an account.
    fn said_err(t: &Theme, s: &Setup, app: &AppState) -> Option<AnyElement> {
        let here = |w: &&Wrong| s.fields.iter().any(|f| f.of == w.of);
        let mut all: Vec<String> = s.wrong.iter().filter(here).map(|w| w.why.clone()).collect();
        all.extend(s.err.clone().or_else(|| app.acct_err.clone().filter(|_| s.page == Page::Account)));
        let all = all.into_iter().map(|e| ui::wrap(e).text_size(crate::ui::font(13.)).text_color(t.bad));
        let some = all.len() > 0;
        some.then(|| div().flex().flex_col().gap(px(4.)).children(all).into_any_element())
    }

    // ------------------------------------------------------------------------------------------- home

    pub(super) fn setup_home(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let here = Self::here_name(c.app).and_then(|n| c.app.snap.machine(&n));
        let body = match here {
            Some(m) => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(crate::ui::font(13.)).text_color(t.ink2).child("Name on the board"))
                .child(div().flex().child(self.name_box(
                    c,
                    s,
                    &Of::Computer(m.name.clone()),
                    &m.label,
                    "This computer's name on the board".into(),
                )))
                .children(Self::said_err(&t, s, c.app))
                .into_any_element(),
            None => div()
                .id("setup-home-load")
                .text_color(t.ink2)
                .child(ui::wrap("You can name this computer once it appears on the board."))
                .into_any_element(),
        };
        let next = main_btn(&t, "setup-home-next", "Choose how to connect")
            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.setup_page(Page::Connections, cx)));
        Strip {
            title: "This is your home computer".into(),
            sub: home_notice(s.os).into(),
            body: Some(body),
            buttons: vec![next.into_any_element()],
            ..Default::default()
        }
    }

    pub(super) fn setup_connections(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let mut body = div().flex().flex_col().gap(px(8.)).text_size(crate::ui::font(13.)).text_color(t.ink2);
        for (id, label, detail) in keys::CONNECTIONS {
            if id == "switchboard" && keys::offered_relay().is_none() {
                body = body.child(ui::wrap(keys::NO_RELAY));
                continue;
            }
            let selected = s.connection.as_deref() == Some(id);
            let choice = side_btn(&t, id, if selected { format!("Selected: {label}") } else { label.to_string() })
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(s) = this.setup.as_mut().filter(|s| !s.connecting) {
                        s.connection = Some(id.into());
                        s.err = None;
                        cx.notify();
                    }
                }));
            body = body.child(div().flex().child(choice)).child(ui::wrap(detail));
            if id == "custom"
                && selected
                && let Some(field) = &s.relay_field
            {
                body = body.child(
                    div().h(crate::ui::font(34.)).border_1().border_color(t.line).child(gpui_base::Input::new(field)),
                );
            }
        }
        let mut links = div().flex().flex_wrap();
        for (label, url) in keys::TAILSCALE_LINKS {
            links = links.child(side_btn(&t, label, label).on_click(move |_: &ClickEvent, _, cx| cx.open_url(url)));
        }
        body = body.child(links).children(Self::said_err(&t, s, c.app));
        let mut buttons = vec![];
        if s.connecting {
            body = body.child(ui::wrap("Saving connection…"));
        } else {
            buttons.push(self.back(c, s));
            buttons.push(
                side_btn(&t, "later", "Choose later")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.open_options(cx)))
                    .into_any_element(),
            );
            if s.connection.is_some() {
                buttons.push(
                    main_btn(&t, "apply-method", "Use this connection")
                        .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.apply_connection(cx)))
                        .into_any_element(),
                );
            }
        }
        Strip {
            title: "How should your devices connect?".into(),
            sub: "This choice needs device keys. Check them in Settings > Devices. Choose later keeps your current settings.".into(),
            body: Some(body.into_any_element()),
            buttons,
            ..Default::default()
        }
    }

    fn apply_connection(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.setup.as_mut().filter(|s| !s.connecting && s.page == Page::Connections) else { return };
        let Some(mut value) = s.connection.clone() else { return };
        if value == "custom" {
            let Some(field) = &s.relay_field else { return };
            match keys::custom_relay(&field.read(cx).value()) {
                Ok(url) => value = url,
                Err(e) => {
                    s.err = Some(e);
                    cx.notify();
                    return;
                }
            }
        }
        s.connecting = true;
        s.err = None;
        let node = self.app.read(cx).node.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { node.set_relay(&value) }).await;
            let _ = this.update(cx, |v, cx| {
                let Some(s) = v.setup.as_mut().filter(|s| s.connecting) else { return };
                s.connecting = false;
                if let Err(e) = result {
                    s.err = Some(format!("Couldn't save the connection. {e} Try again or choose later."));
                } else if s.page == Page::Connections {
                    v.app.update(cx, |a, cx| a.load_keys(cx));
                    v.open_options(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------------------------------- accounts

    pub(super) fn setup_account(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let all: Vec<_> = SIGN_IN.into_iter().flat_map(|a| Self::accounts_here(c.app, a)).collect();
        let acp = Self::acp_here(c.app);
        let ready = all.iter().filter(|(a, st)| Self::ready(a, st)).count() + acp.iter().filter(|a| a.counts()).count();
        let mut cards: Vec<_> = SIGN_IN.map(|a| self.agent_card(c, s, a)).into();
        cards.extend(acp.iter().map(|a| self.agy_card(c, s, a)));
        // The strip's own edges: setupscene.rs.
        let w = self.win_w - if self.win_w < 760. { 40. } else { 80. };
        let cards = div().grid().grid_cols(agy::across(cards.len(), w)).items_start().gap(px(agy::GAP)).children(cards);
        Strip {
            title: "Which agents do you use?".into(),
            sub: "Set up the agents you use on this computer. When you sign in, follow the agent's instructions in \
                  the terminal or browser. You can add more accounts later."
                .into(),
            wide: true,
            hint: Some(match ready {
                0 => "No accounts set up yet. You can add one later in Accounts.".into(),
                n => format!("{n} ready"),
            }),
            body: Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(cards)
                    .children(Self::said_err(&t, s, c.app))
                    .when(c.app.snap.machines.len() > 1, |d| {
                        let many =
                            |_: &ClickEvent, _: &mut Window, cx: &mut App| crate::agents_win::open(None, None, cx);
                        let text = "Install & sign in on your other computers";
                        d.child(div().flex().child(ui::link(&t, "setup-acct-many", text).on_click(many)))
                    })
                    .into_any_element(),
            ),
            buttons: vec![
                self.back(c, s),
                self.to(
                    c,
                    "setup-acct-next",
                    if ready > 0 { "Continue to phones" } else { "Skip agent setup" },
                    Page::Phone,
                    true,
                ),
            ],
        }
    }

    /// Why the last sign-in for an agent came to nothing, until there's a new one, and whether it never started.
    pub(super) fn why_not(app: &AppState, agent: Agent) -> Option<(String, bool)> {
        let here = Self::here_name(app)?;
        // (a new try goes to the end)
        match &app.sign_ins.iter().rfind(|x| x.machine == here && x.agent == agent)?.state {
            SignInState::Failed(e) if e == UNFINISHED => {
                Some(("Sign-in didn't finish. Choose Sign in to try again.".into(), false))
            }
            SignInState::Failed(e) => {
                Some((format!("Couldn't start sign-in. {e} Check that the agent opens, then try again."), true))
            }
            _ => None,
        }
    }

    fn agent_card(&self, c: &Ctx, s: &Setup, agent: Agent) -> AnyElement {
        let t = c.t;
        let mine = Self::accounts_here(c.app, agent);
        let next = Self::next_account(c.app, agent);
        let here = Self::here_name(c.app).unwrap_or_default();
        let (opening, tab) = (c.app.setup_opening(&here, agent), c.app.setup_tab(&here, agent));
        let checking = matches!(next, Next::Ask(_) | Next::Unsure)
            && (c.app.setup_checking(&here, agent) || c.app.told.get(&here) == Some(&Told::Asking));
        let off = c.app.snap.machine(&here).is_some_and(|m| m.is_offline());
        let label = match (&next, mine.is_empty()) {
            (Next::Install(Some(_)), _) if opening => "Opening terminal",
            (Next::Install(Some(_)), _) if tab => "Running installer",
            _ if checking => "Checking",
            (Next::Install(Some(_)), _) if c.app.setup_asks(&here, agent).is_some() => Op::Install.anyway(),
            (Next::Install(Some(_)), _) => Op::Install.label(),
            (Next::Install(None), _) => "Open installation instructions",
            (Next::Window, _) => "Open Accounts",
            (Next::Update, _) => "Open update instructions",
            (Next::Look, _) => "Checking",
            (Next::Unsure | Next::Ask(_) | Next::Never, _) => "Check again",
            (Next::SignIn(_), _) => "Sign in",
            (_, _) => "Add account and sign in",
        };
        let how = match (&next, agent) {
            (Next::Install(Some(_)), _) if tab => Some("Finish the installation in the terminal tab."),
            (Next::Install(_), _) => Some("This agent isn't installed on this computer."),
            (Next::Never, _) => Some("Update Switchboard on that Windows computer to run Codex chats."),
            (Next::Ask(_) | Next::Unsure, _) if off => {
                Some("This computer is offline. Reconnect it, then check again to see whether the agent is installed.")
            }
            (Next::Ask(true), _) => {
                Some("The agent is installed but didn't respond in time. Wait a moment and check again.")
            }
            (Next::Ask(false), _) => Some(
                "Switchboard couldn't check whether the agent is installed. Check again or open the installation instructions.",
            ),
            (Next::Update, _) => Some("Update the Switchboard helper on this computer, then check again."),
            (Next::Look, _) => Some("Checking whether you're signed in."),
            (Next::Unsure, _) => {
                Some("Switchboard couldn't check your sign-in. Check that the agent is installed, then try again.")
            }
            _ if !mine.is_empty() => None,
            (_, Agent::Codex) => Some("Uses a ChatGPT plan or an API key."),
            _ => Some("Uses a Claude plan or an API key."),
        };
        let (failed, command) = match &next {
            Next::Install(cmd) => (c.app.setup_why(&here, agent).map(|w| (w.to_string(), false)), cmd.clone()),
            _ => (Self::why_not(c.app, agent), None),
        };
        let help = matches!(next, Next::Unsure | Next::Ask(false))
            || command.is_some()
            || failed.as_ref().is_some_and(|f| f.1);
        let help = help.then(|| {
            let id = format!("setup-help-{}", agent.key());
            let b = named(ui::line_btn(&t, gpui::ElementId::from(id.clone()), 30.), "Open installation instructions")
                .aria_label(format!("Open installation instructions for {}", agent.name()))
                .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, agent.install_url()));
            div().flex().child(Self::seen(c, s, &id, b))
        });
        // One sign-in at a time, whichever agent it's for.
        let open = matches!(next, Next::SignIn(_) | Next::Add) && (c.app.acct_busy > 0 || c.app.sign_in_open(&here));
        let busy = open || next == Next::Look || checking || ((opening || tab) && command.is_some());
        let id = format!("setup-{}", agent.key());
        let go = named(ui::line_btn(&t, gpui::ElementId::from(id.clone()), 32.), label)
            .px(px(14.))
            .aria_label(format!("{label}, {}", agent.name()))
            .when(busy, |b| b.opacity(0.45).cursor_default())
            .when(open, |b| b.aria_description("Finish or cancel the current sign-in first."))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !busy {
                    this.setup_sign_in(agent, cx)
                }
            }));
        let go = (next != Next::Never).then(|| Self::seen(c, s, &id, go));
        let there = !matches!(next, Next::Install(_) | Next::Never);
        let rows = mine.iter().map(|(a, st)| self.account_row(c, s, a, st, there));
        self.agent_box(&t, agent, go)
            .children(rows)
            .children(how.map(|h| ui::wrap(h).text_size(crate::ui::font(12.5)).text_color(t.ink2)))
            .children(command.map(|cmd| Self::runs(&t, cmd)))
            .children(failed.map(|f| ui::wrap(f.0).text_size(crate::ui::font(12.5)).text_color(t.bad)))
            .children(help)
            .children(self.setup_never_ask(c, agent))
            .into_any_element()
    }

    /// One line with a switch on the sign-in screen: "Never ask me before using <provider>".
    pub(super) fn setup_never_ask(&self, c: &Ctx, agent: Agent) -> Option<AnyElement> {
        let t = c.t;
        let on = c.app.never_ask_for(agent)?;
        let label = format!("Never ask me before using {}", agent.name());
        let note = format!("Sub-chats with {} can run any command and change any file without asking.", agent.name());
        let sw = ui::switch(&t, gpui::ElementId::from(format!("setup-na-{}", agent.key())), on, false)
            .role(Role::Switch)
            .aria_label(label.clone())
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.app.update(cx, |s, cx| s.set_never_ask(agent, !on, cx));
            }));
        Some(
            div()
                .pt(px(6.))
                .border_t_1()
                .border_color(t.line)
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(crate::ui::font(12.5)).text_color(t.ink).child(label))
                        .child(
                            ui::wrap(note)
                                .text_size(crate::ui::font(11.5))
                                .line_height(relative(1.35))
                                .text_color(t.dim),
                        ),
                )
                .child(sw)
                .into_any_element(),
        )
    }

    /// The command that an agent's button runs.
    pub(super) fn runs(t: &Theme, command: String) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                ui::wrap("This command will run in a terminal you can see.")
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.ink2),
            )
            .child(ui::wrap(command).font_family(NUM).text_size(crate::ui::font(12.)).text_color(t.ink2))
    }

    /// A card with an agent's name, and what its button is.
    pub(super) fn agent_box(&self, t: &Theme, agent: Agent, go: Option<impl IntoElement>) -> gpui::Stateful<gpui::Div> {
        let head = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(crate::acct_ui::outline_mark(t, agent, 22., t.ink))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::ui::font(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink)
                    .child(agent.name()),
            )
            .children(go);
        card(t)
            .id(gpui::ElementId::from(format!("setup-card-{}", agent.key())))
            .role(Role::Group)
            .aria_label(agent.name())
            .flex_1()
            .min_w_0()
            .w_full()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(head)
    }

    /// `there`: nothing says that the agent isn't on this computer, so its account can sign in.
    fn account_row(&self, c: &Ctx, s: &Setup, a: &Account, st: &State, there: bool) -> AnyElement {
        let t = c.t;
        let here = Self::here_name(c.app).unwrap_or_default();
        let waiting = c.app.sign_in_waiting(&here, &a.id);
        let ready = Self::ready(a, st);
        let said = match st {
            _ if waiting => "Finish signing in in the terminal or browser",
            State::Unknown if a.api_key => "Uses an API key",
            State::Unknown => "Sign-in status unknown",
            _ => st.word(),
        };
        let small = |id: &str, label: &'static str| {
            let id = format!("setup-{id}-{}", a.id);
            let b = named(ui::line_btn(&t, gpui::ElementId::from(id.clone()), 30.), label).aria_label(format!(
                "{label}, {}, {}",
                a.agent.name(),
                a.name
            ));
            Self::seen(c, s, &id, b)
        };
        let id = a.id.clone();
        let made = s.made.contains(&a.id);
        let cancel = (waiting || (made && !ready)).then(|| {
            small("cancel", if waiting { "Stop waiting" } else { "Remove account" })
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.cancel_sign_in(&id, cx)))
        });
        let busy = c.app.sign_in_open(&here);
        let again = (*st == State::SignedOut && !waiting && there).then(|| {
            let a = a.clone();
            small("again", "Sign in")
                .when(busy, |b| {
                    b.opacity(0.45).cursor_default().aria_description("Finish or cancel the current sign-in first.")
                })
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.sign_in_here(a.clone(), cx)))
        });
        let label = format!("{} account name", a.agent.name());
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(self.name_box(c, s, &Of::Account(a.id.clone()), &a.name, label))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(ready, |d| d.child(badge(t.warm, "check")))
                    .child(ui::wrap(said.to_string()).text_size(crate::ui::font(12.5)).text_color(t.ink2)),
            )
            .children(again)
            .children(cancel)
            .into_any_element()
    }

    /// An agent's button.
    pub(super) fn setup_sign_in(&mut self, agent: Agent, cx: &mut Context<Self>) {
        self.save_names(cx);
        match Self::next_account(self.app.read(cx), agent) {
            Next::Install(None) => crate::state::open_link(cx, agent.install_url()),
            Next::Install(Some(_)) => self.app.update(cx, |a, cx| {
                let Some(here) = Self::here_name(a) else { return };
                let anyway = a.setup_asks(&here, agent).is_some();
                a.setup_run(here, agent, Op::Install, anyway, cx)
            }),
            Next::Window => crate::accounts::open(None, cx),
            Next::Update => crate::state::open_link(cx, HOW_TO_UPDATE),
            Next::Unsure | Next::Ask(_) => self.app.update(cx, |a, cx| {
                a.refresh_accounts(cx);
                let here = Self::here_name(a).and_then(|h| a.snap.machine(&h));
                // (it may be back, and the list of computers not know that yet)
                if let Some(m) = here.filter(|m| m.is_offline()).map(|m| m.name.clone()) {
                    a.ask_accounts(m, cx);
                }
                let here = Self::here_name(a).and_then(|h| a.snap.machine(&h));
                if let Some(m) = here.filter(|m| Self::says_setup(m)).map(|m| m.name.clone()) {
                    a.setup_check(m, agent, cx);
                }
            }),
            Next::Look | Next::Never => {}
            Next::SignIn(a) => self.sign_in_here(*a, cx),
            Next::Add => self.add_here(agent, cx),
        }
        cx.notify();
    }

    pub(super) fn sign_in_here(&mut self, a: Account, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(here) = Self::here_name(app).filter(|h| !app.sign_in_open(h)) else { return };
        if let Some(s) = self.setup.as_mut().filter(|s| !s.tried.contains(&a.id)) {
            s.tried.push(a.id.clone());
        }
        let how = (a.agent == Agent::Codex).then_some("chatgpt");
        self.app.update(cx, |s, cx| s.start_sign_in(here, &a, how, cx));
    }

    /// One more account for an agent on this computer, with a name that's free, and its sign-in.
    fn add_here(&mut self, agent: Agent, cx: &mut Context<Self>) {
        use sb_core::accounts::{COLORS, Color};
        let app = self.app.read(cx);
        let Some(here) = Self::here_name(app).filter(|h| app.acct_busy == 0 && !app.sign_in_open(h)) else { return };
        let all = app.accounts_told();
        let name = free_name(&all.iter().map(|a| a.name.clone()).collect::<Vec<_>>());
        let color = (0..COLORS.len()).find(|i| !all.iter().any(|a| a.color == Color::Named(*i))).unwrap_or(1);
        let body = serde_json::json!({
            "op": "add",
            "machine": here,
            "name": name,
            "color": Color::Named(color).hex(),
            "agent": agent.key(),
            "auth": "plan",
        });
        let me = cx.entity().downgrade();
        self.app.update(cx, |s, cx| {
            s.account_op(body, cx, move |res, cx| {
                let Some(row) = res.ok().and_then(|r| r.row()) else { return };
                let _ = me.update(cx, |v, cx| {
                    // Setup was closed meanwhile: the account is there, signed out, and no window opens.
                    let Some(s) = &mut v.setup else { return };
                    s.made.push(row.id.clone());
                    let a = Account { name: row.name.clone(), agent, ..crate::accounts::blank(&row.id) };
                    v.sign_in_here(a, cx);
                });
            })
        });
    }

    /// Stops waiting for a sign-in. An account that was made for it comes off the list again.
    fn cancel_sign_in(&mut self, id: &str, cx: &mut Context<Self>) {
        let made = self.setup.as_ref().is_some_and(|s| s.made.iter().any(|m| m == id));
        let here = Self::here_name(self.app.read(cx));
        let me = cx.entity().downgrade();
        let gone = id.to_string();
        self.app.update(cx, |a, cx| {
            a.sign_ins.retain(|x| x.account != id || Some(&x.machine) != here.as_ref());
            if let Some(here) = here.filter(|_| made) {
                a.account_op(
                    serde_json::json!({"op": "remove", "machine": here, "account": id}),
                    cx,
                    move |res, cx| {
                        let _ = me.update(cx, |v, cx| {
                            // (it may have been removed somewhere else)
                            let there = v.app.read(cx).accounts().iter().any(|a| a.id == gone);
                            if let Some(s) = v.setup.as_mut().filter(|_| res.is_ok() || !there) {
                                s.made.retain(|m| *m != gone);
                                cx.notify();
                            }
                        });
                    },
                );
            }
            cx.notify();
        });
        cx.notify();
    }

    // ------------------------------------------------------------------------------------------- phones, computers

    pub(super) fn setup_phone(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let n = s.phones.len();
        let title = match &s.phones[..] {
            [] => "Connect a phone or tablet".into(),
            [p] => paired_phone(&p.name),
            _ => format!("{n} phones and tablets"),
        };
        let sub = match n {
            0 => "Open Switchboard on your phone or tablet to read chats and answer questions.",
            _ => "Remove a device here or in Settings > Devices to block its access to your chats.",
        };
        let sub = if s.shot { sub } else { device_notice(s.device_read, s.devices_loaded).unwrap_or(sub) };
        let body = if n == 0 {
            let tip = ui::wrap(hostsetup::find_tip(s.os)).text_size(crate::ui::font(13.)).line_height(relative(1.5));
            tip.text_color(t.ink2).into_any_element()
        } else {
            let rows = s.phones.iter().map(|p| {
                div()
                    .min_h(crate::ui::font(40.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(badge(t.warm, "check"))
                    .child(ui::wrap(p.name.clone()).flex_1().text_size(crate::ui::font(14.)).text_color(t.ink))
                    .child(self.drop_btn(c, s, p))
            });
            div().flex().flex_col().gap(px(4.)).children(rows).children(Self::said_err(&t, s, c.app)).into_any_element()
        };
        let add = side_btn(&t, "setup-phone-add", "Open Devices")
            .on_click(|_: &ClickEvent, _, cx| crate::settings::open_at(Section::Devices, cx));
        Strip {
            title,
            sub: sub.into(),
            body: Some(body),
            buttons: vec![
                self.back(c, s),
                add.into_any_element(),
                self.to(
                    c,
                    "setup-phone-next",
                    if n > 0 { "Continue to computers" } else { "Skip phones and tablets" },
                    Page::Computers,
                    true,
                ),
            ],
            ..Default::default()
        }
    }

    /// Remove for a device: the first click asks, the second does it.
    fn drop_btn(&self, c: &Ctx, s: &Setup, p: &keys::Device) -> AnyElement {
        let (sure, busy) = (s.sure.as_ref() == Some(&p.id), s.dropping.is_some());
        let label = if sure { "Confirm removal" } else { "Remove device" };
        let id = p.id.clone();
        let key = format!("setup-drop-{}", p.id);
        let b = named(ui::line_btn(&c.t, gpui::ElementId::from(key.clone()), 30.), label);
        Self::seen(c, s, &key, b)
            .aria_label(format!("{label}, {}", p.name))
            .when(sure, |b| b.text_color(c.t.bad))
            .when(busy, |b| b.opacity(0.45))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                let Some(s) = this.setup.as_mut().filter(|s| s.dropping.is_none()) else { return };
                if s.sure.as_ref() == Some(&id) {
                    this.drop_phone(id.clone(), cx);
                } else {
                    s.sure = Some(id.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn drop_phone(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        (s.sure, s.err) = (None, None);
        if s.shot {
            return;
        }
        s.dropping = Some(id.clone());
        let base = s.base.clone();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let res = cx.background_executor().spawn(async move { core.remove_device_at(&base, &key) }).await;
            let _ = this.update(cx, |v, cx| {
                let Some(s) = &mut v.setup else { return };
                s.dropping = None;
                match res {
                    Ok(()) => {
                        s.phones.retain(|p| p.id != id);
                        v.app.update(cx, |a, cx| a.load_keys(cx));
                    }
                    Err(e) => {
                        s.err = Some(format!(
                            "Couldn't remove this device. {e} Check the home computer's connection and try again."
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn setup_computers(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let others = Self::others(c.app);
        let n = others.len();
        let title = match &others[..] {
            [] => "Add another computer".into(),
            [(_, label, true)] => format!("{label} is connected"),
            [(_, label, false)] => format!("{label} is offline"),
            _ => format!("{n} other computers"),
        };
        let sub = match n {
            0 => "Start chats on your other computers and see them on this board.",
            _ => "Give each computer a name you'll recognize on the board.",
        };
        let body = if n == 0 {
            ui::wrap(computer_tip())
                .text_size(crate::ui::font(13.))
                .line_height(relative(1.5))
                .text_color(t.ink2)
                .into_any_element()
        } else {
            let rows = others.iter().map(|(name, label, on)| {
                let of = Of::Computer(name.clone());
                let off =
                    (!on && n > 1).then(|| ui::wrap("Offline").text_size(crate::ui::font(12.5)).text_color(t.ink2));
                let name = self.name_box(c, s, &of, label, "Computer name".into());
                div().flex().items_center().gap(px(10.)).child(name).children(off)
            });
            div().flex().flex_col().gap(px(8.)).children(rows).children(Self::said_err(&t, s, c.app)).into_any_element()
        };
        let add =
            side_btn(&t, "setup-add", "Add a computer").on_click(|_: &ClickEvent, _, cx| crate::files::open_pair(cx));
        Strip {
            title,
            sub: sub.into(),
            body: Some(body),
            buttons: vec![
                self.back(c, s),
                add.into_any_element(),
                self.to(
                    c,
                    "setup-computers-next",
                    if n > 0 { "Continue to chats" } else { "Skip other computers" },
                    Page::Chat,
                    true,
                ),
            ],
            ..Default::default()
        }
    }

    // ------------------------------------------------------------------------------------------- what's been done

    /// What setup has done since it was opened, the last thing first: what it is, what undoing it does, and the
    /// button for that. The server has none: it's taken off by a command.
    pub(super) fn so_far(&self, c: &Ctx, s: &Setup) -> Vec<(String, String, Option<AnyElement>)> {
        let mut v = vec![];
        let btn = |id: String, label: &'static str, what: &str| {
            let b = named(ui::line_btn(&c.t, gpui::ElementId::from(id.clone()), 30.), label);
            Self::seen(c, s, &id, b).aria_label(format!("{label}: {what}"))
        };
        for p in s.phones.iter().rev().filter(|p| s.old_phones.as_ref().is_some_and(|o| !o.contains(&setup_tag(&p.id))))
        {
            v.push((
                paired_phone(&p.name),
                "Removing this device blocks its access to your chats. Nothing on the device is deleted.".into(),
                Some(self.drop_btn(c, s, p)),
            ));
        }
        for (name, label, on) in Self::others(c.app).into_iter().rev() {
            if s.old_computers.as_ref().is_none_or(|o| o.contains(&setup_tag(&name))) {
                continue;
            }
            let what = if on { format!("{label} is connected") } else { format!("{label} was added and is offline") };
            let b = btn(format!("setup-undo-{name}"), "Open Devices", &what)
                .on_click(|_: &ClickEvent, _, cx| crate::settings::open_at(Section::Devices, cx));
            v.push((
                what,
                "Remove the computer in Settings > Devices to disable its key.".into(),
                Some(b.into_any_element()),
            ));
        }
        for (a, st) in SIGN_IN.into_iter().flat_map(|a| Self::accounts_here(c.app, a)) {
            if !s.tried.contains(&a.id) || st != State::SignedIn {
                continue;
            }
            let what = format!("{} is signed in to {}", a.name, a.agent.name());
            let here = Self::here_name(c.app).and_then(|h| c.app.snap.machine(&h));
            if here.is_some_and(|m| crate::agents_win::own_codex(m, &a.id)) {
                v.push((what, "Sign out with codex logout in a terminal.".into(), None));
                continue;
            }
            let b = btn(format!("setup-undo-{}", a.id), "Sign out", &what);
            let b = b.on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                let Some(here) = Self::here_name(this.app.read(cx)) else { return };
                this.app.update(cx, |s, cx| s.sign_out(here, &a, cx));
            }));
            v.push((
                what,
                "Opens the agent's sign-out for this account. Your other accounts stay signed in.".into(),
                Some(b.into_any_element()),
            ));
        }
        for a in Self::acp_here(c.app) {
            if a.ready() && s.tried.contains(&crate::state::setup_account(a.agent)) {
                v.push(match a.agent {
                    Agent::OpenCode => (
                        "OpenCode is installed".into(),
                        "To remove it, run opencode uninstall in a terminal.".into(),
                        None,
                    ),
                    Agent::Copilot => (
                        "GitHub Copilot is installed".into(),
                        "If setup installed it in ~/.local/bin, remove the copilot file from that folder to uninstall \
                         it."
                        .into(),
                        None,
                    ),
                    _ => ("Antigravity is signed in".into(), "Sign out in Antigravity itself.".into(), None),
                });
            }
        }
        // Made and not signed in.
        for id in s.made.iter().rev() {
            let row = SIGN_IN.into_iter().flat_map(|a| Self::accounts_here(c.app, a)).find(|(a, _)| a.id == *id);
            let what = match row {
                Some((_, State::SignedIn)) => continue,
                Some((a, _)) => format!("{} was added to {} but isn't signed in", a.name, a.agent.name()),
                None => "Account added".into(),
            };
            let id = id.clone();
            let b = btn(format!("setup-undo-made-{id}"), "Remove account", &what)
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.cancel_sign_in(&id, cx)));
            v.push((what, "Removes this account from Switchboard.".into(), Some(b.into_any_element())));
        }
        for (i, r) in s.renamed.iter().enumerate().rev() {
            if matches!(&r.of, Of::Computer(id) if s.undo.iter().any(|step| matches!(step, undo::Change::Name { id: machine, .. } if machine == id)))
            {
                continue;
            }
            let what = format!("{} was renamed to {}", r.was, r.now);
            let (of, now, was) = (r.of.clone(), r.now.clone(), r.was.clone());
            let b = btn(format!("setup-undo-name-{i}"), "Restore previous name", &what).on_click(
                c.cx.listener(move |this, _: &ClickEvent, _, cx| this.send_name(&of, now.clone(), was.clone(), cx)),
            );
            v.push((what, format!("Restores {}.", r.was), Some(b.into_any_element())));
        }
        if !s.turned.is_empty() {
            let what = format!("{} turned on", count(s.turned.len(), "optional setting", "optional settings"));
            let b = btn("setup-undo-options".into(), "Review settings", &what)
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.open_options(cx)));
            v.push((
                what,
                format!(
                    "{}. Turn a setting off to stop using it. Switchboard removes only configuration changes it made \
                     itself.",
                    hostsetup::and_list(&s.turned)
                ),
                Some(b.into_any_element()),
            ));
        }
        let undo_install = s.undo.iter().any(|step| matches!(step, undo::Change::Install(_)));
        if !s.again && !s.before && !undo_install {
            for step in s.install.steps.iter().rev().filter(|step| step.state == StepState::Done) {
                v.push((
                    format!("Completed setup step: {}", step.title),
                    "Undo keeps installed files and services so the home computer stays available.".into(),
                    None,
                ));
            }
        }
        if !s.again
            && !s.before
            && !undo_install
            && !s.install.steps.is_empty()
            && !s.undo.iter().any(|step| matches!(step, undo::Change::Server { .. }))
            && s.install.steps.iter().all(|x| x.state == StepState::Done)
        {
            v.push((
                "The server is running on this computer".into(),
                "Undo keeps the server because its folders may contain your files.".into(),
                None,
            ));
        }
        v
    }

    pub(super) fn setup_so_far(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let all = self.so_far(c, s);
        let none = all.is_empty()
            && s.undo.is_empty()
            && s.undo_notes.is_empty()
            && !s.paired.iter().any(|p| undo::candidate(s, p, c.app.keys.node.as_ref()));
        let rows = all.into_iter().enumerate().map(|(i, (what, undo, b))| {
            div()
                .px(px(14.))
                .py(px(10.))
                .when(i > 0, |d| d.border_t_1().border_color(t.line))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(point(&t, &what, undo).flex_1())
                .children(b)
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.undo_panel(c, s))
            .when(!none && !s.saving, |d| d.child(card(&t).children(rows)))
            .children(Self::said_err(&t, s, c.app));
        let from = s.from;
        let back = main_btn(&t, "setup-sofar-back", "Back to setup").when(s.saving, |b| b.opacity(0.45)).on_click(
            c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.setup_saving() {
                    this.setup_page(from, cx);
                }
            }),
        );
        let leave = side_btn(&t, "setup-sofar-leave", "Close setup")
            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)));
        Strip {
            title: if none { "Setup hasn't changed anything yet" } else { "What setup has done so far" }.into(),
            sub: if none {
                "You can close setup without undoing anything."
            } else {
                "Review the changes below. You can undo some here. Others have instructions for removing them. \
                 Closing setup keeps saved changes. You can run setup again from Settings > Server."
            }
            .into(),
            wide: true,
            body: (!none).then(|| body.into_any_element()),
            buttons: if s.saving { vec![] } else { vec![leave.into_any_element(), back.into_any_element()] },
            ..Default::default()
        }
    }
}

fn paired_phone(name: &str) -> String {
    format!("{name} is paired")
}

fn computer_tip() -> &'static str {
    "Install Switchboard on the other Mac or PC. Open it and connect with a code or link \
     from Settings > Devices > Add a device."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_the_other_desktop() {
        assert_eq!(paired_phone("Personal"), "Personal is paired");
        assert!(computer_tip().contains("Install Switchboard"));
        assert!(computer_tip().contains("Settings > Devices > Add a device"));
    }

    #[test]
    fn a_new_account_gets_a_name_that_is_free() {
        let name = |t: &[&str]| free_name(&t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(name(&["Default"]), "Personal");
        assert_eq!(name(&["Default", "personal"]), "Work");
        assert_eq!(name(&["Personal", "Work", "Work 2"]), "Work 3");
    }
}
