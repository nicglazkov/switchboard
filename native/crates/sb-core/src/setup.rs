//! Install and Update of the agents on a computer (#95): what the server says can be done there, and the words for it.
//! The agent's own installer runs in a terminal the person sees, only ever after a press that showed the command.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::accounts::Agent;
use crate::api::lenient_opt;

/// `machines[].agent_setup`: one entry for each agent the server can say something of there.
pub type ApiSetups = HashMap<String, ApiSetup>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiSetup {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub version: Option<String>,
    /// "unknown": it is there and didn't say its version in time.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub state: Option<String>,
    /// "install" or "update". None: only what `page` says.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub action: Option<String>,
    /// What runs there.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub command: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub page: Option<String>,
    /// With "unknown": what somebody has to do there first.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
    /// An API key is set there for every program: outside Switchboard the agent uses it before a plan. Not said means
    /// not seen, never that there is none.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub key_set: Option<bool>,
    /// Codex: signed in at its normal place there. Not said means it can't be told.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub signed_in: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Install,
    Update,
}

impl Op {
    pub fn key(self) -> &'static str {
        match self {
            Op::Install => "install",
            Op::Update => "update",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Op::Install => "Install",
            Op::Update => "Update",
        }
    }
    /// The button that goes on while the agent's chats run there.
    pub fn anyway(self) -> &'static str {
        match self {
            Op::Install => "Install anyway",
            Op::Update => "Update anyway",
        }
    }
}

/// The agent's own sign-in there. (Antigravity's keeps the words an older server knows.)
pub fn login(machine: &str, agent: Agent) -> serde_json::Value {
    let who = if agent == Agent::Antigravity { "account" } else { "agent" };
    serde_json::json!({"op": "login", "machine": machine, who: agent.key(), "method": "device"})
}

/// The server's answer to Install or Update.
#[derive(Debug, Clone)]
pub enum Reply {
    Ticket(crate::term::TermTicket),
    /// Chats of that agent run there: nothing was started. The server's words, to go on or not.
    Running(String),
}

/// The server's question when chats of that agent run there (`need: "running"`), whatever the HTTP status is.
pub fn running(raw: &[u8]) -> Option<String> {
    let r: crate::accounts::ApiAccountReply = serde_json::from_slice(raw).ok()?;
    (r.need.as_deref() == Some("running")).then(|| {
        r.error.unwrap_or_else(|| {
            "Chats are running on this computer. Wait for them to finish, or continue while they're running.".into()
        })
    })
}

/// POST /api/accounts for one agent on one computer. `anyway`: the person said to go on while its chats run.
pub fn body(machine: &str, agent: Agent, op: Op, anyway: bool) -> serde_json::Value {
    let mut b = serde_json::json!({"op": op.key(), "machine": machine, "agent": agent.key()});
    if anyway {
        b["anyway"] = true.into();
    }
    b
}

/// POST /api/accounts: that computer asks this agent again now, and says what it found.
pub fn look(machine: &str, agent: Agent) -> serde_json::Value {
    let who = if agent == Agent::Antigravity { "account" } else { "agent" };
    serde_json::json!({"op": "status", "machine": machine, who: agent.key(), "refresh": true})
}

impl ApiSetup {
    /// It is there, but too slow to say its version.
    pub fn slow(&self) -> bool {
        self.state.as_deref() == Some("unknown")
    }

    /// What can be pressed, with the command it runs. Without the command nobody could see what that is.
    pub fn action(&self) -> Option<(Op, &str)> {
        let cmd = self.command.as_deref().filter(|c| !c.trim().is_empty())?;
        match self.action.as_deref() {
            Some("install") => Some((Op::Install, cmd)),
            Some("update") => Some((Op::Update, cmd)),
            _ => None,
        }
    }

    /// How it stands there, in a sentence.
    pub fn line(&self) -> String {
        if self.slow() {
            return self
                .why
                .clone()
                .unwrap_or_else(|| "Installed, but the version check timed out. Check again.".into());
        }
        if let (Some(why), None) = (&self.why, &self.action) {
            return self.version.iter().map(|v| format!("Version {v}. ")).chain([why.clone()]).collect();
        }
        match (&self.version, self.action.as_deref()) {
            (_, Some("install")) => "The agent is missing or couldn't start. Check its installation.".into(),
            (Some(v), Some("update")) => format!("Version {v}."),
            (None, Some("update")) => "Installed.".into(),
            (Some(v), _) => format!("Version {v}. Open Instructions to update it manually."),
            (None, _) => "Install or update this agent manually. Open Instructions for help.".into(),
        }
    }
}

