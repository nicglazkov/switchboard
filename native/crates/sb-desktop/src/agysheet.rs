//! The New sheet's side for Antigravity (#95), OpenCode (#715) and GitHub Copilot (#716): the agent to start, shown only while the server
//! offers one of them, what stands in the way on the computer picked, and the button that would clear it.

use gpui::{
    AnyElement, App, ClickEvent, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::*, px, relative,
};
use sb_core::accounts::Agent;
use sb_core::net::NewRequest;
use sb_core::talk::{self, AgyState, UnsureStart};

use super::NewSheet;
use crate::acct_ui as au;
use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

/// How long the server knows a start by its id: after that the same id would start a second chat.
const SAME_START: f64 = 14. * 60.;

/// The id a start goes out under: the last one's when that may have arrived and asked for exactly this, else a new one.
fn start_id(last: Option<&UnsureStart>, body: &str, now: f64) -> String {
    match last.filter(|u| u.body == body && now >= u.at && now - u.at < SAME_START) {
        Some(u) => u.id.clone(),
        None => talk::new_id(),
    }
}

impl NewSheet {
    /// The chat starts in this one (Antigravity, OpenCode). Never where the server doesn't offer it.
    pub(super) fn acp(&self, cx: &App) -> Option<Agent> {
        self.agy.filter(|a| self.app.read(cx).snap.acp_on(*a))
    }

    pub(super) fn agy_on(&self, cx: &App) -> bool {
        self.acp(cx).is_some()
    }

    /// That agent on the computer picked, as the server has it.
    fn agy_here(&self, cx: &App) -> Option<talk::ApiAcp> {
        self.app.read(cx).snap.machine(&self.machine)?.acp(self.agy?).cloned()
    }

    /// Why that agent can't start on the computer picked, when it can't.
    pub(super) fn agy_why_not(&self, cx: &App) -> Option<String> {
        if self.is_auto() {
            return None;
        }
        let (label, agent) = (self.label(cx), self.agy?);
        match self.agy_here(cx) {
            Some(a) => a.why_not(agent, &label),
            None if self.agy_never(cx) => Some(format!("{} chats run on macOS and Linux for now.", agent.name())),
            None => Some(format!(
                "{} is unavailable on {label}. Check its installation or choose another computer.",
                agent.name()
            )),
        }
    }

    /// Its system is one that agent's chats don't run on, so looking again is no help.
    fn agy_never(&self, cx: &App) -> bool {
        let os = self.app.read(cx).snap.machine(&self.machine).and_then(|m| m.os.as_deref());
        self.agy.is_some_and(|a| a != Agent::Antigravity && sb_core::talk::held_back(a, os))
    }

    pub fn pick_agent(&mut self, agent: Agent, cx: &mut Context<Self>) {
        self.error = None;
        self.extra = None;
        self.agy = agent.is_acp().then_some(agent);
        self.agy_pick.is_for(self.agy);
        cx.notify();
        if self.agy.is_none() {
            let have = if self.on_codex(cx) { Agent::Codex } else { Agent::Claude };
            if have != agent {
                let accts = self.app.read(cx).accounts();
                match accts.iter().find(|a| a.agent == agent) {
                    Some(a) => self.pick_account(a, cx),
                    None => {
                        self.account = None;
                        self.codex_bare = agent == Agent::Codex;
                        if let Some(m) = self.codex_first(cx).filter(|_| self.codex_bare) {
                            self.set_machine(m, cx);
                        }
                    }
                }
            }
            if self.is_auto() {
                self.preview(cx);
            }
            return;
        }
        self.adding = false;
        // Keep Auto when Auto has a ready computer for this agent; otherwise pick a computer that knows of it.
        if self.is_auto() && self.app.read(cx).snap.auto_ready_for(agent, None) {
            self.preview(cx);
            return;
        }
        let next = {
            let snap = &self.app.read(cx).snap;
            let known = |m: &&sb_core::Machine| {
                m.acp(agent).is_some() && !m.is_offline() && sb_core::setup::allows_start(m, agent)
            };
            if snap.machine(&self.machine).is_some_and(|m| known(&m)) {
                None
            } else {
                let ready = |m: &&sb_core::Machine| m.acp(agent).is_some_and(|a| a.state() == AgyState::Ready);
                let all = || snap.machines.iter().filter(known);
                all().find(ready).or_else(|| all().next()).map(|m| m.name.clone())
            }
        };
        if let Some(m) = next {
            self.set_machine(m, cx);
        }
    }

