//! The Accounts window: every account on every computer as a ledger, grouped by agent. Each row has the account's
//! color on its edge, its state, its main limit and 5 hours as meters, when they reset, how many chats run on it
//! and its share this week. A row opens its details on the right: limits, use by day, budget, running chats, tied
//! folders and computers, with Sign out and Remove. Add account picks the agent, a name and a color, then runs the
//! agent's own sign-in in a terminal tab and waits for it to say it's signed in.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::accounts::{self as ac, Account, Agent, COLORS, Color, State, WinKind};
use sb_core::setup::Op;

use crate::acct_ui as au;
use crate::state::{AppState, SignInState};
use crate::theme::{NUM, Theme};
use crate::ui;

// Daily history is indexed by registry ID. Only the extra-usage report names its computer.
fn usage_scope(a: &Account, split: bool, source: Option<&str>) -> (bool, bool) {
    (!split, !split || source.is_some_and(|name| a.machines.iter().any(|m| m.machine == name)))
}

fn shows_chat_on(a: &Account, split_default: bool, machine: &str) -> bool {
    (!split_default && a.agent != Agent::Codex) || a.machines.iter().any(|m| m.machine == machine)
}

fn remove_target<'a>(accounts: &'a [Account], key: &str) -> Option<&'a Account> {
    accounts.iter().find(|a| ac::usage_key(a) == key)
}

const INSPECTOR_W: f32 = 380.;

// Include both table gutters, row padding and every inter-column gap.
fn table_width(narrow: bool, spend: bool) -> f32 {
    let profile_and_insets = if narrow { 156. + 32. + 28. } else { 180. + 48. + 28. };
    profile_and_insets + cols(narrow, spend).iter().map(|(_, width)| width + 12.).sum::<f32>()
}

fn table_layout(width: f32, details: bool, spend: bool) -> (bool, bool) {
    let stacked = details && width < INSPECTOR_W + table_width(true, spend);
    let available = if details && !stacked { width - INSPECTOR_W } else { width };
    (available < table_width(false, spend), stacked)
}

fn account_hint(default: Option<bool>, loaded: bool) -> Option<(&'static str, &'static str)> {
    if !loaded {
        return None;
    }
    let more = "Add another account to keep chats, limits and budgets separate.";
    Some(match default {
        None => ("No accounts yet.", "Add an account to sign in to an agent."),
        Some(true) => ("You're using the default account.", more),
        Some(false) => ("You have one account.", more),
    })
}

#[test]
fn account_hint_requires_a_read_and_distinguishes_the_default() {
    assert_eq!(account_hint(None, false), None);
    assert_eq!(account_hint(Some(true), false), None);
    assert_eq!(account_hint(None, true).unwrap().0, "No accounts yet.");
    assert_eq!(account_hint(Some(true), true).unwrap().0, "You're using the default account.");
    assert_eq!(account_hint(Some(false), true).unwrap().0, "You have one account.");
}

/// An account on an API Switchboard reads no usage from (a custom endpoint): what stands in for its limits.
pub(crate) const QUIET_LINE: &str = "This provider doesn't report a balance or usage limits.";

/// What Add account offers: the accounts a computer can have several of, and the agents with one sign-in for each
/// computer (Agent::ACP).
const OFFERED: [Agent; 6] =
    [Agent::Claude, Agent::Codex, Agent::Antigravity, Agent::OpenCode, Agent::Copilot, Agent::Silk];

/// What Remove does to the person's own Codex.
const HIDES: &str = "Switchboard stops using it and takes it off the list. Codex itself stays signed in, and its folder, \
                     settings and chats stay as they are.";

/// Opens Accounts (with one account's details open), or brings it forward and shows that account.
pub fn open(focus: Option<String>, cx: &mut App) {
    open_with(focus, None, cx)
}

/// What a screenshot asks the window to show on top: Add account at a step, or Remove for an account.
#[derive(Clone, Debug)]
pub enum Show {
    /// The add flow at a step, for an account of that agent.
    Add(u8, Agent),
    /// Replace key for an account.
    Key(String),
    Remove(String),
}

pub fn open_with(focus: Option<String>, show: Option<Show>, cx: &mut App) {
    let app = crate::state::app(cx);
    if app.update(cx, |s, cx| s.needs_home(cx)) {
        return;
    }
    if let Some(h) = app.read(cx).accounts_win
        && h.downcast::<AccountsView>()
            .and_then(|w| {
                w.update(cx, |v, window, cx| {
                    window.activate_window();
                    v.focus(focus.clone(), show.clone(), window, cx);
                })
                .ok()
            })
            .is_some()
    {
        return;
    }
    let opts = crate::files::options("Accounts, Switchboard", 1180., 760., (860., 520.), cx);
    match cx.open_window(opts, |window, cx| {
        cx.new(|cx| {
            let mut v = AccountsView::new(window, cx);
            v.focus(focus, show, window, cx);
            v
        })
    }) {
        Ok(h) => app.update(cx, |s, cx| {
            s.accounts_win = Some(h.into());
            s.refresh_accounts(cx);
        }),
        Err(e) => log::error!("could not open Accounts: {e:#}"),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Agent,
    Name,
    SignIn,
    /// An API-key account: paste its key (also Replace key on a row).
    Key,
}

/// How a new account signs in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum How {
    /// The agent's own sign-in (Claude Code; Codex with ChatGPT).
    Plan,
    /// Codex's device code sign-in, for a computer without a browser at hand.
    Device,
    /// An API key, kept in the computer's keychain. No sign-in.
    Key,
}

impl How {
    fn label(self) -> &'static str {
        match self {
            How::Plan => "ChatGPT",
            How::Device => "Device code",
            How::Key => "API key",
        }
    }
}

/// Where a key goes: the computers as (name, label), the account's id and its name.
type KeyFor = (Vec<(String, String)>, String, String);

struct AddFlow {
    step: Step,
    agent: Agent,
    color: usize,
    machine: String,
    how: How,
    /// The Key step: (machines, account id, account name). Replace key goes to every computer the account is on.
    key_for: Option<KeyFor>,
    /// The Key step's field (masked). Each opening has its own, so however the step closes, the pasted key goes with
    /// it and can never be saved to the next account.
    key: Option<Entity<InputState>>,
    /// Replace key on a row: the Key step on its own.
    replace: bool,
    /// The SignIn step's own sign-in: (machine, account id).
    signing: Option<(String, String)>,
}

pub struct AccountsView {
    app: Entity<AppState>,
    /// The account whose details show.
    sel: Option<String>,
    /// The details were opened or closed here: the window stops opening them on the default account by itself.
    picked: bool,
    /// Bumped when the window opens or the details change account, so their meters fill in again.
    epoch: u64,
    add: Option<AddFlow>,
    /// Remove: the account, and whether its folder goes too.
    remove: Option<(String, bool)>,
    name: Entity<InputState>,
    tie: Entity<InputState>,
    tying: bool,
    /// Some account knows what it spent this week: the table has a This week column.
    spend: bool,
    scroll: ScrollHandle,
    ins_scroll: ScrollHandle,
    _subs: Vec<gpui::Subscription>,
}

