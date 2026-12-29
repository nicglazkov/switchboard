//! Install & sign in (#721, #916): pick an agent and the computers, install on all at once, then sign in on each in
//! turn with the browser here. The installers and the sign-ins are the agent's own, over the same terminals a tab would show
//! (`TermTab`); this window reads the link and the code from their text, in memory only. Closing it ends what runs.

use std::collections::{BTreeSet, HashMap};

use gpui::{App, Context, Entity, ScrollHandle, Subscription, Window, prelude::*};
use gpui_base::input::{InputEvent, InputState};
use sb_core::accounts::{self as ac, Account, Agent, ApiAccountRow, State};
use sb_core::far::{self, Far, Seen};
use sb_core::setup::Op;
use sb_core::{Machine, talk};

use crate::settings::agents_ui::agent_row;
use crate::state::{self, AppEvent, AppState, SignInState};
use crate::term::{Phase, Start, TermTab};

#[path = "agents_draw.rs"]
mod draw;
pub(crate) use draw::names;

/// The window's name, and that of the buttons that open it.
pub const TITLE: &str = "Install & sign in";
/// What those buttons say it does.
pub const ABOUT: &str = "Install Claude Code, Codex and other agents on your computers, and sign in to them from here.";
/// Earlier Windows helpers could install Codex but could not start its terminal.
pub const CODEX_WINDOWS: &str = "Update Switchboard on that Windows computer to run Codex chats.";

/// Opens the window, or brings it forward. `machine`: ticked from the start.
pub fn open(agent: Option<Agent>, machine: Option<String>, cx: &mut App) {
    let app = state::app(cx);
    if app.update(cx, |s, cx| s.needs_home(cx)) {
        return;
    }
    if let Some(h) = app.read(cx).agents_win
        && let Some(w) = h.downcast::<AgentsView>()
        && w.update(cx, |v, window, cx| {
            window.activate_window();
            v.show(agent, machine.clone(), cx);
        })
        .is_ok()
    {
        return;
    }
    let opts = crate::files::options(&format!("{TITLE}, Switchboard"), 800., 520., (680., 440.), cx);
    match cx.open_window(opts, |window, cx| cx.new(|cx| AgentsView::new(agent, machine, window, cx))) {
        Ok(h) => app.update(cx, |s, cx| {
            s.agents_win = Some(h.into());
            s.refresh_accounts(cx);
        }),
        Err(e) => log::error!("could not open the agents window: {e:#}"),
    }
}

/// How an agent is on a computer, and what this window can do there.
#[derive(Debug, Clone, PartialEq)]
enum Has {
    Away,
    /// The command that puts it there, or a newer one.
    Install(Op, String),
    /// Signed out, as far as anyone knows.
    SignedOut(&'static str),
    Ready,
    /// Nothing here can: why.
    Cant(String),
}

impl Has {
    fn can(&self) -> bool {
        matches!(self, Has::Install(..) | Has::SignedOut(_))
    }

