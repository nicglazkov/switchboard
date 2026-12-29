//! Settings > Computers, one computer: Claude Code, Codex and those of Agent::ACP there, with Install, Update and
//! Sign in (#95). Install and Update show the command first; it then runs in a terminal tab, where the person sees it.

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    Window, canvas, div, prelude::*, px, relative,
};
use sb_core::accounts::Agent;
use sb_core::api::ApiMachineRow;
use sb_core::setup::Op;
use sb_core::talk::{self, AgyRun, AgyState};

use super::SettingsView;
use crate::state::{AppState, setup_account};
use crate::theme::{NUM, Theme};
use crate::ui;

/// The room kept under the row for answering an agent's questions when the page is scrolled to it.
const ANSWERS_MARGIN: f32 = 40.;

/// An agent on one computer, as its row shows it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct AgentRow {
    pub line: String,
    /// Install or Update, and the command it runs.
    pub run: Option<(Op, String)>,
    /// The accounts signed out there, by id and name. Those of Agent::ACP have no name for theirs.
    pub sign_in: Vec<(String, String)>,
    pub page: Option<String>,
    /// It is there but didn't answer in time.
    pub slow: bool,
}

/// Why the last sign-ins there came to nothing, for the accounts still signed out.
fn sign_in_said(app: &AppState, machine: &str, out: &[(String, String)]) -> Vec<String> {
    let said = out.iter().filter_map(|(id, name)| Some((name, app.sign_in_error(machine, id)?)));
    said.map(|(name, why)| {
        let who = if out.len() > 1 { format!("{name}: ") } else { String::new() };
        format!("{who}{}", crate::term::ensure_stop(&why))
    })
    .collect()
}

pub(crate) fn agent_row(m: &sb_core::Machine, agent: Agent) -> Option<AgentRow> {
    let page = |p: &Option<String>| p.clone().filter(|p| p.starts_with("https://"));
    if agent.is_acp() {
        let a = m.acp(agent)?;
        let mut line = match (a.state(), &a.version) {
            (AgyState::Ready, Some(v)) => format!("Version {v}."),
            (AgyState::Ready, None) => "Installed.".into(),
            _ => a.why_not(agent, &m.label).unwrap_or_default(),
        };
        let mut r = AgentRow { page: a.install.as_ref().and_then(|i| page(&i.page)), ..Default::default() };
        match a.fix() {
            Some((AgyRun::SignIn, ..)) => r.sign_in.push((setup_account(agent), String::new())),
            Some((AgyRun::Install, _, Some(c))) => r.run = Some((Op::Install, c.into())),
            Some((AgyRun::Update, _, Some(c))) => r.run = Some((Op::Update, c.into())),
            _ if a.state() == AgyState::SignedOut => line = format!("{line} {}", talk::NO_SIGN_IN),
            _ => {}
        }
        // (one that works can still be updated)
        if r.run.is_none() && matches!(a.state(), AgyState::Ready | AgyState::SignedOut) {
            let cmd = a.install.as_ref().and_then(|i| i.command.clone()).filter(|c| !c.trim().is_empty());
            r.run = cmd.map(|c| (Op::Update, c));
        }
        return Some(AgentRow { line, ..r });
    }
    let s = m.agent_setup.as_ref()?.get(agent.key())?;
    let run = s.action().map(|(op, c)| (op, c.to_string()));
    let out = |a: &&sb_core::accounts::ApiAccountRow| {
        Agent::parse(a.agent.as_deref()) == agent
            && a.signed_in == Some(false)
            && a.installed != Some(false)
            && a.auth.as_deref() != Some("api_key")
            && a.endpoint.is_none()
    };
    let no_chats = agent == Agent::Codex && m.needs_windows_codex_update();
    let here = !no_chats && (s.slow() || !matches!(run, Some((Op::Install, _))));
    let sign_in = m.accounts.iter().filter(out).filter(|_| here).map(|a| (a.id.clone(), a.name.clone())).collect();
    let line = if no_chats && s.state.as_deref() != Some("unsupported") {
        format!(
            "{} You can use Codex in a Windows terminal. Update Switchboard on that Windows computer to run Codex chats.",
            s.line()
        )
    } else {
        s.line()
    };
    Some(AgentRow { line, run, sign_in, page: page(&s.page), slow: s.slow() })
}

/// The Agents group has Claude Code's version there, read by that computer itself, so no other row needs it.
pub(super) fn says_claude(m: &sb_core::Machine) -> bool {
    agent_row(m, Agent::Claude).is_some()
}