impl AccountsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> AccountsView {
        let app = crate::state::app(cx);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Work"));
        let tie = cx.new(|cx| InputState::new(window, cx).placeholder("/Users/you/work"));
        let mut home = app.read(cx).prefs_epoch;
        let subs = vec![
            cx.observe_in(&app, window, move |v, app, window, cx| {
                let epoch = app.read(cx).prefs_epoch;
                if home != epoch {
                    home = epoch;
                    v.add = None;
                    v.remove = None;
                    v.sel = None;
                    v.picked = false;
                    v.tying = false;
                    v.epoch += 1;
                    v.tie.update(cx, |field, cx| field.set_value("", window, cx));
                    v.name.update(cx, |field, cx| field.set_value("", window, cx));
                }
                cx.notify();
            }),
            cx.subscribe(&name, |_, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    cx.notify();
                }
            }),
        ];
        AccountsView {
            app,
            sel: None,
            picked: false,
            epoch: 1,
            add: None,
            remove: None,
            name,
            tie,
            tying: false,
            spend: false,
            scroll: ScrollHandle::new(),
            ins_scroll: ScrollHandle::new(),
            _subs: subs,
        }
    }

    fn focus(&mut self, focus: Option<String>, show: Option<Show>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = focus {
            // sent here for another account than the one whose key is asked for: that step closes, key and all
            if self.add.as_ref().and_then(|f| f.key_for.as_ref()).is_some_and(|k| k.1 != id) {
                self.add = None;
            }
            self.select(Some(id), cx);
        }
        match show {
            Some(Show::Key(id)) => {
                if let Some(a) = self.app.read(cx).accounts_told().into_iter().find(|a| a.id == id) {
                    self.ask_key(&a, window, cx);
                }
            }
            Some(Show::Add(step, agent)) => {
                self.start_add(window, cx);
                if let Some(f) = self.add.as_mut() {
                    f.agent = agent;
                    f.how = if agent == Agent::Silk { How::Key } else { How::Plan };
                }
                if step >= 2 {
                    self.name.update(cx, |n, cx| n.set_value("Research", window, cx));
                    if let Some(f) = self.add.as_mut() {
                        f.step = Step::Name;
                        f.color = 2;
                    }
                }
                if step >= 3
                    && let Some(f) = self.add.as_mut()
                {
                    f.step = Step::SignIn;
                }
            }
            Some(Show::Remove(id)) => {
                let key = self
                    .app
                    .read(cx)
                    .usage_groups()
                    .iter()
                    .flat_map(|g| &g.members)
                    .find(|a| a.id == id)
                    .map(ac::usage_key)
                    .unwrap_or(id);
                self.remove = Some((key, false));
            }
            None => {}
        }
        cx.notify();
    }

    fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.picked = true;
        if self.sel == id {
            return;
        }
        self.sel = id.clone();
        self.tying = false;
        self.epoch += 1;
        self.ins_scroll.set_offset(gpui::point(px(0.), px(0.)));
        if let Some(id) = id {
            let raw = id.split(':').next().unwrap_or_default().to_owned();
            self.app.update(cx, |s, cx| s.load_acct_usage(raw, cx));
        }
        cx.notify();
    }

    /// The machines Accounts can add to: online, with a helper that knows accounts (and runs Codex chats, for a Codex
    /// account).
    fn add_machines(&self, cx: &App) -> Vec<(String, String)> {
        self.machines_for(self.add.as_ref().map_or(Agent::Claude, |f| f.agent), cx)
    }

    fn machines_for(&self, agent: Agent, cx: &App) -> Vec<(String, String)> {
        let app = self.app.read(cx);
        let can = app.snap.machines.iter().filter(|m| cant_add(app, m, agent).is_none());
        can.map(|m| (m.name.clone(), m.label.clone())).collect()
    }

    /// Next goes on in Install & sign in: the agent has one sign-in for each computer, or none can take an account of
    /// it, and that window says why for each.
    fn goes_on_there(&self, agent: Agent, cx: &App) -> bool {
        // (while the list isn't here nobody knows if one can: the name step waits for it)
        let read = self.app.read(cx).accounts_list.is_some();
        agent.is_acp() || (agent == Agent::Codex && read && self.machines_for(agent, cx).is_empty())
    }

    /// From Add account's first step.
    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.add.as_ref().map(|f| f.agent) else { return };
        if self.goes_on_there(agent, cx) {
            self.add = None;
            crate::agents_win::open(Some(agent), None, cx);
        } else {
            if let Some(f) = self.add.as_mut() {
                f.step = Step::Name;
            }
            self.name.update(cx, |n, cx| n.focus(window, cx));
        }
        cx.notify();
    }

    fn start_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machine = self.add_machines(cx).first().map(|m| m.0.clone()).unwrap_or_default();
        // A fresh name each time: the last one added would show as taken.
        self.name.update(cx, |n, cx| n.set_value("", window, cx));
        let used: Vec<Color> = self.app.read(cx).accounts().iter().map(|a| a.color).collect();
        let color = (0..COLORS.len()).find(|i| !used.contains(&Color::Named(*i))).unwrap_or(1);
        self.add = Some(AddFlow {
            step: Step::Agent,
            agent: Agent::Claude,
            color,
            machine,
            how: How::Plan,
            key_for: None,
            key: None,
            replace: false,
            signing: None,
        });
        self.app.update(cx, |s, _| s.acct_err = None);
        cx.notify();
    }

    fn add_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machines = self.add_machines(cx);
        if let Some(f) = self.add.as_mut()
            && !machines.iter().any(|m| m.0 == f.machine)
        {
            f.machine = machines.first().map(|m| m.0.clone()).unwrap_or_default();
        }
        let Some(f) = self.add.as_ref() else { return };
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || f.machine.is_empty() {
            return;
        }
        let mut body = serde_json::json!({
            "op": "add",
            "machine": f.machine,
            "name": name,
            "color": Color::Named(f.color).hex(),
            "agent": f.agent.key(),
            "auth": if f.how == How::Key { "api_key" } else { "plan" },
        });
        // Silk Compute is a Claude Code account on Silk's API (#96): the preset sets it up, then its key is saved.
        if f.agent == Agent::Silk {
            body["agent"] = "claude".into();
            body["preset"] = "silk".into();
            body["auth"] = "api_key".into();
        }
        let machine = f.machine.clone();
        let how = f.how;
        let method = match (f.agent, how) {
            (Agent::Codex, How::Device) => Some("device"),
            (Agent::Codex, _) => Some("chatgpt"),
            _ => None,
        };
        let me = cx.entity().downgrade();
        let window = window.window_handle();
        let app = self.app.downgrade();
        self.app.update(cx, |s, cx| {
            let epoch = s.prefs_epoch;
            s.account_op(body, cx, move |res, cx| {
                if crate::state::app(cx).read(cx).prefs_epoch != epoch {
                    return;
                }
                let Ok(row) = res.map(|r| r.row()) else { return };
                let Some(row) = row else { return };
                let a = Account {
                    id: row.id.clone(),
                    name: row.name.clone(),
                    agent: Agent::parse(row.agent.as_deref()),
                    ..blank(&row.id)
                };
                let id = row.id.clone();
                if how == How::Key {
                    let (m, name) = (vec![(machine.clone(), String::new())], a.name.clone());
                    let _ = window.update(cx, |_, window, cx| {
                        me.update(cx, |v, cx| {
                            let key = key_field(window, cx);
                            if let Some(f) = v.add.as_mut() {
                                f.step = Step::Key;
                                f.key_for = Some((m, id.clone(), name));
                                f.key = Some(key);
                            }
                            v.select(Some(id), cx);
                        })
                    });
                    return;
                }
                let on = machine.clone();
                let _ = app.update(cx, |st, cx| st.start_sign_in(on, &a, method, cx));
                let _ = me.update(cx, |v, cx| {
                    if let Some(f) = v.add.as_mut() {
                        f.step = Step::SignIn;
                        f.signing = Some((machine, id.clone()));
                    }
                    v.select(Some(id), cx);
                });
            })
        });
    }

    /// Replace key: the Key step for an account that runs on an API key. The key goes to every computer the
    /// account is on (each keeps its own copy in its keychain), and the step says which.
    fn ask_key(&mut self, a: &Account, window: &mut Window, cx: &mut Context<Self>) {
        // (the person's own Codex has no key)
        let app = self.app.read(cx);
        let takes = a.machines.iter().filter(|m| !own_codex_on(app, a, &m.machine)).cloned().collect();
        let a = &Account { machines: takes, ..a.clone() };
        let Some(m) = self.machine_for(a, cx) else { return };
        // (the computers that can take it now: online ones; an offline one gets it when Replace key runs again)
        let snap = &self.app.read(cx).snap;
        let on: Vec<(String, String)> = a
            .machines
            .iter()
            .filter(|x| snap.machine(&x.machine).is_some_and(|m| !m.is_offline()))
            .map(|x| (x.machine.clone(), x.label.clone()))
            .collect();
        self.add = Some(AddFlow {
            step: Step::Key,
            agent: a.agent,
            color: 0,
            machine: m.clone(),
            how: How::Key,
            key_for: Some((if on.is_empty() { vec![(m, String::new())] } else { on }, a.id.clone(), a.name.clone())),
            key: Some(key_field(window, cx)),
            replace: true,
            signing: None,
        });
        cx.notify();
    }

    /// Sends the pasted key (op key) to each computer the account is on: it goes into each one's keychain, and the
    /// step closes, with its field, once every one has saved it.
    fn save_key(&mut self, cx: &mut Context<Self>) {
        if self.app.read(cx).acct_busy > 0 {
            return;
        }
        let Some((machines, account, _)) = self.add.as_ref().and_then(|f| f.key_for.clone()) else { return };
        let Some(field) = self.add.as_ref().and_then(|f| f.key.as_ref()) else { return };
        let (step, key) = (field.entity_id(), field.read(cx).value().trim().to_string());
        if key.is_empty() || machines.is_empty() {
            return;
        }
        let left = std::rc::Rc::new(std::cell::Cell::new(machines.len()));
        let failed = std::rc::Rc::new(std::cell::Cell::new(false));
        for (machine, _) in machines {
            let body = serde_json::json!({"op": "key", "machine": machine, "account": account, "key": key});
            let me = cx.entity().downgrade();
            let (left, failed) = (left.clone(), failed.clone());
            self.app.update(cx, |s, cx| {
                s.account_op(body, cx, move |res, cx| {
                    if res.is_err() {
                        failed.set(true);
                    }
                    left.set(left.get().saturating_sub(1));
                    if left.get() > 0 || failed.get() {
                        return;
                    }
                    // After a failure the key stays, so trying again needs no second paste. A step opened since
                    // for another account is left alone.
                    let _ = me.update(cx, |v, cx| {
                        if v.add.as_ref().and_then(|f| f.key.as_ref()).is_some_and(|k| k.entity_id() == step) {
                            v.add = None;
                        }
                        cx.notify();
                    });
                })
            });
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        self.remove = None;
        self.app.update(cx, |s, _| s.acct_err = None);
        cx.notify();
    }

    /// The machine an account's sign-in, sign-out and changes go to: the first online one that has it.
    fn machine_for(&self, a: &Account, cx: &App) -> Option<String> {
        let snap = &self.app.read(cx).snap;
        a.machines
            .iter()
            .find(|m| snap.machine(&m.machine).is_some_and(|x| !x.is_offline()))
            .or(a.machines.first())
            .map(|m| m.machine.clone())
    }
}

/// Why there is no computer to pick for a new account, and whether something is wrong.
fn none_can(app: &AppState) -> (String, bool) {
    match (&app.accounts_list, &app.accounts_err) {
        (None, _) if app.accounts_loading => ("Checking which computers can use this account".into(), false),
        (None, Some(e)) => (format!("The list of accounts couldn't be read. {}", crate::term::ensure_stop(e)), true),
        _ => (
            "No computer is ready to use this account. Check that the agent is installed and the computer is online."
                .into(),
            true,
        ),
    }
}

/// The person's own Codex, on a computer the account is on (agents_win::own_codex).
fn own_codex_on(app: &AppState, a: &Account, machine: &str) -> bool {
    app.snap.machine(machine).is_some_and(|m| crate::agents_win::own_codex(m, &a.id))
}

/// ... and on every computer it's on: then there is no key to replace and no folder to delete.
fn only_own_codex(app: &AppState, a: &Account) -> bool {
    !a.machines.is_empty() && a.machines.iter().all(|m| own_codex_on(app, a, &m.machine))
}

/// What Remove does. `own`: the computers where the account is the person's own Codex.
fn remove_line(own: &[&str], everywhere: bool) -> String {
    match own {
        _ if everywhere => HIDES.into(),
        [] => "Switchboard stops using it on every computer. Its chats stay in its folder unless you delete that too."
            .into(),
        _ => format!(
            "Switchboard stops using it on every computer. On {} it's your own Codex: that stays signed in, and its \
             folder, settings and chats stay as they are. Elsewhere its chats stay in its folder unless you delete that too.",
            crate::agents_win::names(own)
        ),
    }
}

/// Why no account of this agent can be added on that computer, in a sentence.
fn cant_add(app: &AppState, m: &sb_core::Machine, agent: Agent) -> Option<String> {
    let knows = app
        .accounts_list
        .as_ref()
        .is_some_and(|l| l.machines.iter().any(|x| x.machine == m.name && x.can == Some(true)));
    if m.is_offline() {
        Some(format!("{} is away.", m.label))
    } else if agent == Agent::Codex && m.needs_windows_codex_update() {
        Some(format!("{}: {}", m.label, crate::agents_win::CODEX_WINDOWS))
    } else if !knows || (agent == Agent::Codex && !m.features.iter().any(|f| f == "codex")) {
        Some(format!("{}: Update Switchboard there first.", m.label))
    } else {
        None
    }
}

/// The program an account of this agent needs isn't on that computer: how it stands, and the command that installs it.
pub(crate) fn missing(m: &sb_core::Machine, agent: Agent) -> Option<(String, Option<String>)> {
    let s = m.agent_setup.as_ref()?.get(program(agent).key())?;
    if s.slow() {
        return None;
    }
    match s.action() {
        Some((Op::Install, cmd)) => Some((s.line(), Some(cmd.to_string()))),
        None if s.version.is_none() => Some((s.line(), None)),
        _ => None,
    }
}

/// Silk Compute runs in Claude Code.
fn program(agent: Agent) -> Agent {
    if agent == Agent::Silk { Agent::Claude } else { agent }
}

/// A field to paste an API key into: masked, empty.
fn key_field(window: &mut Window, cx: &mut Context<AccountsView>) -> Entity<InputState> {
    let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste the API key"));
    cx.subscribe(&key, |_, _, ev: &InputEvent, cx| {
        if let InputEvent::Change = ev {
            cx.notify();
        }
    })
    .detach();
    key
}

/// A stand-in account for one just added, until the list has it.
pub(crate) fn blank(id: &str) -> Account {
    Account {
        id: id.to_string(),
        name: id.to_string(),
        agent: Agent::Claude,
        color: Color::Named(5),
        default: false,
        api_key: false,
        plan: None,
        state: State::SignedOut,
        windows: Vec::new(),
        balance: None,
        running: 0,
        waiting: 0,
        folders: Vec::new(),
        machines: Vec::new(),
        week_cost: None,
        metered: false,
        models: Vec::new(),
        model_rows: Vec::new(),
        models_note: None,
        usage_error: None,
        refresh_error: None,
        usage_at: None,
        listed: true,
    }
}