    fn line(&self) -> String {
        match self {
            Has::Away => "Offline".into(),
            Has::Install(Op::Install, _) => "Not installed".into(),
            Has::Install(Op::Update, _) => "Update needed".into(),
            Has::SignedOut(s) => s.to_string(),
            Has::Ready => "Ready".into(),
            Has::Cant(s) => s.clone(),
        }
    }
}

/// Why nobody can sign in there from here.
fn blocked(m: &Machine, far: &Far) -> Option<String> {
    if m.acp(far.agent).is_some_and(|a| !a.may_sign_in()) {
        return Some(talk::NO_SIGN_IN.into());
    }
    if far.agent == Agent::Codex && m.needs_windows_codex_update() {
        return Some(CODEX_WINDOWS.into());
    }
    let old = far.feature.is_some_and(|f| !m.features.iter().any(|x| x == f));
    old.then(|| "Update Switchboard on that computer, then sign in from here.".into())
}

/// OpenCode has free models: a sign-in only adds a provider.
const FREE: &str = "Works without a sign-in";

/// How one of Agent::ACP is on a computer, for its row in Accounts, and the button that opens this window there. None:
/// it isn't there.
pub(crate) fn stands(m: &Machine, agent: Agent) -> Option<(String, Option<&'static str>)> {
    // (what was last known also counts while the computer is away)
    let a = m.acp(agent)?;
    if a.state() == talk::AgyState::Missing || matches!(a.fix(), Some((talk::AgyRun::Install, ..))) {
        return None;
    }
    let h = has(m, far::of(agent)?, None);
    let press = match &h {
        Has::Install(..) => Some("Update"),
        Has::SignedOut(_) if agent == Agent::OpenCode => Some("Add a provider"),
        Has::SignedOut(_) => Some("Sign in"),
        Has::Ready => return Some(("Signed in".into(), None)),
        _ => None,
    };
    Some((h.line(), press))
}

fn is_of(a: &ApiAccountRow, agent: Agent) -> bool {
    Agent::parse(a.agent.as_deref()) == agent
}

/// The person's own Codex, in its normal folder, as an account (#915).
pub(crate) const CODEX_DEFAULT: &str = "codex-default";

fn knows_own_codex(m: &Machine) -> bool {
    m.features.iter().any(|f| f == "codex_default")
}

/// Is this account the person's own Codex on that computer? Its helper never signs it out, puts a key on it or deletes
/// its folder. A helper that says it knows that Codex keeps the id for it; to an older one the id is any account's.
pub(crate) fn own_codex(m: &Machine, id: &str) -> bool {
    id == CODEX_DEFAULT && knows_own_codex(m) && m.accounts.iter().any(|a| a.id == id && is_of(a, Agent::Codex))
}

/// The agent there has nobody to sign in: Codex has no account until one is added.
fn no_account(m: &Machine, agent: Agent) -> bool {
    agent == Agent::Codex && !m.accounts.iter().any(|a| is_of(a, agent))
}

/// The accounts of the agent there that sign in with a plan: id, name and how it stands. `told`: what the computer
/// said of its own Claude Code sign-in, which the list leaves out where it's the only one.
fn plans(m: &Machine, agent: Agent, told: Option<&State>) -> Vec<(String, String, State)> {
    let mut out: Vec<_> = m
        .accounts
        .iter()
        .filter(|a| is_of(a, agent) && a.auth.as_deref() != Some("api_key") && a.endpoint.is_none())
        .map(|a| (a.id.clone(), a.name.clone(), ac::state_of(a)))
        .collect();
    if agent == Agent::Claude && !m.accounts.iter().any(|a| a.id == ac::DEFAULT_ID) {
        out.insert(0, (ac::DEFAULT_ID.into(), "Default".into(), told.cloned().unwrap_or(State::Unknown)));
    }
    out
}

fn has(m: &Machine, far: &Far, told: Option<&State>) -> Has {
    if m.is_offline() {
        return Has::Away;
    }
    let agent = far.agent;
    if talk::held_back(agent, m.os.as_deref()) {
        return Has::Cant(format!("{} chats don't run on Windows yet.", far.name));
    }
    let Some(r) = agent_row(m, agent) else {
        return Has::Cant(
            "The computer hasn't reported its agent status. If the status doesn't appear, update Switchboard there."
                .into(),
        );
    };
    let acp = m.acp(agent);
    let old = acp.is_some_and(|a| a.state() == talk::AgyState::Old);
    if let Some((op, cmd)) = r.run.clone().filter(|(op, _)| *op == Op::Install || old) {
        return Has::Install(op, cmd);
    }
    let there = match acp {
        Some(a) => matches!(a.state(), talk::AgyState::Ready | talk::AgyState::SignedOut),
        None => m.agent_setup.as_ref().and_then(|s| s.get(agent.key())).is_some_and(|s| s.version.is_some()),
    };
    if r.slow || !there {
        return Has::Cant(r.line);
    }
    let says = match acp {
        Some(a) if a.signed_in == Some(true) => return Has::Ready,
        Some(a) if agent == Agent::OpenCode && a.state() == talk::AgyState::Ready => FREE,
        Some(a) if a.signed_in.is_none() => "Sign-in not checked",
        Some(_) => "Signed out",
        None if no_account(m, agent) => "No account yet",
        None => {
            let all = plans(m, agent, told);
            if all.iter().all(|a| a.2 == State::SignedIn) {
                return Has::Ready;
            }
            if all.iter().any(|a| a.2 == State::SignedOut) { "Signed out" } else { "Sign-in not checked" }
        }
    };
    blocked(m, far).map_or(Has::SignedOut(says), Has::Cant)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Pick,
    Install,
    Sign,
    Done,
}

/// How an installer goes.
#[derive(Debug, Clone, PartialEq)]
enum Going {
    /// On its way to that computer.
    Asking,
    Runs,
    /// Chats of the agent run there: go on or not.
    Asks(String),
    Done,
    Failed(String),
}

type Tab = (Entity<TermTab>, Subscription);

struct Run {
    op: Op,
    is: Going,
    tab: Option<Tab>,
}

#[derive(Debug, Clone, PartialEq)]
enum TurnIs {
    Next,
    Now,
    Done,
    Skipped,
    Failed(String),
    /// Can't be done from here.
    Cant(String),
}

/// One sign-in: an account on a computer.
#[derive(Debug, Clone, PartialEq)]
struct Turn {
    machine: String,
    label: String,
    /// Its id there, or the one to add it with (None: the computer makes one).
    account: Option<String>,
    /// Empty when the agent has only one sign-in for a computer.
    name: String,
    /// It isn't on that computer yet: added first, in this color.
    add: Option<String>,
    /// That is on its way.
    adding: bool,
    is: TurnIs,
}

/// The sign-in whose turn it is.
#[derive(Default)]
struct Live {
    tab: Option<Tab>,
    /// What it asks of the person. Gone with the turn.
    seen: Option<Seen>,
    /// Its page was opened here.
    opened: bool,
    /// The code went out when it had asked this often.
    sent: usize,
}

/// Codex's account on some computer, for one that has none: id, name and color.
type Known = Option<(String, String, String)>;

/// The sign-ins these computers need, in the order they are listed. `fresh`: just installed, where not knowing who is
/// signed in means nobody is.
fn turns(machines: &[(&Machine, Option<State>)], far: &Far, fresh: impl Fn(&str) -> bool, known: &Known) -> Vec<Turn> {
    let mut out = vec![];
    for (m, told) in machines {
        let turn = |account: Option<&str>, name: &str, is: TurnIs| Turn {
            machine: m.name.clone(),
            label: m.label.clone(),
            account: account.map(str::to_string),
            name: name.to_string(),
            add: None,
            adding: false,
            is,
        };
        if !fresh(&m.name) && !matches!(has(m, far, told.as_ref()), Has::SignedOut(_)) {
            continue;
        }
        if let Some(why) = blocked(m, far) {
            out.push(turn(None, "", TurnIs::Cant(why)));
            continue;
        }
        if far.agent.is_acp() {
            // (OpenCode just installed is ready: its sign-in is there for whoever picks it)
            let free = far.agent == Agent::OpenCode && fresh(&m.name);
            if free || m.acp(far.agent).is_some_and(|a| a.signed_in == Some(true)) {
                continue;
            }
            out.push(turn(Some(&state::setup_account(far.agent)), "", TurnIs::Next));
            continue;
        }
        if no_account(m, far.agent) {
            let color = || sb_core::accounts::Color::Named(2).hex();
            let (id, name, color) = match known {
                _ if knows_own_codex(m) => (Some(CODEX_DEFAULT), "Default", color()),
                Some((id, name, color)) => (Some(id.as_str()), name.as_str(), color.clone()),
                None => (None, "Codex", color()),
            };
            out.push(Turn { add: Some(color), ..turn(id, name, TurnIs::Next) });
            continue;
        }
        let all = plans(m, far.agent, told.as_ref());
        for (id, name, _) in all.iter().filter(|a| a.2 != State::SignedIn) {
            // (named where there are several to tell apart)
            let name = if all.len() > 1 || far.agent != Agent::Claude { name } else { "" };
            out.push(turn(Some(id), name, TurnIs::Next));
        }
    }
    out
}

pub struct AgentsView {
    app: Entity<AppState>,
    far: &'static Far,
    step: Step,
    ticks: BTreeSet<String>,
    runs: HashMap<String, Run>,
    queue: Vec<Turn>,
    at: usize,
    live: Live,
    /// The computer whose installer shows.
    look: Option<String>,
    /// The sign-in's terminal shows in place of its card.
    term: bool,
    code: Entity<InputState>,
    /// What was pasted can't be a code.
    odd: bool,
    copied: bool,
    scroll: ScrollHandle,
    list: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl AgentsView {
    fn new(agent: Option<Agent>, machine: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> AgentsView {
        let app = state::app(cx);
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("Code"));
        // (the only computer there is needs no picking)
        let machine = machine.or_else(|| match &app.read(cx).snap.machines[..] {
            [one] => Some(one.name.clone()),
            _ => None,
        });
        let mut home = app.read(cx).prefs_epoch;
        let subs = vec![
            cx.observe_in(&app, window, move |v, app, window, cx| {
                let epoch = app.read(cx).prefs_epoch;
                if home != epoch {
                    home = epoch;
                    v.queue.clear();
                    v.end_all(cx);
                    v.ticks.clear();
                    v.runs.clear();
                    v.step = Step::Pick;
                    v.at = 0;
                    v.term = false;
                    v.look = None;
                    v.code.update(cx, |c, cx| c.set_value("", window, cx));
                }
                v.look_again(cx);
            }),
            cx.subscribe_in(&app, window, |v, _, ev: &AppEvent, window, cx| v.on_app(ev, window, cx)),
            cx.subscribe_in(&code, window, |v, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => v.send_code(window, cx),
                InputEvent::Change => {
                    v.odd = false;
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            crate::wake::watch(window),
            cx.on_release(|v, cx| v.end_all(cx)),
        ];
        AgentsView {
            app,
            far: agent.and_then(far::of).unwrap_or(&far::ALL[0]),
            step: Step::Pick,
            ticks: machine.into_iter().collect(),
            runs: HashMap::new(),
            queue: vec![],
            at: 0,
            live: Live::default(),
            look: None,
            term: false,
            code,
            odd: false,
            copied: false,
            scroll: ScrollHandle::new(),
            list: ScrollHandle::new(),
            _subs: subs,
        }
    }

    // ---------- pick ----------

    /// Asked for again while it's open: for this agent and computer, unless something runs or waits here.
    fn show(&mut self, agent: Option<Agent>, machine: Option<String>, cx: &mut Context<Self>) {
        if (agent.is_none() && machine.is_none()) || !matches!(self.step, Step::Pick | Step::Done) {
            return;
        }
        self.end_all(cx);
        self.runs.clear();
        self.queue.clear();
        self.step = Step::Pick;
        self.far = agent.and_then(far::of).unwrap_or(self.far);
        // Opening setup from a particular computer should target only that computer.
        if let Some(machine) = machine {
            self.ticks = BTreeSet::from([machine]);
        }
        cx.notify();
    }

    /// The agents to pick from: all that the server knows.
    fn agents(&self, cx: &App) -> Vec<&'static Far> {
        let app = self.app.read(cx);
        far::ALL.iter().filter(|f| !f.agent.is_acp() || app.acp_chats(f.agent).is_some()).collect()
    }

    /// The agent's chats are off in Settings, and then the server neither installs it nor signs in to it.
    fn off(&self, app: &AppState) -> bool {
        self.far.agent.is_acp() && app.acp_chats(self.far.agent) != Some(true)
    }

    fn has(&self, m: &Machine, app: &AppState) -> Has {
        if self.off(app) {
            return Has::Cant("Turned off in Settings".into());
        }
        has(m, self.far, app.told_state(&m.name).as_ref())
    }

    fn pick_agent(&mut self, far: &'static Far, cx: &mut Context<Self>) {
        self.far = far;
        cx.notify();
    }

    fn tick(&mut self, machine: &str, cx: &mut Context<Self>) {
        if !self.ticks.remove(machine) {
            self.ticks.insert(machine.to_string());
        }
        cx.notify();
    }

    /// The ticked computers something can be done on now.
    fn chosen(&self, cx: &App) -> Vec<(String, Has)> {
        let app = self.app.read(cx);
        let on = app.snap.machines.iter().filter(|m| self.ticks.contains(&m.name));
        on.map(|m| (m.name.clone(), self.has(m, app))).filter(|(_, h)| h.can()).collect()
    }

    fn pick_help(&self, app: &AppState) -> &'static str {
        let machines = &app.snap.machines;
        if machines.is_empty() {
            return "Connect a computer in Settings, then come back here.";
        }
        if machines.iter().all(|m| m.is_offline()) {
            return "Bring a computer online to set it up here.";
        }
        if machines.iter().any(|m| self.has(m, app).can()) {
            return "Choose the computers to set up.";
        }
        if machines.iter().any(|m| self.has(m, app) == Has::Ready) {
            return "Close this window and start a new chat on a computer marked Ready.";
        }
        "Check the status beside each computer to see what it needs."
    }

    /// From Pick: the commands shown there run now, all at the same time.
    fn go(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen(cx);
        // (one that is away stays ticked, for when it's back)
        let all = &self.app.read(cx).snap.machines;
        self.ticks.retain(|t| chosen.iter().any(|c| c.0 == *t) || all.iter().any(|m| m.name == *t && m.is_offline()));
        self.runs.clear();
        self.queue.clear();
        let ops: Vec<_> = chosen
            .into_iter()
            .filter_map(|(m, h)| if let Has::Install(op, _) = h { Some((m, op)) } else { None })
            .collect();
        if ops.is_empty() {
            return self.start_signing(cx);
        }
        self.step = Step::Install;
        self.look = ops.first().map(|o| o.0.clone());
        for (m, op) in ops {
            self.install(&m, op, false, false, cx);
        }
    }

    /// From the list at the end: one that was away is back.
    fn set_up(&mut self, machine: &str, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let has = app.snap.machines.iter().find(|m| m.name == machine).map(|m| self.has(m, app));
        match has {
            Some(Has::Install(op, _)) => {
                (self.step, self.look) = (Step::Install, Some(machine.to_string()));
                self.install(machine, op, false, false, cx);
            }
            Some(Has::SignedOut(_)) => self.start_signing(cx),
            _ => {}
        }
    }

    // ---------- install ----------

    fn install(&mut self, machine: &str, op: Op, anyway: bool, again: bool, cx: &mut Context<Self>) {
        self.end_run(machine, cx);
        let agent = self.far.agent;
        let ok = self.app.update(cx, |s, cx| s.far_run(machine, agent, op, anyway, again, cx));
        let is = if ok {
            Going::Asking
        } else {
            Going::Failed(
                "The installer is already open on that computer. Finish or close it before trying again.".into(),
            )
        };
        self.runs.insert(machine.to_string(), Run { op, is, tab: None });
        cx.notify();
    }

    fn end_run(&mut self, machine: &str, cx: &mut App) {
        if let Some((tab, _)) = self.runs.get_mut(machine).and_then(|r| r.tab.take()) {
            tab.update(cx, |t, cx| t.closed(cx));
        }
    }

    /// Try again, or go on although chats run there.
    fn install_again(&mut self, machine: &str, cx: &mut Context<Self>) {
        let Some(r) = self.runs.get(machine) else { return };
        let (op, anyway, again) = (r.op, matches!(r.is, Going::Asks(_)), r.tab.is_some());
        self.install(machine, op, anyway, again, cx);
    }

    fn stop_installs(&mut self, cx: &mut Context<Self>) {
        let on: Vec<String> = self.runs.iter().filter(|(_, r)| r.busy()).map(|(m, _)| m.clone()).collect();
        for m in on {
            self.end_run(&m, cx);
            if let Some(r) = self.runs.get_mut(&m) {
                r.is = Going::Failed(
                    if r.op == Op::Update {
                        "Update stopped. Choose Retry update to start again."
                    } else {
                        "Installation stopped. Choose Retry installation to start again."
                    }
                    .into(),
                );
            }
        }
        cx.notify();
    }

    fn installing(&self) -> bool {
        self.runs.values().any(Run::busy)
    }

    fn heard_run(&mut self, machine: &str, cx: &mut Context<Self>) {
        let Some(r) = self.runs.get_mut(machine) else { return };
        let Some((tab, _)) = &r.tab else { return };
        let is = match &tab.read(cx).phase {
            Phase::Ended { retry: false, .. } => Going::Done,
            Phase::Ended { note, .. } | Phase::Failed(note) => Going::Failed(crate::term::ensure_stop(note)),
            Phase::Need { message, .. } => Going::Failed(crate::term::ensure_stop(message)),
            _ => Going::Runs,
        };
        self.set_run(machine, is, cx);
    }

    fn set_run(&mut self, machine: &str, is: Going, cx: &mut Context<Self>) {
        let Some(r) = self.runs.get_mut(machine).filter(|r| r.is != is) else { return };
        r.is = is;
        if r.is == Going::Done {
            self.app.update(cx, |s, cx| s.ask_accounts(machine.to_string(), cx));
        }
        // All of them there: on to the sign-ins by itself.
        if self.step == Step::Install && self.runs.values().all(|r| r.is == Going::Done) {
            self.start_signing(cx);
        }
        cx.notify();
    }

    // ---------- sign in ----------

    fn start_signing(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let known = app.accounts().into_iter().find(|a| {
            // (that one is only for computers that know it)
            a.agent == self.far.agent && !a.api_key && a.listed && a.id != CODEX_DEFAULT
        });
        let known = known.map(|a| (a.id, a.name, a.color.hex()));
        // (those that had their turn keep it)
        let had = |m: &Machine| self.queue.iter().any(|t| t.machine == m.name);
        let on = app.snap.machines.iter().filter(|m| self.ticks.contains(&m.name) && !had(m));
        let on: Vec<_> = on.map(|m| (m, app.told_state(&m.name))).collect();
        let fresh = |m: &str| self.runs.get(m).is_some_and(|r| r.is == Going::Done);
        let more = turns(&on, self.far, fresh, &known);
        self.queue.extend(more);
        self.next(cx);
    }

    /// The next one whose turn it is, or the list of how it went.
    fn next(&mut self, cx: &mut Context<Self>) {
        self.end_live(cx);
        match self.queue.iter().position(|t| t.is == TurnIs::Next) {
            Some(i) => self.begin(i, cx),
            None => self.step = Step::Done,
        }
        cx.notify();
    }

    /// Starts one sign-in over there. Its page opens only when the person says so.
    fn begin(&mut self, i: usize, cx: &mut Context<Self>) {
        self.end_live(cx);
        (self.step, self.at, self.term) = (Step::Sign, i, false);
        let Some(t) = self.queue.get_mut(i) else { return };
        t.is = TurnIs::Now;
        let Some(color) = t.add.clone() else { return self.sign(i, cx) };
        if std::mem::replace(&mut t.adding, true) {
            return; // (skipped and back again: `added` goes on from there)
        }
        let mut body = serde_json::json!({"op": "add", "machine": t.machine, "name": t.name, "color": color,
                                          "agent": self.far.agent.key(), "auth": "plan"});
        if let Some(id) = &t.account {
            body["id"] = id.clone().into();
        }
        #[cfg(test)]
        self.app.update(cx, |s, _| s.test_setup.push(body.clone()));
        let (me, machine) = (cx.entity().downgrade(), t.machine.clone());
        self.app.update(cx, |s, cx| {
            let home = s.prefs_epoch;
            s.account_op(body, cx, move |res, cx| {
                if state::app(cx).read(cx).prefs_epoch != home {
                    return;
                }
                let _ =
                    me.update(cx, |v, cx| v.added(i, &machine, res.map(|r| r.row()).map_err(|e| e.to_string()), cx));
            })
        });
    }

    fn added(&mut self, i: usize, machine: &str, res: Result<Option<ApiAccountRow>, String>, cx: &mut Context<Self>) {
        let on = self.at == i && self.step == Step::Sign;
        let Some(t) = self.queue.get_mut(i).filter(|t| t.machine == machine && t.add.is_some()) else { return };
        t.adding = false;
        match res {
            Ok(Some(row)) => {
                (t.account, t.name, t.add) = (Some(row.id), row.name, None);
                if on && t.is == TurnIs::Now {
                    self.sign(i, cx);
                }
            }
            Ok(None) => {
                self.fail(i, "Couldn't add the account. Check the computer's connection and try again.".into(), cx)
            }
            Err(e) => self.fail(i, crate::term::ensure_stop(&e), cx),
        }
        cx.notify();
    }

    fn sign(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(t) = self.queue.get(i).cloned() else { return };
        let Some(id) = t.account else { return };
        let agent = self.far.agent;
        let known = self.app.read(cx).accounts().into_iter().find(|a| a.id == id && a.agent == agent);
        let a = known.unwrap_or_else(|| Account { agent, name: t.name.clone(), ..crate::accounts::blank(&id) });
        if !self.app.update(cx, |s, cx| s.far_sign_in(&t.machine, &a, cx)) {
            let tab = !agent.is_acp() || self.app.read(cx).setup_tab(&t.machine, agent);
            let why = if tab {
                "This sign-in is already open in a terminal tab. Close it there first."
            } else {
                "The previous sign-in request is still pending. Wait a moment and try again."
            };
            self.fail(i, why.into(), cx);
        }
    }

    /// The agent asks everything in its terminal: what to say over it.
    fn own(&self) -> Option<&'static str> {
        if let far::Way::Own { how } = self.far.way { Some(how) } else { None }
    }

