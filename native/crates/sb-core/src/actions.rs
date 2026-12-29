//! What you can do with a chat, in the same order and words as the web app. The primary one comes first.

use serde::{Deserialize, Serialize};

use crate::model::{Band, Lamp, Replaced, Session, Snapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActionId {
    /// Open the chat's claude.ai link.
    Open,
    /// Open a running background chat in a terminal tab (desktop). Disabled, with the reason, for a chat that is
    /// open in a terminal on its machine.
    Terminal,
    /// Resume a stopped chat in the background, then open its terminal (desktop).
    ResumeOpen,
    /// Copy `claude attach <bg_id>` (waiting, background, no link).
    Attach,
    Fresh,
    /// Send the held message anyway.
    Pass,
    Resume,
    Continue,
    Handoff,
    Stop,
    Dismiss,
    /// Replaced rows: jump to the chat that replaced it.
    Newer,
    /// Replaced rows: open the old chat in Claude to archive it there.
    ArchiveInClaude,
    /// v2: Keep running (toggles): the reaper leaves this background chat alone.
    Keep,
    /// v2: "This continues...": pick the older chat this one carries on from.
    Link,
    /// v2: "Not the same topic": split this chat from the earlier ones in its history.
    Unlink,
    /// v2, replaced rows: "Not the same topic": put it back on the list as a chat of its own.
    Split,
    /// Give the chat a name of its own (the window opens a field for it; POST /api/action verb rename).
    Rename,
    /// A task a chat sent (run_on): from here on it is one of the person's own chats (POST /api/action verb adopt).
    Adopt,
    /// A copy of the chat with the same history, to try something another way (POST /api/action verb resume with
    /// fork). The chat itself stays as it is.
    Fork,
}

impl ActionId {
    /// The verb the server takes on POST /api/action, if this is one.
    pub fn verb(self) -> Option<&'static str> {
        match self {
            ActionId::Fresh => Some("fresh"),
            ActionId::Pass => Some("pass"),
            ActionId::Resume | ActionId::Fork => Some("resume"),
            ActionId::Handoff => Some("handoff"),
            ActionId::Stop => Some("stop"),
            ActionId::Dismiss => Some("dismiss"),
            ActionId::Keep => Some("keep"),
            ActionId::Link => Some("link"),
            ActionId::Unlink | ActionId::Split => Some("unlink"),
            _ => None,
        }
    }
    /// v2: the thread actions, which the menu sets apart under a rule.
    pub fn is_thread(self) -> bool {
        matches!(self, ActionId::Link | ActionId::Unlink | ActionId::Split)
    }
    /// Verbs the server runs as a job (followed with GET /api/job/server/<id>).
    pub fn is_job(self) -> bool {
        matches!(self, ActionId::Fresh | ActionId::Resume | ActionId::Handoff | ActionId::Fork)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: ActionId,
    pub title: String,
    pub note: String,
    pub primary: bool,
    pub danger: bool,
    pub disabled: bool,
    /// Icon name from the shared stroke set.
    pub icon: String,
    /// The key that runs it from the board ("Enter", "F", "R", "C"), if any.
    pub key: Option<String>,
    pub href: Option<String>,
}

fn a(id: ActionId, title: &str, note: &str, icon: &str) -> Action {
    Action {
        id,
        title: title.into(),
        note: note.into(),
        primary: false,
        danger: false,
        disabled: false,
        icon: icon.into(),
        key: None,
        href: None,
    }
}

fn can_move_any(s: &Session, snap: &Snapshot) -> bool {
    let has_feat = |m: &crate::model::Machine| m.features.iter().any(|f| f == crate::handover::MOVE_WHOLE);
    snap.machine(&s.machine).is_some_and(has_feat) && snap.other_machines(&s.machine).into_iter().any(has_feat)
}

/// An ACP or chat-page agent has no terminal, cache or saved notes, and nobody sees it start or stop: it opens as a
/// page with its messages (`Terminal` is the one way in, whether it runs or not), and Stop ends only its answer.
/// When the helper sends per-agent `agent_features` (#173, #170), each optional control follows that list.
fn for_acp(s: &Session, snap: &Snapshot, now: f64) -> Vec<Action> {
    let mut open = a(ActionId::Terminal, "Open chat", "Read it and write to it here", "reply");
    open.primary = true;
    open.key = Some("Enter".into());
    let mut items = if snap.agent_has(s, "transcript") == Some(false) { Vec::new() } else { vec![open] };
    if can_move_any(s, snap) && snap.agent_has(s, "continue").unwrap_or(true) {
        let mut cont =
            a(ActionId::Continue, "Continue on another computer", "Choose a summary or the whole chat", "cont");
        cont.key = Some("C".into());
        items.push(cont);
    }
    if matches!(s.lamp(now), Lamp::Run | Lamp::Stall | Lamp::Wait) && snap.agent_has(s, "stop").unwrap_or(true) {
        let mut stop = a(ActionId::Stop, "Stop", "Ends its answer. You can write to it again right away.", "stop");
        stop.danger = true;
        items.push(stop);
    }
    if snap.agent_has(s, "rename").unwrap_or(true) {
        let can_rename = snap.agent_has(s, "rename").unwrap_or_else(|| snap.can_rename(&s.machine));
        let mut rename = a(
            ActionId::Rename,
            "Rename chat",
            if can_rename {
                "Shows on every device"
            } else {
                "Update Switchboard on that computer to rename its chats"
            },
            "pencil",
        );
        rename.disabled = !can_rename;
        items.push(rename);
    }
    if snap.agent_has(s, "dismiss").unwrap_or(true) {
        items.push(a(ActionId::Dismiss, "Dismiss", "Hides it until it's used again", "dismiss"));
    }
    if snap.away.is_some() {
        away(&mut items);
    }
    items
}

pub fn for_session(s: &Session, snap: &Snapshot, now: f64) -> Vec<Action> {
    if s.is_acp() || (!s.is_claude() && !s.is_codex() && snap.agent_has(s, "terminal") == Some(false)) {
        return for_acp(s, snap, now);
    }
    let l = s.lamp(now);
    let bg = s.background();
    let alive = s.alive;
    let label = snap.label_of(&s.machine).unwrap_or_else(|| s.machine_label.clone());
    let recommend_fresh = s.recommend_fresh(now) && snap.agent_has(s, "fresh") != Some(false);
    let mut items = Vec::new();
    // A running background chat opens in a terminal tab: that is Enter and the primary button. Open in Claude stays,
    // as a secondary.
    let term = bg && alive;
    if term {
        let mut x = a(ActionId::Terminal, "Open terminal", "Type into it here. Closing the tab only detaches.", "term");
        x.primary = !recommend_fresh;
        x.key = Some("Enter".into());
        items.push(x);
    }
    if let Some(url) = &s.url {
        let mut x = a(ActionId::Open, "Open in Claude", "Pick up this session on this device", "out");
        x.primary = !recommend_fresh && alive && !term;
        x.key = (!term).then(|| "Enter".into());
        x.href = Some(url.clone());
        items.push(x);
    } else if let (true, true, Some(id)) = (s.asked() && !s.held, bg, &s.bg_id) {
        items.push(a(
            ActionId::Attach,
            "Copy the attach command",
            &format!("claude attach {id}, then run it on {label} to answer"),
            "copy",
        ));
    }
    if alive && !bg {
        let mut x = a(
            ActionId::Terminal,
            "Open terminal",
            &format!("It's open in a terminal on {label}. Only background chats open here."),
            "term",
        );
        x.disabled = true;
        items.push(x);
    }
    // The menu says what each choice costs, live: the agent's numbers for the cache as it is this second.
    let warm = s.cache_left(now) > 0;
    let kc = |n: f64| crate::fmt::k(n.max(0.0).round() as u64);
    let fresh_cost = s.cost.as_ref().map(|c| {
        if c.summary_ready {
            format!(", about {} (summary already written)", kc(c.fresh.total))
        } else {
            format!(", about {} (summary {} + new chat {})", kc(c.fresh.total), kc(c.fresh.summary), kc(c.fresh.first))
        }
    });
    let fresh_note = format!(
        "{}{}",
        if s.held {
            "New chat with your notes and the held message"
        } else {
            "New chat that starts from a summary of this one"
        },
        fresh_cost.unwrap_or_default()
    );
    let mut fresh = a(ActionId::Fresh, "Start fresh", &fresh_note, "fresh");
    fresh.primary = recommend_fresh;
    fresh.key = Some("F".into());
    items.push(fresh);
    if s.held {
        items.push(a(
            ActionId::Pass,
            "Send anyway",
            &format!("Re-reads {} once, then the guard leaves it alone", s.ctx_label()),
            "send",
        ));
    }
    let resume_note = if alive && !bg {
        format!("Already open in a terminal on {label}")
    } else {
        match s.cost.as_ref() {
            Some(c) if warm => format!("Re-opens the full chat, about {} while the cache is warm", kc(c.resume.warm)),
            Some(c) => format!("Re-opens the full chat, about {} because the cache is cold", kc(c.resume.cold)),
            None => format!(
                "Re-opens the full chat{}",
                if l == Lamp::Cold { format!(", re-reading {}", s.ctx_label()) } else { String::new() }
            ),
        }
    };
    if !alive {
        let mut x =
            a(ActionId::ResumeOpen, "Open chat", "Read it here. It starts when you say so, or write to it.", "term");
        x.primary = !recommend_fresh;
        items.push(x);
    }
    let mut resume = a(ActionId::Resume, "Start", &resume_note, "resume");
    resume.disabled = alive;
    resume.key = Some("R".into());
    items.push(resume);
    let can_fork = snap.can_fork_chat(s);
    let mut fork = a(
        ActionId::Fork,
        "Fork",
        if can_fork {
            "A copy with the same history. This chat stays as it is."
        } else {
            "Update Switchboard on that computer to fork its chats"
        },
        "copy",
    );
    fork.disabled = !can_fork;
    items.push(fork);
    let mut cont = a(ActionId::Continue, "Continue on another computer", "Writes a handoff and starts there", "cont");
    cont.key = Some("C".into());
    cont.disabled = snap.other_machines(&s.machine).is_empty();
    items.push(cont);
    items.push(a(
        ActionId::Handoff,
        if bg && alive { "Hand off and stop" } else { "Write a handoff" },
        if s.handoff {
            "A handoff exists; this writes a newer one if needed"
        } else {
            "Saves notes you can start from later"
        },
        "handoff",
    ));
    if s.can_keep() {
        let (title, note) = if s.keep {
            ("Kept running", "Switchboard leaves it running. Click to let it sleep when it's idle.")
        } else {
            ("Keep running", "Idle background chats sleep after a while. Click to keep this one running.")
        };
        items.push(a(ActionId::Keep, title, note, "pin"));
    }
    if bg && alive {
        let mut stop =
            a(ActionId::Stop, "Stop", "Stops the chat and keeps its history. Open it later to resume.", "stop");
        stop.danger = true;
        items.push(stop);
    }
    if s.is_sent() && snap.origins {
        items.push(a(
            ActionId::Adopt,
            "Move to my chats",
            "It joins your own chats in the columns and keeps running like them",
            "user",
        ));
    }
    items.push(a(
        ActionId::Dismiss,
        "Dismiss",
        if bg && alive {
            "Stops it and hides it from this list"
        } else if alive {
            "Hides it here. The terminal stays open."
        } else {
            "Hides it until it's used again"
        },
        "dismiss",
    ));
    // An older agent cannot keep a name (Snapshot::can_rename).
    let can_rename = snap.agent_has(s, "rename").unwrap_or_else(|| snap.can_rename(&s.machine));
    let mut rename = a(
        ActionId::Rename,
        "Rename chat",
        if can_rename {
            "Shows on every device, and in Claude Code's own list"
        } else {
            "Update Switchboard on that computer to rename its chats"
        },
        "pencil",
    );
    rename.disabled = !can_rename;
    items.push(rename);
    items.push(a(ActionId::Link, "This continues...", "Pick the older chat it carries on from", "link"));
    if s.history > 0 {
        let what =
            if s.history == 1 { "the earlier chat".to_string() } else { format!("the {} earlier chats", s.history) };
        items.push(a(
            ActionId::Unlink,
            "Not the same topic",
            &format!("Splits it from {what} in its history"),
            "unlink",
        ));
    }
    // Per-agent capabilities from the helper (#173). When the computer sends `agent_features`, use that list
    // instead of hard-coded Codex rules; fall back to the legacy Codex check only for older helpers.
    {
        use ActionId::*;
        let move_ok = can_move_any(s, snap);
        if let Some(has_fresh) = snap.agent_has(s, "fresh") {
            let cap = |f: &str| snap.agent_has(s, f).unwrap_or(false);
            items.retain(|x| match x.id {
                Terminal => cap("terminal"),
                ResumeOpen => cap("transcript"),
                Resume => cap("resume"),
                Rename => cap("rename"),
                Stop => cap("stop"),
                Dismiss => cap("dismiss") && (!bg || !alive || cap("stop")),
                Fresh => has_fresh,
                Handoff => cap("handoff"),
                Attach => cap("attach"),
                Keep => cap("keep"),
                Open => cap("remote_link"),
                Fork => cap("fork"),
                Continue => cap("continue") && move_ok,
                _ => true,
            });
        } else if s.is_codex() {
            // Legacy fallback for helpers older than #173 that do not send `agent_features`.
            items.retain(|x| match x.id {
                Fresh => snap.can_start_fresh(s),
                Handoff | Attach | Keep | Open => false,
                Continue => move_ok,
                _ => true,
            });
            if !snap.can_fork_chat(s) {
                items.retain(|x| x.id != Fork);
            }
        }
    }
    if snap.away.is_some() {
        away(&mut items);
    }
    if let Some(pi) = items.iter().position(|x| x.primary)
        && pi > 0
    {
        let p = items.remove(pi);
        items.insert(0, p);
    }
    items
}

/// What a chat's own computer does without the home computer: its terminal, and stop, dismiss, send anyway and
/// resume (sb-link standin.rs). Opening a link and copying a command need nobody.
pub fn works_away(id: ActionId) -> bool {
    use ActionId::*;
    matches!(id, Open | Terminal | ResumeOpen | Attach | Pass | Resume | Stop | Dismiss | Newer | ArchiveInClaude)
}

/// While the home computer is away: everything that needs it is off, with the one reason, and the first thing
/// that still works is the primary one.
fn away(items: &mut [Action]) {
    for x in items.iter_mut().filter(|x| !works_away(x.id)) {
        x.disabled = true;
        x.primary = false;
        x.key = None;
        x.note = crate::api::AWAY_REASON.into();
    }
    if !items.iter().any(|x| x.primary)
        && let Some(x) = items.iter_mut().find(|x| !x.disabled)
    {
        x.primary = true;
    }
}

pub fn for_replaced(r: &Replaced, snap: &Snapshot) -> Vec<Action> {
    let mut out = Vec::new();
    if let Some(newer) = r.newer_key().and_then(|k| snap.session(&k)) {
        let mut x = a(ActionId::Newer, "Open the newer session", &newer.title, "chev");
        x.primary = true;
        x.key = Some("Enter".into());
        out.push(x);
    }
    if let Some(url) = &r.url {
        let mut x = a(
            ActionId::ArchiveInClaude,
            "Archive it in Claude",
            "Opens the old chat in Claude; archive it there so only the new one shows",
            "out",
        );
        x.href = Some(url.clone());
        out.push(x);
    }
    let mut resume = a(
        ActionId::Resume,
        "Start",
        if r.alive { "It's still open on that computer" } else { "Re-opens this older chat, as it was" },
        "resume",
    );
    resume.disabled = r.alive;
    out.push(resume);
    out.push(a(
        ActionId::Dismiss,
        "Dismiss",
        if r.background() && r.alive { "Stops it and hides it from this list" } else { "Hides it from this list" },
        "dismiss",
    ));
    if r.can_split() {
        out.push(a(ActionId::Split, "Not the same topic", "Puts it back on the list as a chat of its own", "unlink"));
    }
    if snap.away.is_some() {
        away(&mut out);
    }
    out
}

/// The confirm dialog before Start fresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirm {
    pub title: String,
    pub body: String,
    pub ok: String,
    pub cancel: String,
}

