//! The flags drawer (the web app's, 1491dec): what a chat runs with ("Active now"), what can change ("Can add": model,
//! effort, permissions, Claude in Chrome, extra folders, other flags) and the changes waiting ("Pending").
//! Model, effort, plan mode (on) and folders change live: they are typed into the chat (/model, /effort, /add-dir,
//! /plan). Leaving plan mode is a permissions change like any other.
//! Anything else relaunches the chat with `--resume` through POST /api/relaunch, after a notice, and the subagent
//! safety check ("busy": wait for its work, or go now) the rest of the app uses. Opened from a card's flag button, the
//! inspector, the right-click menu and the terminal's bar.

use std::time::Duration;

use gpui::{
    AnimationExt, AnyElement, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
    relative,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::api::{ApiFlagsPlan, ApiFlagsView};

use crate::theme::{NUM, Theme};
use crate::ui;
use crate::view::{BoardView, Ctx};

/// Only a stand-in until the server says what the chat's model takes (actions::effort_choices).
pub const EFFORTS: [(&str, &str); 6] = [
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra high"),
    ("max", "Max"),
    ("ultracode", "UltraCode"),
];
pub const PERMS: [(&str, &str); 6] = [
    ("default", "Asks first"),
    ("acceptEdits", "Accept edits"),
    ("plan", "Plan"),
    ("auto", "Auto"),
    ("bypassPermissions", "Bypass"),
    ("dontAsk", "Never asks"),
];
/// The drawer's width; the corner's jobs and toasts sit just left of it.
pub const FLAGS_W: f32 = 460.;

/// Never removable from the drawer: the model, effort and permissions always have a value; Remote Control is Switchboard's.
const FIXED: [&str; 4] = ["--model", "--effort", "--permission-mode", "--remote-control"];

/// A row with no remove button: one of the fixed four, or one the server marks locked (a worktree is made once,
/// when the chat starts, and a relaunch runs inside it).
pub fn row_fixed(x: &sb_core::api::ApiFlagItem) -> bool {
    FIXED.contains(&x.name.as_str()) || x.how == "locked"
}

/// The permission modes the drawer's list offers. Plan has its own chip (turning it on is typed into the chat),
/// unless the chat is in plan mode now: leaving it is a relaunch, so then Plan sits in the list as what is picked.
pub fn perm_choices(now: &str) -> Vec<(&'static str, &'static str)> {
    PERMS.iter().copied().filter(|(k, _)| *k != "plan" || now == "plan").collect()
}

/// The lines under "Changes live" and "Needs a relaunch", for a chat in that state.
pub fn group_notes(kind: Option<&str>, status: Option<&str>) -> (&'static str, &'static str) {
    if status == Some("stopped") {
        return (
            "Typed straight into a running chat. This one is asleep, so they go in when it wakes up.",
            "Claude Code reads these when it starts, so the chat wakes up with them and carries on with its history.",
        );
    }
    if kind == Some("interactive") {
        // open in a terminal Switchboard does not own: nothing can be typed into it from here
        return (
            "This chat is open in a terminal of its own, so Switchboard can't type into it. You get one command \
             to run there instead.",
            "Claude Code reads these when it starts. You get the command that resumes the chat with them.",
        );
    }
    (
        "Typed straight into the chat (/model, /effort, /fast, /output-style, /add-dir, /plan). No restart.",
        "Claude Code reads these when it starts, so the chat relaunches with --resume and carries on with its history.",
    )
}
const DIRS_MAX: usize = 8;

/// What the user wants the chat to run with, as POST /api/flags takes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub perm: String,
    pub chrome: bool,
    /// Computer use for the chat's folder (Claude Code's built-in computer-use server; Macs only).
    pub computer: bool,
    pub dirs: Vec<String>,
    /// Fast mode and the output style (live: /fast, /output-style), and the agent (a relaunch).
    pub fast: bool,
    pub style: String,
    pub agent: String,
    pub extra: Vec<Vec<String>>,
    pub other: String,
}

impl Want {
    pub fn of(v: &ApiFlagsView) -> Want {
        let mut w = Want { perm: "default".into(), ..Default::default() };
        for x in &v.active {
            match x.name.as_str() {
                "--model" => w.model = x.value.clone(),
                "--effort" => w.effort = x.value.clone(),
                "--permission-mode" => {
                    w.perm = if x.value.as_deref() == Some("manual") {
                        "default".into()
                    } else {
                        x.value.clone().unwrap_or_else(|| "default".into())
                    }
                }
                "--chrome" => w.chrome = true,
                "--computer-use" => w.computer = true,
                "--add-dir" => w.dirs.extend(x.value.clone()),
                "--fast-mode" => w.fast = true,
                "--output-style" => w.style = x.value.clone().unwrap_or_default(),
                "--agent" => w.agent = x.value.clone().unwrap_or_default(),
                "--remote-control" => {}
                _ if x.how == "locked" => {} // shown, never the user's to change (and never sent back)
                n => w.extra.push(std::iter::once(n.to_string()).chain(x.value.clone()).collect()),
            }
        }
        w
    }

    pub fn body(&self) -> serde_json::Value {
        let mut flags: Vec<serde_json::Value> = self.dirs.iter().map(|d| serde_json::json!(["--add-dir", d])).collect();
        if self.fast {
            flags.push(serde_json::json!(["--fast-mode"]));
        }
        if !self.style.is_empty() {
            flags.push(serde_json::json!(["--output-style", self.style]));
        }
        if !self.agent.is_empty() {
            flags.push(serde_json::json!(["--agent", self.agent]));
        }
        flags.extend(self.extra.iter().map(|f| serde_json::json!(f)));
        serde_json::json!({"model": self.model, "effort": self.effort, "perm": self.perm, "chrome": self.chrome, "computer": self.computer, "other": self.other.trim(), "flags": flags})
    }

    fn toggle_active(&mut self, name: &str, value: Option<&str>) {
        let kept = self.keeps(name, value);
        match name {
            "--chrome" => self.chrome = !kept,
            "--computer-use" => self.computer = !kept,
            "--fast-mode" => self.fast = !kept,
            "--output-style" => self.style = if kept { String::new() } else { value.unwrap_or_default().into() },
            "--agent" => self.agent = if kept { String::new() } else { value.unwrap_or_default().into() },
            "--add-dir" => {
                let dir = value.unwrap_or_default();
                if kept { self.dirs.retain(|d| d != dir) } else { self.dirs.push(dir.into()) }
            }
            _ if kept => self.extra.retain(|f| !(f[0] == name && f.get(1).map(String::as_str) == value)),
            _ => self.extra.push(std::iter::once(name.to_string()).chain(value.map(str::to_string)).collect()),
        }
    }