    fn failed(&self) -> bool {
        self.queue.get(self.at).is_some_and(|t| matches!(t.is, TurnIs::Failed(_)))
    }

    /// Show and Hide terminal are there. While an agent asks everything in its terminal, that is all there is to see.
    fn may_hide(&self) -> bool {
        self.live.tab.is_some() && (self.own().is_none() || self.failed())
    }

    fn fail(&mut self, i: usize, why: String, cx: &mut Context<Self>) {
        if let Some(t) = self.queue.get_mut(i) {
            t.is = TurnIs::Failed(why);
        }
        if self.at == i {
            (self.live.seen, self.live.opened, self.term) = (None, false, false); // (the card says why)
            // A code that ran out: its program ends too. One that ended by itself stays to be read.
            let on = |(tab, _): &mut Tab| !matches!(tab.read(cx).phase, Phase::Ended { .. } | Phase::Failed(_));
            if let Some((tab, _)) = self.live.tab.take_if(on) {
                tab.update(cx, |t, cx| t.closed(cx));
            }
        }
        cx.notify();
    }

    /// Ends the sign-in on that computer, whether it runs or is on its way there, and forgets its link and code.
    fn end_live(&mut self, cx: &mut App) {
        let live = std::mem::take(&mut self.live);
        (self.odd, self.copied) = (false, false);
        let now = self.queue.get(self.at).filter(|t| t.is == TurnIs::Now);
        match (live.tab, now) {
            (Some((tab, _)), _) => tab.update(cx, |t, cx| t.closed(cx)),
            (None, Some(t)) => {
                // its terminal is still on the way: it's never opened when it comes
                let (m, a) = (t.machine.clone(), t.account.clone().unwrap_or_default());
                self.app.update(cx, |s, cx| {
                    if let Some(n) = s.sign_in_of(&m, &a).filter(|_| s.sign_in_waiting(&m, &a)).map(|x| x.attempt) {
                        s.login_closed(&m, &a, n, cx);
                    }
                });
            }
            _ => {}
        }
    }