pub fn fresh_confirm(s: &Session) -> Confirm {
    let cost = s.cost_line(crate::fmt::now_epoch()).map(|c| format!(" {c}")).unwrap_or_default();
    Confirm {
        title: format!("Start {} fresh?", s.topic),
        body: format!(
            "Writes a summary on {} and opens a new chat with your notes{}, so the next message doesn't re-read {}. The old chat moves to Replaced.{cost}",
            s.machine_label,
            if s.held { " and the held message" } else { "" },
            s.ctx_label()
        ),
        ok: "Start fresh".into(),
        cancel: "Cancel".into(),
    }
}

/// New session form constants, the same as the web app.
pub const MODES: [(&str, &str, &str); 3] = [
    ("normal", "Normal", "Your usual effort"),
    ("max", "Max effort", "Deepest reasoning on every turn"),
    ("ultracode", "UltraCode", "Multi-agent workflows for big builds"),
];
/// UltraCode runs on this model: the machine's helper starts it on no other (agent/sb.py). Where the machines'
/// Claude Code no longer offers it, UltraCode is not offered (ultra_model).
pub const ULTRA_MODEL: &str = "opus";

/// The model UltraCode runs on, or None when the machines' list (GET /api/models) no longer has it. Before the
/// list is read, the stand-in.
pub fn ultra_model(list: Option<&crate::api::ApiModels>) -> Option<&'static str> {
    match list {
        Some(l) if !l.models.is_empty() => l.models.iter().any(|m| m.id == ULTRA_MODEL).then_some(ULTRA_MODEL),
        _ => Some(ULTRA_MODEL),
    }
}