    /// Is this "Active now" row still in what the user wants?
    pub fn keeps(&self, name: &str, value: Option<&str>) -> bool {
        match name {
            "--chrome" => self.chrome,
            "--computer-use" => self.computer,
            "--fast-mode" => self.fast,
            "--output-style" => value.is_some_and(|v| v == self.style),
            "--agent" => value.is_some_and(|v| v == self.agent),
            "--add-dir" => value.is_some_and(|v| self.dirs.iter().any(|d| d == v)),
            n if FIXED.contains(&n) => true,
            n => self.extra.iter().any(|f| f[0] == n && f.get(1).map(String::as_str) == value),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Load,
    Edit,
    /// "Relaunch with these flags?"
    Confirm,
    /// Sent; the job runs in the corner and any terminal on it reconnects.
    Sent,
    /// Open in a terminal Switchboard does not own: the command to run there.
    Cmd {
        cmd: String,
        err: String,
    },
    /// Typed into the chat.
    Applied(Vec<String>),
    /// Waiting for the reply to end before typing.
    WaitLive,
    Error(String),
}

fn next_request() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, PartialEq)]
enum LiveStep {
    Wait,
    Attach,
    Type,
    Stop,
}

fn live_step(view: Option<&ApiFlagsView>, ready: bool, opening: Option<i32>, attempt: i32) -> LiveStep {
    let Some(view) = view.filter(|v| v.running) else { return LiveStep::Stop };
    match view.status.as_deref() {
        Some("idle") if ready => LiveStep::Type,
        _ if attempt >= 299 => LiveStep::Stop,
        Some("busy" | "waiting") => LiveStep::Wait,
        Some("idle") => match opening {
            None => LiveStep::Attach,
            Some(start) if attempt - start < 50 => LiveStep::Wait,
            _ => LiveStep::Stop,
        },
        _ => LiveStep::Stop,
    }
}

pub struct Drawer {
    _inputs: Vec<gpui::Subscription>,
    home: String,
    pub key: String,
    pub machine: String,
    pub sid: String,
    pub title: String,
    pub label: String,
    pub view: Option<ApiFlagsView>,
    pub want: Want,
    pub plan: Option<ApiFlagsPlan>,
    pub plan_err: Option<String>,
    pub stage: Stage,
    pub seq: u64,
    pub adding: bool,
    /// Other flags, and a folder being added. Made on the first frame (they need the window).
    pub other: Option<Entity<InputState>>,
    pub dir: Option<Entity<InputState>>,
    /// The computer's saved agents and output styles, for the pickers (None until read, or from an older helper).
    pub named: Option<sb_core::api::ApiMcp>,
}

impl Drawer {
    fn check_home(&mut self, home: String) -> bool {
        if self.home == home {
            return true;
        }
        self.invalidate();
        self.stage = Stage::Error("The home computer changed. Reopen chat options.".into());
        false
    }

    fn invalidate(&mut self) {
        self.seq = next_request();
        self.plan = None;
        self.plan_err = None;
        self.stage = Stage::Edit;
    }
}

/// The drawer holds changes that were not applied (`was`: what the chat runs with, as the drawer opened with it):
/// closing it would lose them.
fn unsaved(stage: &Stage, want: &Want, was: Option<&Want>) -> bool {
    matches!(stage, Stage::Edit | Stage::Confirm | Stage::WaitLive | Stage::Error(_))
        && was.is_some_and(|w| Want { other: want.other.trim().into(), ..want.clone() } != *w)
}

/// Esc on the drawer: with changes not applied it only says "Press Esc again", unless it said so within the last
/// two seconds (as Cmd+W does before it closes Switchboard).
fn discard_asks_again(unsaved: bool, hinted: Option<f64>, now: f64) -> bool {
    unsaved && !hinted.is_some_and(|at| now >= at && now - at <= crate::view::CLOSE_AGAIN_SECS)
}

/// The drawer still waits to type into chat `key`: it was not closed or switched to another chat meanwhile.
fn still_waits(d: Option<&Drawer>, key: &str) -> bool {
    d.is_some_and(|d| d.key == key && d.stage == Stage::WaitLive)
}