    /// Skip for now: this one is left for later and the next has its turn.
    fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx);
        self.next(cx);
    }

    /// Cancel: this sign-in ends, and none after it starts.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx);
        self.step = Step::Done;
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_live(cx);
        self.code.update(cx, |c, cx| c.set_value("", window, cx));
        if let Some(t) = self.queue.get_mut(self.at).filter(|t| t.is == TurnIs::Now) {
            t.is = TurnIs::Skipped;
        }
    }

    /// Try again on the one that shows, or Sign in on one from the list at the end. Those after it stay where they are.
    fn sign_again(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.code.update(cx, |c, cx| c.set_value("", window, cx));
        self.begin(i, cx);
        cx.notify();
    }

    /// The maker's page, in the browser here. Its address was checked when it was read (`Far::is_theirs`).
    fn open_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Seen::Ask(ask)) = &self.live.seen else { return };
        if !self.far.is_theirs(&ask.link) {
            return;
        }
        let link = ask.link.clone();
        self.live.opened = true;
        state::open_link(cx, &link);
        if matches!(self.far.way, far::Way::Paste { .. }) {
            self.code.update(cx, |c, cx| c.focus(window, cx)); // (back here, the code can be pasted at once)
        }
        cx.notify();
    }

    /// The code the page gave goes into that computer's sign-in, as if typed there.
    fn send_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Seen::Ask(ask)) = &self.live.seen else { return };
        if self.live.sent >= ask.asked || ask.code.is_some() {
            return; // (it's being checked)
        }
        let asked = ask.asked;
        let Some(code) = self.far.answer(&self.code.read(cx).value()) else {
            self.odd = !self.code.read(cx).value().trim().is_empty();
            return cx.notify();
        };
        let Some((tab, _)) = &self.live.tab else { return };
        tab.update(cx, |t, cx| t.type_cmds(vec![code], cx));
        (self.live.sent, self.odd) = (asked, false);
        self.code.update(cx, |c, cx| c.set_value("", window, cx));
        cx.notify();
    }

    /// The program over there said something, or ended.
    fn heard_sign(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.at != i || self.queue.get(i).is_none_or(|t| t.is != TurnIs::Now) {
            return;
        }
        let Some((tab, _)) = &self.live.tab else { return };
        let tab = tab.read(cx);
        let label = self.queue[i].label.clone();
        match &tab.phase {
            Phase::Ended { retry, .. } => {
                let (retry, off) = (*retry, tab.said().iter().any(|l| l.contains("device code login is not enabled")));
                self.live.seen = None;
                if self.far.agent.is_acp() && !retry {
                    return self.took(i, cx);
                }
                if off {
                    return self.fail(
                        i,
                        "ChatGPT refused the device code. Enable device codes in ChatGPT's security settings and try \
                         again."
                            .into(),
                        cx,
                    );
                }
                if self.far.agent.is_acp() {
                    return self.fail(
                        i,
                        format!("Sign-in on {label} didn't finish. Check the terminal, then try signing in again."),
                        cx,
                    );
                }
                // (any other agent: that computer is asked who is signed in, `look_again` hears it)
            }
            Phase::Failed(why) | Phase::Need { message: why, .. } => {
                let why = crate::term::ensure_stop(why);
                return self.fail(i, why, cx);
            }
            _ => {
                let seen = self.far.read(&tab.said());
                if self.live.seen.as_ref() != Some(&seen) {
                    // An address it can't know: the person sees what the program says, and decides.
                    self.term |= seen == Seen::Strange;
                    self.live.seen = Some(seen);
                }
            }
        }
        cx.notify();
    }

    fn took(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(t) = self.queue.get_mut(i) {
            t.is = TurnIs::Done;
        }
        if self.step == Step::Sign && self.at == i {
            self.next(cx);
        }
        cx.notify();
    }

    // ---------- what the app hears ----------

    fn on_app(&mut self, ev: &AppEvent, window: &mut Window, cx: &mut Context<Self>) {
        let AppEvent::OpenLogin { ticket, title, account, attempt, far: true } = ev else { return };
        let machine = ticket.machine.clone();
        let setup = state::is_setup(account, *attempt);
        let wanted = if setup {
            self.runs.get(&machine).is_some_and(|r| r.is == Going::Asking)
                && *account == state::setup_account(self.far.agent)
        } else {
            let app = self.app.read(cx);
            let now = self.queue.get(self.at).filter(|t| t.is == TurnIs::Now && self.live.tab.is_none());
            now.is_some_and(|t| t.machine == machine && t.account.as_ref() == Some(account))
                // (an earlier try that was given up can answer late)
                && (self.far.agent.is_acp()
                    || app.sign_in_of(&machine, account).is_some_and(|s| s.attempt == *attempt && !s.over))
        };
        if !wanted {
            return; // the ticket is never used, so nothing starts over there
        }
        let start = Start::Login {
            ticket: ticket.clone(),
            title: title.clone(),
            account: account.clone(),
            attempt: *attempt,
            far: true,
        };
        let tab = cx.new(|cx| TermTab::new(start, cx));
        if setup {
            let m = machine.clone();
            let sub = cx.observe(&tab, move |v, _, cx| v.heard_run(&m, cx));
            if let Some(r) = self.runs.get_mut(&machine) {
                (r.tab, r.is) = (Some((tab, sub)), Going::Runs);
            }
        } else {
            let i = self.at;
            let sub = cx.observe(&tab, move |v, _, cx| v.heard_sign(i, cx));
            if self.own().is_some() {
                // The keyboard goes to it in this window, where nothing else takes text now. Another window keeps its own.
                self.term = true;
                let focus = tab.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
            self.live.tab = Some((tab, sub));
        }
        cx.notify();
    }

    /// The app's state changed: an installer that never started, a question, a sign-in that took.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let agent = self.far.agent;
        let app = self.app.read(cx);
        let mut runs = vec![];
        for (m, _) in self.runs.iter().filter(|(_, r)| r.is == Going::Asking && r.tab.is_none()) {
            if let Some(ask) = app.setup_asks(m, agent) {
                runs.push((m.clone(), Going::Asks(ask.why.clone())));
            } else if !app.setup_opening(m, agent)
                && let Some(r) = app.login_refused(m, &state::setup_account(agent), 2)
            {
                let is = if r.again { Going::Failed(crate::term::ensure_stop(&r.why)) } else { Going::Done };
                runs.push((m.clone(), is));
            }
        }
        // Somebody signed in meanwhile, here or there.
        let all = app.accounts_told();
        let on = |t: &Turn| {
            let a = all.iter().find(|a| Some(&a.id) == t.account.as_ref() && a.agent == agent);
            a.is_some_and(|a| a.machines.iter().any(|m| m.machine == t.machine && m.state == State::SignedIn))
        };
        let late: Vec<usize> = (0..self.queue.len())
            .filter(|&i| {
                let t = &self.queue[i];
                matches!(t.is, TurnIs::Next | TurnIs::Skipped | TurnIs::Failed(_)) && t.add.is_none() && on(t)
            })
            .collect();
        let now = self.queue.get(self.at).filter(|t| t.is == TurnIs::Now && t.add.is_none());
        let now = now.and_then(|t| {
            let id = t.account.as_ref()?;
            if agent.is_acp() {
                let started = self.live.tab.is_some() || app.acp_signing(&t.machine, agent);
                return app.login_refused(&t.machine, id, 1).filter(|_| !started).map(|r| Err(r.why));
            }
            match &app.sign_in_of(&t.machine, id)?.state {
                SignInState::Waiting => None,
                SignInState::Done => Some(Ok(())),
                SignInState::Failed(why) if why == state::UNFINISHED => Some(Err(format!(
                    "Sign-in on {} didn't finish. Check the terminal, then try signing in again.",
                    t.label
                ))),
                SignInState::Failed(why) => Some(Err(why.clone())),
            }
        });
        for i in late {
            self.queue[i].is = TurnIs::Done;
        }
        for (m, is) in runs {
            self.set_run(&m, is, cx);
        }
        match now {
            Some(Ok(())) => self.took(self.at, cx),
            Some(Err(why)) => self.fail(self.at, crate::term::ensure_stop(&why), cx),
            None => {}
        }
        cx.notify();
    }

    /// The window is gone: nothing it started goes on.
    fn end_all(&mut self, cx: &mut App) {
        self.end_live(cx);
        let on: Vec<String> = self.runs.keys().cloned().collect();
        for m in on {
            self.end_run(&m, cx);
        }
    }
}