/// The line under the switch: what it does, where it doesn't, and what is still needed when no row of the
/// agent's own says so.
fn agy_note(agent: Agent, all: &[sb_core::Machine], m: &sb_core::Machine, on: bool) -> String {
    let held = |m: &sb_core::Machine| talk::held_back(agent, m.os.as_deref());
    let name = agent.name();
    let mut says = format!(
        "Allow {name} chats on all supported computers. Each chat sends its messages to the selected model and uses \
         its account's plan or API credit, if applicable."
    );
    if all.iter().any(held) {
        says += " Windows isn't supported yet.";
    }
    if agent == Agent::Copilot {
        says += " Tested with a local model only. GitHub account sign-in hasn't been tested.";
    }
    if agent == Agent::Antigravity && m.features.iter().any(|f| f == "agy_asks") {
        says +=
            " Antigravity asks before changes and commands, even in Auto mode. Your own permission rules still apply.";
    }
    if on && m.acp(agent).is_none() && !held(m) {
        says += &if m.is_offline() {
            format!(" {} is offline. Reconnect it to check what {name} needs.", m.label)
        } else {
            format!(
                " Can't confirm whether {name} is installed on {}. Check again or update the helper there.",
                m.label
            )
        };
    }
    says
}

/// What turning it off does, said before it happens.
fn agy_off_says(name: &str, all: usize, working: usize, asks: usize, queued: bool) -> String {
    let lead = if all == 1 {
        format!("Your {name} chat stays in the list. It won't accept new messages until you turn {name} chats back on.")
    } else {
        format!(
            "Your {all} {name} chats stay in the list. They won't accept new messages until you turn {name} chats \
             back on."
        )
    };
    let now = match working {
        0 => String::new(),
        1 => " 1 chat will finish its current reply. New permission requests will be denied.".into(),
        n => format!(" {n} chats will finish their current replies. New permission requests will be denied."),
    };
    let ask = match asks {
        0 => String::new(),
        1 => " 1 chat is waiting for permission. Its request will be denied.".into(),
        n => format!(" {n} chats are waiting for permission. Their requests will be denied."),
    };
    let late = if queued { " Messages already waiting will still be sent." } else { "" };
    format!("{lead}{now}{ask}{late}")
}

const ANSWERS_PRIVACY: &str = "Questions and your answers pass through your home computer. Answering can let the agent \
    continue using its account's plan or API credit.";

/// Whether the switch for answering is on, and the words under it. None where it does nothing, unless it was left on.
fn agy_answers_row(agent: Agent, m: &ApiMachineRow, chats: bool) -> Option<(bool, String)> {
    let (on, knows) = match agent {
        Agent::OpenCode => (m.opencode_answers?, m.has("opencode")),
        Agent::Copilot => (m.copilot_answers?, m.has("copilot")),
        _ => (m.agy_answers?, m.has("agy_answers")),
    };
    if !knows || !(chats || on) || talk::held_back(agent, m.os.as_deref()) {
        return None;
    }
    let what = format!(
        "Answer {} permission requests from this or another computer, or from iPhone app 1.17 or later. Anyone with \
         access to your Switchboard can answer. {ANSWERS_PRIVACY}",
        agent.name()
    );
    let now = if m.answer_file {
        "The answer.on file on this computer keeps this enabled."
    } else {
        "When off, permission requests are denied automatically."
    };
    Some((on, format!("{what} {now}")))
}

/// Claude Code's first version whose prompts can be answered without its terminal (agent/sb.py GATE_CLAUDE).
const CLAUDE_ANSWERS_FROM: &str = "2.1.358";

/// The same for Claude's prompts. What it changes there is more than for the others, so it says all of it.
fn claude_answers_row(m: &ApiMachineRow) -> Option<(bool, String)> {
    let on = m.claude_answers?;
    let has = m.versions.as_ref().and_then(|v| v.claude.as_deref());
    if !m.has("claude_answers") || !(on || m.answer_file || has.is_some()) {
        return None;
    }
    let at = &m.label;
    let mut says = format!(
        "Answer Claude Code questions, permission requests and plans without opening the terminal. Anyone with access \
         to your Switchboard can answer. Each question starts a small program on {at} until answered. {ANSWERS_PRIVACY}"
    );
    let nums = |v: &str| v.split('.').map(|n| n.parse().unwrap_or(0)).collect::<Vec<u32>>();
    if let Some(old) = has.filter(|v| nums(v) < nums(CLAUDE_ANSWERS_FROM)) {
        says += &format!(" {at} has Claude Code {old}. Update to {CLAUDE_ANSWERS_FROM} or later to answer here.");
    }
    if let Some(os) = match m.os.as_deref() {
        Some("mac") => Some("a Mac"),
        Some("windows") => Some("Windows"),
        _ => None,
    } {
        says += &format!(" Answering hasn't been tested on {os} yet.");
    }
    if m.answer_file {
        says += " The answer.on file on this computer keeps this enabled.";
    }
    Some((on, says))
}