    /// Claude, Codex, and those of Agent::ACP. None while the server offers none of the latter and Codex is nowhere or
    /// in the account menu: the sheet is as it always was.
    pub(super) fn agent_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        // Codex with no account yet is offered too: the sheet says what each computer lacks.
        let account = app.accounts().iter().any(|a| a.agent == Agent::Codex);
        let there = |s: &sb_core::setup::ApiSetup| s.version.is_some() || s.slow() || s.action.is_some();
        let mut setups = app.snap.machines.iter().filter_map(|m| m.agent_setup.as_ref()?.get("codex"));
        let codex = account || self.codex_bare || setups.any(there);
        let mut more = std::collections::BTreeMap::new();
        for m in &app.snap.machines {
            if (self.is_auto() && m.is_offline()) || (!self.is_auto() && m.name != self.machine) {
                continue;
            }
            for (key, fields) in &m.agent_features {
                if super::startfields::additional(key, fields) {
                    let name = fields.iter().find_map(|s| s.strip_prefix("new_name=")).unwrap_or(key);
                    more.entry(key.clone()).or_insert((name.to_owned(), m.name.clone()));
                }
            }
        }
        if more.is_empty()
            && self.extra.is_none()
            && !Agent::ACP.iter().any(|a| app.snap.acp_on(*a))
            && (account || !codex)
        {
            return None; // (with an account of it, Codex is in the account menu)
        }
        let now = if let Some(a) = self.acp(cx) {
            a
        } else if self.on_codex(cx) {
            Agent::Codex
        } else {
            Agent::Claude
        };
        let there = |a: &Agent| match a {
            Agent::Codex => codex,
            a => !a.is_acp() || app.snap.acp_on(*a),
        };
        let agents = [Agent::Claude, Agent::Codex].into_iter().chain(Agent::ACP);
        let mut row = agents.filter(there).fold(ui::seg_box(t).max_w_full().flex_wrap(), |row, a| {
            let on = self.extra.is_none() && a == now;
            // The sheet's own words: with whole names, five don't fit beside each other.
            let name = match a {
                Agent::Claude => "Claude",
                Agent::Copilot => "Copilot",
                a => a.name(),
            };
            row.child(
                ui::seg_btn(t, gpui::SharedString::from(format!("nw-agent-{name}")), on, false)
                    .aria_label(name)
                    .child(au::outline_mark(t, a, 14., if on { t.ink } else { t.dim }))
                    .child(name)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_agent(a, cx))),
            )
        });
        for (key, (name, machine)) in more {
            let on = self.extra.as_ref().is_some_and(|x| x.key == key);
            row = row.child(
                ui::seg_btn(t, gpui::SharedString::from(format!("nw-extra-{key}")), on, false).child(name).on_click(
                    cx.listener(move |s, _: &ClickEvent, _, cx| {
                        if on {
                            return;
                        }
                        s.agy = None;
                        s.account = None;
                        s.codex_bare = false;
                        s.set_machine(machine.clone(), cx);
                        s.extra = Some(super::startfields::Extra { key: key.clone(), ..Default::default() });
                        cx.notify();
                    }),
                ),
            );
        }
        Some(row.into_any_element())
    }

    /// What stands in the way on the computer picked, and what clears it. None when a chat can start there.
    pub(super) fn agy_box(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        if self.offline(cx) {
            return None; // (the foot says so)
        }
        let (why, agent) = (self.agy_why_not(cx)?, self.agy?);
        let here = self.agy_here(cx).unwrap_or_default();
        let app = self.app.read(cx);
        let (opening, checking) = (app.setup_opening(&self.machine, agent), app.setup_checking(&self.machine, agent));
        let mut acts = div().flex().flex_wrap().items_center().gap(px(8.));
        let mut command = None;
        if let Some((run, label, cmd)) = here.fix() {
            command = cmd.map(str::to_string);
            let signing = app.acp_signing(&self.machine, agent);
            let word = match run {
                sb_core::talk::AgyRun::SignIn if signing => "Signing in",
                _ if signing && !opening => "In a tab",
                _ => "Opening",
            };
            let b = ui::line_btn(t, "nw-agy-fix", 30.).child(if opening || signing { word } else { label });
            acts = acts.child(if opening || signing {
                b.opacity(ui::OFF)
            } else {
                b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let m = this.machine.clone();
                    this.app.update(cx, |s, cx| s.acp_open(m, agent, run, cx));
                }))
            });
        }
        let b = ui::ghost(t, "nw-agy-check", Some(if checking { "Checking" } else { "Check again" }), None);
        let b = b.when(checking, |b| b.opacity(ui::OFF)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            let m = this.machine.clone();
            this.app.update(cx, |s, cx| s.setup_check(m, agent, cx));
        }));
        acts = acts.children((!self.agy_never(cx)).then_some(b));
        if let Some(page) = here.install.as_ref().and_then(|i| i.page.clone()).filter(|p| p.starts_with("https://")) {
            let word = if agent == Agent::Antigravity { "Google's instructions" } else { "Instructions" };
            acts = acts.child(
                ui::ghost(t, "nw-agy-page", Some(word), None)
                    .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, &page)),
            );
        }
        let asked = app.setup_asks(&self.machine, agent).cloned();
        if let Some(op) = asked.as_ref().map(|a| a.op) {
            acts = acts.child(ui::line_btn(t, "nw-agy-anyway", 30.).child(op.anyway()).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    let m = this.machine.clone();
                    this.app.update(cx, |s, cx| s.setup_run(m, agent, op, true, cx));
                },
            )));
        }
        let no_sign_in = here.state() == AgyState::SignedOut && !here.may_sign_in();
        let dim =
            |text: String| ui::wrap(text).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.dim);
        Some(
            div()
                .p(px(12.))
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(t.line2)
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(ui::wrap(why).text_size(crate::ui::font(13.)).line_height(relative(1.45)).text_color(t.ink))
                .when(no_sign_in, |d| d.child(dim(talk::NO_SIGN_IN.into())))
                .when_some(command, |d, c| {
                    d.child(dim(format!("This runs on {}, in a terminal you see here:", self.label(cx)))).child(
                        ui::wrap(c)
                            .font_family(NUM)
                            .text_size(crate::ui::font(12.))
                            .line_height(relative(1.45))
                            .text_color(t.ink2),
                    )
                })
                .children(asked.map(|a| dim(a.why)))
                .child(acts)
                .into_any_element(),
        )
    }

    pub(super) fn agy_request(
        &self,
        agent: Agent,
        folder: String,
        create: bool,
        prompt: String,
        trust: bool,
        cx: &App,
    ) -> NewRequest {
        let (model, effort) = self.agy_sends(cx);
        NewRequest {
            machine: self.machine.clone(),
            folder,
            create,
            prompt,
            mode: "normal".into(),
            trust,
            model,
            effort,
            agent: Some(agent.key().into()),
            ..Default::default()
        }
    }

    /// The id for this start, and what it asks for (kept to know the same start again).
    pub(super) fn agy_once(&self, req: &NewRequest, cx: &App) -> (String, String) {
        let body = serde_json::to_string(req).unwrap_or_default();
        let app = self.app.read(cx);
        let fallback = start_id(app.settings.unsure_start.as_ref(), &body, AppState::now());
        (app.work_id("Start", &serde_json::json!(req), fallback), body)
    }

    /// `msg` went out as a start of this agent's and nobody knows if it arrived: starting it again counts once.
    pub(super) fn agy_doubt(&self, msg: &str, cx: &App) -> Option<Agent> {
        let app = self.app.read(cx);
        let now = AppState::now();
        let u = app.settings.unsure_start.as_ref()?;
        let body = serde_json::from_str::<serde_json::Value>(&u.body).unwrap_or_default();
        let same = now >= u.at && now - u.at < SAME_START && body["prompt"].as_str().map(str::trim) == Some(msg.trim());
        Agent::known(body["agent"].as_str()).filter(|a| same && a.is_acp() && app.snap.acp_on(*a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_that_may_have_arrived_goes_out_under_its_own_id_again() {
        let u = UnsureStart { body: "a".into(), id: "one".into(), at: 1000. };
        assert_eq!(start_id(Some(&u), "a", 1010.), "one");
        // another message, or so late that the server no longer knows the id: a new start
        assert_ne!(start_id(Some(&u), "b", 1010.), "one");
        assert_ne!(start_id(Some(&u), "a", 1000. + SAME_START), "one");
        assert_ne!(start_id(None, "a", 1010.), start_id(None, "a", 1010.));
    }

    use sb_core::CoreError;

    /// The sheet over a board of two computers, with Antigravity as the server words it on the first.
    fn sheet(agy: serde_json::Value, cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<NewSheet> {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"machines": [
                {"name": "studio", "label": "Studio", "online": true, "sessions": [], "antigravity": agy},
                {"name": "tower", "label": "Tower", "online": true, "sessions": []}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        cx.run_until_parked();
        w
    }

    #[gpui::test]
    fn with_antigravity_off_the_sheet_is_as_it_was(cx: &mut gpui::TestAppContext) {
        let w = sheet(serde_json::Value::Null, cx);
        w.update(cx, |s, _, cx| {
            let t = Theme::dark();
            assert!(s.agent_row(&t, cx).is_none());
            s.agy = Some(Agent::Antigravity); // (it was picked, and then the server's switch went off)
            assert!(!s.agy_on(cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn codex_says_what_each_computer_lacks(cx: &mut gpui::TestAppContext) {
        let w = sheet(serde_json::Value::Null, cx);
        let board = |w: &gpui::WindowHandle<NewSheet>, accounts: serde_json::Value, cx: &mut gpui::TestAppContext| {
            let app = w.update(cx, |s, _, _| s.app.clone()).unwrap();
            app.update(cx, |a, cx| {
                let f = serde_json::json!(["codex", "codex_default"]);
                let raw = serde_json::json!({"machines": [
                    {"name": "studio", "label": "Studio", "online": true, "os": "mac", "sessions": [], "features": f,
                     "agent_setup": {"codex": {"version": null, "action": "install", "command": "get it"}}},
                    {"name": "laptop", "label": "Laptop", "online": true, "os": "mac", "sessions": [], "features": f,
                     "accounts": accounts, "agent_setup": {"codex": {"version": "0.179.0", "signed_in": false}}},
                    {"name": "tower", "label": "Tower", "online": true, "os": "windows", "sessions": [], "features": f}]});
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
                cx.notify();
            });
            cx.run_until_parked();
        };
        board(&w, serde_json::json!([]), cx);
        w.update(cx, |s, _, cx| {
            let t = Theme::dark();
            assert!(s.agent_row(&t, cx).is_some(), "Codex is on one of them, with no account yet");
            s.set_machine("studio".into(), cx);
            s.pick_agent(Agent::Codex, cx);
            for (m, why, button) in [
                ("studio", "Codex isn't installed on Studio.", Some("Install")),
                ("laptop", "Codex isn't signed in on Laptop.", Some("Sign in")),
                ("tower", "Update Switchboard on that Windows computer to run Codex chats.", None),
            ] {
                s.set_machine(m.into(), cx);
                assert_eq!(s.codex_here(cx), Some(sb_core::setup::CodexThere::No(why.into(), button)));
                assert!(s.codex_box(&t, cx).is_some() && !s.can_start(cx));
                assert_eq!(s.where_text(cx), why);
            }
            s.set_machine("laptop".into(), cx);
        })
        .unwrap();
        // signed in while the sheet is open: its Default account is taken, and the chat can start
        let own = serde_json::json!([{"id": "codex-default", "name": "Default", "agent": "codex", "signed_in": true}]);
        board(&w, own, cx);
        w.update(cx, |s, _, cx| {
            s.codex_fits(cx);
            assert_eq!(s.codex_account(cx).map(|a| a.id).as_deref(), Some("codex-default"));
            assert!(!s.codex_bare && s.codex_box(&Theme::dark(), cx).is_none() && s.can_start(cx));
            s.set_machine("studio".into(), cx);
            assert!(!s.can_start(cx) && s.where_text(cx).starts_with("Codex isn't installed"));
            s.pick_agent(Agent::Claude, cx);
            assert!(!s.on_codex(cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn antigravity_says_what_stands_in_the_way(cx: &mut gpui::TestAppContext) {
        let w = sheet(serde_json::json!({"state": "signed_out", "signed_in": false}), cx);
        w.update(cx, |s, _, cx| {
            let t = Theme::dark();
            assert!(s.agent_row(&t, cx).is_some());
            s.set_machine("tower".into(), cx);
            s.pick_agent(Agent::Antigravity, cx);
            assert_eq!(s.machine, "studio", "the computer that knows of it");
            assert!(s.agy_on(cx) && s.agy_why_not(cx).is_some() && s.agy_box(&t, cx).is_some());
            s.set_machine("tower".into(), cx);
            assert_eq!(
                s.agy_why_not(cx).as_deref(),
                Some("Antigravity is unavailable on Tower. Check its installation or choose another computer.")
            );
            s.pick_agent(Agent::Claude, cx);
            assert!(!s.agy_on(cx));
        })
        .unwrap();
        let w = sheet(serde_json::json!({"state": "ok", "signed_in": null}), cx);
        w.update(cx, |s, _, cx| {
            s.set_machine("studio".into(), cx);
            s.pick_agent(Agent::Antigravity, cx);
            assert_eq!(s.agy_why_not(cx), None, "nobody asked yet: it may start");
        })
        .unwrap();
    }

    #[gpui::test]
    fn opencode_is_offered_only_where_the_server_has_it(cx: &mut gpui::TestAppContext) {
        let w = sheet(serde_json::json!({"state": "ok", "signed_in": true}), cx);
        w.update(cx, |s, _, cx| {
            // (Studio's helper is an older one, so the server says nothing of OpenCode there)
            s.pick_agent(Agent::OpenCode, cx);
            assert!(!s.agy_on(cx) && s.acp(cx).is_none());
            let tower = serde_json::from_value(serde_json::json!({"state": "ok"})).ok();
            s.app.update(cx, |a, _| a.snap.machines.iter_mut().find(|m| m.name == "tower").unwrap().opencode = tower);
            s.set_machine("studio".into(), cx);
            assert_eq!(
                s.agy_why_not(cx).as_deref(),
                Some("OpenCode is unavailable on Studio. Check its installation or choose another computer.")
            );
            let os = |s: &NewSheet, os: &str, cx: &mut Context<NewSheet>| {
                let os = Some(os.to_string());
                s.app.update(cx, |a, _| a.snap.machines.iter_mut().find(|m| m.name == "studio").unwrap().os = os);
            };
            os(s, "windows", cx);
            assert_eq!(s.agy_why_not(cx).as_deref(), Some("OpenCode chats run on macOS and Linux for now."));
            os(s, "mac", cx);
            s.pick_agent(Agent::OpenCode, cx);
            assert_eq!((s.machine.as_str(), s.acp(cx), s.agy_why_not(cx)), ("tower", Some(Agent::OpenCode), None));
            let req = s.agy_request(Agent::OpenCode, "~/code".into(), false, "hello".into(), false, cx);
            assert_eq!(req.agent.as_deref(), Some("opencode"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_start_with_no_answer_is_not_made_twice(cx: &mut gpui::TestAppContext) {
        let w = sheet(serde_json::json!({"state": "ok", "signed_in": true}), cx);
        let app = w.update(cx, |s, _, _| s.app.clone()).unwrap();
        let once = |w: &gpui::WindowHandle<NewSheet>, cx: &mut gpui::TestAppContext| {
            w.update(cx, |s, _, cx| {
                s.set_machine("studio".into(), cx);
                let req = s.agy_request(Agent::Antigravity, "~/code".into(), false, "hello".into(), false, cx);
                assert_eq!(req.agent.as_deref(), Some("antigravity"));
                s.agy_once(&req, cx)
            })
            .unwrap()
        };
        let first = once(&w, cx);
        assert_ne!(first.0, once(&w, cx).0, "nothing is waiting for an answer");
        let _ = app.update(cx, |a, _| a.agy_start_out(first.clone()));
        let lost = Err(CoreError::Timeout);
        let said = app.update(cx, |a, _| a.agy_start_said(&first.0, &lost));
        assert_eq!(said.as_deref(), Some(talk::MAYBE_STARTED));
        assert_eq!(once(&w, cx).0, first.0, "the same start again");
        // the sheet closed and opened again: still the same start, and it says so
        w.update(cx, |_, window, _| window.remove_window()).unwrap();
        let w = cx.add_window(|window, cx| NewSheet::new(app.clone(), None, window, cx));
        cx.run_until_parked();
        assert_eq!(once(&w, cx).0, first.0);
        w.update(cx, |s, _, cx| assert!(s.agy_doubt("hello", cx).is_some() && s.agy_doubt("other", cx).is_none()))
            .unwrap();
        // and so does the harbor's small box: Enter there leaves it alone
        let q = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
        cx.run_until_parked();
        q.update(cx, |s, window, cx| {
            s.set_machine("studio".into(), cx);
            s.agy = Some(Agent::Antigravity);
            s.msg.update(cx, |m, cx| m.set_value("hello", window, cx));
            assert!(s.in_doubt(cx));
            s.start_quick(false, window, cx);
            assert!(!s.is_sending());
        })
        .unwrap();
        assert_eq!(app.update(cx, |a, _| a.agy_start_said(&first.0, &Ok(None))), None);
        assert_ne!(once(&w, cx).0, first.0);
    }

    #[gpui::test]
    fn auto_is_available_for_every_agent_and_one_click_changes_it(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let feats = serde_json::json!(["codex", "antigravity", "opencode", "copilot"]);
            let raw = serde_json::json!({"machines": [
                {"name": "studio", "label": "Studio", "online": true, "os": "mac", "sessions": [],
                 "caps": {"os": "mac", "ram_free_gb": 16.0}, "features": feats,
                 "accounts": [
                     {"id": "default", "name": "Default", "agent": "claude", "signed_in": true},
                     {"id": "codex-default", "name": "Default", "agent": "codex", "signed_in": true}
                 ],
                 "antigravity": {"state": "ok", "signed_in": true},
                 "opencode": {"state": "ok", "signed_in": true},
                 "copilot": {"state": "ok", "signed_in": true}},
                {"name": "laptop", "label": "Laptop", "online": false, "os": "mac", "sessions": [],
                 "caps": {"os": "mac", "ram_free_gb": 32.0}, "features": feats,
                 "antigravity": {"state": "ok", "signed_in": true}}
            ]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        let w = cx.add_window(|window, cx| NewSheet::new(app.clone(), None, window, cx));
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            // Opens on Auto for Claude
            assert!(s.is_auto());
            for agent in [Agent::Claude, Agent::Codex, Agent::Antigravity, Agent::OpenCode, Agent::Copilot] {
                s.pick_agent(agent, cx);
                assert!(s.is_auto(), "stays on Auto for {agent:?}");
                assert!(s.auto_ready(cx), "Auto is ready for {agent:?}");
                assert!(s.can_start(cx), "can start on Auto for {agent:?}");
            }
            s.app.update(cx, |a, _| {
                a.snap.machines[0].agent_features.insert("copilot".into(), vec![]);
            });
            assert!(!s.auto_ready(cx));
            assert!(!s.can_start(cx));
            s.app.update(cx, |a, _| {
                a.snap.machines[0].agent_features.remove("copilot");
            });
            // One click changes from Auto to a specific computer
            s.set_machine("studio".into(), cx);
            assert!(!s.is_auto());
            assert_eq!(s.machine, "studio");
            // And clicking Auto returns to Auto
            s.pick_auto(cx);
            assert!(s.is_auto());
        })
        .unwrap();
        // If Studio goes offline, Auto is no longer ready for any agent (Laptop is also offline)
        app.update(cx, |a, cx| {
            a.snap.machines[0].online = Some(false);
            cx.notify();
        });
        w.update(cx, |s, _, cx| {
            for agent in [Agent::Claude, Agent::Codex, Agent::Antigravity, Agent::OpenCode, Agent::Copilot] {
                assert!(!s.app.read(cx).snap.auto_ready_for(agent, None), "offline computer never ready for {agent:?}");
            }
            assert!(!s.can_start(cx));
        })
        .unwrap();
    }
}