impl Render for AccountsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let now = AppState::now();
        let app = self.app.read(cx);
        let checking = app.checking_accounts();
        let scale = ui::text_scale(app.settings.ui_text_scale);
        window.set_rem_size(px(16. * scale));
        app.accounts_shown.set(now);
        let mut accts = app.accounts_told();
        let mut groups = app.usage_groups();
        // Keep setup's fresh sign-in answers and all original action targets.
        let scoped = |a: &Account| a.agent == Agent::Codex || (a.agent == Agent::Claude && !a.api_key);
        if let Some(default) = accts.iter().find(|a| a.id == ac::DEFAULT_ID) {
            for g in &mut groups {
                for account in std::iter::once(&mut g.row).chain(&mut g.members) {
                    if account.id == ac::DEFAULT_ID {
                        let states = default
                            .machines
                            .iter()
                            .filter(|m| account.machines.iter().any(|x| x.machine == m.machine))
                            .map(|m| (m.machine.clone(), m.label.clone(), m.state.clone()))
                            .collect();
                        ac::fill_told(std::slice::from_mut(account), states);
                    }
                }
            }
        }
        accts.retain(|a| !scoped(a));
        accts.extend(groups.iter().flat_map(|g| &g.members).filter(|a| scoped(a)).cloned());
        let err = app.acct_err.clone().or_else(|| app.accounts_err.clone().filter(|_| app.accounts_list.is_none()));
        let machines: std::collections::BTreeSet<&str> =
            groups.iter().flat_map(|g| g.row.machines.iter().map(|m| m.machine.as_str())).collect();
        let fresh = app.accounts_list.is_some() && app.accounts_err.is_none();
        let sub = match machines.len() {
            _ if app.accounts_list.is_none() => pending_count(app.accounts_loading, app.accounts_err.is_some()).into(),
            0 | 1 => ac::count_words(groups.len()),
            n => format!("{} on {n} computers", ac::count_words(groups.len())),
        };
        self.spend = accts.iter().any(|a| a.week_cost.is_some());
        // The window opens with the default account's details beside the list (a short list leaves the room for
        // them), until one is picked or closed here.
        if !self.picked
            && self.sel.is_none()
            && let Some(a) = accts.iter().find(|a| a.default).or(accts.first())
        {
            self.picked = true;
            self.sel = Some(a.id.clone());
            let (id, st) = (a.id.clone(), self.app.clone());
            cx.defer(move |cx| st.update(cx, |s, cx| s.load_acct_usage(id, cx)));
        }
        let sel =
            self.sel.as_ref().and_then(|id| accts.iter().find(|a| &a.id == id || ac::usage_key(a) == *id)).cloned();
        let w = f32::from(window.viewport_size().width);
        let (narrow, stacked) = table_layout(w / scale, sel.is_some(), self.spend);
        let selected = sel.as_ref().map(|a| a.id.clone());
        let header = div()
            .flex_none()
            .px(px(24.))
            .pt(px(20.))
            .pb(px(16.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(crate::ui::font(20.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink)
                            .child("Accounts"),
                    )
                    .child(div().text_size(crate::ui::font(13.)).text_color(t.dim).child(sub)),
            )
            .child(ui::spacer())
            .child(
                ui::line_btn(&t, "acct-refresh", 32.)
                    .px(px(12.))
                    .text_size(crate::ui::font(13.))
                    .child(ui::icon("relaunch", 13., t.ink2))
                    .aria_label("Check again")
                    .child(if checking { "Checking…" } else { "Check again" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.app.update(cx, |s, cx| s.recheck_accounts(selected.clone(), cx));
                    })),
            )
            .child(
                ui::line_btn(&t, "acct-many", 32.)
                    .aria_label(crate::agents_win::TITLE)
                    .px(px(12.))
                    .text_size(crate::ui::font(13.))
                    .child(crate::agents_win::TITLE)
                    .tooltip(ui::tip(crate::agents_win::ABOUT))
                    .on_click(|_: &ClickEvent, _, cx| crate::agents_win::open(None, None, cx)),
            )
            .child(
                ui::primary_btn(&t, "acct-add", 32.)
                    .child(ui::icon("plus", 13., t.on_accent))
                    .aria_label("Add account")
                    .child("Add account")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.start_add(window, cx))),
            );
        let mut table = div()
            .min_w(ui::font(table_width(narrow, self.spend)))
            .flex()
            .flex_col()
            .px(px(if narrow { 16. } else { 24. }))
            .pb(px(24.));
        if let Some(e) = err {
            table = table.child(
                div()
                    .mb(px(12.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(ui::R_CARD))
                    .bg(t.bad.alpha(0.08))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.bad)
                    .child(ui::icon("warn", 13., t.bad))
                    .child(ui::wrap(e)),
            );
        }
        table = table.child(self.head_row(&t, narrow));
        let mut i = 0u64;
        for agent in Agent::SHOWN {
            let group: Vec<_> = groups.iter().filter(|g| g.row.agent == agent).collect();
            if group.is_empty() {
                continue;
            }
            table = table.child(group_row(&t, agent));
            let multiple = group.len() > 1;
            for g in group {
                let on = sel.as_ref().is_some_and(|a| g.matches(&ac::usage_key(a)));
                table = table.child(self.acct_row(&t, &g.row, on, multiple, narrow, i, now, cx));
                if g.members.len() > 1 {
                    let mut links = div().flex().flex_wrap().gap(px(12.)).pl(px(16.)).py(px(8.));
                    for member in &g.members {
                        let key = ac::usage_key(member);
                        let title = format!("{} on {}", member.name, member.machines[0].label);
                        links = links.child(
                            ui::link(&t, SharedString::from(format!("login-{key}")), title.clone())
                                .aria_label(format!("Manage {title}"))
                                .on_click(
                                    cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(key.clone()), cx)),
                                ),
                        );
                    }
                    table = table.child(links);
                }
                i += 1;
            }
        }
        for agent in Agent::ACP {
            table = table.children(self.acp_group(&t, agent, narrow, &groups, cx));
        }
        if groups.len() <= 1
            && let Some((title, note)) = account_hint(groups.first().map(|g| g.row.default), fresh)
        {
            table = table.child(self.empty_card(&t, title, note, cx));
        }
        let main =
            div().flex_1().min_w_0().min_h_0().when(!stacked, |d| d.h_full()).flex().flex_col().child(header).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("acct-scroll")
                            .size_full()
                            .overflow_x_scroll()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(table),
                    )
                    .child(ui::scrollbar(&self.scroll)),
            );
        let mut body = div()
            .id("accounts")
            .when(stacked, |d| d.flex_col())
            .size_full()
            .relative()
            .flex()
            .bg(t.bg)
            .text_color(t.ink)
            .font_family(crate::theme::UI)
            .child(main);
        if let Some(a) = &sel {
            body = body.child(self.inspector(
                &t,
                a,
                groups.iter().filter(|g| g.row.agent == a.agent).count() > 1,
                accts.iter().filter(|x| x.id == a.id).count() > 1,
                now,
                stacked,
                cx,
            ));
        }
        if self.add.is_some() {
            body = body.child(self.add_sheet(&t, window, cx));
        } else if let Some((key, del)) = self.remove.clone() {
            if let Some(a) = remove_target(&accts, &key) {
                body = body.child(self.remove_sheet(&t, a, del, window, cx));
            } else {
                self.remove = None;
            }
        }
        crate::frame::framed(window, &t, "Accounts", body)
    }
}

/// The table's columns: (title, width). Profile takes what is left.
fn cols(narrow: bool, spend: bool) -> Vec<(&'static str, f32)> {
    // Narrow (with or without details): the meters give up some width, Resets and This week go.
    let mut v = if narrow {
        vec![("State", 132.), ("Main limit", 150.), ("5 hours", 120.)]
    } else {
        vec![("State", 132.), ("Main limit", 170.), ("5 hours", 150.)]
    };
    if !narrow {
        v.push(("Resets", 118.));
    }
    v.push(("Running", 84.));
    if !narrow && spend {
        v.push(("This week", 92.));
    }
    v
}