impl SettingsView {
    /// Nothing when the server says nothing of agents there: the page is as it was.
    pub(super) fn agents_group(&self, t: &Theme, machine: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let m = app.snap.machine(machine)?;
        let row = |a| Some(self.agent_el(t, m, a, agent_row(m, a)?, cx));
        let na = |a| self.never_ask_row(t, a, "st-ag-na", cx);
        let own = |a| [self.agy_switch(t, m, a, cx), row(a), self.agy_answers(t, m, a, cx), na(a)];
        let has_silk = m.accounts.iter().any(|a| a.endpoint.as_ref().and_then(|e| e.preset.as_deref()) == Some("silk"));
        let rows = [
            row(Agent::Claude),
            self.agy_answers(t, m, Agent::Claude, cx),
            na(Agent::Claude),
            row(Agent::Codex),
            na(Agent::Codex),
            has_silk.then(|| na(Agent::Silk)).flatten(),
        ]
        .into_iter()
        .chain(Agent::ACP.into_iter().flat_map(own));
        let mut rows: Vec<AnyElement> = rows.flatten().collect();
        if !rows.is_empty() {
            let on = machine.to_string();
            let open =
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| crate::agents_win::open(None, Some(on.clone()), cx);
            let btn = ui::line_btn(t, "st-agents-many", 28.)
                .child(crate::agents_win::TITLE)
                .tooltip(ui::tip(crate::agents_win::ABOUT))
                .on_click(open);
            let note = crate::agents_win::ABOUT;
            rows.push(Self::crow(t, "All agents and computers", Some(note.into()), Some(btn.into_any_element())));
        }
        (!rows.is_empty()).then(|| Self::group(t, "Agents", None, rows))
    }