impl BoardView {
    /// Opens the drawer for a chat and reads what it runs with.
    pub fn open_flags(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(s) = self.app.read(cx).snap.session(&key) else { return };
        if let Some(who) = s.acp() {
            self.menu = None;
            self.app.update(cx, |a, cx| {
                a.toast(format!("{} chats have no options to change here", who.name()), None, false, cx)
            });
            return cx.notify();
        }
        if s.is_codex() {
            // The drawer changes Claude Code's flags; a Codex chat takes none of them.
            self.menu = None;
            self.app.update(cx, |a, cx| {
                a.toast(
                    "Codex chats keep their options",
                    Some("Change the model or approvals in the chat with /model or /permissions.".into()),
                    false,
                    cx,
                )
            });
            cx.notify();
            return;
        }
        self.menu = None;
        self.flags_hint = None;
        self.flags = Some(Drawer {
            _inputs: Vec::new(),
            home: self.app.read(cx).chat_home(),
            key: key.clone(),
            machine: s.machine.clone(),
            sid: s.sid.clone(),
            title: s.topic.clone(),
            label: s.machine_label.clone(),
            view: None,
            want: Want::default(),
            plan: None,
            plan_err: None,
            stage: Stage::Load,
            seq: next_request(),
            adding: false,
            other: None,
            dir: None,
            named: None,
        });
        self.flags_load(false, cx);
        let has_mcp =
            self.app.read(cx).snap.machine(&s_machine(&key)).is_some_and(|m| m.features.iter().any(|f| f == "mcp"));
        if has_mcp {
            let core = self.app.read(cx).core.clone();
            let (m, k2) = (s_machine(&key), key.clone());
            cx.spawn(async move |this, cx| {
                let res = cx.background_executor().spawn(async move { core.machine_mcp(&m) }).await;
                let _ = this.update(cx, |v, cx| {
                    if let (Ok(r), Some(d)) = (res, v.flags.as_mut().filter(|d| d.key == k2)) {
                        d.named = Some(r);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Esc, or a click beside the drawer: it closes, but changes that were not applied are not lost to one stray
    /// key. The first press says so; a second one within two seconds discards them.
    pub fn flags_dismiss(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.flags else { return };
        let now = crate::state::AppState::now();
        let pending = unsaved(&d.stage, &d.want, d.view.as_ref().map(Want::of).as_ref());
        if !discard_asks_again(pending, self.flags_hint, now) {
            self.flags = None;
            self.flags_hint = None;
            return cx.notify();
        }
        if let Some(d) = self.flags.as_mut().filter(|d| d.stage == Stage::WaitLive) {
            d.stage = Stage::Edit;
        }
        self.flags_hint = Some(now);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs_f64(crate::view::CLOSE_AGAIN_SECS)).await;
            let _ = this.update(cx, |v, cx| {
                if v.flags_hint == Some(now) {
                    v.flags_hint = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn flags_load(&mut self, quiet: bool, cx: &mut Context<Self>) {
        let Some(d) = &self.flags else { return };
        let (m, sid, seq) = (d.machine.clone(), d.sid.clone(), d.seq);
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.flags_view(&m, &sid) }).await;
            let _ = this.update(cx, |v, cx| {
                let Some(d) = v.flags.as_mut().filter(|d| d.seq == seq) else { return };
                match res {
                    Ok(view) => {
                        let keep =
                            quiet && d.stage == Stage::Edit && d.plan.as_ref().is_some_and(|p| !p.changes.is_empty());
                        if !keep {
                            d.want = Want::of(&view);
                            d.plan = None;
                            d.stage = Stage::Edit;
                        }
                        d.view = Some(view);
                    }
                    Err(e) if !quiet => d.stage = Stage::Error(e.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks the server what the wanted set changes (300 ms after typing in Other flags).
    fn flags_replan(&mut self, soon: bool, cx: &mut Context<Self>) {
        self.flags_hint = None;
        let Some(d) = self.flags.as_mut() else { return };
        if !d.check_home(self.app.read(cx).chat_home()) {
            cx.notify();
            return;
        }
        d.invalidate();
        let seq = d.seq;
        let (m, sid, want) = (d.machine.clone(), d.sid.clone(), d.want.body());
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            if soon {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                if this.update(cx, |v, _| v.flags.as_ref().map(|d| d.seq) != Some(seq)).unwrap_or(true) {
                    return;
                }
            }
            let res = cx.background_executor().spawn(async move { core.flags_plan(&m, &sid, &want) }).await;
            let _ = this.update(cx, |v, cx| {
                let Some(d) = v.flags.as_mut().filter(|d| d.seq == seq) else { return };
                match res {
                    Ok(p) => {
                        d.plan = Some(p);
                        d.plan_err = None;
                    }
                    Err(e) => {
                        d.plan = None;
                        d.plan_err = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn flags_pick(&mut self, f: impl FnOnce(&mut Want), cx: &mut Context<Self>) {
        if let Some(d) = self.flags.as_mut() {
            f(&mut d.want);
            d.stage = Stage::Edit;
        }
        self.flags_replan(false, cx);
        cx.notify();
    }

    pub fn flags_relaunching(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(d) = self.flags.as_mut().filter(|d| d.key == key) {
            d.stage = Stage::Sent;
            cx.notify();
        }
    }

    pub fn flags_need_terminal(&mut self, key: &str, cmd: String, err: String, cx: &mut Context<Self>) {
        if let Some(d) = self.flags.as_mut().filter(|d| d.key == key) {
            d.stage = Stage::Cmd { cmd, err };
            cx.notify();
        }
    }

    fn flags_restart(&mut self, seq: u64, stage: Stage, cx: &mut Context<Self>) {
        let Some(d) = self.flags.as_mut().filter(|d| d.seq == seq && d.stage == stage) else { return };
        if !d.check_home(self.app.read(cx).chat_home()) {
            cx.notify();
            return;
        }
        let Some(plan) = &d.plan else { return };
        let (key, body) = (d.key.clone(), plan.body.clone());
        d.seq = next_request();
        self.app.update(cx, |s, cx| s.relaunch(&key, body, None, cx));
    }

    /// Live changes: typed into the chat's open terminal tab (opened first if needed). Mid-reply, they wait.
    fn flags_apply(&mut self, seq: u64, cx: &mut Context<Self>) {
        let Some(d) = self.flags.as_mut().filter(|d| d.seq == seq && d.stage == Stage::Edit) else { return };
        if !d.check_home(self.app.read(cx).chat_home()) {
            cx.notify();
            return;
        }
        let Some(cmds) = d.plan.as_ref().map(|p| p.cmds.clone()).filter(|c| !c.is_empty()) else { return };
        let (key, m, sid) = (d.key.clone(), d.machine.clone(), d.sid.clone());
        let core = self.app.read(cx).core.clone();
        let home = d.home.clone();
        d.seq = next_request();
        let seq = d.seq;
        d.stage = Stage::WaitLive;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut opening = None;
            for attempt in 0..300 {
                if attempt > 0 {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                }
                let active = |v: &BoardView| {
                    still_waits(v.flags.as_ref(), &key) && v.flags.as_ref().is_some_and(|d| d.seq == seq)
                };
                if !this.update(cx, |v, _| active(v)).unwrap_or(false) {
                    return;
                }
                let (c, machine, chat) = (core.clone(), m.clone(), sid.clone());
                let result = cx.background_executor().spawn(async move { c.flags_view(&machine, &chat) }).await;
                let stop = this.update(cx, |v, cx| {
                    if !active(v) {
                        return true;
                    }
                    let app = v.app.read(cx);
                    let same = std::sync::Arc::ptr_eq(&app.core, &core) && app.chat_home() == home;
                    let view = result.as_ref().ok().filter(|_| same);
                    let tab = v.tab_for(&key, cx).and_then(|i| v.tabs.get(i)).cloned();
                    let ready = tab.as_ref().is_some_and(|t| t.read(cx).ready());
                    // After attaching, check the chat again. Back still cancels until we actually type.
                    match live_step(view, ready, opening, attempt) {
                        LiveStep::Type => {
                            if let Some(tab) = tab {
                                tab.update(cx, |t, cx| t.type_cmds(cmds.clone(), cx));
                                v.flags_sent(seq, cmds.clone(), cx);
                                return true;
                            }
                        }
                        LiveStep::Attach => {
                            v.open_terminal(key.clone(), false, cx);
                            opening = Some(attempt);
                            if v.tab_for(&key, cx).is_some() {
                                return false;
                            }
                        }
                        LiveStep::Wait if opening.is_none() || tab.is_some() => return false,
                        _ => {}
                    }
                    if let Some(d) = v.flags.as_mut() {
                        d.stage = Stage::Error("Couldn't confirm the chat was ready. No commands were sent.".into());
                    }
                    cx.notify();
                    true
                });
                if stop.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    fn flags_sent(&mut self, seq: u64, cmds: Vec<String>, cx: &mut Context<Self>) {
        if let Some(d) = self.flags.as_mut() {
            d.stage = Stage::Applied(cmds);
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |v, cx| {
                if v.flags.as_ref().is_some_and(|d| d.seq == seq && matches!(d.stage, Stage::Applied(_))) {
                    v.flags_load(false, cx);
                }
            });
        })
        .detach();
    }

    /// The drawer, when open: over the board or the terminal, on the right, below the header.
    pub fn flags_layer(&mut self, c: &Ctx, _w: f32, _h: f32) -> Option<AnyElement> {
        let d = self.flags.as_ref()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, c.cx.listener(|this, _, _, cx| this.flags_dismiss(cx)))
                .child(
                    div()
                        .id("flags-drawer")
                        .absolute()
                        .top(px(ui::header() + 8.))
                        .right(px(12.))
                        .bottom(px(ui::FOOTER + 8.))
                        .w(px(FLAGS_W))
                        .rounded(px(ui::R_SHEET))
                        .border_1()
                        .border_color(c.t.line2)
                        .bg(c.t.panel)
                        .shadow(c.t.drop())
                        .overflow_hidden()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .child(self.flags_body(c, d))
                        .map(|drawer| {
                            if crate::acct_ui::reduce_motion() {
                                return drawer.into_any_element();
                            }
                            drawer
                                .with_animation(
                                    "flags-in",
                                    gpui::Animation::new(ui::FADE).with_easing(gpui::ease_out_quint()),
                                    |e, k| e.opacity(k).mr(px(-24. * (1. - k))),
                                )
                                .into_any_element()
                        }),
                )
                .into_any_element(),
        )
    }

    /// Makes the drawer's text fields on the first frame it shows.
    pub fn flags_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.flags.as_mut() else { return };
        if d.other.is_some() {
            return;
        }
        let other = cx.new(|cx| InputState::new(window, cx).placeholder("--verbose"));
        let dir = cx.new(|cx| InputState::new(window, cx).placeholder("Folder in the Claude folder"));
        let s1 = cx.subscribe_in(&other, window, |this, inp, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                let v = inp.read(cx).value().to_string();
                if let Some(d) = this.flags.as_mut() {
                    d.want.other = v;
                }
                this.flags_replan(true, cx);
            }
        });
        let s2 = cx.subscribe_in(&dir, window, |this, inp, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let v = inp.read(cx).value().to_string();
                inp.update(cx, |i, cx| i.set_value("", window, cx));
                this.flags_add_dir(v, cx);
            }
        });
        d._inputs = vec![s1, s2];
        d.other = Some(other);
        d.dir = Some(dir);
    }

    fn flags_add_dir(&mut self, v: String, cx: &mut Context<Self>) {
        // A folder under the Claude folder, with "/" between its parts even when typed the Windows way ("app\src").
        let dir = v.trim().replace('\\', "/");
        let dir = dir.trim_start_matches("./").trim_start_matches('/').trim_end_matches('/').to_string();
        if let Some(d) = self.flags.as_mut() {
            d.adding = false;
        }
        self.flags_pick(
            move |w| {
                if !dir.is_empty() && !w.dirs.contains(&dir) && w.dirs.len() < DIRS_MAX {
                    w.dirs.push(dir);
                }
            },
            cx,
        );
    }

    fn flags_body(&self, c: &Ctx, d: &Drawer) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let head = div()
            .flex_none()
            .px(px(20.))
            .pt(px(16.))
            .pb(px(12.))
            .flex()
            .items_start()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(crate::ui::font(17.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink)
                            .child("Flags"),
                    )
                    .child(
                        ui::wrap(format!("{} on {}", d.title, d.label))
                            .text_size(crate::ui::font(13.))
                            .text_color(t.dim),
                    )
                    .children(
                        d.view
                            .as_ref()
                            .filter(|v| !v.summary.is_empty())
                            .map(|v| ui::wrap(v.summary.clone()).text_size(crate::ui::font(12.)).text_color(t.faint)),
                    ),
            )
            .child(ui::icon_btn(&t, "flags-x", "x", 28.).aria_label("Close flags").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.flags_dismiss(cx);
                },
            )));
        let Some(v) = d.view.as_ref() else {
            let body = match &d.stage {
                Stage::Error(e) => div()
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(ui::wrap(e.clone()).text_size(crate::ui::font(13.)).text_color(t.bad))
                    .child(
                        ui::line_btn(&t, "fl-retry", 30.).aria_label("Reload flags").child("Reload flags").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                if let Some(d) = this.flags.as_mut() {
                                    d.stage = Stage::Load;
                                }
                                this.flags_load(false, cx);
                            }),
                        ),
                    ),
                _ => ui::loading(&t, "fl-load", "Reading what it runs with").p(px(20.)),
            };
            return div().size_full().flex().flex_col().child(head).child(body).into_any_element();
        };
        let w = &d.want;
        let section = |title: &str, n: Option<usize>| {
            div()
                .mt(px(14.))
                .mb(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(crate::ui::font(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.dim)
                .child(title.to_string())
                .children(n.map(|n| div().text_color(t.faint).child(n.to_string())))
        };
        let tag = |how: &str| {
            let (text, col) = match how {
                "live" => ("Live", t.warm),
                "key" => ("Shift+Tab", t.warm),
                "locked" => ("Kept on", t.faint),
                "start" => ("Set at start", t.faint),
                _ => ("Relaunch", t.cold),
            };
            div()
                .flex_none()
                .px(px(7.))
                .h(crate::ui::font(20.))
                .flex()
                .items_center()
                .rounded(px(ui::R_CHIP))
                .bg(col.alpha(0.12))
                .text_size(crate::ui::font(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(col)
                .child(text)
        };
        // Active now: what, its value, how it changes, and remove (or keep it, once removed).
        let mut active = div().flex().flex_col();
        for (i, x) in v.active.iter().enumerate() {
            let fixed = row_fixed(x);
            let kept = fixed || w.keeps(&x.name, x.value.as_deref());
            let (name, val) = (x.name.clone(), x.value.clone());
            active = active.child(
                div()
                    .min_h(crate::ui::font(36.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(t.line)
                    .when(!kept, |d| d.opacity(0.5))
                    .child(
                        div()
                            .w(px(120.))
                            .flex_none()
                            .text_size(crate::ui::font(13.))
                            .text_color(t.ink2)
                            .child(x.label.clone()),
                    )
                    .child(
                        ui::wrap(x.text.clone())
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink),
                    )
                    .child(tag(if x.how == "locked" && x.name != "--remote-control" { "start" } else { &x.how }))
                    .child(if fixed {
                        div().w(px(26.)).into_any_element()
                    } else {
                        ui::icon_btn(&t, SharedString::from(format!("fl-rm-{i}")), if kept { "x" } else { "undo" }, 26.)
                            .aria_label(format!("{} {}", if kept { "Remove" } else { "Restore" }, x.label))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.flags_pick(|w| w.toggle_active(&name, val.as_deref()), cx)
                            }))
                            .into_any_element()
                    }),
            );
        }
        // The models the machines take (GET /api/models, or the built-in list), six efforts and five permission
        // modes: dropdowns. The model menu has no Default: a running chat has a model.
        let menu: Vec<_> = self.app.read(cx).model_menu().into_iter().filter(|c| !c.id.is_empty()).collect();
        let models = ui::model_pick(
            &t,
            cx,
            "fl-model",
            self.drop.is_open("fl-model"),
            self.drop.more,
            &self.drop.scroll,
            &menu,
            w.model.as_deref().unwrap_or(""),
            None,
            |v| &mut v.drop,
            |v, k, cx| v.flags_pick(move |w| w.model = Some(k), cx),
        );
        let orow = |label: &str, ctl: AnyElement| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .py(px(4.))
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .pt(px(5.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.dim)
                        .child(label.to_string()),
                )
                .child(div().flex_1().min_w_0().child(ctl))
        };
        let mut dirs = div().flex().flex_wrap().items_center().gap(px(5.));
        for dd in &w.dirs {
            let d2 = dd.clone();
            dirs = dirs.child(
                chip(&t, SharedString::from(format!("fl-dir-{dd}")), true, dd)
                    .child(ui::icon("x", 11., t.dim))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let d2 = d2.clone();
                        this.flags_pick(move |w| w.dirs.retain(|x| *x != d2), cx)
                    })),
            );
        }
        if d.adding {
            if let Some(inp) = &d.dir {
                dirs = dirs.child(field(&t, inp, 200.));
            }
        } else if w.dirs.len() < DIRS_MAX {
            dirs =
                dirs.child(chip(&t, "fl-adddir", false, "Add a folder").child(ui::icon("plus", 11., t.dim)).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        if let Some(d) = this.flags.as_mut() {
                            d.adding = true;
                            if let Some(i) = &d.dir {
                                i.update(cx, |i, cx| i.focus(window, cx));
                            }
                        }
                        cx.notify();
                    }),
                ));
        }
        // Two groups, so what changes live and what relaunches the chat can never be mistaken for each other.
        let notes = group_notes(v.kind.as_deref(), v.status.as_deref());
        let group = |live: bool, title: &str, sub: &str, rows: gpui::Div| {
            let col = if live { t.warm } else { t.cold };
            div()
                .mt(px(10.))
                .p(px(ui::PAD_CARD))
                .rounded(px(ui::R_CARD))
                .bg(col.alpha(if t.dark { 0.09 } else { 0.06 }))
                .shadow(vec![Theme::ring(col.alpha(0.28))])
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::icon(if live { "bolt" } else { "relaunch" }, 15., col))
                        .child(
                            ui::wrap(title.to_string())
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::ui::font(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.ink),
                        )
                        .child(tag(if live { "live" } else { "relaunch" })),
                )
                .child(
                    ui::wrap(sub.to_string())
                        .mb(px(6.))
                        .text_size(crate::ui::font(12.))
                        .line_height(relative(1.45))
                        .text_color(t.dim),
                )
                .child(rows)
        };
        let orig_perm = Want::of(v).perm;
        let plan_on = w.perm == "plan";
        let plan_chip =
            chip(&t, "fl-plan", plan_on, "Plan mode").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let back = if orig_perm == "plan" { "default".to_string() } else { orig_perm.clone() };
                this.flags_pick(move |w| w.perm = if w.perm == "plan" { back } else { "plan".into() }, cx)
            }));
        let in_plan = Want::of(v).perm == "plan";
        let perms = perm_choices(if in_plan { "plan" } else { "" });
        // The levels this chat's model takes, as the machines' Claude Code reports them (a stand-in before that),
        // and UltraCode while its model is offered.
        let model = w.model.clone().unwrap_or_default();
        let mut levels: Vec<(String, String)> =
            sb_core::actions::effort_choices(c.app.models.as_ref(), &model, &EFFORTS, false)
                .into_iter()
                .filter(|e| !e.0.is_empty())
                .collect();
        if sb_core::actions::ultra_model(c.app.models.as_ref()).is_some() && !levels.iter().any(|e| e.0 == "ultracode")
        {
            levels.push(("ultracode".into(), "UltraCode".into()));
        }
        let cur_effort = w.effort.clone().unwrap_or_default();
        let effort_shown = levels
            .iter()
            .find(|e| e.0 == cur_effort)
            .map(|e| e.1.clone())
            .unwrap_or_else(|| sb_core::actions::effort_word(&cur_effort));
        let efforts = ui::pick_owned(
            &t,
            cx,
            "fl-effort",
            self.drop.is_open("fl-effort"),
            effort_shown,
            levels.into_iter().map(|(v, l)| (v, l, None)).collect(),
            &cur_effort,
            false,
            |v| &mut v.drop,
            |v, k, cx| v.flags_pick(move |w| w.effort = Some(k), cx),
        );
        let perm_drop = ui::choice(
            &t,
            cx,
            "fl-perm",
            self.drop.is_open("fl-perm"),
            &perms,
            &w.perm,
            false,
            Some("bypassPermissions"),
            |v| &mut v.drop,
            |v, k, cx| v.flags_pick(move |w| w.perm = k.into(), cx),
        );
        // Output style and agent: Claude Code's own, then the ones saved on that computer.
        let named = d.named.clone().unwrap_or_default();
        let mut styles: Vec<(String, String, Option<String>)> =
            sb_core::flags::STYLES.iter().map(|(v, l)| (v.to_string(), l.to_string(), None)).collect();
        for x in named.styles.iter().chain(
            (!w.style.is_empty())
                .then(|| sb_core::api::ApiNamed { name: w.style.clone(), ..Default::default() })
                .iter(),
        ) {
            if !styles.iter().any(|s| s.0 == x.name) {
                styles.push((x.name.clone(), x.name.clone(), Some(x.description.clone())));
            }
        }
        let style_shown = styles.iter().find(|s| s.0 == w.style).map(|s| s.1.clone()).unwrap_or_default();
        let style_pick = ui::pick_owned(
            &t,
            cx,
            "fl-style",
            self.drop.is_open("fl-style"),
            style_shown,
            styles,
            &w.style,
            false,
            |v| &mut v.drop,
            |v, k, cx| v.flags_pick(move |w| w.style = k, cx),
        );
        let mut agents: Vec<(String, String, Option<String>)> = vec![(String::new(), "None".into(), None)];
        for x in named.agents.iter().chain(
            (!w.agent.is_empty())
                .then(|| sb_core::api::ApiNamed { name: w.agent.clone(), ..Default::default() })
                .iter(),
        ) {
            if !agents.iter().any(|a| a.0 == x.name) {
                agents.push((x.name.clone(), x.name.clone(), Some(x.description.clone())));
            }
        }
        let agent_pick = ui::pick_owned(
            &t,
            cx,
            "fl-agent",
            self.drop.is_open("fl-agent"),
            if w.agent.is_empty() { "None".into() } else { w.agent.clone() },
            agents,
            &w.agent,
            false,
            |v| &mut v.drop,
            |v, k, cx| v.flags_pick(move |w| w.agent = k, cx),
        );
        // Silk Compute runs on its own API: no fast mode there.
        let silk = c
            .app
            .snap
            .session(&d.key)
            .and_then(|s| s.account.clone())
            .is_some_and(|id| c.app.accounts().iter().any(|a| a.id == id && a.metered));
        let live_rows = div()
            .flex()
            .flex_col()
            .child(orow("Model", div().flex().child(models).into_any_element()))
            .child(orow("Effort", div().flex().child(efforts).into_any_element()))
            .children((!in_plan).then(|| orow("Plan", div().flex().child(plan_chip).into_any_element())))
            .children((!silk).then(|| {
                orow(
                    "Fast mode",
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().flex().child(chip(&t, "fl-fast", w.fast, "Fast mode").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.flags_pick(|w| w.fast = !w.fast, cx)),
                        )))
                        .child(
                            ui::wrap("Faster replies, billed from usage credits.")
                                .text_size(crate::ui::font(11.5))
                                .text_color(t.dim),
                        )
                        .into_any_element(),
                )
            }))
            .child(orow("Output style", div().flex().child(style_pick).into_any_element()))
            .child(orow("Also open", dirs.into_any_element()));
        let relaunch_rows = div()
            .flex()
            .flex_col()
            .child(orow("Permissions", div().flex().child(perm_drop).into_any_element()))
            .child(orow("Agent", div().flex().child(agent_pick).into_any_element()))
            .child(orow(
                "Browser",
                div()
                    .flex()
                    .child(chip(&t, "fl-chrome", w.chrome, "Claude in Chrome").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.flags_pick(|w| w.chrome = !w.chrome, cx)),
                    ))
                    .into_any_element(),
            ))
            .child(orow("Computer", {
                // Claude Code's computer use: on a Mac it is turned on for the chat's folder and the chat relaunches;
                // elsewhere the row says why it can't be.
                let why = computer_use_blocker(c.app.snap.machine(&d.machine));
                let row = div().flex().flex_col().gap(px(4.));
                match why {
                    None => row
                        .child(div().flex().child(chip(&t, "fl-computer", w.computer, "Computer use").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.flags_pick(|w| w.computer = !w.computer, cx)),
                        )))
                        .when(w.computer, |r| {
                            r.child(ui::wrap(
                                "For this chat's folder. The first time, macOS asks that Mac to allow Accessibility and \
                                 Screen Recording for Claude Code.",
                            ).text_size(crate::ui::font(11.5)).text_color(t.dim))
                        })
                        .into_any_element(),
                    Some(why) => row.child(ui::wrap(why).text_size(crate::ui::font(11.5)).text_color(t.dim)).into_any_element(),
                }
            }))
            .children(d.other.as_ref().map(|inp| orow("Other flags", field(&t, inp, 0.).into_any_element())));
        let can = div()
            .flex()
            .flex_col()
            .child(group(true, "Changes live", notes.0, live_rows))
            .child(group(false, "Needs a relaunch", notes.1, relaunch_rows))
            .children(
                d.plan_err.clone().map(|e| ui::wrap(e).mt(px(6.)).text_size(crate::ui::font(12.)).text_color(t.bad)),
            );
        let changes = d.plan.as_ref().map(|p| p.changes.clone()).unwrap_or_default();
        let mut pend = div().flex().flex_col();
        if changes.is_empty() {
            pend = pend
                .child(div().text_size(crate::ui::font(13.)).text_color(t.faint).child("Choose a setting to change."));
        }
        for ch in &changes {
            let what = match (&ch.from, &ch.to) {
                (None, Some(to)) if to == "On" => "Turns on".to_string(),
                (None, Some(to)) => format!("Adds {to}"),
                (Some(f), None) if f == "On" => "Turns off".to_string(),
                (Some(f), None) => format!("Drops {f}"),
                (Some(f), Some(to)) => format!("{f} to {to}"),
                (None, None) => String::new(),
            };
            pend = pend.child(
                div()
                    .min_h(crate::ui::font(34.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .w(px(120.))
                            .flex_none()
                            .text_size(crate::ui::font(13.))
                            .text_color(t.ink2)
                            .child(ch.label.clone()),
                    )
                    .child(
                        ui::wrap(what)
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink),
                    )
                    .child(tag(&ch.how)),
            );
        }
        if let Some(p) = d.plan.as_ref().filter(|p| p.relaunch && !p.dropped.is_empty()) {
            pend = pend.child(
                ui::wrap(format!("The relaunch leaves out {}.", p.dropped.join(" ")))
                    .mt(px(6.))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.dim),
            );
        }
        let body = div()
            .id("flags-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.flags_scroll)
            .px(px(20.))
            .pb(px(16.))
            .child(section("Active now", Some(v.active.len())))
            .child(active)
            .when(!v.other.is_empty(), |e| {
                e.child(
                    ui::wrap(format!(
                        "Also on its command line: {}. A relaunch leaves {} out.",
                        v.other.join(" "),
                        if v.other.len() == 1 { "it" } else { "them" }
                    ))
                    .mt(px(6.))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.dim),
                )
            })
            .when(!v.complete, |e| {
                e.child(
                    ui::wrap("Update Switchboard on that computer to see all the chat's options.")
                        .mt(px(6.))
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim),
                )
            })
            .child(section("What you can change", None))
            .child(can)
            .child(section("Pending", Some(changes.len())))
            .child(pend);
        let body =
            div().flex_1().min_h_0().relative().flex().flex_col().child(body).child(ui::scrollbar(&self.flags_scroll));
        div().size_full().flex().flex_col().child(head).child(body).child(self.flags_foot(c, d, v)).into_any_element()
    }

    fn flags_foot(&self, c: &Ctx, d: &Drawer, v: &ApiFlagsView) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let seq = d.seq;
        let plan = d.plan.as_ref();
        let n = plan.map(|p| p.changes.len()).unwrap_or(0);
        // Its own shade, with the drawer's bottom radius (less the 1 px border) so the corners stay round.
        let foot = div()
            .flex_none()
            .px(px(20.))
            .py(px(14.))
            .border_t_1()
            .border_color(t.line)
            .bg(t.panel2)
            .rounded_b(px(ui::R_SHEET - 1.))
            .flex()
            .flex_col()
            .gap(px(10.));
        let note = |text: String, col| {
            ui::wrap(text).text_size(crate::ui::font(13.)).line_height(relative(1.45)).text_color(col)
        };
        let reset = ui::ghost(&t, "fl-reset", Some("Undo the changes"), None)
            .h(crate::ui::font(32.))
            .px(px(10.))
            .text_size(crate::ui::font(13.))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                // the Other flags field too: left filled, it would show flags that are no longer sent
                if let Some(inp) = this.flags.as_ref().and_then(|d| d.other.clone()) {
                    inp.update(cx, |i, cx| i.set_value("", window, cx));
                }
                if let Some(d) = this.flags.as_mut() {
                    if let Some(v) = &d.view {
                        d.want = Want::of(v);
                    }
                    d.invalidate();
                }
                cx.notify();
            }));
        let primary = |id: &'static str, label: String| {
            ui::primary_btn(&t, id, 34.).px(px(14.)).text_size(crate::ui::font(13.)).child(label)
        };
        let back = ui::line_btn(&t, "fl-back", 34.).px(px(14.)).aria_label("Back").child("Back").on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                if let Some(d) = this.flags.as_mut() {
                    d.stage = Stage::Edit;
                }
                cx.notify();
            },
        ));
        let el = match &d.stage {
            Stage::Confirm => {
                let busy = plan.is_some_and(|p| p.busy);
                foot.child(note("Claude restarts in the same folder with the new flags and picks up where it left off. An open terminal reconnects on its own.".into(), t.ink2))
                    .when(busy, |f| f.child(note("Claude is replying right now. You can wait for it to finish, or relaunch now.".into(), t.cold)))
                    .child(
                        div().flex().justify_end().gap(px(8.)).child(back).child(primary("fl-go", "Relaunch".into()).child(ui::icon("resume", 14., t.on_accent)).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.flags_restart(seq, Stage::Confirm, cx);
                            },
                        ))),
                    )
            }
            Stage::Sent => foot
                .child(note(
                    "Relaunching. You can follow it in the corner, and an open terminal reconnects when it's done."
                        .into(),
                    t.ink2,
                ))
                .child(div().flex().justify_end().child(
                    ui::line_btn(&t, "fl-done", 34.).px(px(14.)).aria_label("Close").child("Close").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.flags = None;
                            cx.notify();
                        }),
                    ),
                )),
            Stage::Cmd { cmd, err } => {
                let cmd2 = cmd.clone();
                foot.child(note(err.clone(), t.ink2))
                    .child(
                        div()
                            .p(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .bg(t.panel3)
                            .font_family(NUM)
                            .text_size(crate::ui::font(12.))
                            .text_color(t.ink)
                            .child(ui::wrap(cmd.clone())),
                    )
                    .child(div().flex().justify_end().gap(px(8.)).child(back).child(
                        primary("fl-copy", "Copy the command".into()).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                crate::state::copy_text(cx, cmd2.clone());
                                this.app.update(cx, |s, cx| {
                                    s.toast(
                                        "Copied. Paste it in that terminal once Claude has exited.",
                                        None,
                                        false,
                                        cx,
                                    )
                                });
                            },
                        )),
                    ))
            }
            Stage::Applied(cmds) => foot.child(note(
                format!("Sending to the chat: {}. Checking the settings again shortly.", cmds.join(", ")),
                t.warm,
            )),
            Stage::WaitLive => foot
                .child(note("Waiting for the chat to be ready.".into(), t.ink2))
                .child(div().flex().justify_end().child(back)),
            Stage::Error(e) => foot.child(note(e.clone(), t.bad)).child(div().flex().justify_end().child(back)),
            Stage::Load | Stage::Edit if n == 0 => foot.child(
                div().flex().justify_end().child(
                    ui::line_btn(&t, "fl-none", 34.)
                        .px(px(14.))
                        .opacity(0.6)
                        .aria_label("No changes to apply")
                        .child("No changes to apply"),
                ),
            ),
            Stage::Load | Stage::Edit => {
                let p = plan.cloned().unwrap_or_default();
                let mine =
                    v.kind.as_deref() == Some("interactive") && v.status.as_deref().is_some_and(|s| s != "stopped");
                // The summary bar: how many of each kind, so what the button will do is never a surprise.
                let lives = p.changes.iter().filter(|c| c.how == "live" || c.how == "key").count();
                let rels = p.changes.len() - lives;
                let mut parts = Vec::new();
                if lives > 0 {
                    parts.push(format!("{} live {}", lives, if lives == 1 { "change" } else { "changes" }));
                }
                if rels > 0 {
                    parts.push(format!("{} {} a relaunch", rels, if rels == 1 { "needs" } else { "need" }));
                }
                let count = |n: usize, col, ic: &'static str| {
                    div().flex_none().flex().items_center().gap(px(5.)).child(ui::icon(ic, 13., col)).child(
                        div()
                            .text_size(crate::ui::font(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(col)
                            .child(n.to_string()),
                    )
                };
                let summary = div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        ui::wrap(parts.join(", "))
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink),
                    )
                    .when(lives > 0, |d| d.child(count(lives, t.warm, "bolt")))
                    .when(rels > 0, |d| d.child(count(rels, t.cold, "relaunch")));
                let act = if mine {
                    primary("fl-relaunch", "Get the command to relaunch it".into()).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.flags_restart(seq, Stage::Edit, cx)),
                    )
                } else if !p.relaunch && p.running {
                    primary("fl-apply", "Apply live".into())
                        .child(ui::icon("bolt", 14., t.on_accent))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.flags_apply(seq, cx)))
                } else {
                    primary(
                        "fl-relaunch",
                        if p.running {
                            "Apply and relaunch".to_string()
                        } else {
                            format!("Resume with {}", plural(n, "change"))
                        },
                    )
                    .child(ui::icon("relaunch", 14., t.on_accent))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(d) = this.flags.as_mut() {
                            d.stage = Stage::Confirm;
                        }
                        cx.notify();
                    }))
                };
                let how = if mine {
                    format!("It's open in a terminal on {}, so you'll get the command to run there.", d.label)
                } else if !p.relaunch && p.running {
                    format!("Types {} into the chat. No restart.", p.cmds.join(", "))
                } else if p.running && lives > 0 {
                    "Relaunches the same chat with --resume, so it keeps its history. The live changes go in with the relaunch.".to_string()
                } else if p.running {
                    "Relaunches the same chat with --resume, so it keeps its history.".to_string()
                } else {
                    "Resumes the chat with --resume and these flags. It keeps its history.".to_string()
                };
                foot.child(summary)
                    .child(note(how, t.dim))
                    .child(div().flex().items_center().justify_end().gap(px(8.)).child(reset).child(act))
            }
        };
        el.into_any_element()
    }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// A choice chip: on (filled) or off (a ring).
