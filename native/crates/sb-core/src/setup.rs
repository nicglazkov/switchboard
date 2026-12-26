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
    (r.need.as_deref() == Some("running")).then(|| r.error.unwrap_or_else(|| "Chats are running there.".into()))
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
            return self.why.clone().unwrap_or_else(|| "Installed, but it didn't answer in time.".into());
        }
        if let (Some(why), None) = (&self.why, &self.action) {
            return self.version.iter().map(|v| format!("Version {v}. ")).chain([why.clone()]).collect();
        }
        match (&self.version, self.action.as_deref()) {
            (_, Some("install")) => "Not installed, or it doesn't start.".into(),
            (Some(v), Some("update")) => format!("Version {v}."),
            (None, Some("update")) => "Installed.".into(),
            (Some(v), _) => format!("Version {v}. Its instructions say how to update it."),
            (None, _) => "Switchboard can't install or update it there. Its instructions say how.".into(),
        }
    }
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
        assert!(slow.slow() && slow.line() == "Installed, but it didn't answer in time.", "{}", slow.line());
        let held = s(serde_json::json!({"state": "unknown", "why": "Run claude once."}));
        assert!(held.slow() && held.line() == "Run claude once." && held.action().is_none());
        let gone = s(serde_json::json!({"version": null, "action": "install", "command": "get it"}));
        assert!(!gone.slow() && gone.line().starts_with("Not installed"));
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
}