/// Whether a Codex chat can start on a computer.
#[derive(Debug, Clone, PartialEq)]
pub enum CodexThere {
    /// On this account of it.
    Ready(String),
    /// Why not, and whether setting Codex up there helps: the word on the button.
    No(String, Option<&'static str>),
}

/// Codex on `m`, for account `want` when that one is there. What nobody could find out is never called missing.
pub fn codex_there(m: &crate::Machine, want: Option<&str>) -> CodexThere {
    use crate::accounts::{State, state_of};
    let at = &m.label;
    let no = |why: String, fix| CodexThere::No(why, fix);
    if m.is_offline() {
        return no(format!("{at} is offline."), None);
    }
    if m.needs_windows_codex_update() {
        return no("Update Switchboard on that Windows computer to run Codex chats.".into(), None);
    }
    if m.features.is_empty() {
        return no(format!("Can't tell yet whether Codex chats run on {at}. It hasn't said."), None);
    }
    let has = |f: &str| m.features.iter().any(|x| x == f);
    if !has("codex") {
        return no(format!("Switchboard on {at} is too old for Codex chats. Update it there."), None);
    }
    let rows = || m.accounts.iter().filter(|a| Agent::known(a.agent.as_deref()) == Some(Agent::Codex));
    let ready = |a: &&crate::accounts::ApiAccountRow| state_of(a).ok();
    let wanted = rows().find(|a| Some(a.id.as_str()) == want);
    if let Some(a) = wanted.filter(ready).or_else(|| rows().find(ready)) {
        return CodexThere::Ready(a.id.clone());
    }
    let setup = m.agent_setup.as_ref().and_then(|s| s.get("codex"));
    if let Some(s) = setup.filter(|s| s.slow()) {
        return no(format!("Codex on {at}: {}", s.line()), None);
    }
    let missing = setup.is_some_and(|s| s.version.is_none() && s.action.as_deref() == Some("install"));
    let row = wanted.or_else(|| rows().next()).map(state_of);
    if missing || row == Some(State::NotInstalled) {
        return no(format!("Codex isn't installed on {at}."), Some("Install"));
    }
    match row {
        Some(State::Error(e)) => return no(format!("Codex on {at}: {e}"), Some("Sign in")),
        Some(State::NoKey | State::KeyRejected) => {
            return no(format!("Codex's API key on {at} is missing or was refused."), None);
        }
        Some(_) => return no(format!("Codex isn't signed in on {at}."), Some("Sign in")),
        None => {}
    }
    match setup {
        Some(s) if s.version.is_some() => match s.signed_in {
            Some(true) => {
                no(format!("Codex is signed in on {at}, but isn't one of its accounts here."), Some("Set up"))
            }
            Some(false) => no(format!("Codex isn't signed in on {at}."), Some("Sign in")),
            None if !has("codex_default") => no(
                format!("Can't tell whether Codex is signed in on {at}. Update Switchboard there, or sign in here."),
                Some("Sign in"),
            ),
            None => no(format!("Can't tell whether Codex is signed in on {at}."), Some("Sign in")),
        },
        Some(s) => no(format!("Codex on {at}: {}", s.line()), None),
        None => no(format!("Can't tell whether Codex is on {at}."), None),
    }
}

/// A missing row comes from an older helper. An empty row disables starts.
pub fn allows_start(m: &crate::Machine, agent: Agent) -> bool {
    m.agent_features.get(agent.key()).is_none_or(|actions| actions.iter().any(|a| a == "start"))
}

/// A short reason for each computer in New chat. Missing reports are not proof of a missing agent.
pub fn start_advice(m: &crate::Machine, agent: Agent) -> Option<(String, Option<&'static str>)> {
    if !allows_start(m, agent) {
        return Some((format!("{} can't start chats here.", agent.name()), None));
    }
    if m.is_offline() {
        return Some(("Offline".into(), None));
    }
    if agent == Agent::Codex {
        return match codex_there(m, None) {
            CodexThere::Ready(_) => None,
            CodexThere::No(why, action) => {
                let old = m.needs_windows_codex_update()
                    || (!m.features.is_empty() && !m.features.iter().any(|f| f == "codex"));
                Some((why, if old { Some("Update help") } else { action }))
            }
        };
    }
    if agent.is_acp() {
        if crate::talk::held_back(agent, m.os.as_deref()) {
            return Some((format!("{} chats need macOS or Linux.", agent.name()), None));
        }
        return match m.acp(agent) {
            Some(a) => a.why_not(agent, &m.label).map(|reason| {
                let action = a.fix().map(|(_, label, _)| label).unwrap_or("Settings");
                (reason, Some(action))
            }),
            None => Some((format!("{} hasn't reported its status.", agent.name()), Some("Settings"))),
        };
    }
    let setup = m.agent_setup.as_ref()?.get(agent.key())?;
    if setup.slow() {
        return Some((setup.line(), Some("Settings")));
    }
    if setup.version.is_none() && setup.action.as_deref() == Some("install") {
        return Some((format!("{} isn't installed.", agent.name()), Some("Install")));
    }
    if setup.signed_in == Some(false)
        && !m
            .accounts
            .iter()
            .any(|a| Agent::known(a.agent.as_deref()) == Some(agent) && crate::accounts::state_of(a).ok())
    {
        return Some((format!("{} isn't signed in.", agent.name()), Some("Sign in")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_only_with_the_command_it_runs() {
        let s = |v: serde_json::Value| serde_json::from_value::<ApiSetup>(v).unwrap();
        let up = s(serde_json::json!({"version": "2.1.4", "action": "update", "command": "claude update"}));
        assert_eq!((up.action(), up.line().as_str()), (Some((Op::Update, "claude update")), "Version 2.1.4."));
        assert_eq!(s(serde_json::json!({"action": "install", "command": " "})).action(), None);
        assert_eq!(s(serde_json::json!({"action": "remove", "command": "rm"})).action(), None);
        assert_eq!(s(serde_json::json!({"action": null, "version": "1.0", "command": null})).action(), None);
        assert_eq!(s(serde_json::json!({"version": "1.0", "why": "Do this."})).line(), "Version 1.0. Do this.");
        assert_eq!(s(serde_json::json!({"state": "unsupported", "why": "Do this."})).line(), "Do this.");
    }

    #[test]
    fn a_slow_one_is_not_called_missing() {
        let s = |v: serde_json::Value| serde_json::from_value::<ApiSetup>(v).unwrap();
        let slow =
            s(serde_json::json!({"state": "unknown", "version": null, "action": "install", "command": "get it"}));
        assert!(
            slow.slow() && slow.line() == "Installed, but the version check timed out. Check again.",
            "{}",
            slow.line()
        );
        let held = s(serde_json::json!({"state": "unknown", "why": "Run claude once."}));
        assert!(held.slow() && held.line() == "Run claude once." && held.action().is_none());
        let gone = s(serde_json::json!({"version": null, "action": "install", "command": "get it"}));
        assert!(!gone.slow() && gone.line().starts_with("The agent is missing"));
    }

    #[test]
    fn a_look_names_the_agent_and_brings_its_version() {
        let b = look("studio", Agent::Claude);
        assert_eq!(b, serde_json::json!({"op": "status", "machine": "studio", "agent": "claude", "refresh": true}));
        assert_eq!(look("studio", Agent::Antigravity)["account"], "antigravity");
        // (somebody may have an account named opencode)
        assert_eq!(look("studio", Agent::OpenCode)["agent"], "opencode");
        let r: crate::accounts::ApiAccountReply = serde_json::from_value(serde_json::json!({
            "ok": true, "agent_setup": {"claude": {"version": "2.1.5"}}, "antigravity": {"version": "1.6.4"}, "opencode": {"version": "2.6.7"}}))
        .unwrap();
        assert_eq!(r.setup_version(Agent::Claude).as_deref(), Some("2.1.5"));
        assert_eq!(r.setup_version(Agent::Codex), None);
        assert_eq!(r.setup_version(Agent::Antigravity).as_deref(), Some("1.6.4"));
        assert_eq!(r.setup_version(Agent::OpenCode).as_deref(), Some("2.6.7"));
    }

    #[test]
    fn running_chats_are_a_question_and_a_refusal_is_not() {
        let ask = br#"{"ok": false, "need": "running", "running": 2, "error": "2 chats are running on Studio."}"#;
        assert_eq!(running(ask).as_deref(), Some("2 chats are running on Studio."));
        assert!(running(br#"{"ok": false, "need": "running", "running": null}"#).is_some());
        assert_eq!(running(br#"{"ok": false, "error": "Studio is offline."}"#), None);
        assert_eq!(running(br#"{"ok": true, "ws": "/ws/1"}"#), None);
    }

    #[test]
    fn going_on_is_only_said_after_a_press() {
        let b = body("studio", Agent::Codex, Op::Update, false);
        assert_eq!(b, serde_json::json!({"op": "update", "machine": "studio", "agent": "codex"}));
        assert_eq!(body("studio", Agent::Codex, Op::Update, true)["anyway"], true);
    }

    #[test]
    fn starts_follow_each_agent_even_when_the_computer_is_ready() {
        let raw = serde_json::json!({"machines":[{"name":"a","online":true,"sessions":[],
            "agent_features":{"claude":[],"opencode":["transcript"],"codex":["start"]}}]});
        let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        let m = snap.machine("a").unwrap();
        assert!(allows_start(m, Agent::Codex));
        assert!(allows_start(m, Agent::Copilot));
        assert!(!allows_start(m, Agent::Claude));
        assert_eq!(start_advice(m, Agent::OpenCode), Some(("OpenCode can't start chats here.".into(), None)));
    }

    #[test]
    fn start_advice_distinguishes_old_offline_and_missing() {
        let raw = serde_json::json!({"machines": [
            {"name":"a","online":true,"features":["files"],"sessions":[]},
            {"name":"b","online":false,"sessions":[]},
            {"name":"c","online":true,"sessions":[],"agent_setup":{"claude":{"action":"install"}}}
        ]});
        let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        assert_eq!(start_advice(snap.machine("a").unwrap(), Agent::Codex).unwrap().1, Some("Update help"));
        assert_eq!(start_advice(snap.machine("b").unwrap(), Agent::Codex), Some(("Offline".into(), None)));
        assert_eq!(start_advice(snap.machine("c").unwrap(), Agent::Claude).unwrap().1, Some("Install"));
    }

    #[test]
    fn why_a_codex_chat_cant_start_somewhere() {
        let on = |v: serde_json::Value, want: Option<&str>| {
            let mut m = serde_json::json!({"name": "laptop", "label": "Laptop", "online": true, "os": "mac",
                "sessions": [], "features": ["codex", "codex_default"]});
            m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            let raw = serde_json::json!({"machines": [m]});
            let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            codex_there(&snap.machines[0], want)
        };
        let row = |id: &str, signed_in: Option<bool>| serde_json::json!({"id": id, "name": id, "agent": "codex", "signed_in": signed_in});
        let has = |setup: serde_json::Value| serde_json::json!({"agent_setup": {"codex": setup}});
        let no = |why: &str, fix| CodexThere::No(why.into(), fix);

        let two = serde_json::json!({"accounts": [row("codex-default", Some(true)), row("work", None)]});
        assert_eq!(on(two.clone(), None), CodexThere::Ready("codex-default".into()));
        assert_eq!(on(two.clone(), Some("work")), CodexThere::Ready("work".into()));
        assert_eq!(on(two, Some("elsewhere")), CodexThere::Ready("codex-default".into()));
        let out = serde_json::json!({"accounts": [row("work", Some(false))]});
        assert_eq!(on(out, Some("work")), no("Codex isn't signed in on Laptop.", Some("Sign in")));

        let absent = serde_json::json!({"version": null, "action": "install", "command": "get it"});
        assert_eq!(on(has(absent), None), no("Codex isn't installed on Laptop.", Some("Install")));
        let unseen = serde_json::json!({"state": "unknown", "why": "Can't tell whether Codex is on this computer. Check again.",
            "version": null, "action": "install", "command": "get it"});
        assert_eq!(
            on(has(unseen), None),
            no("Codex on Laptop: Can't tell whether Codex is on this computer. Check again.", None)
        );
        let mut stale = has(serde_json::json!({"state":"unknown","why":"Check again."}));
        stale["accounts"] = serde_json::json!([{"id":"work","name":"Work","agent":"codex","installed":false}]);
        assert_eq!(on(stale, None), no("Codex on Laptop: Check again.", None));
        let v = |signed_in: serde_json::Value| has(serde_json::json!({"version": "0.179.0", "signed_in": signed_in}));
        assert_eq!(on(v(false.into()), None), no("Codex isn't signed in on Laptop.", Some("Sign in")));
        let unsure = |x: CodexThere| matches!(x, CodexThere::No(why, _) if why.starts_with("Can't tell"));
        assert!(unsure(on(v(serde_json::Value::Null), None)));
        assert!(unsure(on(serde_json::json!({}), None)));
        // an older helper is never read as Codex not being there
        let mut old = v(serde_json::Value::Null);
        old["features"] = serde_json::json!(["codex"]);
        assert!(unsure(on(old, None)));

        // before its first answer nothing is known, and it isn't called too old
        for more in [serde_json::json!({"online": null, "features": []}), serde_json::json!({"features": []})] {
            assert!(unsure(on(more, None)));
        }
        let too_old = on(serde_json::json!({"features": ["files"]}), None);
        assert!(matches!(too_old, CodexThere::No(why, None) if why.contains("too old")));

        let current = serde_json::json!({"os":"windows", "features":["codex","codex_windows"],
            "accounts":[row("work", Some(true))]});
        assert_eq!(on(current, None), CodexThere::Ready("work".into()));
        // Earlier Windows helpers advertised codex even though they could only install it.
        let win = serde_json::json!({"os": "windows", "accounts": [row("work", Some(true))]});
        assert_eq!(on(win, None), no("Update Switchboard on that Windows computer to run Codex chats.", None));
        let off = serde_json::json!({"online": false, "accounts": [row("work", Some(true))]});
        assert_eq!(on(off, None), no("Laptop is offline.", None));
    }
}