fn group_row(t: &Theme, agent: Agent) -> AnyElement {
    div()
        .h(crate::ui::font(40.))
        .mt(px(6.))
        .px(px(14.))
        .flex()
        .items_end()
        .pb(px(8.))
        .gap(px(8.))
        .child(au::outline_mark(t, agent, 15., t.ink2))
        .child(
            div()
                .text_size(crate::ui::font(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.ink2)
                .child(agent.name()),
        )
        .into_any_element()
}

impl AccountsView {
    fn head_row(&self, t: &Theme, narrow: bool) -> AnyElement {
        let mut row = div()
            .h(crate::ui::font(32.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .text_size(crate::ui::font(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .child(div().flex_1().min_w(px(if narrow { 156. } else { 180. })).pl(px(41.)).child("Profile"));
        for (name, w) in cols(narrow, self.spend) {
            row = row.child(div().flex_none().w(ui::font(w)).child(name));
        }
        row.into_any_element()
    }

    /// The agents without accounts of their own: a row for each computer that has one, with how its sign-in stands.
    fn acp_group(
        &self,
        t: &Theme,
        agent: Agent,
        narrow: bool,
        groups: &[ac::UsageGroup],
        cx: &App,
    ) -> Option<AnyElement> {
        let app = self.app.read(cx);
        // Turning off new chats does not sign the person out.
        let chats_off = app.acp_chats(agent) == Some(false);
        let now = AppState::now();
        // (from the State column to the end)
        let w = cols(narrow, self.spend);
        let span = w.iter().map(|c| c.1).sum::<f32>() + 12. * (w.len() - 1) as f32;
        let on = app.snap.machines.iter().filter_map(|m| Some((m, crate::agents_win::stands(m, agent)?)));
        let rows: Vec<AnyElement> = on
            .filter_map(|(m, (line, press))| {
                let (line, press) = account_status(line, press, chats_off);
                let name = m.name.clone();
                let key = format!("{}{}:{}", ac::ACP_FOCUS, agent.key(), name);
                let group = groups.iter().find(|g| g.matches(&key));
                if press.is_none() && group.is_some_and(|g| g.row.id != key) {
                    return None;
                }
                let account = group.map(|g| &g.row);
                let places = account
                    .map(|a| a.machines.iter().map(|x| x.label.as_str()).collect::<Vec<_>>().join(", "))
                    .unwrap_or_else(|| m.label.clone());
                let version = m.acp(agent).and_then(|a| a.version.clone()).map(|v| format!("Version {v}"));
                let agy_wins = account.map(|a| a.windows.as_slice()).unwrap_or_default();
                let agy_age = account.and_then(|a| a.usage_age(now));
                let agy_err = account.and_then(|a| a.refresh_error.clone().or_else(|| a.usage_error.clone()));
                let right = if !agy_wins.is_empty() {
                    let mut col = div().flex_1().min_w_0().flex().flex_col().gap(px(6.));
                    let mut last_group: Option<&str> = None;
                    for (k, win) in agy_wins.iter().enumerate().filter(|(_, w)| !w.absent) {
                        if let Some(g) = win.group.as_deref()
                            && last_group != Some(g)
                        {
                            last_group = Some(g);
                            col = col.child(
                                div()
                                    .text_size(crate::ui::font(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.dim)
                                    .child(g.to_string()),
                            );
                        }
                        if let Some(note) = &win.sub {
                            col = col.child(ui::wrap(format!("{}: {note}", win.label())).text_color(t.dim));
                        }
                        if win.pct.is_none() {
                            continue;
                        }
                        col = col.child(
                            div()
                                .id(SharedString::from(format!("acct-agy-label-{name}-{k}")))
                                .role(gpui::Role::Image)
                                .aria_label(win.spoken(now))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .w(ui::font(36.))
                                        .text_size(crate::ui::font(11.5))
                                        .text_color(t.dim)
                                        .child(win.label()),
                                )
                                .child(div().w(px(90.)).child(au::win_meter(
                                    t,
                                    format!("acct-agy-{name}-{k}"),
                                    self.epoch,
                                    0,
                                    win,
                                    5.,
                                )))
                                .child(div().w(ui::font(36.)).flex().justify_end().child(au::value(
                                    t,
                                    win.value(),
                                    win.tone(),
                                    11.5,
                                )))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(crate::ui::font(11.5))
                                        .text_color(t.dim)
                                        .child(win.short_reset(now)),
                                ),
                        );
                    }
                    if let Some(age) = agy_age {
                        col = col.child(div().text_size(crate::ui::font(11.5)).text_color(t.dim).child(age));
                    }
                    if agy_err.is_some() {
                        col = col
                            .child(div().text_size(crate::ui::font(11.5)).text_color(t.cold).child("Couldn't check."));
                    }
                    col.into_any_element()
                } else {
                    let text = if matches!(agent, Agent::OpenCode | Agent::Copilot) && press.is_none() {
                        format!("{line}. Doesn't report usage.")
                    } else if let Some(err) = agy_err {
                        format!("{line}. {err}")
                    } else {
                        line
                    };
                    ui::wrap(text).flex_1().text_size(crate::ui::font(12.5)).text_color(t.dim).into_any_element()
                };
                Some(
                    div()
                        .min_h(crate::ui::font(56.))
                        .px(px(14.))
                        .py(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .border_b_1()
                        .border_color(t.line)
                        .child(au::mark(t, agent, Color::Named(5), 28.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    ui::wrap(places)
                                        .text_size(crate::ui::font(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink),
                                )
                                .children(
                                    version
                                        .filter(|_| account.is_none_or(|a| a.machines.len() == 1))
                                        .map(|v| ui::line(v).text_size(crate::ui::font(12.)).text_color(t.dim)),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(ui::font(span))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(right)
                                .children(press.map(|label| {
                                    ui::line_btn(t, SharedString::from(format!("acct-{}-{name}", agent.key())), 28.)
                                        .aria_label(format!("{label} on {}", m.label))
                                        .child(format!("{label} on {}", m.label))
                                        .on_click(move |_: &ClickEvent, _, cx| {
                                            crate::agents_win::open(Some(agent), Some(name.clone()), cx)
                                        })
                                })),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        (!rows.is_empty()).then(|| div().child(group_row(t, agent)).children(rows).into_any_element())
    }

    /// Add account's second step, where the agent isn't on the picked computer yet: what would install it, in a terminal
    /// tab of the main window.
    fn install_first(&self, t: &Theme, machine: &str, agent: Agent, cx: &App) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let m = app.snap.machine(machine)?;
        let (line, cmd) = missing(m, agent)?;
        let agent = program(agent);
        let small =
            |s: String| ui::wrap(s).text_size(crate::ui::font(12.5)).line_height(relative(1.4)).text_color(t.ink2);
        let asked = app.setup_asks(machine, agent).map(|a| (a.op.anyway(), a.why.clone()));
        let why = app.setup_why(machine, agent).filter(|_| asked.is_none()).map(str::to_string);
        let (opening, tab) = (app.setup_opening(machine, agent), app.setup_tab(machine, agent));
        let mut card = div().p(px(12.)).rounded(px(ui::R_CARD)).bg(t.bg2).flex().flex_col().gap(px(10.));
        card = card.child(small(match &cmd {
            Some(_) => format!(
                "{} isn't on {} yet, or it doesn't start. Install it first. This runs there, in a terminal tab in the \
                 main window:",
                agent.name(),
                m.label
            ),
            None => format!("{} on {}: {line}", agent.name(), m.label),
        }));
        if let Some(cmd) = cmd {
            let (name, anyway) = (machine.to_string(), asked.is_some());
            let st = self.app.clone();
            let label = match &asked {
                _ if opening => "Opening",
                _ if tab => "In a tab",
                Some((go, _)) => *go,
                None => "Install",
            };
            let b = ui::line_btn(t, "add-install", 28.).child(label);
            let b = if opening || tab {
                b.opacity(ui::OFF).cursor_default()
            } else {
                b.on_click(move |_: &ClickEvent, _, cx| {
                    st.update(cx, |s, cx| s.setup_run(name.clone(), agent, Op::Install, anyway, cx))
                })
            };
            card = card
                .child(ui::wrap(cmd).font_family(NUM).text_size(crate::ui::font(12.)).text_color(t.ink))
                .children(asked.map(|(_, why)| small(why)))
                .children(why.map(|w| small(w).text_color(t.bad)))
                .child(div().flex().child(b));
        }
        Some(card.into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn acct_row(
        &self,
        t: &Theme,
        a: &Account,
        on: bool,
        multiple: bool,
        narrow: bool,
        i: u64,
        now: f64,
        cx: &Context<Self>,
    ) -> AnyElement {
        let edge = au::color(a.color, t);
        let (hover, selbg) = (t.hover, t.accent.alpha(if t.dark { 0.12 } else { 0.08 }));
        let id = ac::usage_key(a);
        let delay = i * au::STAGGER_MS;
        let epoch = self.epoch;
        let profile = div()
            .flex_1()
            .min_w(px(if narrow { 156. } else { 180. }))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(au::usage_mark(t, a.runs(), a.color, 28., multiple))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(7.))
                            .child(
                                ui::wrap(a.name.clone())
                                    .text_size(crate::ui::font(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .when(a.default_tag(), |d| d.child(ui::tag(t, "Default"))),
                    )
                    .child(ui::line(a.plan_long()).text_size(crate::ui::font(12.)).text_color(t.dim))
                    .children(
                        a.usage_age(now).map(|age| ui::line(age).text_size(crate::ui::font(12.)).text_color(t.dim)),
                    )
                    .when(a.agent == Agent::Codex || multiple || a.machines.len() > 1, |d| {
                        d.child(
                            ui::wrap(a.machines.iter().map(|m| m.label.as_str()).collect::<Vec<_>>().join(", "))
                                .text_size(crate::ui::font(12.))
                                .text_color(t.dim),
                        )
                    }),
            );
        let mut row = ui::focusable_flat(div().id(SharedString::from(format!("acct-{id}"))), t)
            .role(gpui::Role::Button)
            .aria_selected(on)
            .aria_label(a.name.clone())
            .active(|d| d.opacity(0.8))
            .relative()
            .min_h(px(56.))
            .pl(px(14.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .when(on, |d| d.bg(selbg))
            .cursor_pointer()
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let next = if on { None } else { Some(id.clone()) };
                this.select(next, cx);
            }))
            .child(div().absolute().left_0().top(px(8.)).bottom(px(8.)).w(px(3.)).rounded_r(px(2.)).bg(edge))
            .child(profile)
            .child(div().flex_none().w(ui::font(132.)).flex().child(au::state_pill(t, a, now)));
        let span: f32 = cols(narrow, self.spend).iter().skip(1).map(|c| c.1).sum::<f32>()
            + 12. * (cols(narrow, self.spend).len() - 2) as f32;
        // An account that can't show limits: one line and its one action across the cells.
        if let Some(line) = a.state_line() {
            let action = match a.state {
                State::SignedOut => Some("Choose computer"),
                State::NoKey | State::KeyRejected if !only_own_codex(self.app.read(cx), a) => Some("Replace key"),
                State::NotInstalled => Some("Get it"),
                _ => None,
            };
            let acct = a.clone();
            return row
                .child(
                    div()
                        .flex_none()
                        .w(ui::font(span))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            ui::wrap(line).flex_1().text_size(crate::ui::font(12.5)).text_color(if a.state.alarm() {
                                t.bad
                            } else {
                                t.dim
                            }),
                        )
                        .children(action.map(|label| {
                            ui::line_btn(t, SharedString::from(format!("acct-act-{}", ac::usage_key(a))), 28.)
                                .text_size(crate::ui::font(12.5))
                                .aria_label(format!("{label} for {}", a.name))
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.row_action(&acct, window, cx);
                                }))
                        })),
                )
                .into_any_element();
        }
        if a.checking() {
            return row
                .child(
                    div()
                        .flex_none()
                        .w(ui::font(span))
                        .text_size(crate::ui::font(12.5))
                        .text_color(if a.usage_error.is_some() { t.bad } else { t.dim })
                        .child(a.unread_line()),
                )
                .into_any_element();
        }
        let main = a.main().filter(|w| !w.absent);
        let cw = cols(narrow, self.spend);
        row = row.child(div().flex_none().w(ui::font(cw[1].1)).children(if a.metered {
            // An account that pays by credit: its balance in place of a meter, and what is left of its plan
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .font_family(NUM)
                            .font_weight(FontWeight::BOLD)
                            .text_size(crate::ui::font(13.))
                            .text_color(if a.balance.is_some() { t.ink } else { t.faint })
                            .child(a.balance.clone().unwrap_or_else(|| "--".into())),
                    )
                    .children(
                        main.and_then(|w| w.sub.clone())
                            .map(|x| div().text_size(crate::ui::font(12.)).text_color(t.dim).child(x)),
                    )
                    .into_any_element(),
            )
        } else {
            main.map(|w| cell_meter(t, format!("tbl-{i}-main"), epoch, delay, w, w.long_label(), now))
        }));
        let five = a.five();
        row = row.child(div().flex_none().w(ui::font(cw[2].1)).child(match five {
            Some(w) if !w.absent => cell_meter(t, format!("tbl-{i}-five"), epoch, delay, w, "", now),
            _ => div().into_any_element(),
        }));
        if !narrow {
            let reset = main.map(|w| w.short_reset(now)).unwrap_or_default();
            row = row.child(
                div()
                    .flex_none()
                    .w(ui::font(118.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(if a.limit(now).is_some() { t.bad } else { t.ink2 })
                    .child(reset),
            );
        }
        row = row.child(div().flex_none().w(ui::font(84.)).child(match a.activity() {
            Some((words, run)) => au::run_text(t, words, run).into_any_element(),
            None => div().text_size(crate::ui::font(12.5)).text_color(t.faint).child("Idle").into_any_element(),
        }));
        if !narrow && self.spend {
            row = row.child(
                div()
                    .flex_none()
                    .w(ui::font(92.))
                    .font_family(NUM)
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.ink2)
                    .child(match a.week_cost {
                        Some(c) => format!("${c:.2}"),
                        None => "--".into(),
                    }),
            );
        }
        row.into_any_element()
    }

    fn row_action(&mut self, a: &Account, window: &mut Window, cx: &mut Context<Self>) {
        match a.state {
            State::NotInstalled => cx.open_url(a.agent.install_url()),
            State::NoKey | State::KeyRejected => self.ask_key(a, window, cx),
            State::SignedOut => self.select(Some(ac::usage_key(a)), cx),
            _ => self.select(Some(a.id.clone()), cx),
        }
    }

    fn sign_in(&self, a: &Account, machine: String, cx: &mut Context<Self>) {
        let method = (a.agent == Agent::Codex).then_some("chatgpt");
        self.app.update(cx, |s, cx| s.start_sign_in(machine, a, method, cx));
    }

    /// Sign in or Sign out in the details. The person's own Codex is only signed out by themselves, in a terminal.
    fn sign_button(&self, a: &Account, cx: &App) -> Option<(&'static str, String)> {
        let app = self.app.read(cx);
        let out = |m: &str| a.machines.iter().any(|x| x.machine == m && x.state == State::SignedOut);
        a.sign_button(|m| self.is_on(m, cx) && (out(m) || !own_codex_on(app, a, m)))
    }

    fn is_on(&self, machine: &str, cx: &App) -> bool {
        self.app.read(cx).snap.machine(machine).is_some_and(|m| !m.is_offline())
    }

    fn empty_card(&self, t: &Theme, title: &'static str, note: &'static str, cx: &Context<Self>) -> AnyElement {
        let marks = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(au::outline_mark(t, Agent::Claude, 22., t.dim))
            .child(au::outline_mark(t, Agent::Codex, 22., t.dim));
        div()
            .mt(px(20.))
            .px(px(24.))
            .py(px(28.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .child(marks)
            .child(
                div().text_size(crate::ui::font(15.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(title),
            )
            .child(ui::wrap(note).text_size(crate::ui::font(13.)).text_color(t.dim))
            .child(
                ui::line_btn(t, "acct-add-empty", 32.)
                    .mt(px(4.))
                    .px(px(14.))
                    .text_size(crate::ui::font(13.))
                    .child(ui::icon("plus", 13., t.ink2))
                    .aria_label("Add account")
                    .child("Add account")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.start_add(window, cx))),
            )
            .into_any_element()
    }
}

/// A table cell's meter: the bar and its value, and the window's name under it when given.
fn cell_meter(t: &Theme, id: String, epoch: u64, delay: u64, w: &ac::Win, label: &'static str, now: f64) -> AnyElement {
    div()
        .id(SharedString::from(format!("{id}-label")))
        .role(gpui::Role::Image)
        .aria_label(w.spoken(now))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(au::win_meter(t, id, epoch, delay, w, 6.)))
                .child(div().w(ui::font(38.)).flex().justify_end().child(au::value(t, w.value(), w.tone(), 12.5))),
        )
        .when(!label.is_empty(), |d| d.child(div().text_size(crate::ui::font(11.5)).text_color(t.dim).child(label)))
        .children(w.sub.clone().map(|s| div().text_size(crate::ui::font(11.5)).text_color(t.dim).child(s)))
        .into_any_element()
}

// ---------- details ----------

impl AccountsView {
    #[allow(clippy::too_many_arguments)]
    fn inspector(
        &self,
        t: &Theme,
        a: &Account,
        multiple: bool,
        split_default: bool,
        now: f64,
        stacked: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let epoch = self.epoch;
        let head = div()
            .flex_none()
            .px(px(20.))
            .pt(px(18.))
            .pb(px(14.))
            .flex()
            .items_start()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .child(au::usage_mark(t, a.runs(), a.color, 36., multiple))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        ui::wrap(a.usage_name())
                            .text_size(crate::ui::font(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink),
                    )
                    .child(
                        ui::line(format!("{}, {}", a.agent.name(), a.plan_long()))
                            .text_size(crate::ui::font(12.5))
                            .text_color(t.dim),
                    )
                    .child(div().pt(px(4.)).flex().child(au::state_pill(t, a, now))),
            )
            .child(ui::icon_btn(t, "ins-close", "close", 26.).aria_label("Close account details").on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.select(None, cx);
                }),
            ));
        let mut body = div().flex().flex_col().px(px(20.)).pb(px(20.));
        // A model of its API went away or moved up lately: what replaced it.
        if let Some(n) = &a.models_note {
            body = body.child(
                div()
                    .mt(px(14.))
                    .px(px(11.))
                    .py(px(9.))
                    .rounded(px(ui::R_CARD))
                    .bg(t.panel2)
                    .border_1()
                    .border_color(t.line)
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.ink2)
                    .child(ui::icon("info", 13., t.dim))
                    .child(ui::wrap(n.clone()).flex_1()),
            );
        }
        // Limits
        if a.state.ok() && !a.checking() {
            let mut lim = section(t, "Limits");
            if a.reports_nothing() {
                lim = lim.child(ui::wrap(QUIET_LINE).text_size(crate::ui::font(12.5)).text_color(t.dim));
            }
            if let Some(b) = &a.balance {
                lim = lim.child(big_line(t, "Balance", b.clone(), None));
            }
            for (k, w) in a.usage_windows().enumerate() {
                // (a plan paid in money with no known allowance: what is left and when it renews, no meter)
                if a.metered && w.pct.is_none() {
                    let left = w.sub.clone().unwrap_or_else(|| "No plan active".into());
                    lim = lim.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(big_line(t, "Plan", left.replace(" of the plan left", " left"), None))
                            .when(!w.short_reset(now).is_empty(), |d| {
                                d.child(
                                    div().text_size(crate::ui::font(12.)).text_color(t.dim).child(w.short_reset(now)),
                                )
                            }),
                    );
                    continue;
                }
                let mut col = div()
                    .id(SharedString::from(format!("ins-meter-{k}")))
                    .role(gpui::Role::Image)
                    .aria_label(w.spoken(now))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(crate::ui::font(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink)
                                    .child(crate::usage::kind_title(w.kind)),
                            )
                            .child(ui::spacer())
                            .child(au::value(t, w.value(), w.tone(), 13.)),
                    );
                col = col.child(au::win_meter(t, format!("ins-{}-{k}", a.id), epoch, k as u64 * au::STAGGER_MS, w, 8.));
                let mut note = w.short_reset(now);
                if let Some(p) = w.pace {
                    note = format!("{note}. On pace for {}%", (p * 100.).round() as i64);
                }
                if !note.is_empty() {
                    col = col.child(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(note));
                }
                lim = lim.child(col);
            }
            body = body.child(lim);
        } else {
            let line = a.state_line().unwrap_or_else(|| a.unread_line());
            body = body
                .child(section(t, "Limits").child(ui::wrap(line).text_size(crate::ui::font(12.5)).text_color(t.dim)));
        }
        // Use by day
        let usage = if a.id == ac::DEFAULT_ID { app.usage.as_ref() } else { app.acct_usage.get(&a.id) };
        let source = usage.and_then(|u| u.account.as_ref()).and_then(|x| x.machine.as_deref());
        let (history, extra) = usage_scope(a, split_default, source);
        if let Some(u) = usage.filter(|_| history) {
            let offset = chrono::Local::now().offset().local_minus_utc();
            let reset = a.windows.iter().find(|w| w.kind == WinKind::Week).and_then(|w| w.reset);
            let days = sb_core::usage::week_days(u, reset, now, offset);
            if !days.is_empty() {
                body = body.child(section(t, "Use by day").child(day_bars(t, a, &days, epoch)));
            }
        }
        // This week: budget
        let budget = if a.id == ac::DEFAULT_ID { app.snap.budget.clone() } else { app.acct_budget.get(&a.id).cloned() };
        let mut week = section(t, if split_default { "Shared budget" } else { "This week" });
        let mut stats = div().flex().gap(px(12.));
        if let Some(c) = a.week_cost {
            stats = stats.child(stat(t, "Spend", format!("${c:.2}")));
        }
        let metered = a.metered || budget.as_ref().is_some_and(|b| b.status().metered == Some(true));
        if metered {
            // It pays by credit: the server's one line on it, and no budget numbers or settings.
            let line =
                budget.as_ref().and_then(|b| b.status().summary).filter(|x| !x.trim().is_empty()).unwrap_or_else(
                    || "This account uses API credit. It has no subscription limits to budget against.".into(),
                );
            if a.week_cost.is_some() {
                week = week.child(stats);
            }
            week = week
                .child(ui::wrap(line).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.dim));
        } else {
            let (daily, hard, today) = match &budget {
                Some(b) => {
                    let (s, st) = (b.settings(), b.status());
                    (
                        st.daily.or(s.daily).map(|d| format!("{}%", sb_core::usage::pts(d))),
                        match s.hard().on {
                            Some(true) => "On".to_string(),
                            _ => "Off".to_string(),
                        },
                        st.today.map(|x| format!("{}%", sb_core::usage::pts(x))),
                    )
                }
                None => (None, "Off".into(), None),
            };
            stats = stats
                .child(stat(t, "Today", today.unwrap_or_else(|| "--".into())))
                .child(stat(t, "Daily budget", daily.unwrap_or_else(|| "None".into())))
                .child(stat(t, "Hard stop", hard));
            week = week.child(stats);
            if a.default {
                week =
                    week.child(ui::link(t, "ins-budget", "Budget settings").text_size(crate::ui::font(12.)).on_click(
                        |_: &ClickEvent, _, cx| crate::settings::open_at(crate::settings::Section::Budget, cx),
                    ));
            }
        }
        body = body.child(week);
        // Extra usage, from the account's own usage report
        if let Some(x) = sb_core::usage::extra_view(usage.filter(|_| extra).and_then(|u| u.account.as_ref())) {
            let mut ex = section(t, "Extra usage").child(
                div()
                    .text_size(crate::ui::font(12.5))
                    .text_color(match x.tone {
                        sb_core::Tone::Bad => t.bad,
                        sb_core::Tone::Warn => t.cold,
                        sb_core::Tone::Ok => t.ink2,
                    })
                    .child(x.state),
            );
            let mut st = div().flex().gap(px(12.));
            st = st.child(stat(t, "Spent this month", x.spent.clone().unwrap_or_else(|| "--".into())));
            st = st.child(stat(t, "Monthly limit", x.limit.clone().unwrap_or_else(|| "None set".into())));
            if let Some(b) = &x.balance {
                st = st.child(stat(t, "Balance", b.clone()));
            }
            ex = ex.child(st);
            body = body.child(ex);
        }
        // Running now
        let chats: Vec<(String, String, bool)> = app
            .snap
            .sessions()
            .into_iter()
            .filter(|s| s.alive && ac::account_of(s) == a.id)
            .filter(|s| shows_chat_on(a, split_default, &s.machine))
            .map(|s| (s.topic.clone(), s.machine_label.clone(), s.activity == sb_core::model::Activity::Working))
            .take(6)
            .collect();
        let mut run = section(t, "Running now");
        if chats.is_empty() {
            run = run.child(
                div().text_size(crate::ui::font(12.5)).text_color(t.faint).child("No chats are using this account."),
            );
        }
        for (topic, label, working) in chats {
            run = run.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(if working { t.run } else { t.faint }))
                    .child(ui::line(topic).flex_1().text_color(t.ink2))
                    .child(div().flex_none().text_color(t.dim).child(label)),
            );
        }
        body = body.child(run);
        // Tied folders
        body = body.child(self.folders_section(t, a, cx));
        // Computers
        let mut comps = section(t, "Computers");
        for m in &a.machines {
            let acct = a.on_computer(m);
            let mut line = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(crate::ui::font(12.5))
                .child(ui::machine_icon(&m.machine, 13., t.dim))
                .child(ui::line(m.label.clone()).flex_1().text_color(t.ink2))
                .child(div().flex_none().text_color(if m.state.alarm() { t.bad } else { t.dim }).child(a.word_on(m)));
            if let Some((word, on)) = self.sign_button(&acct, cx) {
                let id = SharedString::from(format!("login-action-{on}"));
                line = line.child(ui::line_btn(t, id, 28.).child(format!("{word} on {}", m.label)).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if word == "Sign out" {
                            this.app.update(cx, |s, cx| s.sign_out(on.clone(), &acct, cx));
                        } else {
                            this.sign_in(&acct, on.clone(), cx);
                        }
                    }),
                ));
            }
            comps = comps.child(line);
        }
        body = body.child(comps);
        // Footer
        let remove_key = ac::usage_key(a);
        let mut foot = div()
            .flex_none()
            .px(px(20.))
            .py(px(12.))
            .border_t_1()
            .border_color(t.line)
            .flex()
            .items_center()
            .gap(px(8.));
        foot = foot.child(ui::spacer());
        if !a.default {
            let bad = t.bad;
            foot = foot.child(ui::ghost(t, "ins-remove", Some("Remove"), None).text_color(bad).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.remove = Some((remove_key.clone(), false));
                    cx.notify();
                },
            )));
        }
        let panel = div()
            .id("acct-ins")
            .flex_none()
            .when(stacked, |d| d.w_full().h(relative(0.5)).border_t_1())
            .when(!stacked, |d| d.w(ui::font(INSPECTOR_W)).h_full().border_l_1())
            .flex()
            .flex_col()
            .bg(t.panel)
            .border_color(t.line)
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("ins-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.ins_scroll)
                            .child(body),
                    )
                    .child(ui::scrollbar(&self.ins_scroll)),
            )
            .child(foot);
        if stacked || au::reduce_motion() {
            return panel.into_any_element();
        }
        use gpui::AnimationExt;
        panel
            .with_animation(
                SharedString::from(format!("ins-in-{epoch}")),
                gpui::Animation::new(std::time::Duration::from_millis(420)).with_easing(au::ease),
                |d, k| d.opacity(k).mr(px(-24. * (1. - k))),
            )
            .into_any_element()
    }

    fn folders_section(&self, t: &Theme, a: &Account, cx: &Context<Self>) -> gpui::Div {
        let mut s = section(t, "Tied folders");
        if a.folders.is_empty() {
            s = s.child(
                div()
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.faint)
                    .child("New chats in a tied folder start on this account."),
            );
        }
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (i, (m, f)) in a.machines.iter().flat_map(|m| m.folders.iter().map(move |f| (m, f))).enumerate() {
            let (acct, gone) = (a.on_computer(m), f.clone());
            chips = chips.child(
                div()
                    .h(crate::ui::font(26.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(ui::R_CHIP))
                    .bg(t.chip_bg)
                    .text_size(crate::ui::font(12.))
                    .text_color(t.ink2)
                    .child(ui::icon("lock", 11., t.dim))
                    .child(ui::line(format!("{}: {}", m.label, sb_core::fmt::last_seg(f))).max_w(px(200.)))
                    .child(
                        ui::icon_btn(t, SharedString::from(format!("untie-{i}")), "close", 24.)
                            .aria_label(format!("Untie {f} on {}", m.label))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                // Only the computers that have it, each with its own folders.
                                this.app.update(cx, |s, cx| s.untie_folder(&acct, &gone, cx));
                            })),
                    ),
            );
        }
        s = s.child(chips);
        if self.tying {
            let acct = a.clone();
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(crate::ui::font(30.))
                            .px(px(8.))
                            .rounded(px(ui::R_CTRL))
                            .shadow(vec![Theme::ring(t.line2)])
                            .flex()
                            .items_center()
                            .text_size(crate::ui::font(12.5))
                            .child(gpui_base::Input::new(&self.tie)),
                    )
                    .flex_wrap()
                    .children(a.machines.iter().filter(|m| self.is_on(&m.machine, cx)).map(|m| {
                        let on = m.machine.clone();
                        let acct = acct.clone();
                        ui::line_btn(t, SharedString::from(format!("tie-go-{on}")), 30.)
                            .child(format!("Tie on {}", m.label))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let f = this.tie.read(cx).value().trim().to_string();
                                if f.is_empty() || !this.is_on(&on, cx) {
                                    return;
                                }
                                this.tying = false;
                                this.app.update(cx, |s, cx| s.tie_folder(&acct, &on, &f, cx));
                            }))
                    })),
            );
        } else {
            s = s.child(ui::link(t, "tie-open", "Tie a folder").text_size(crate::ui::font(12.5)).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.tying = true;
                    cx.notify();
                }),
            ));
        }
        s
    }
}