/// How an effort level reads: the usual ones by name, any other title-cased ("turbo" is "Turbo").
pub fn effort_word(e: &str) -> String {
    match e {
        "" => "Default".into(),
        "xhigh" => "Extra high".into(),
        "ultracode" => "UltraCode".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// The effort menu for model `model` ("" is Default, first): the levels the server says that model takes, else
/// every level its machines' models take, else `standin` (an older server, or nothing read yet). Max and UltraCode
/// are modes of their own on the New sheet: `modes_apart` leaves them out.
pub fn effort_choices(
    list: Option<&crate::api::ApiModels>,
    model: &str,
    standin: &[(&str, &str)],
    modes_apart: bool,
) -> Vec<(String, String)> {
    let row = list.and_then(|l| {
        l.models.iter().chain(&l.more).find(|m| !model.is_empty() && (m.id == model || m.version == model))
    });
    let levels: Vec<String> = match (row, list) {
        (Some(r), _) if !r.efforts.is_empty() => r.efforts.clone(),
        (_, Some(l)) if !l.efforts.is_empty() => l.efforts.clone(),
        _ => standin.iter().filter(|e| !e.0.is_empty()).map(|e| e.0.to_string()).collect(),
    };
    // lowest to highest where the level is a usual one; any other keeps its place after them
    const RANK: [&str; 8] = ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultracode"];
    let mut levels = levels;
    levels.sort_by_key(|e| RANK.iter().position(|r| r == e).unwrap_or(RANK.len()));
    let mut out = vec![(String::new(), "Default".to_string())];
    for e in levels {
        if modes_apart && (e == "max" || e == "ultracode") {
            continue;
        }
        if !out.iter().any(|x| x.0 == e) {
            out.push((e.clone(), effort_word(&e)));
        }
    }
    out
}

/// The model picker when the server has not said (an older one, or offline): the aliases every Claude Code takes.
/// Only a stand-in until GET /api/models answers.
pub const MODELS: [(&str, &str); 5] =
    [("", "Default"), ("fable", "Fable"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];

/// The model picker from GET /api/models: Default, then what the machines' Claude Code takes, each shown with the
/// newest version the chats ran on ("Opus 5.5") when there is one. Nothing from the server: the built-in list.
pub fn model_choices(list: Option<&[crate::api::ApiModel]>) -> Vec<(String, String)> {
    match list {
        Some(l) if !l.is_empty() => std::iter::once((String::new(), "Default".to_string()))
            .chain(l.iter().map(|m| {
                let shown = if !m.detail.is_empty() {
                    m.detail.clone()
                } else if !m.label.is_empty() {
                    m.label.clone()
                } else {
                    model_word(&m.id)
                };
                (m.id.clone(), shown)
            }))
            .collect(),
        _ => MODELS.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect(),
    }
}

/// One row of the model menu: `id` goes to --model ("" is Default), `name` is how it reads ("Fable 5.2"), `desc` the
/// catalog's line for it, `more` puts it under the menu's collapsed "More models", `version` the full id behind it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    pub desc: String,
    pub version: String,
    pub more: bool,
    /// What it's good and bad at, when there's a note for exactly this model.
    pub about: Option<crate::api::ApiModelAbout>,
    /// How hard it can think, the least first. Only for Antigravity (`handover::listed`): Claude's and Codex's come from
    /// `effort_choices`.
    pub efforts: Vec<String>,
}

/// The model menu from GET /api/models: Default, the main list with descriptions, then the older versions the
/// catalog offers (under "More models"). Nothing from the server: the built-in list.
pub fn model_menu(list: Option<&crate::api::ApiModels>) -> Vec<ModelChoice> {
    let main = model_choices(list.map(|l| l.models.as_slice()));
    let find = |id: &str| list.and_then(|l| l.models.iter().find(|m| m.id == id));
    let mut out: Vec<ModelChoice> = main
        .into_iter()
        .map(|(id, name)| {
            let m = find(&id);
            ModelChoice {
                desc: m.map(|m| m.description.clone()).unwrap_or_default(),
                version: m.map(|m| m.version.clone()).unwrap_or_default(),
                about: m.and_then(|m| m.about.clone()),
                id,
                name,
                more: false,
                efforts: Vec::new(),
            }
        })
        .collect();
    for m in list.map(|l| l.more.as_slice()).unwrap_or_default() {
        if m.id.is_empty() || out.iter().any(|c| c.id == m.id) {
            continue;
        }
        let name = if m.label.is_empty() { model_word(&m.id) } else { m.label.clone() };
        out.push(ModelChoice {
            id: m.id.clone(),
            name,
            desc: m.description.clone(),
            version: m.version.clone(),
            more: true,
            about: m.about.clone(),
            efforts: Vec::new(),
        });
    }
    out
}

/// How the menu's trigger names the model `cur`: its row, the row whose version it is, or its own words.
pub fn model_menu_name(menu: &[ModelChoice], cur: &str) -> String {
    menu.iter()
        .find(|c| c.id == cur)
        .or_else(|| menu.iter().find(|c| !cur.is_empty() && c.version == cur))
        .map(|c| c.name.clone())
        .unwrap_or_else(|| if cur.is_empty() { "Default".into() } else { model_word(cur) })
}

/// "Opus" for opus, "Opus 5.5" for claude-opus-5-5: a model as a chip says it.
pub fn model_word(v: &str) -> String {
    let cap = |s: &str| {
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    };
    let parts: Vec<&str> = v.trim_end_matches("[1m]").split('-').collect();
    if parts.len() >= 3
        && parts[0] == "claude"
        && let Ok(major) = parts[2].parse::<u32>()
    {
        let minor = parts.get(3).filter(|p| p.len() <= 2).and_then(|p| p.parse::<u32>().ok());
        return format!("{} {major}{}", cap(parts[1]), minor.map(|m| format!(".{m}")).unwrap_or_default());
    }
    cap(v)
}
pub const ULTRA_NOTE: &str =
    "Runs multi-agent workflows for big builds, on Opus at extra high effort. Uses the plan faster.";

/// A new folder name the server accepts: letters, numbers, spaces, dots, dashes, underscores, 1 to 64.
pub fn valid_folder_name(name: &str) -> bool {
    let n = name.chars().count();
    (1..=64).contains(&n) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._ -".contains(c))
}

/// The warning under UltraCode when the five-hour window is already busy.
pub fn ultra_warn(plan: &crate::model::Plan, now: f64) -> Option<String> {
    let five = plan.five_hour.unwrap_or(0.0).round() as i64;
    if five < 60 {
        return None;
    }
    let mut w = format!("The 5-hour window is at {five}%. Workflows stop if it fills mid-run.");
    if plan.five_live(now)
        && let Some(r) = plan.five_hour_reset
    {
        w.push_str(&format!(" It resets at {}.", crate::fmt::when(r, now)));
    }
    Some(w)
}

/// Resume or Start fresh: which one the inspector suggests now, and why, in plain words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pick {
    Resume,
    Fresh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggest {
    /// None while it is working: open the terminal to watch it instead.
    pub pick: Option<Pick>,
    pub why: String,
    /// What resuming costs: "Pays only for your new message while warm (12:40 left)" or "Your next message re-reads 213k".
    pub resume_cost: String,
    /// Both choices in full from the agent's cost model, for the cache as it is now: "Start fresh: about 91k
    /// (summary 79k + new chat 12k). Resume: about 290k, because the cache is cold..." None from an older agent.
    pub cost: Option<String>,
    /// "How is this estimated?": its inputs and ratios.
    pub how: Option<String>,
}

// Close to where Claude Code compacts a chat (nine tenths of the chat's own limit, compact::near), a fresh start is
// the better pick even when the chat is small enough to read.

pub fn suggest(s: &Session, now: f64) -> Suggest {
    let left = s.cache_left(now);
    let kk = s.ctx_label();
    let resume_cost = if left > 0 {
        format!(
            "The cache should last about {}. Resuming now can reduce how much the agent reads again.",
            crate::fmt::clock(left)
        )
    } else if s.ctx > 0 {
        format!("Your next message re-reads {kk}")
    } else {
        "Nothing to re-read yet".to_string()
    };
    let (pick, why) = match s.lamp(now) {
        _ if s.working(now) => (None, "It's working right now. Open the terminal to watch or steer it.".to_string()),
        // Codex chats only resume (no summary to start fresh from yet).
        _ if s.is_codex() && left > 0 => (
            Some(Pick::Resume),
            format!("The cache should last about {}. Resuming now may use less of your plan.", crate::fmt::mins(left)),
        ),
        _ if s.is_codex() => (Some(Pick::Resume), "Codex chats pick up where they left off.".to_string()),
        _ if s.held => (
            Some(Pick::Fresh),
            format!("It went cold at {kk}. Sending your held message would re-read all of it first."),
        ),
        _ if left > 0 => (
            Some(Pick::Resume),
            format!("The cache should last about {}. Resuming now may use less of your plan.", crate::fmt::mins(left)),
        ),
        _ if s.ctx >= crate::compact::near(s.limit()) => (
            Some(Pick::Fresh),
            format!(
                "This chat has {kk} tokens. Claude Code starts summarizing older messages at about {}.",
                crate::compact::k(s.limit())
            ),
        ),
        _ if s.ctx == 0 => (Some(Pick::Resume), "It has no history to re-read yet.".to_string()),
        _ => {
            // Cold: the cheaper one up front by the cost model, else by size band.
            // Since when: the server's cache end, never a guess. Not known: say it is quiet instead.
            let went = if s.cache_until > 0.0 && s.cache_until <= now {
                format!("It went cold {} ago", crate::fmt::sago(s.cache_until, now))
            } else {
                format!("It has been quiet {}", crate::fmt::sago(s.active, now))
            };
            let band = s.band();
            let pick = s.cost_pick(now).unwrap_or(if band == Band::Small { Pick::Resume } else { Pick::Fresh });
            let why = match (pick, band) {
                (_, Band::Small) => {
                    format!(
                        "This chat has {kk} tokens. Resuming should cost relatively little even though the cache has expired."
                    )
                }
                (Pick::Fresh, Band::Big) => format!("{went} and holds {kk}. Resuming re-reads all of it."),
                (Pick::Fresh, Band::Medium) => format!(
                    "{went}. Resuming reads {kk} tokens again. Start fresh is estimated to cost less if you don't need the full history."
                ),
                (Pick::Resume, _) => {
                    format!("{went}, but resuming its {kk} still costs less than writing a summary and starting over.")
                }
            };
            (Some(pick), why)
        }
    };
    let codex = s.is_codex();
    Suggest { pick, why, resume_cost, cost: s.cost_line(now).filter(|_| !codex), how: s.cost_how().filter(|_| !codex) }
}

#[cfg(test)]
mod live_models {
    use super::*;
    use crate::api::{ApiModel, ApiModels};

    fn row(id: &str, efforts: &[&str]) -> ApiModel {
        ApiModel { id: id.into(), efforts: efforts.iter().map(|e| e.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn efforts_follow_what_the_server_says() {
        let l = ApiModels {
            models: vec![row("opus", &["low", "high", "turbo", "max"]), row("haiku", &[])],
            more: vec![],
            efforts: vec!["low".into(), "high".into(), "turbo".into(), "max".into()],
            agent: None,
        };
        let words: Vec<String> = effort_choices(Some(&l), "opus", &[], true).into_iter().map(|e| e.1).collect();
        assert_eq!(words, ["Default", "Low", "High", "Turbo"]);
        let l2 = ApiModels { efforts: vec!["high".into(), "minimal".into(), "low".into()], ..Default::default() };
        let order: Vec<String> = effort_choices(Some(&l2), "", &[], false).into_iter().map(|e| e.0).collect();
        assert_eq!(order, ["", "minimal", "low", "high"]);
        // a model that says nothing gets every level the machines' models take
        assert_eq!(effort_choices(Some(&l), "haiku", &[], false).len(), 5);
        // before the server has said: the stand-in
        assert_eq!(effort_choices(None, "opus", &[("", "Default"), ("low", "Low")], false).len(), 2);
        assert_eq!(effort_word("xhigh"), "Extra high");
    }

    #[test]
    fn ultracode_needs_its_model_listed() {
        assert_eq!(ultra_model(None), Some("opus"));
        let l = ApiModels { models: vec![row("sonnet", &[])], ..Default::default() };
        assert_eq!(ultra_model(Some(&l)), None);
        let l = ApiModels { models: vec![row("opus", &[])], ..Default::default() };
        assert_eq!(ultra_model(Some(&l)), Some("opus"));
    }

    #[test]
    fn away_actions_keep_a_working_primary_and_drop_unavailable_shortcuts() {
        let mut items = [
            a(ActionId::Handoff, "Move", "", "move"),
            a(ActionId::Terminal, "Terminal", "", "terminal"),
            a(ActionId::Rename, "Rename", "", "edit"),
        ];
        items[0].primary = true;
        items[2].key = Some("R".into());
        away(&mut items);
        assert!(items[1].primary && !items[1].disabled);
        for i in [0, 2] {
            assert!(!items[i].primary && items[i].disabled && items[i].key.is_none());
            assert_eq!(items[i].note, crate::api::AWAY_REASON);
        }
    }

    #[test]
    fn actions_follow_per_agent_features_instead_of_hardcoded_codex_rules() {
        let raw: crate::api::ApiSessions = serde_json::from_value(serde_json::json!({
            "now": 1000.0,
            "machines": [{
                "name": "studio",
                "label": "Studio",
                "online": true,
                "features": ["codex", "codex_fork", "codex_fresh"],
                "agent_features": {
                    "codex": ["start", "resume", "fork", "fresh", "handoff", "stop", "dismiss", "rename", "terminal"]
                },
                "sessions": [{
                    "sid": "11111111-2222-3333-4444-555555555555",
                    "agent": "codex",
                    "kind": "background",
                    "status": "idle",
                    "title": "Build",
                    "folder": "app",
                    "active": 990.0
                }]
            }]
        }))
        .unwrap();
        let snap = crate::model::normalize(&raw, 1000.0);
        let s = snap.sessions()[0];
        let ids: Vec<ActionId> = for_session(s, &snap, 1000.0).into_iter().map(|a| a.id).collect();
        // Adapter advertises fresh, handoff, fork -> shown on Codex without hard-coded exceptions!
        assert!(ids.contains(&ActionId::Fresh));
        assert!(ids.contains(&ActionId::Handoff));
        assert!(ids.contains(&ActionId::Fork));
        // Adapter does NOT advertise remote_link or keep -> hidden cleanly
        assert!(!ids.contains(&ActionId::Open));
        assert!(!ids.contains(&ActionId::Keep));
    }

    #[test]
    fn explicit_empty_controls_override_machine_features() {
        let raw: crate::api::ApiSessions = serde_json::from_value(serde_json::json!({
            "now": 1000.0, "machines": [{"name":"desk", "label":"Desk", "online":true,
            "features":["rename","fork"], "agent_features":{"claude":[], "codex":[]},
            "sessions":[{"sid":"a","agent":"","kind":"background","status":"busy","active":999.0},
                        {"sid":"b","agent":"codex","kind":"background","status":"idle","active":990.0}]}]
        }))
        .unwrap();
        let snap = crate::model::normalize(&raw, 1000.0);
        assert_eq!(snap.sessions().len(), 2);
        for s in snap.sessions() {
            assert!(!snap.can_rename_key(&s.key));
            assert!(for_session(s, &snap, 1000.0).iter().all(|a| a.id == ActionId::Link));
        }
    }

    #[test]
    fn new_unknown_agent_follows_agent_features_without_special_cases() {
        let raw: crate::api::ApiSessions = serde_json::from_value(serde_json::json!({
            "now": 1000.0,
            "machines": [{
                "name": "studio",
                "label": "Studio",
                "online": true,
                "features": ["move_whole"],
                "agent_features": {
                    "quill": ["start", "resume", "stop", "dismiss", "rename", "transcript"]
                },
                "sessions": [{
                    "sid": "11111111-2222-3333-4444-555555555556",
                    "agent": "quill",
                    "kind": "background",
                    "status": "busy",
                    "title": "Quill task",
                    "folder": "app",
                    "active": 995.0
                }]
            }, {
                "name": "laptop",
                "label": "Laptop",
                "online": true,
                "features": ["move_whole"],
                "sessions": []
            }]
        }))
        .unwrap();
        let snap = crate::model::normalize(&raw, 1000.0);
        let s = snap.sessions()[0];
        let acts = for_session(s, &snap, 1000.0);
        let ids: Vec<ActionId> = acts.iter().map(|a| a.id).collect();
        assert_eq!(acts[0].title, "Open chat", "new non-terminal agent opens as chat page");
        assert!(ids.contains(&ActionId::Stop));
        assert!(ids.contains(&ActionId::Rename));
        assert!(ids.contains(&ActionId::Dismiss));
        assert!(!ids.contains(&ActionId::Continue), "quill did not advertise continue");
        assert!(!ids.contains(&ActionId::Fresh));
        assert!(!ids.contains(&ActionId::Handoff));
    }
}