fn chip(t: &Theme, id: impl Into<gpui::ElementId>, on: bool, label: &str) -> gpui::Stateful<gpui::Div> {
    let (hover, press) = (t.hover, t.press);
    ui::focusable(div().id(id.into()), t)
        .role(gpui::Role::Button)
        .aria_label(label.to_string())
        .flex_none()
        .h(crate::ui::font(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(ui::R_CTRL))
        .text_size(crate::ui::font(12.5))
        .cursor_pointer()
        .active(move |s| s.bg(press))
        .when(on, |d| {
            d.bg(t.accent.alpha(if t.dark { 0.2 } else { 0.12 }))
                .shadow(vec![Theme::ring(t.accent)])
                .text_color(t.ink)
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!on, |d| d.shadow(vec![Theme::ring(t.line2)]).text_color(t.ink2).hover(move |s| s.bg(hover)))
        .child(label.to_string())
}

/// A one-line text field in the drawer.
fn field(t: &Theme, inp: &Entity<InputState>, w: f32) -> gpui::Div {
    div()
        .when(w > 0., |d| d.w(px(w)))
        .when(w == 0., |d| d.w_full())
        .h(crate::ui::font(30.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(ui::R_CTRL))
        .border_1()
        .border_color(t.line2)
        .bg(t.bg)
        .font_family(NUM)
        .text_size(crate::ui::font(12.5))
        .text_color(t.ink)
        .child(gpui_base::Input::new(inp))
}

/// The machine part of a chat's key ("studio:abc" is on studio).
fn s_machine(key: &str) -> String {
    key.split_once(':').map(|(m, _)| m.to_string()).unwrap_or_default()
}

/// Why a chat on this machine can't have computer use, or None when it can.
pub fn computer_use_blocker(m: Option<&sb_core::model::Machine>) -> Option<String> {
    let m = m?;
    if !m.features.iter().any(|f| f == "computer_use") {
        return Some(format!("Update Switchboard on {} to turn computer use on from here.", m.label));
    }
    match &m.computer_use {
        Some(cu) if cu.supported => None,
        Some(cu) => Some(cu.why.clone().unwrap_or_else(|| {
            format!("Computer use is unavailable on {}. Turn it off or choose a computer that supports it.", m.label)
        })),
        // Not measured yet: a Mac has it built in; a PC says once its agent has looked.
        None if m.os.as_deref() == Some("mac") => None,
        None => Some(format!("Update Switchboard on {} to turn computer use on from here.", m.label)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb_core::api::ApiFlagItem;

    #[test]
    fn esc_does_not_lose_flag_changes_that_were_not_applied() {
        let was = Want { perm: "default".into(), ..Default::default() };
        let mut want = was.clone();
        assert!(!unsaved(&Stage::Edit, &want, Some(&was)), "nothing changed: Esc closes at once");
        want.other = "  ".into();
        assert!(!unsaved(&Stage::Edit, &want, Some(&was)), "a space typed in Other flags is no change");
        want.model = Some("opus".into());
        assert!(unsaved(&Stage::Edit, &want, Some(&was)));
        assert!(unsaved(&Stage::Confirm, &want, Some(&was)));
        assert!(unsaved(&Stage::WaitLive, &want, Some(&was)));
        assert!(unsaved(&Stage::Error("Offline".into()), &want, Some(&was)));
        assert!(!unsaved(&Stage::Sent, &want, Some(&was)), "sent: there is nothing left to lose");
        assert!(!unsaved(&Stage::Load, &want, None), "still loading");
        // the first press says so, a second one within two seconds discards
        assert!(discard_asks_again(true, None, 50.));
        assert!(!discard_asks_again(true, Some(49.), 50.));
        assert!(discard_asks_again(true, Some(47.), 50.), "too late: it says so again");
        assert!(!discard_asks_again(false, None, 50.));
    }

    fn item(name: &str, value: Option<&str>) -> ApiFlagItem {
        ApiFlagItem {
            name: name.into(),
            value: value.map(str::to_string),
            label: name.into(),
            text: value.unwrap_or("On").into(),
            how: "relaunch".into(),
        }
    }

    fn drawer(key: &str, stage: Stage) -> Drawer {
        Drawer {
            _inputs: Vec::new(),
            home: String::new(),
            key: key.into(),
            machine: "studio".into(),
            sid: "s1".into(),
            title: String::new(),
            label: String::new(),
            view: None,
            want: Want::default(),
            plan: None,
            plan_err: None,
            stage,
            seq: next_request(),
            adding: false,
            other: None,
            dir: None,
            named: None,
        }
    }

    #[test]
    fn edits_and_reopens_retire_old_commands() {
        let mut d = drawer("m:a", Stage::Confirm);
        let old = d.seq;
        d.plan = Some(ApiFlagsPlan { cmds: vec!["/model".into()], ..Default::default() });
        d.invalidate();
        assert_ne!(d.seq, old);
        assert_ne!(d.seq, drawer("m:a", Stage::Edit).seq);
        assert!(d.plan.is_none() && d.stage == Stage::Edit);
        assert!(d.check_home(String::new()));
        assert!(!d.check_home("another".into()));
        assert!(matches!(d.stage, Stage::Error(_)));
    }

    #[test]
    fn only_an_idle_chat_with_a_ready_terminal_gets_commands() {
        let mut view = ApiFlagsView { running: true, ..Default::default() };
        assert_eq!(live_step(None, true, None, 0), LiveStep::Stop);
        assert_eq!(live_step(Some(&view), true, None, 0), LiveStep::Stop);
        for status in ["busy", "waiting"] {
            view.status = Some(status.into());
            assert_eq!(live_step(Some(&view), true, None, 0), LiveStep::Wait);
            assert_eq!(live_step(Some(&view), true, None, 299), LiveStep::Stop);
        }
        view.status = Some("idle".into());
        assert_eq!(live_step(Some(&view), false, None, 0), LiveStep::Attach);
        assert_eq!(live_step(Some(&view), false, Some(0), 1), LiveStep::Wait);
        assert_eq!(live_step(Some(&view), false, Some(0), 50), LiveStep::Stop);
        assert_eq!(live_step(Some(&view), true, Some(0), 1), LiveStep::Type);
        view.running = false;
        assert_eq!(live_step(Some(&view), true, None, 0), LiveStep::Stop);
    }

    #[test]
    fn fast_mode_style_and_agent_have_their_own_controls() {
        let v = ApiFlagsView {
            active: vec![
                item("--fast-mode", None),
                item("--output-style", Some("Concise")),
                item("--agent", Some("reviewer")),
            ],
            ..Default::default()
        };
        let w = Want::of(&v);
        assert!(w.fast && w.style == "Concise" && w.agent == "reviewer" && w.extra.is_empty());
        assert!(w.keeps("--output-style", Some("Concise")) && !w.keeps("--output-style", Some("Learning")));
        let flags = w.body()["flags"].clone();
        assert_eq!(flags, serde_json::json!([["--fast-mode"], ["--output-style", "Concise"], ["--agent", "reviewer"]]));
    }

    #[test]
    fn active_rows_remove_and_restore_their_own_controls() {
        for x in [item("--fast-mode", None), item("--output-style", Some("Concise")), item("--agent", Some("review"))] {
            let original = Want::of(&ApiFlagsView { active: vec![x.clone()], ..Default::default() });
            let mut want = original.clone();
            want.toggle_active(&x.name, x.value.as_deref());
            assert_eq!(want.body()["flags"], serde_json::json!([]));
            want.toggle_active(&x.name, x.value.as_deref());
            assert_eq!(want, original);
        }
    }

    #[test]
    fn a_locked_row_is_shown_and_never_sent_back() {
        let wt = ApiFlagItem { how: "locked".into(), ..item("--worktree", Some("fix")) };
        let v = ApiFlagsView {
            active: vec![item("--permission-mode", Some("manual")), wt.clone(), item("--verbose", None)],
            ..Default::default()
        };
        let w = Want::of(&v);
        assert_eq!(w.extra, vec![vec!["--verbose".to_string()]]);
        assert_eq!(w.perm, "default", "one mode, two names");
        assert!(row_fixed(&wt) && row_fixed(&item("--model", Some("opus"))) && !row_fixed(&item("--verbose", None)));
        assert_eq!(w.body()["flags"], serde_json::json!([["--verbose"]]));
    }

    #[test]
    fn plan_is_in_the_list_only_while_the_chat_is_in_it() {
        let names = |now: &str| perm_choices(now).iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(names("auto"), ["default", "acceptEdits", "auto", "bypassPermissions", "dontAsk"]);
        assert_eq!(names("plan"), ["default", "acceptEdits", "plan", "auto", "bypassPermissions", "dontAsk"]);
    }

    #[test]
    fn a_terminal_chat_is_not_told_its_changes_are_typed_in() {
        let (live, relaunch) = group_notes(Some("interactive"), Some("idle"));
        assert!(live.contains("can't type into it") && relaunch.contains("command"));
        assert!(group_notes(Some("background"), Some("idle")).0.contains("No restart"));
        assert!(group_notes(Some("interactive"), Some("stopped")).0.contains("is asleep"));
    }

    #[test]
    fn commands_wait_only_while_the_drawer_shows_their_chat() {
        assert!(still_waits(Some(&drawer("studio:a", Stage::WaitLive)), "studio:a"));
        assert!(!still_waits(Some(&drawer("studio:b", Stage::WaitLive)), "studio:a"), "switched to another chat");
        assert!(!still_waits(Some(&drawer("studio:a", Stage::Edit)), "studio:a"));
        assert!(!still_waits(None, "studio:a"), "closed");
    }

    #[test]
    fn want_reads_the_active_list_and_round_trips() {
        let v = ApiFlagsView {
            active: vec![
                item("--model", Some("opus")),
                item("--effort", Some("high")),
                item("--permission-mode", Some("manual")),
                item("--chrome", None),
                item("--add-dir", Some("notes")),
                item("--verbose", None),
                item("--remote-control", None),
            ],
            ..Default::default()
        };
        let w = Want::of(&v);
        assert_eq!(
            (w.model.as_deref(), w.effort.as_deref(), w.perm.as_str(), w.chrome),
            (Some("opus"), Some("high"), "default", true)
        );
        assert_eq!(w.dirs, vec!["notes".to_string()]);
        assert_eq!(w.extra, vec![vec!["--verbose".to_string()]]);
        assert!(w.keeps("--remote-control", None), "Switchboard's own flag never drops");
        let b = w.body();
        assert_eq!(b["flags"], serde_json::json!([["--add-dir", "notes"], ["--verbose"]]));
        let mut w2 = w.clone();
        w2.dirs.clear();
        assert!(!w2.keeps("--add-dir", Some("notes")));
    }
}