impl Run {
    fn busy(&self) -> bool {
        matches!(self.is, Going::Asking | Going::Runs)
    }
}

/// Screenshots: the window at `step`, with made-up progress. Nothing runs anywhere.
#[cfg(feature = "shots")]
pub fn shot(step: &str, cx: &mut App) {
    let agent = match step {
        "sign" | "install" => Agent::Claude,
        "opencode" => Agent::OpenCode,
        "copilot" => Agent::Copilot,
        _ => Agent::Codex,
    };
    open(Some(agent), None, cx);
    let Some(h) = state::app(cx).read(cx).agents_win.and_then(|h| h.downcast::<AgentsView>()) else { return };
    let step = step.to_string();
    let _ = h.update(cx, |v, _, cx| v.pose(&step, cx));
}

#[cfg(feature = "shots")]
impl AgentsView {
    fn pose(&mut self, step: &str, cx: &mut Context<Self>) {
        let all: Vec<(String, String)> =
            self.app.read(cx).snap.machines.iter().map(|m| (m.name.clone(), m.label.clone())).collect();
        self.ticks = all.iter().map(|m| m.0.clone()).collect();
        let turn = |i: usize, name: &str, is: TurnIs| Turn {
            machine: all[i].0.clone(),
            label: all[i].1.clone(),
            account: Some("work".into()),
            name: name.into(),
            add: None,
            adding: false,
            is,
        };
        let ask = |link: &str, code: Option<&str>| {
            Some(Seen::Ask(far::Ask { link: link.into(), code: code.map(str::to_string), asked: 1 }))
        };
        match step {
            "install" => {
                self.step = Step::Install;
                self.look = Some(all[1].0.clone());
                let ticket = sb_core::term::TermTicket {
                    ws: "ws://127.0.0.1:1/term?t=fixture".into(),
                    bg: None,
                    title: None,
                    machine: all[1].0.clone(),
                    label: None,
                };
                let account = state::setup_account(self.far.agent);
                let start = Start::Login { ticket, title: String::new(), account, attempt: 2, far: true };
                let tab = cx.new(|cx| TermTab::new(start, cx));
                let said = b"Downloading Claude Code\r\ncurl: (28) Connection timed out\r\n".to_vec();
                tab.update(cx, |t, cx| t.hear(vec![sb_core::term::ws::FromHub::Data(said)], cx));
                let sub = cx.observe(&tab, |_, _, cx| cx.notify());
                for (i, (m, _)) in all.iter().enumerate() {
                    let is = match i {
                        0 => Going::Done,
                        1 => Going::Failed("It stopped before it was done.".into()),
                        _ => Going::Runs,
                    };
                    self.runs.insert(m.clone(), Run { op: Op::Install, is, tab: None });
                }
                self.runs.get_mut(&all[1].0).unwrap().tab = Some((tab, sub));
            }
            "sign" | "code" | "refused" => {
                (self.step, self.at) = (Step::Sign, 1);
                let now = match step {
                    "refused" => TurnIs::Failed("ChatGPT didn't allow a device code.".into()),
                    _ => TurnIs::Now,
                };
                self.queue = vec![turn(0, "Work", TurnIs::Done), turn(1, "Work", now), turn(2, "Work", TurnIs::Next)];
                self.live.seen = match step {
                    "sign" => ask("https://claude.ai/oauth/authorize?x", None),
                    _ => ask("https://auth.openai.com/codex/device", Some("WXYZ-12345")),
                };
                self.live.opened = step == "code";
            }
            "done" => {
                self.step = Step::Done;
                self.queue = vec![
                    turn(0, "Work", TurnIs::Done),
                    turn(1, "Work", TurnIs::Done),
                    turn(2, "Work", TurnIs::Skipped),
                ];
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
#[path = "agents_test.rs"]
mod tests;