fn section(t: &Theme, title: &str) -> gpui::Div {
    div().pt(px(16.)).flex().flex_col().gap(px(10.)).child(
        div()
            .text_size(crate::ui::font(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .child(SharedString::from(title.to_string())),
    )
}

fn big_line(t: &Theme, label: &str, value: String, sub: Option<String>) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .child(
            div()
                .text_size(crate::ui::font(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.ink)
                .child(label.to_string()),
        )
        .child(ui::spacer())
        .child(
            div()
                .font_family(NUM)
                .font_weight(FontWeight::BOLD)
                .text_size(crate::ui::font(13.))
                .text_color(t.ink)
                .child(value),
        )
        .children(sub.map(|s| div().text_size(crate::ui::font(12.)).text_color(t.dim).child(s)))
}

fn stat(t: &Theme, name: &'static str, value: String) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(div().text_size(crate::ui::font(11.5)).text_color(t.dim).child(name))
        .child(
            div()
                .when(value.starts_with(|c: char| c.is_ascii_digit() || c == '$'), |d| d.font_family(NUM))
                .text_size(crate::ui::font(14.))
                .font_weight(FontWeight::BOLD)
                .text_color(t.ink)
                .child(value),
        )
}

/// Seven bars, Monday to Sunday, in the account's color; today at full strength.
fn day_bars(t: &Theme, a: &Account, days: &[sb_core::usage::DaySlot], epoch: u64) -> AnyElement {
    let c: Hsla = au::color(a.color, t);
    let top = sb_core::usage::day_scale(days);
    let h = 64.;
    let mut row = div().h(px(h + 18.)).flex().items_end().gap(px(6.));
    for (i, d) in days.iter().enumerate() {
        let frac = (d.used.unwrap_or(0.0) / top).clamp(0.0, 1.0) as f32;
        let bar_h = if d.future || d.used.is_none() { 2. } else { (h * frac).max(3.) };
        let color = if d.today { c } else { c.alpha(0.45) };
        let bar = div().w_full().h(px(bar_h)).rounded_t(px(3.)).bg(if d.future { t.track } else { color });
        let bar = if au::reduce_motion() || d.future {
            bar.into_any_element()
        } else {
            use gpui::AnimationExt;
            bar.with_animation(
                SharedString::from(format!("day-{}-{i}-{epoch}", a.id)),
                gpui::Animation::new(au::FILL).with_easing(au::ease),
                move |b, k| b.h(px((bar_h * k).max(2.))),
            )
            .into_any_element()
        };
        row = row.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(div().w_full().h(px(h)).flex().flex_col().justify_end().child(bar))
                .child(
                    div()
                        .text_size(crate::ui::font(10.5))
                        .font_weight(if d.today { FontWeight::BOLD } else { FontWeight::NORMAL })
                        .text_color(if d.today { t.ink } else { t.dim })
                        .child(d.label),
                ),
        );
    }
    row.into_any_element()
}

// ---------- add and remove ----------

impl AccountsView {
    fn scrim(&self, t: &Theme, card: gpui::Stateful<gpui::Div>, cx: &Context<Self>) -> AnyElement {
        let card = card
            .w(px(480.))
            .rounded(px(ui::R_SHEET))
            .bg(if t.dark { t.panel3 } else { t.panel2 })
            .shadow({
                let mut s = t.drop();
                s.push(Theme::ring(t.line2));
                s
            })
            .occlude();
        let card = if au::reduce_motion() {
            card.into_any_element()
        } else {
            use gpui::AnimationExt;
            card.with_animation(
                "acct-sheet-in",
                gpui::Animation::new(std::time::Duration::from_millis(420)).with_easing(au::ease),
                |d, k| d.opacity(k).mt(px(-14. * (1. - k))),
            )
            .into_any_element()
        };
        div()
            .id("acct-scrim")
            .absolute()
            .inset_0()
            .bg(gpui::black().alpha(if t.dark { 0.45 } else { 0.18 }))
            .flex()
            .justify_center()
            .items_start()
            .pt(px(96.))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.add.as_ref().is_none_or(|f| f.step != Step::SignIn) {
                        this.add = None;
                        this.remove = None;
                        cx.notify();
                    }
                }),
            )
            .child(card)
            .into_any_element()
    }

    fn add_sheet(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let f = self.add.as_ref().expect("add flow");
        let step = f.step;
        let n = match step {
            Step::Agent => 1,
            Step::Name => 2,
            Step::SignIn | Step::Key => 3,
        };

        let head = div()
            .px(px(22.))
            .pt(px(20.))
            .pb(px(6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .text_size(crate::ui::font(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.ink)
                    .child(if f.replace { "Replace key" } else { "Add account" }),
            )
            .child(ui::spacer())
            .when(!f.replace, |d| {
                d.child(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(format!("Step {n} of 3")))
            });
        let mut body = div().px(px(22.)).pb(px(20.)).flex().flex_col().gap(px(14.));
        let mut foot =
            div().px(px(22.)).py(px(14.)).border_t_1().border_color(t.line).flex().items_center().gap(px(8.));
        match step {
            Step::Agent => {
                body = body.child(
                    div().text_size(crate::ui::font(13.)).text_color(t.dim).child("Which agent is the account for?"),
                );
                let mut grid = div().flex().flex_wrap().gap(px(10.));
                let codex_here = !self.goes_on_there(Agent::Codex, cx);
                let app = self.app.read(cx);
                // (an older server doesn't know the newer agents)
                for agent in OFFERED.into_iter().filter(|a| !a.is_acp() || app.acp_chats(*a).is_some()) {
                    let on = f.agent == agent;
                    let accent = t.accent;
                    let hover = t.hover;
                    let tile = ui::focusable(div().id(SharedString::from(format!("add-agent-{}", agent.key()))), t)
                        .role(gpui::Role::RadioButton)
                        .aria_label(agent.name())
                        .aria_selected(on)
                        .active(|d| d.opacity(0.8))
                        .w(px(209.))
                        .min_h(px(64.))
                        .py(px(8.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(ui::R_CARD))
                        .shadow(vec![if on {
                            gpui::BoxShadow { spread_radius: px(2.), ..Theme::ring(accent) }
                        } else {
                            Theme::ring(t.line2)
                        }])
                        .child(au::mark(t, agent, Color::Named(if on { 0 } else { 5 }), 26.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(crate::ui::font(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink)
                                        .child(agent.name()),
                                )
                                .child(div().text_size(crate::ui::font(11.5)).text_color(t.dim).child(match agent {
                                    Agent::Claude => "Sign in with your Claude account",
                                    Agent::Codex if codex_here => "ChatGPT or an API key",
                                    Agent::Codex => "See what each computer needs",
                                    Agent::Silk => "Use Claude Code with a Silk Compute API key",
                                    a if app.acp_chats(a) == Some(false) => "Turned off in Settings",
                                    Agent::OpenCode => "Works without a sign-in",
                                    _ => "One sign-in per computer",
                                })),
                        );
                    grid = grid.child(tile.cursor_pointer().hover(move |s| s.bg(hover)).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            if let Some(f) = this.add.as_mut() {
                                f.agent = agent;
                                // (Silk Compute takes an API key, never a sign-in)
                                f.how = if agent == Agent::Silk { How::Key } else { How::Plan };
                            }
                            cx.notify();
                        },
                    )));
                }
                body = body.child(grid);
                foot = foot.child(ui::spacer()).child(cancel_btn(t, cx)).child(
                    ui::primary_btn(t, "add-next", 30.)
                        .aria_label("Next")
                        .child("Next")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.next(window, cx))),
                );
            }
            Step::Name => {
                let machines = self.add_machines(cx);
                let picked = if machines.iter().any(|m| m.0 == f.machine) {
                    f.machine.clone()
                } else {
                    machines.first().map(|m| m.0.clone()).unwrap_or_default()
                };
                let typed = self.name.read(cx).value().trim().to_string();
                // (names are per computer: the same account goes on a second computer by the same name)
                let taken = ac::name_taken(&self.app.read(cx).accounts(), &typed, &picked);
                body = body
                    .child(field_lbl(t, "Name"))
                    .child(
                        div()
                            .h(crate::ui::font(34.))
                            .px(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .shadow(vec![Theme::ring(if taken { t.bad } else { t.line2 })])
                            .bg(t.panel)
                            .flex()
                            .items_center()
                            .text_size(crate::ui::font(13.5))
                            .child(gpui_base::Input::new(&self.name)),
                    )
                    .when(taken, |d| {
                        d.child(
                            div()
                                .text_size(crate::ui::font(12.))
                                .text_color(t.bad)
                                .child("This computer already has an account with that name. Choose another name."),
                        )
                    })
                    .child(field_lbl(t, "Color"));
                let mut sw = div().flex().gap(px(10.));
                for (i, (label, ..)) in COLORS.iter().enumerate() {
                    let on = f.color == i;
                    let c = au::color(Color::Named(i), t);
                    let ink = t.ink;
                    sw = sw.child(
                        ui::focusable(div().id(SharedString::from(format!("add-color-{i}"))), t)
                            .role(gpui::Role::RadioButton)
                            .aria_label(*label)
                            .aria_selected(on)
                            .size(px(28.))
                            .rounded_full()
                            .bg(c)
                            .cursor_pointer()
                            .when(on, |d| {
                                d.shadow(vec![
                                    gpui::BoxShadow { spread_radius: px(2.), ..Theme::ring(t.bg) },
                                    gpui::BoxShadow { spread_radius: px(4.), ..Theme::ring(ink) },
                                ])
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(f) = this.add.as_mut() {
                                    f.color = i;
                                }
                                cx.notify();
                            })),
                    );
                }
                body = body.child(sw);
                // (one of several can take it: which one is said too)
                if !machines.is_empty() && self.app.read(cx).snap.machines.len() > 1 {
                    let mut seg = ui::seg_box(t);
                    for (name, label) in machines.iter().cloned() {
                        let on = picked == name;
                        seg = seg.child(
                            ui::seg_btn(t, SharedString::from(format!("add-m-{name}")), on, false)
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(f) = this.add.as_mut() {
                                        f.machine = name.clone();
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                    body = body.child(field_lbl(t, "Computer")).child(seg);
                } else if machines.is_empty() {
                    let (why, bad) = none_can(self.app.read(cx));
                    let c = if bad { t.bad } else { t.dim };
                    body = body.child(ui::wrap(why).text_size(crate::ui::font(12.5)).text_color(c));
                }
                // The computers that aren't there to pick, and why. (Not before the list is here: nobody knows yet.)
                let app = self.app.read(cx);
                let agent = f.agent;
                if app.accounts_list.is_some() {
                    let out = app.snap.machines.iter().filter_map(|m| cant_add(app, m, agent));
                    body = body.children(out.map(|w| {
                        ui::wrap(w).text_size(crate::ui::font(12.)).line_height(relative(1.4)).text_color(t.dim)
                    }));
                }
                let install = self.install_first(t, &picked, agent, cx);
                let there = install.is_none();
                body = body.children(install);
                if f.agent == Agent::Codex {
                    let mut seg = ui::seg_box(t);
                    for how in [How::Plan, How::Device, How::Key] {
                        seg = seg.child(
                            ui::seg_btn(t, SharedString::from(format!("add-how-{}", how.label())), f.how == how, false)
                                .child(how.label())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(f) = this.add.as_mut() {
                                        f.how = how;
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                    let hint = match f.how {
                        How::Plan => "Sign in to Codex in a terminal tab. Finish in your browser.",
                        How::Device => "Codex shows a code. Enter it in a browser on another device to sign in.",
                        How::Key => "Switchboard saves the API key in the selected computer's keychain.",
                    };
                    body = body.child(field_lbl(t, "Sign in with")).child(seg).child(
                        ui::wrap(hint).text_size(crate::ui::font(12.)).line_height(relative(1.4)).text_color(t.faint),
                    );
                }
                if f.agent == Agent::Silk {
                    body = body.child(
                        ui::wrap(
                            "Claude Code runs on Silk Compute's models and pays from its credit. Paste the API key \
                             from your Silk Compute account in the next step.",
                        )
                        .text_size(crate::ui::font(12.))
                        .line_height(relative(1.4))
                        .text_color(t.faint),
                    );
                }
                if let Some(na_on) = self.app.read(cx).never_ask_for(f.agent) {
                    let agent = f.agent;
                    let label = format!("Never ask me before using {}", agent.name());
                    let note = format!(
                        "On: sub-chats with {} can run any command and change any file without asking.",
                        agent.name()
                    );
                    let sw = ui::switch(t, SharedString::from(format!("add-na-{}", agent.key())), na_on, false)
                        .role(gpui::Role::Switch)
                        .aria_label(label.clone())
                        .aria_toggled(if na_on { gpui::Toggled::True } else { gpui::Toggled::False })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.app.update(cx, |s, cx| s.set_never_ask(agent, !na_on, cx));
                        }));
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(div().text_size(crate::ui::font(13.)).text_color(t.ink).child(label))
                                    .child(
                                        ui::wrap(note)
                                            .text_size(crate::ui::font(11.5))
                                            .line_height(relative(1.4))
                                            .text_color(t.faint),
                                    ),
                            )
                            .child(sw),
                    );
                }
                // a preview of the row it makes
                let preview = Account {
                    name: if typed.is_empty() { "Work".into() } else { typed.clone() },
                    color: Color::Named(f.color),
                    agent: f.agent,
                    ..blank("new")
                };
                body = body.child(
                    div()
                        .mt(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.dim)
                        .child(au::acct_mark(t, &preview, 22.))
                        .child(format!("{} on {}", preview.name, f.agent.name())),
                );
                let busy = self.app.read(cx).acct_busy > 0;
                let can = !typed.is_empty() && !taken && !machines.is_empty() && !busy && there;
                if let Some(e) = self.app.read(cx).acct_err.clone() {
                    body = body.child(ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad));
                }
                foot = foot
                    .child(ui::link(t, "add-back", "Back").text_size(crate::ui::font(12.5)).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(f) = this.add.as_mut() {
                                f.step = Step::Agent;
                            }
                            cx.notify();
                        },
                    )))
                    .child(ui::spacer())
                    .child(cancel_btn(t, cx))
                    .child(
                        ui::primary_btn(t, "add-go", 30.)
                            .when(!can, |d| d.opacity(0.5).cursor_default())
                            .when(busy, |d| d.child(ui::spinner("add-spin", 12., t.on_accent)))
                            .child(if f.how == How::Key { "Add" } else { "Add and sign in" })
                            .when(can, |d| {
                                d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add_account(window, cx)))
                            }),
                    );
            }
            Step::Key => {
                let (on, _, name) = f.key_for.clone().unwrap_or_default();
                let typed = f.key.as_ref().is_some_and(|k| !k.read(cx).value().trim().is_empty());
                let busy = self.app.read(cx).acct_busy > 0;
                let labels: Vec<String> = on.iter().map(|m| m.1.clone()).filter(|l| !l.is_empty()).collect();
                let where_to = match labels.as_slice() {
                    [] | [_] if on.len() <= 1 => "that computer's keychain".to_string(),
                    [] => "the keychain of each computer it's on".to_string(),
                    [l] => format!("the keychain on {l}"),
                    [rest @ .., last] => format!("the keychain on {} and {last}", rest.join(", ")),
                };
                body = body
                    .child(
                        ui::wrap(format!("Paste {name}'s API key. It goes into {where_to} and nowhere else."))
                            .text_size(crate::ui::font(13.))
                            .line_height(relative(1.45))
                            .text_color(t.dim),
                    )
                    .child(
                        div()
                            .h(crate::ui::font(34.))
                            .px(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .shadow(vec![Theme::ring(t.line2)])
                            .bg(t.panel)
                            .flex()
                            .items_center()
                            .text_size(crate::ui::font(13.5))
                            .children(f.key.as_ref().map(gpui_base::Input::new)),
                    );
                if let Some(e) = self.app.read(cx).acct_err.clone() {
                    body = body.child(ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad));
                }
                let can = typed && !busy;
                foot = foot.child(ui::spacer()).child(cancel_btn(t, cx)).child(
                    ui::primary_btn(t, "key-save", 30.)
                        .aria_label("Save API key")
                        .when(!can, |d| d.opacity(0.5).cursor_default())
                        .when(busy, |d| d.child(ui::spinner("key-spin", 12., t.on_accent)))
                        .child("Save API key")
                        .when(can, |d| d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_key(cx)))),
                );
            }
            Step::SignIn => {
                let of = f.signing.as_ref();
                let si = of.and_then(|(m, a)| self.app.read(cx).sign_in_of(m, a)).cloned();
                let name = si.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "Work".into());
                let agent = si.as_ref().map(|s| s.agent).unwrap_or(f.agent);
                match si.map(|s| s.state).unwrap_or(SignInState::Waiting) {
                    SignInState::Waiting => {
                        body = body
                            .child(
                                div()
                                    .mt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(ui::spinner("signin-spin", 18., t.accent))
                                    .child(
                                        div()
                                            .text_size(crate::ui::font(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink)
                                            .child(format!("Waiting for {} to say it's signed in", agent.name())),
                                    ),
                            )
                            .child(
                                ui::wrap(format!(
                                    "{}'s own sign-in is open in a terminal tab in the main window. Finish it there and this updates by itself.",
                                    agent.name()
                                ))
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.45))
                                .text_color(t.dim),
                            );
                        foot = foot.child(ui::spacer()).child(
                            ui::line_btn(t, "signin-later", 30.)
                                .px(px(12.))
                                .aria_label("Finish later")
                                .child("Finish later")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.add = None;
                                    cx.notify();
                                })),
                        );
                    }
                    SignInState::Done => {
                        body = body.child(
                            div()
                                .mt(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(ui::icon("check", 18., t.warm))
                                .child(
                                    div()
                                        .text_size(crate::ui::font(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink)
                                        .child(format!("{name} is signed in")),
                                ),
                        );
                        foot = foot.child(ui::spacer()).child(
                            ui::primary_btn(t, "signin-done", 30.).aria_label("Close").child("Close").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.add = None;
                                    cx.notify();
                                }),
                            ),
                        );
                    }
                    SignInState::Failed(why) => {
                        body = body
                            .child(
                                div()
                                    .mt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(ui::icon("warn", 18., t.bad))
                                    .child(
                                        div()
                                            .text_size(crate::ui::font(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink)
                                            .child(why),
                                    ),
                            )
                            .child(
                                ui::wrap(format!(
                                    "{name} was added, but sign-in didn't finish. Try again here or in Accounts."
                                ))
                                .text_size(crate::ui::font(12.5))
                                .text_color(t.dim),
                            );
                        foot = foot.child(ui::spacer()).child(cancel_btn(t, cx)).child(
                            ui::primary_btn(t, "signin-again", 30.)
                                .aria_label("Retry sign-in")
                                .child("Retry sign-in")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    let of = this.add.as_ref().and_then(|f| f.signing.as_ref());
                                    let si = of.and_then(|(m, a)| this.app.read(cx).sign_in_of(m, a)).cloned();
                                    let Some(si) = si else { return };
                                    let a = this
                                        .app
                                        .read(cx)
                                        .accounts()
                                        .into_iter()
                                        .find(|a| a.id == si.account)
                                        .unwrap_or_else(|| Account { name: si.name.clone(), ..blank(&si.account) });
                                    this.app.update(cx, |s, cx| s.start_sign_in(si.machine.clone(), &a, si.method, cx));
                                })),
                        );
                    }
                }
            }
        }
        let card = div()
            .id("add-card")
            .max_h(px((f32::from(window.viewport_size().height) - 144.).max(200.)))
            .flex()
            .flex_col()
            .child(head.flex_none())
            .child(div().id(("acct-step", n as usize)).min_h_0().overflow_y_scroll().child(body))
            .child(foot.flex_none().flex_wrap());
        self.scrim(t, card, cx)
    }

    /// The computers Remove goes to, and whether it takes the folder there too: when that's asked for, and never the
    /// person's own Codex.
    fn removes(&self, a: &Account, asked: bool, cx: &App) -> Vec<(String, bool)> {
        let app = self.app.read(cx);
        a.machines.iter().map(|m| (m.machine.clone(), asked && !own_codex_on(app, a, &m.machine))).collect()
    }

    fn remove_sheet(&self, t: &Theme, a: &Account, delete: bool, window: &Window, cx: &Context<Self>) -> AnyElement {
        let busy = self.app.read(cx).acct_busy > 0;
        let err = self.app.read(cx).acct_err.clone();
        let acct = a.clone();
        let app = self.app.read(cx);
        let everywhere = only_own_codex(app, a);
        let own: Vec<_> = a.machines.iter().filter(|m| own_codex_on(app, a, &m.machine)).map(|m| &*m.label).collect();
        let line = match a.machines.as_slice() {
            [m] if a.agent == Agent::Codex && !everywhere => format!(
                "Switchboard stops using it on {}. Its chats stay in its folder unless you delete that too.",
                m.label
            ),
            _ => remove_line(&own, everywhere),
        };
        let machines = self.removes(a, delete, cx);
        let check = ui::focusable(div().id("rm-delete"), t)
            .role(gpui::Role::CheckBox)
            .aria_label("Also delete the account folder and its chats")
            .aria_toggled(if delete { gpui::Toggled::True } else { gpui::Toggled::False })
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .text_size(crate::ui::font(13.))
            .text_color(t.ink2)
            .child(
                div()
                    .size(px(16.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(delete, |d| d.bg(t.bad))
                    .when(!delete, |d| d.shadow(vec![Theme::ring(t.line2)]))
                    .when(delete, |d| d.child(ui::icon("check", 11., gpui::white()))),
            )
            .child("Also delete the account folder and its chats")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(r) = this.remove.as_mut() {
                    r.1 = !r.1;
                }
                cx.notify();
            }));
        let bad = t.bad;
        let card = div()
            .id("rm-card")
            .max_h(px((f32::from(window.viewport_size().height) - 144.).max(200.)))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("rm-description")
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(22.))
                    .pt(px(20.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(au::acct_mark(t, a, 26.))
                            .child(div().text_size(crate::ui::font(16.)).font_weight(FontWeight::BOLD).text_color(t.ink).child(format!("Remove {}?", a.name))),
                    )
                    .child(
                        ui::wrap(format!(
                            "{}{}",
                            line,
                            if a.running > 0 { " Stop its running chats first." } else { "" }
                        ))
                        .text_size(crate::ui::font(13.))
                        .line_height(relative(1.45))
                        .text_color(t.dim),
                    )
                    .when(!everywhere, |d| d.child(check))
                    .children(err.map(|e| ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad))),
            )
            .child(
                div()
                    .flex_none()
                    .flex_wrap()
                    .px(px(22.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(t.line)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::spacer())
                    .child(cancel_btn(t, cx))
                    .child(
                        ui::primary_btn(t, "rm-go", 30.).aria_label("Remove account")
                            .bg(bad)
                            .hover(move |s| s.bg(bad.alpha(0.9)))
                            .text_color(gpui::white())
                            .when(busy, |d| d.child(ui::spinner("rm-spin", 12., gpui::white())))
                            .child("Remove")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                // One remove at a time: a second click would send it again and fail after it worked.
                                if this.app.read(cx).acct_busy > 0 {
                                    return;
                                }
                                let machines = machines.clone();
                                let id = acct.id.clone();
                                // The sheet closes once every computer has answered, and stays with the error if one failed.
                                let left = std::rc::Rc::new(std::cell::Cell::new(machines.len()));
                                let failed = std::rc::Rc::new(std::cell::Cell::new(false));
                                for (m, delete) in machines {
                                    let body = serde_json::json!({"op": "remove", "machine": m, "account": id, "delete": delete});
                                    let me = cx.entity().downgrade();
                                    let key = ac::usage_key(&acct);
                                    let (left, failed) = (left.clone(), failed.clone());
                                    this.app.update(cx, |s, cx| {
                                        let epoch = s.prefs_epoch;
                                        s.account_op(body, cx, move |res, cx| {
                                            if crate::state::app(cx).read(cx).prefs_epoch != epoch {
                                                return;
                                            }
                                            if res.is_err() {
                                                failed.set(true);
                                            }
                                            left.set(left.get().saturating_sub(1));
                                            if left.get() > 0 || failed.get() {
                                                return;
                                            }
                                            let _ = me.update(cx, |v, cx| {
                                                if v.remove.as_ref().is_some_and(|r| r.0 == key) {
                                                    v.remove = None;
                                                }
                                                if v.sel.as_deref() == Some(key.as_str()) {
                                                    v.sel = None;
                                                }
                                                cx.notify();
                                            });
                                        })
                                    });
                                }
                            })),
                    ),
            );
        self.scrim(t, card, cx)
    }
}