    /// Chats of one of Agent::ACP, on or off. One setting for every computer, beside the row of the agent it is about.
    fn agy_switch(&self, t: &Theme, m: &sb_core::Machine, agent: Agent, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let on = app.acp_chats(agent)?;
        let id = |what: &str| gpui::SharedString::from(format!("st-{what}-{}", agent.key()));
        let sw = ui::switch(t, id("chats"), on, false).aria_label(format!("{} chats", agent.name())).on_click(
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.agy_off_ask = (on && this.app.read(cx).acp_chat_count(agent).0 > 0).then_some(agent);
                if this.agy_off_ask.is_none() {
                    this.app.update(cx, |s, cx| s.set_acp_chats(agent, !on, cx));
                }
                cx.notify();
            }),
        );
        let row = Self::crow(
            t,
            format!("{} chats", agent.name()),
            Some(agy_note(agent, &app.snap.machines, m, on)),
            Some(sw.into_any_element()),
        );
        let (all, working, asks, queued) = app.acp_chat_count(agent);
        let ask = (on && self.agy_off_ask == Some(agent) && all > 0).then(|| {
            div()
                .p(px(12.))
                .rounded(px(ui::R_CARD))
                .bg(t.bg2)
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    ui::wrap(agy_off_says(agent.name(), all, working, asks, queued))
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.ink2),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            ui::primary_btn(t, id("off"), 30.)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Turn off {}", agent.name()))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.agy_off_ask = None;
                                    this.app.update(cx, |s, cx| s.set_acp_chats(agent, false, cx));
                                })),
                        )
                        .child(ui::ghost(t, id("keep"), Some("Cancel"), None).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.agy_off_ask = None;
                                cx.notify();
                            },
                        ))),
                )
        });
        let err = app.acp_chats_err.as_ref().filter(|e| e.0 == agent).map(|(_, e)| {
            let why = format!("Couldn't save this setting. {} Try again.", crate::term::ensure_stop(e));
            ui::wrap(why).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.bad)
        });
        Some(div().w_full().flex().flex_col().gap(px(10.)).child(row).children(err).children(ask).into_any_element())
    }

    /// Answering that agent's questions from Switchboard: one switch for each computer, off until it's turned on here.
    fn agy_answers(&self, t: &Theme, m: &sb_core::Machine, agent: Agent, cx: &Context<Self>) -> Option<AnyElement> {
        let row = self.row_of(&m.name)?;
        let (on, says) = match agent {
            Agent::Claude => claude_answers_row(&row)?,
            _ => agy_answers_row(agent, &row, self.app.read(cx).acp_chats(agent) == Some(true))?,
        };
        let name = m.name.clone();
        let key = agent.answers();
        let ctl = if row.answer_file {
            div().text_size(crate::ui::font(13.)).text_color(t.dim).child("On").into_any_element()
        } else {
            ui::switch(t, gpui::SharedString::from(format!("st-answers-{}", agent.key())), on, false)
                .aria_label(format!("Answer questions from {}", agent.name()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.send(serde_json::json!({"op": key, "machine": name, key: !on}), cx)
                }))
                .into_any_element()
        };
        let title = if agent == Agent::Claude {
            "Answer Claude Code questions".to_string()
        } else {
            format!("Answer {}'s questions", agent.name())
        };
        let row = Self::crow(t, title, Some(says), Some(ctl));
        // The chat's "Open Settings" leads to this row: it is brought into sight once it has been laid out.
        let place = (self.answers_reveal == Some(agent)).then(|| {
            let (me, scroll) = (cx.entity().downgrade(), self.scroll.clone());
            canvas(
                move |b, _, cx| {
                    let top = b.top() - scroll.offset().y;
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |v, cx| v.reveal_answers(f32::from(top), f32::from(b.size.height), cx));
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        });
        Some(div().relative().w_full().child(row).children(place).into_any_element())
    }

    /// Scrolls the page to that row, `top` in the window as if the page stood at its top.
    fn reveal_answers(&mut self, top: f32, height: f32, cx: &mut Context<Self>) {
        if self.answers_reveal.take().is_none() {
            return;
        }
        let (view, off) = (self.scroll.bounds(), self.scroll.offset());
        let top = top - f32::from(view.top());
        let max = f32::from(self.scroll.max_offset().y);
        if let Some(y) =
            super::reveal_offset(top, top + height, f32::from(view.size.height), f32::from(off.y), max, ANSWERS_MARGIN)
        {
            self.scroll.set_offset(gpui::point(off.x, px(y)));
        }
        cx.notify();
    }

    fn agent_el(&self, t: &Theme, m: &sb_core::Machine, agent: Agent, r: AgentRow, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let id = |what: &str| gpui::SharedString::from(format!("st-{what}-{}", agent.key()));
        let online = !m.is_offline();
        let opening = app.setup_opening(&m.name, agent);
        let tab = app.setup_tab(&m.name, agent);
        let mut acts = div().flex().flex_wrap().items_center().gap(px(8.));
        for (acct, name) in r.sign_in.iter().filter(|_| online) {
            let waits = opening || tab || app.sign_in_waiting(&m.name, acct);
            let word = if app.sign_in_error(&m.name, acct).is_some() { "Try again" } else { "Sign in" };
            // (its name only where there are several to tell apart)
            let word = if r.sign_in.len() > 1 { format!("{word}, {name}") } else { word.to_string() };
            let b =
                ui::line_btn(t, id(&format!("in-{acct}")), 30.).child(if waits { "Signing in".into() } else { word });
            let (m, acct) = (m.name.clone(), acct.clone());
            acts = acts.child(if waits {
                b.opacity(ui::OFF)
            } else {
                b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.agent_sign_in(&m, agent, &acct, cx)))
            });
        }
        // the card has the button while it's open
        let asked = app.setup_asks(&m.name, agent).cloned();
        let open = self.agent_ask.as_ref().is_some_and(|(n, a)| *n == m.name && *a == agent);
        if let Some((op, _)) = r.run.as_ref().filter(|_| online && !open && asked.is_none()) {
            let key = (m.name.clone(), agent);
            acts = acts.child(
                ui::line_btn(t, id("run"), 30.)
                    .child(if opening {
                        "Opening terminal"
                    } else if tab {
                        "Terminal open"
                    } else {
                        op.label()
                    })
                    .map(|b| {
                        if opening || tab {
                            return b.opacity(ui::OFF);
                        }
                        b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.agent_ask = Some(key.clone());
                            this.app.update(cx, |s, cx| s.setup_drop_ask(&key.0, key.1, cx));
                            cx.notify();
                        }))
                    }),
            );
        }
        if online && (agent.is_acp() || r.slow) {
            let checking = app.setup_checking(&m.name, agent);
            let b = ui::ghost(t, id("check"), Some(if checking { "Checking" } else { "Check again" }), None);
            let m = m.name.clone();
            acts = acts.child(b.when(checking, |b| b.opacity(ui::OFF)).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    let m = m.clone();
                    this.app.update(cx, |s, cx| s.setup_check(m, agent, cx));
                },
            )));
        }
        // (it works without one: more models come with a provider of the person's own. Copilot doesn't say if it's signed in)
        let more = match agent {
            Agent::OpenCode => Some("Add a provider"),
            Agent::Copilot => Some("Sign in"),
            _ => None,
        };
        let ready = online && m.acp(agent).is_some_and(|a| a.state() == AgyState::Ready);
        if let Some(more) = more.filter(|_| ready) {
            let (waits, name) = (opening || tab, m.name.clone());
            let b = ui::ghost(t, id("provider"), Some(if waits { "Terminal open" } else { more }), None);
            acts = acts
                .child(b.when(waits, |b| b.opacity(ui::OFF)).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.agent_sign_in(&name, agent, "", cx)),
                ));
        }
        if let Some(page) = r.page.clone() {
            acts = acts.child(
                ui::ghost(t, id("page"), Some("Instructions"), None)
                    .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, &page)),
            );
        }
        let line =
            if r.sign_in.is_empty() || agent.is_acp() { r.line.clone() } else { format!("{} Signed out.", r.line) };
        let row = Self::crow(t, agent.name(), Some(line), Some(acts.into_any_element()));
        let said = sign_in_said(app, &m.name, &r.sign_in);
        let card = match (&r.run, &asked) {
            (_, Some(ask)) if online => Some((ask.op, ask.why.clone(), None, ask.op.anyway())),
            (Some((op, cmd)), None) if open && online => {
                let say = if *op == Op::Update {
                    format!(
                        "This command checks for and installs an available update on {}. You can follow it in a \
                         terminal here.",
                        m.label
                    )
                } else {
                    format!("This command installs the agent on {}. You can follow it here.", m.label)
                };
                Some((*op, say, Some(cmd.clone()), op.label()))
            }
            _ => None,
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(row)
            .children(
                said.into_iter().map(|s| {
                    ui::wrap(s).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.bad)
                }),
            )
            .children(card.map(|(op, say, cmd, go)| {
                let (name, anyway) = (m.name.clone(), asked.is_some());
                let drop = name.clone();
                div()
                    .p(px(12.))
                    .rounded(px(ui::R_CARD))
                    .bg(t.bg2)
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        ui::wrap(say).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.ink2),
                    )
                    .children(cmd.map(|c| {
                        ui::wrap(c)
                            .font_family(NUM)
                            .text_size(crate::ui::font(12.))
                            .line_height(relative(1.45))
                            .text_color(t.ink)
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                ui::primary_btn(t, id("go"), 30.).font_weight(FontWeight::SEMIBOLD).child(go).on_click(
                                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.agent_ask = None;
                                        let m = name.clone();
                                        this.app.update(cx, |s, cx| s.setup_run(m, agent, op, anyway, cx));
                                    }),
                                ),
                            )
                            .child(ui::ghost(t, id("no"), Some("Cancel"), None).on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.agent_ask = None;
                                    this.app.update(cx, |s, cx| s.setup_drop_ask(&drop, agent, cx));
                                    cx.notify();
                                },
                            ))),
                    )
            }))
            .into_any_element()
    }

    fn agent_sign_in(&mut self, machine: &str, agent: Agent, account: &str, cx: &mut Context<Self>) {
        let m = machine.to_string();
        self.app.update(cx, |s: &mut AppState, cx| {
            if agent.is_acp() {
                return s.acp_open(m, agent, AgyRun::SignIn, cx);
            }
            let known = s.accounts().into_iter().find(|a| a.id == account);
            let a = known.unwrap_or_else(|| {
                let mut a = crate::accounts::blank(account);
                a.agent = agent;
                a
            });
            s.start_sign_in(m, &a, (agent == Agent::Codex).then_some("chatgpt"), cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGY: Agent = Agent::Antigravity;

    fn machine(v: serde_json::Value) -> sb_core::Machine {
        let mut m = serde_json::json!({"name": "studio", "label": "Studio", "online": true, "sessions": []});
        m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        let raw = serde_json::from_value(serde_json::json!({"machines": [m]})).unwrap();
        sb_core::model::normalize(&raw, 1791782400.).machines.remove(0)
    }

    #[test]
    fn a_server_that_says_nothing_of_agents_adds_no_rows() {
        let m = machine(serde_json::json!({}));
        assert!([Agent::Claude, Agent::Codex].iter().chain(&Agent::ACP).all(|a| agent_row(&m, *a).is_none()));
    }

    #[test]
    fn answering_is_a_switch_of_its_own_for_each_computer() {
        let of = |v: serde_json::Value| -> ApiMachineRow {
            let mut m = serde_json::json!({"name": "studio", "label": "Studio", "features": ["agy_answers"]});
            m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(m).unwrap()
        };
        let (off, on) = (of(serde_json::json!({"agy_answers": false})), of(serde_json::json!({"agy_answers": true})));
        let (is, says) = agy_answers_row(AGY, &off, true).unwrap();
        assert!(
            !is && says.contains("Answer Antigravity permission requests")
                && says.contains("permission requests are denied automatically"),
            "{says}"
        );
        assert!(says.contains("Anyone with access to your Switchboard can answer."), "{says}");
        assert!(agy_answers_row(AGY, &on, true).unwrap().0);
        assert!(agy_answers_row(AGY, &off, false).is_none(), "no Antigravity chats, nothing to answer");
        assert!(agy_answers_row(AGY, &on, false).is_some(), "one that is on never hides");
        assert!(agy_answers_row(AGY, &of(serde_json::json!({})), true).is_none(), "an older server");
        assert!(
            agy_answers_row(AGY, &of(serde_json::json!({"agy_answers": false, "features": []})), true).is_none(),
            "an older helper"
        );
        let file =
            agy_answers_row(AGY, &of(serde_json::json!({"agy_answers": false, "answer_file": true})), true).unwrap();
        assert!(file.1.contains("answer.on") && !file.1.contains("When off"), "{}", file.1);
    }

    #[test]
    fn answering_claude_says_all_it_changes() {
        let of = |v: serde_json::Value| -> Option<(bool, String)> {
            let mut m = serde_json::json!({"name": "studio", "label": "Studio", "features": ["claude_answers"], "os": "linux",
                "claude_answers": false, "versions": {"claude": "2.1.358"}});
            m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            claude_answers_row(&serde_json::from_value(m).unwrap())
        };
        let (on, says) = of(serde_json::json!({})).unwrap();
        assert!(
            !on && says.contains("Anyone with access to your Switchboard") && says.contains("small program on Studio")
        );
        assert!(!says.contains("tested") && !says.contains("Update to"), "{says}");
        assert!(of(serde_json::json!({"os": "mac"})).unwrap().1.contains("hasn't been tested on a Mac yet"));
        assert!(of(serde_json::json!({"os": "windows"})).unwrap().1.contains("hasn't been tested on Windows yet"));
        for (v, old) in [("2.1.357", true), ("2.1.1000", false), ("2.2", false), ("1.9.999", true)] {
            let (_, says) = of(serde_json::json!({"versions": {"claude": v}})).unwrap();
            assert_eq!(says.contains(&format!("Studio has Claude Code {v}. Update to")), old, "{says}");
        }
        assert!(of(serde_json::json!({"features": []})).is_none(), "an older helper");
        assert!(of(serde_json::json!({"claude_answers": null})).is_none(), "an older server");
        assert!(of(serde_json::json!({"versions": {}})).is_none(), "no Claude Code there");
        assert!(
            of(serde_json::json!({"versions": {}, "claude_answers": true})).unwrap().0,
            "one that is on never hides"
        );
        assert!(of(serde_json::json!({"answer_file": true})).unwrap().1.contains("answer.on"));
    }

    #[gpui::test]
    fn open_settings_in_a_chat_shows_the_row_itself(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &["idle"]);
        app.update(cx, |s, _| {
            s.snap.machines[0].agent_setup = machine(serde_json::json!({"agent_setup": {
            "claude": {"version": "2.1.0"}, "codex": {"version": "0.60.0"}}}))
            .agent_setup
        });
        let w = cx.add_window(|window, cx| SettingsView::new(super::super::Section::Machines, window, cx));
        let mut v = gpui::VisualTestContext::from_window(w.into(), cx);
        v.simulate_resize(gpui::size(px(720.), px(500.)));
        let row: ApiMachineRow = serde_json::from_value(serde_json::json!({
            "name": "studio", "label": "Studio", "features": ["agy_answers"], "agy_answers": false}))
        .unwrap();
        for reveal in [None, Some(AGY)] {
            w.update(&mut v, |s, _, cx| {
                s.open_machine("studio".into(), cx);
                s.machines = Some(Ok(sb_core::api::ApiMachines { machines: vec![row.clone()], ..Default::default() }));
                s.answers_reveal = reveal;
                cx.notify();
            })
            .unwrap();
            v.run_until_parked();
            v.update(|window, _| window.refresh());
            v.run_until_parked();
            w.update(&mut v, |s, _, _| {
                assert!(s.answers_reveal.is_none(), "once, then the page stays where the person scrolls it");
                // (at the top it stands at its heading, just under the page's edge)
                assert_eq!(s.scroll.offset().y < px(-60.), reveal.is_some(), "{:?}", s.scroll.offset());
            })
            .unwrap();
        }
    }

    /// Studio with these chats of Antigravity's, by status, and the setting on.
    fn with_agy(cx: &mut gpui::TestAppContext, chats: &[&str]) -> gpui::Entity<AppState> {
        let app = cx.update(crate::state::init_for_test);
        let of = |(i, st): (usize, &&str)| serde_json::json!({"sid": format!("a{i}"), "title": "Tidy", "agent": "antigravity", "status": st});
        let chats: Vec<_> = chats.iter().enumerate().map(of).collect();
        app.update(cx, |s, _| {
            s.snap.machines = vec![machine(serde_json::json!({ "sessions": chats }))];
            s.prefs = serde_json::from_str(r#"{"antigravity": true}"#).ok();
        });
        app
    }

    #[gpui::test]
    fn the_switch_moves_at_once_and_goes_back_with_the_reason(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &[]);
        for was in [true, false] {
            app.update(cx, |s, cx| {
                s.prefs.as_mut().unwrap().antigravity = Some(was);
                s.set_acp_chats(AGY, !was, cx);
                assert_eq!((s.acp_chats(AGY), s.acp_chats_err.clone()), (Some(!was), None));
                s.set_acp_chats(AGY, was, cx);
                assert_eq!(s.acp_chats(AGY), Some(!was), "one save at a time");
            });
            // there is no server in a test: nothing can be saved
            cx.run_until_parked();
            app.read_with(cx, |s, _| {
                assert_eq!(s.acp_chats(AGY), Some(was));
                assert!(s.acp_chats_err.is_some());
            });
        }
    }

    #[gpui::test]
    fn an_older_server_has_no_switch(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &[]);
        app.update(cx, |s, cx| {
            s.prefs = serde_json::from_str("{}").ok();
            s.set_acp_chats(AGY, true, cx);
            assert_eq!((s.acp_chats(AGY), s.agy_busy.len()), (None, 0), "and nothing is sent");
        });
    }

    #[gpui::test]
    fn turning_it_off_says_what_happens_to_the_chats(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &["busy", "waiting", "idle"]);
        assert_eq!(app.read_with(cx, |s, _| s.acp_chat_count(AGY)), (3, 1, 1, false));
        let says = agy_off_says("Antigravity", 3, 2, 1, true);
        assert!(says.contains("3 Antigravity chats stay in the list") && says.contains("new messages"), "{says}");
        assert!(says.contains("2 chats will finish their current replies") && says.contains("denied"), "{says}");
        assert!(says.contains("1 chat is waiting for permission"), "{says}");
        assert!(says.contains("already waiting will still be sent"), "{says}");
        let quiet = agy_off_says("Antigravity", 1, 0, 0, false);
        assert!(!quiet.contains("finish") && !quiet.contains("permission"), "{quiet}");
        app.update(cx, |s, _| s.snap.machines[0].sessions[0].queued = 1);
        assert!(app.read_with(cx, |s, _| s.acp_chat_count(AGY)).3);
        assert_eq!(with_agy(cx, &[]).read_with(cx, |s, _| s.acp_chat_count(AGY)).0, 0, "nothing to ask about");
    }

    #[test]
    fn the_switch_says_what_is_needed_until_the_agents_own_row_does() {
        let none = machine(serde_json::json!({}));
        assert!(agy_note(AGY, &[], &none, true).contains("installed on Studio"));
        assert!(!agy_note(AGY, &[], &none, false).contains("Studio"));
        let there = machine(serde_json::json!({"antigravity": {"state": "missing"}}));
        assert!(!agy_note(AGY, &[], &there, true).contains("Studio"), "its row says it isn't installed");
        assert!(!agy_note(AGY, &[], &there, true).contains("Auto"), "an older one there doesn't see to it");
        let asks = machine(serde_json::json!({"antigravity": {"state": "ok"}, "features": ["agy_asks"]}));
        assert!(
            agy_note(AGY, &[], &asks, true).contains("even in Auto mode")
                && !agy_note(Agent::OpenCode, &[], &asks, true).contains("Auto")
        );

        let tower = machine(serde_json::json!({"os": "windows", "label": "Tower"}));
        assert!(!agy_note(AGY, std::slice::from_ref(&tower), &there, true).contains("Windows"));
        assert!(agy_note(AGY, std::slice::from_ref(&tower), &tower, true).contains("installed on Tower"));
    }

    #[test]
    fn claude_codes_version_shows_in_one_place() {
        assert!(!says_claude(&machine(serde_json::json!({}))), "an older server: the row above stays");
        assert!(says_claude(&machine(serde_json::json!({"agent_setup": {"claude": {"version": "2.1.0"}}}))));
    }

    #[test]
    fn a_slow_one_can_be_checked_again_and_signed_in_to() {
        let m = machine(serde_json::json!({
            "agent_setup": {"claude": {"state": "unknown", "version": null, "action": "install", "command": "get it"}},
            "accounts": [{"id": "default", "name": "Personal", "agent": "claude", "signed_in": false}]}));
        let r = agent_row(&m, Agent::Claude).unwrap();
        assert!(
            r.slow && r.line.contains("Couldn’t verify the installation") && !r.line.contains("missing"),
            "{}",
            r.line
        );
        assert_eq!(r.sign_in.len(), 1);
    }

    fn out(names: &[&str]) -> Vec<(String, String)> {
        names.iter().map(|n| (n.to_lowercase(), n.to_string())).collect()
    }

    #[gpui::test]
    fn a_refused_sign_in_is_said_on_its_own_computer(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        // there is no server in a test: the sign-in can't start
        let a = crate::accounts::blank("work");
        app.update(cx, |s, cx| s.start_sign_in("studio".into(), &a, None, cx));
        assert!(app.read_with(cx, |s, _| sign_in_said(s, "studio", &out(&["Work"])).is_empty()), "it still waits");
        cx.run_until_parked();
        app.read_with(cx, |s, _| {
            let said = sign_in_said(s, "studio", &out(&["Work"]));
            assert!(said.len() == 1 && said[0].ends_with('.'), "{said:?}");
            assert!(sign_in_said(s, "studio", &out(&["Work", "Personal"]))[0].starts_with("Work: "));
            assert!(sign_in_said(s, "laptop", &out(&["Work"])).is_empty());
            assert!(!s.sign_in_waiting("studio", "work"), "and it can be tried again");
        });
    }

    #[test]
    fn each_agent_offers_what_can_be_done_there() {
        let m = machine(serde_json::json!({
            "agent_setup": {"claude": {"version": "2.1.4", "action": "update", "command": "claude update"},
                            "codex": {"version": null, "action": "install", "command": "get codex"}},
            "accounts": [{"id": "default", "name": "Personal", "agent": "claude", "signed_in": true},
                         {"id": "work", "name": "Work", "agent": "claude", "signed_in": false},
                         {"id": "bot", "name": "Bot", "agent": "claude", "signed_in": false, "auth": "api_key"},
                         {"id": "codex", "name": "Codex", "agent": "codex", "signed_in": false}]}));
        let claude = agent_row(&m, Agent::Claude).unwrap();
        assert_eq!(claude.run, Some((Op::Update, "claude update".into())));
        assert_eq!(claude.sign_in, [("work".to_string(), "Work".to_string())]);
        let codex = agent_row(&m, Agent::Codex).unwrap();
        assert_eq!(
            (codex.line.as_str(), codex.run),
            (
                "The agent is missing or couldn't start. Check its installation.",
                Some((Op::Install, "get codex".into()))
            )
        );
        assert!(codex.sign_in.is_empty(), "nothing to sign in to before it is there");
        assert!(agent_row(&m, Agent::Antigravity).is_none(), "its setting is off");
        let tower = agent_row(
            &machine(serde_json::json!({"os": "windows",
                "agent_setup": {"codex": {"version": "0.180.0", "action": "update", "command": "codex update"}},
                "accounts": [{"id": "codex", "name": "Codex", "agent": "codex", "signed_in": false}]})),
            Agent::Codex,
        )
        .unwrap();
        assert!(tower.line.starts_with("Version 0.180.0.") && tower.line.contains("Windows terminal"));
        assert!(tower.run.is_some() && tower.sign_in.is_empty(), "no chats there to sign in for");
        let agy = |v: serde_json::Value| agent_row(&machine(serde_json::json!({"antigravity": v})), Agent::Antigravity);
        let out = agy(serde_json::json!({"state": "signed_out", "version": "1.6.4"})).unwrap();
        assert_eq!((out.sign_in.len(), out.run), (1, None));
        let far = agy(serde_json::json!({"state": "signed_out", "can_sign_in": false})).unwrap();
        assert!(far.sign_in.is_empty() && far.line.ends_with(talk::NO_SIGN_IN));
        let nobody_knows = agy(serde_json::json!({"state": "ok", "version": "1.6.4", "can_sign_in": false})).unwrap();
        assert_eq!(nobody_knows.line, far.line);
        // nobody knows yet, or a word from a newer helper: the row stays, and never says it is missing
        for word in ["unknown", "later"] {
            let r = agy(serde_json::json!({"state": word, "install": {"command": "get it"}})).unwrap();
            assert!(r.line.contains("couldn't verify") && !r.line.contains("installed"), "{}", r.line);
            assert_eq!(r.run.is_some(), word == "unknown");
        }
    }

    #[test]
    fn opencode_has_rows_of_its_own() {
        let oc = Agent::OpenCode;
        let row = |v: serde_json::Value| agent_row(&machine(serde_json::json!({"opencode": v})), oc);
        let ready =
            row(serde_json::json!({"state": "ok", "version": "2.6.7", "install": {"command": "opencode upgrade"}}));
        let ready = ready.unwrap();
        assert_eq!((ready.line.as_str(), ready.sign_in.len()), ("Version 2.6.7.", 0), "it works without a sign-in");
        assert_eq!(ready.run, Some((Op::Update, "opencode upgrade".into())));
        let old = row(serde_json::json!({"state": "old", "version": "1.2.3", "need": "2.6.0",
            "install": {"command": "opencode upgrade"}}));
        assert!(old.unwrap().line.starts_with("Update OpenCode on Studio to 2.6.0 or newer. You have 1.2.3."));
        // the server says nothing of a computer whose helper is too old for it
        let none = machine(serde_json::json!({"antigravity": {"state": "ok"}}));
        assert!(agent_row(&none, oc).is_none() && agy_note(oc, &[], &none, true).contains("update the helper there"));
        let tower = machine(serde_json::json!({"os": "windows", "label": "Tower"}));
        let note = agy_note(oc, std::slice::from_ref(&tower), &tower, true);
        assert!(note.ends_with("Windows isn't supported yet."), "{note}");

        let of = |v: serde_json::Value| serde_json::from_value::<ApiMachineRow>(v).unwrap();
        let on = of(serde_json::json!({"name": "studio", "label": "Studio", "features": ["opencode", "agy_answers"],
            "agy_answers": true, "opencode_answers": false}));
        let (is, says) = agy_answers_row(oc, &on, true).unwrap();
        assert!(!is && says.starts_with("Answer OpenCode permission requests"), "one switch each: {says}");
        let old = of(serde_json::json!({"name": "studio", "features": ["agy_answers"], "opencode_answers": false}));
        assert!(agy_answers_row(oc, &old, true).is_none());
    }

    #[test]
    fn copilot_has_rows_of_its_own() {
        let cop = Agent::Copilot;
        let m = machine(serde_json::json!({"copilot": {"state": "ok", "version": "1.0.129", "signed_in": null}}));
        assert_eq!(agent_row(&m, cop).unwrap().line, "Version 1.0.129.");
        assert!(
            agy_note(cop, &[], &m, true)
                .ends_with("Tested with a local model only. GitHub account sign-in hasn't been tested.")
        );
        let of = |v: serde_json::Value| serde_json::from_value::<ApiMachineRow>(v).unwrap();
        let on =
            serde_json::json!({"name": "studio", "label": "Studio", "features": ["copilot"], "copilot_answers": true});
        let (is, says) = agy_answers_row(cop, &of(on), true).unwrap();
        assert!(is && says.starts_with("Answer GitHub Copilot permission requests"), "{says}");
    }

    #[gpui::test]
    fn each_agents_chats_are_counted_and_switched_apart(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &["idle"]);
        app.update(cx, |s, cx| {
            s.prefs.as_mut().unwrap().opencode = Some(false);
            assert_eq!((s.acp_chat_count(AGY).0, s.acp_chat_count(Agent::OpenCode).0), (1, 0));
            s.set_acp_chats(Agent::OpenCode, true, cx);
            assert_eq!((s.acp_chats(AGY), s.acp_chats(Agent::OpenCode)), (Some(true), Some(true)));
        });
        cx.run_until_parked();
        app.read_with(cx, |s, _| {
            assert_eq!((s.acp_chats(AGY), s.acp_chats(Agent::OpenCode)), (Some(true), Some(false)), "put back");
            assert_eq!(s.acp_chats_err.as_ref().map(|e| e.0), Some(Agent::OpenCode));
        });
    }
}