fn field_lbl(t: &Theme, text: &'static str) -> gpui::Div {
    div().mt(px(2.)).text_size(crate::ui::font(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.dim).child(text)
}

fn cancel_btn(t: &Theme, cx: &Context<AccountsView>) -> gpui::Stateful<gpui::Div> {
    ui::line_btn(t, "acct-cancel", 30.)
        .px(px(12.))
        .aria_label("Cancel")
        .child("Cancel")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use sb_core::accounts::OnMachine;

    #[test]
    fn account_grid_keeps_every_visible_column_inside_the_window() {
        for spend in [false, true] {
            for width in [760., 900., 1100., 1240., 1400., 1600.] {
                for details in [false, true] {
                    let (narrow, stacked) = table_layout(width, details, spend);
                    let side = if details && !stacked { INSPECTOR_W } else { 0. };
                    assert!(side + table_width(narrow, spend) <= width);
                    assert_eq!(stacked, details && width < 1130.);
                }
            }
        }
    }

    fn account(id: &str) -> Account {
        let on = OnMachine { machine: "studio".into(), label: "Studio".into(), state: State::NoKey, folders: vec![] };
        Account { machines: vec![on], api_key: true, state: State::NoKey, ..blank(id) }
    }

    #[test]
    fn split_defaults_hide_shared_history_and_scope_extra_usage() {
        let a = account(ac::DEFAULT_ID);
        assert_eq!(usage_scope(&a, true, Some("studio")), (false, true));
        assert_eq!(usage_scope(&a, true, Some("laptop")), (false, false));
        assert_eq!(usage_scope(&a, true, None), (false, false));
        assert_eq!(usage_scope(&a, false, None), (true, true));
    }

    #[test]
    fn codex_details_and_removal_stay_on_the_selected_computer() {
        let studio = Account { agent: Agent::Codex, ..account("work") };
        let mut other = studio.clone();
        other.machines[0].machine = "tower".into();
        let key = ac::usage_key(&studio);
        assert!(shows_chat_on(&studio, false, "studio"));
        assert!(!shows_chat_on(&studio, false, "tower"));
        let list = [other, studio];
        assert_eq!(remove_target(&list, &key).unwrap().machines[0].machine, "studio");
        assert!(remove_target(&list[..1], &key).is_none());
    }

    fn typed(v: &AccountsView, cx: &App) -> Option<String> {
        v.add.as_ref().and_then(|f| f.key.as_ref()).map(|k| k.read(cx).value().to_string())
    }

    fn paste(v: &AccountsView, text: &str, window: &mut Window, cx: &mut Context<AccountsView>) {
        let field = v.add.as_ref().and_then(|f| f.key.clone()).expect("the key step is open");
        field.update(cx, |k, cx| k.set_value(text.to_string(), window, cx));
    }

    #[gpui::test]
    fn switching_homes_retires_open_account_actions(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(AccountsView::new);
        w.update(cx, |v, window, cx| {
            v.start_add(window, cx);
            v.remove = Some(("work".into(), true));
            v.tying = true;
        })
        .unwrap();
        app.update(cx, |s, cx| {
            s.prefs_epoch += 1;
            cx.notify();
        });
        w.update(cx, |v, _, _| {
            assert!(v.add.is_none() && v.remove.is_none() && !v.tying);
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_key_pasted_for_one_account_never_shows_for_another(cx: &mut TestAppContext) {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(AccountsView::new);
        w.update(cx, |v, window, cx| {
            v.ask_key(&account("work"), window, cx);
            paste(v, "pasted for work", window, cx);
            v.cancel(cx);
            assert_eq!(typed(v, cx), None);
            v.ask_key(&account("personal"), window, cx);
            assert_eq!(typed(v, cx).as_deref(), Some(""));

            // straight to another account, with no Cancel between
            paste(v, "pasted for personal", window, cx);
            v.ask_key(&account("work"), window, cx);
            assert_eq!(typed(v, cx).as_deref(), Some(""));

            // the window is asked to show another account
            paste(v, "pasted for work", window, cx);
            v.focus(Some("work".into()), None, window, cx);
            assert_eq!(typed(v, cx).as_deref(), Some("pasted for work"), "the same account: it stays");
            v.focus(Some("personal".into()), None, window, cx);
            assert_eq!(typed(v, cx), None);

            // Add account starts over
            v.ask_key(&account("work"), window, cx);
            paste(v, "pasted for work", window, cx);
            v.start_add(window, cx);
            assert_eq!(typed(v, cx), None);
        })
        .unwrap();
    }

    fn pc(v: serde_json::Value) -> sb_core::Machine {
        let mut m = serde_json::json!({"name": "studio", "label": "Studio", "online": true, "os": "mac", "sessions": [],
                                       "features": ["codex"]});
        m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        let raw = serde_json::from_value(serde_json::json!({"machines": [m]})).unwrap();
        sb_core::model::normalize(&raw, 1791782400.).machines.remove(0)
    }

    /// Both computers can take accounts, and the settings of Agent::ACP are as given.
    fn with(cx: &mut TestAppContext, prefs: serde_json::Value) -> Entity<AppState> {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, _| {
            let tower = serde_json::json!({"name": "tower", "label": "Tower", "os": "windows"});
            s.snap.machines = vec![pc(serde_json::json!({})), pc(tower)];
            s.prefs = serde_json::from_value(prefs).ok();
            let can = |m: &str| serde_json::json!({"machine": m, "can": true, "accounts": []});
            let list = serde_json::json!({"machines": [can("studio"), can("tower")], "accounts": []});
            s.accounts_list = Some(serde_json::from_value(list).unwrap());
        });
        app
    }

    #[gpui::test]
    fn a_computer_that_cant_take_an_account_says_why(cx: &mut TestAppContext) {
        let app = with(cx, serde_json::json!({}));
        app.read_with(cx, |s, _| {
            let why = |i: usize, a| cant_add(s, &s.snap.machines[i], a);
            assert_eq!((why(0, Agent::Codex), why(1, Agent::Claude), why(1, Agent::Silk)), (None, None, None));
            assert_eq!(
                why(1, Agent::Codex).as_deref(),
                Some(format!("Tower: {}", crate::agents_win::CODEX_WINDOWS).as_str())
            );
            let old = pc(serde_json::json!({"features": []}));
            assert!(cant_add(s, &old, Agent::Codex).unwrap().contains("Update Switchboard there first"));
            let away = pc(serde_json::json!({"online": false}));
            assert_eq!(cant_add(s, &away, Agent::Claude).as_deref(), Some("Studio is away."));
        });
    }

    #[gpui::test]
    fn codex_waits_for_the_list_of_accounts(cx: &mut TestAppContext) {
        let app = with(cx, serde_json::json!({}));
        let w = cx.add_window(AccountsView::new);
        let next = |cx: &mut TestAppContext| {
            w.update(cx, |v, window, cx| {
                v.start_add(window, cx);
                v.add.as_mut().unwrap().agent = Agent::Codex;
                assert!(!v.goes_on_there(Agent::Codex, cx));
                v.next(window, cx);
                (v.add.as_ref().is_some_and(|f| f.step == Step::Name), none_can(v.app.read(cx)))
            })
            .unwrap()
        };
        app.update(cx, |s, _| (s.accounts_list, s.accounts_loading) = (None, true));
        assert_eq!(next(cx), (true, ("Checking which computers can use this account".into(), false)));
        app.update(cx, |s, _| (s.accounts_err, s.accounts_loading) = (Some("No answer".into()), false));
        assert_eq!(next(cx), (true, ("The list of accounts couldn't be read. No answer.".into(), true)));
    }

    #[gpui::test]
    fn the_persons_own_codex_is_only_taken_off_the_list(cx: &mut TestAppContext) {
        let app = with(cx, serde_json::json!({}));
        let w = cx.add_window(AccountsView::new);
        let at = |features: &[&str], home: &str, signed: bool, cx: &mut TestAppContext| {
            let row = serde_json::json!({"id": "codex-default", "name": "Default", "agent": "codex", "auth": "plan",
                                         "home": home, "signed_in": signed});
            app.update(cx, |s, _| {
                s.snap.machines = vec![pc(serde_json::json!({"features": features, "accounts": [row]}))];
                s.accounts_list = None;
            });
            w.read_with(cx, |v, cx| {
                let all = v.app.read(cx).accounts();
                let a = all.iter().find(|a| a.id == "codex-default").unwrap();
                (v.sign_button(a, cx).map(|b| b.0), v.removes(a, true, cx)[0].1)
            })
            .unwrap()
        };
        let new = ["codex", "codex_default"];
        assert_eq!(at(&new, "/Users/you/.codex", true, cx), (None, false));
        assert_eq!(at(&new, "/Users/you/.codex", false, cx), (Some("Sign in"), false));
        // an older helper doesn't know that Codex, whatever the folder is called
        assert_eq!(at(&["codex"], "/Users/you/.codex", true, cx), (Some("Sign out"), true));
    }

    #[gpui::test]
    fn the_own_codex_is_told_by_its_computer_and_not_by_its_folder(cx: &mut TestAppContext) {
        let app = with(cx, serde_json::json!({}));
        let w = cx.add_window(AccountsView::new);
        let row = |id: &str, home: &str| serde_json::json!({"id": id, "name": id, "agent": "codex", "auth": "plan", "home": home, "signed_in": true});
        let own = row("codex-default", "/Users/you/.codex");
        app.update(cx, |s, _| {
            let studio = serde_json::json!({"features": ["codex", "codex_default"],
                                            "accounts": [own, row("work", "/Users/you/work/.codex")]});
            let laptop = serde_json::json!({"name": "laptop", "label": "Laptop", "accounts": [own]});
            s.snap.machines = vec![pc(studio), pc(laptop)];
            s.accounts_list = None;
        });
        let of =
            |v: &AccountsView, id: &str, cx: &App| v.app.read(cx).accounts().into_iter().find(|a| a.id == id).unwrap();
        w.update(cx, |v, window, cx| {
            // an added account keeps everything, in a folder of that name too
            let work = of(v, "work", cx);
            assert_eq!(v.sign_button(&work, cx), Some(("Sign out", "studio".into())));
            assert_eq!(v.removes(&work, true, cx), [("studio".into(), true)]);
            v.ask_key(&work, window, cx);
            assert!(v.add.take().is_some());
            // the same id on two computers, and only one of them says it's the person's own
            let both = of(v, "codex-default", cx);
            assert_eq!(v.sign_button(&both, cx), Some(("Sign out", "laptop".into())));
            assert_eq!(v.removes(&both, true, cx), [("studio".into(), false), ("laptop".into(), true)]);
            assert!(!only_own_codex(v.app.read(cx), &both));
            v.ask_key(&both, window, cx);
            let (on, ..) = v.add.take().unwrap().key_for.unwrap();
            assert_eq!(on, [("laptop".into(), "Laptop".into())]);
        })
        .unwrap();
        assert!(remove_line(&["Studio"], false).contains("On Studio it's your own Codex"));
        assert!(!remove_line(&[], false).contains("your own Codex"));
        // with the one computer left there is no key to ask for
        app.update(cx, |s, _| s.snap.machines.truncate(1));
        w.update(cx, |v, window, cx| {
            let a = of(v, "codex-default", cx);
            assert!(only_own_codex(v.app.read(cx), &a));
            v.ask_key(&a, window, cx);
            assert!(v.add.is_none());
        })
        .unwrap();
    }

    #[test]
    fn an_agent_that_isnt_there_is_installed_first() {
        let of = |v: serde_json::Value| pc(serde_json::json!({"agent_setup": {"claude": v}}));
        let none = of(serde_json::json!({"version": null, "action": "install", "command": "get it"}));
        assert_eq!(missing(&none, Agent::Claude).unwrap().1.as_deref(), Some("get it"));
        assert!(missing(&none, Agent::Silk).is_some(), "Silk Compute runs in Claude Code");
        assert!(missing(&none, Agent::Codex).is_none(), "nothing is known of Codex there");
        let by_hand = of(serde_json::json!({"version": null, "action": null}));
        assert_eq!(missing(&by_hand, Agent::Claude).unwrap().1, None, "said, with nothing to press");
        for there in [
            serde_json::json!({"version": "2.1.4", "action": "update", "command": "claude update"}),
            serde_json::json!({"version": null, "state": "unknown", "action": "install", "command": "get it"}),
        ] {
            assert!(missing(&of(there.clone()), Agent::Claude).is_none(), "{there}");
        }
    }

    #[gpui::test]
    fn an_agent_with_one_sign_in_for_a_computer_goes_on_in_install_and_sign_in(cx: &mut TestAppContext) {
        let app = with(cx, serde_json::json!({"antigravity": true, "opencode": false}));
        let w = cx.add_window(AccountsView::new);
        let mut next = |agent| {
            w.update(cx, |v, window, cx| {
                v.start_add(window, cx);
                v.add.as_mut().unwrap().agent = agent;
                let there = v.goes_on_there(agent, cx);
                if !there {
                    v.next(window, cx);
                    assert!(v.add.as_ref().is_some_and(|f| f.step == Step::Name));
                }
                there
            })
            .unwrap()
        };
        assert_eq!(Agent::ACP.map(&mut next), [true; 3]);
        assert_eq!([Agent::Claude, Agent::Codex, Agent::Silk].map(&mut next), [false; 3]);
        // only a Windows computer is left: Codex can be installed there, and an account can't be added
        app.update(cx, |s, _| s.snap.machines.remove(0));
        w.read_with(cx, |v, cx| assert!(v.goes_on_there(Agent::Codex, cx) && !v.goes_on_there(Agent::Claude, cx)))
            .unwrap();
    }

    #[gpui::test]
    fn a_key_that_was_not_saved_stays_for_another_try(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(AccountsView::new);
        w.update(cx, |v, window, cx| {
            v.ask_key(&account("work"), window, cx);
            paste(v, "pasted for work", window, cx);
            v.save_key(cx);
        })
        .unwrap();
        // there is no server in a test, so the save fails
        cx.run_until_parked();
        assert!(app.read_with(cx, |s, _| s.acct_err.is_some() && s.acct_busy == 0));
        w.update(cx, |v, _, cx| assert_eq!(typed(v, cx).as_deref(), Some("pasted for work"))).unwrap();
    }
}

fn account_status(line: String, press: Option<&'static str>, off: bool) -> (String, Option<&'static str>) {
    if off { (format!("{line}. Chats are off in Settings."), None) } else { (line, press) }
}

#[test]
fn turning_chats_off_keeps_the_real_sign_in_state() {
    assert_eq!(account_status("Signed in".into(), None, true), ("Signed in. Chats are off in Settings.".into(), None));
    assert_eq!(account_status("Signed out".into(), Some("Sign in"), true).1, None);
    assert_eq!(account_status("Signed out".into(), Some("Sign in"), false).1, Some("Sign in"));
}

pub(crate) fn pending_count(loading: bool, failed: bool) -> &'static str {
    if loading {
        "Loading accounts…"
    } else if failed {
        "Couldn't load accounts"
    } else {
        "Accounts unavailable"
    }
}

#[test]
fn unknown_account_count_never_says_zero() {
    assert_eq!(pending_count(false, false), "Accounts unavailable");
    assert_eq!(pending_count(false, true), "Couldn't load accounts");
    assert_eq!(pending_count(true, true), "Loading accounts…");
}
