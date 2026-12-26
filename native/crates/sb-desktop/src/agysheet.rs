//! The New sheet's Antigravity side (#95): the agent to start, shown only while the server offers Antigravity, what
//! stands in the way on the computer picked, and the button that would clear it.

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
    /// The chat starts in Antigravity. Never true where the server doesn't offer it.
    pub(super) fn agy_on(&self, cx: &App) -> bool {
        self.agy && self.app.read(cx).snap.antigravity_on()
    }

    /// Antigravity on the computer picked, as the server has it.
    fn agy_here(&self, cx: &App) -> Option<talk::ApiAntigravity> {
        self.app.read(cx).snap.machine(&self.machine).and_then(|m| m.antigravity.clone())
    }

    /// Why Antigravity can't start on the computer picked, when it can't.
    pub(super) fn agy_why_not(&self, cx: &App) -> Option<String> {
        let label = self.label(cx);
        match self.agy_here(cx) {
            Some(a) => a.why_not(&label),
            None => Some(format!("Antigravity can't run on {label}.")),
        }
    }

    pub fn pick_agent(&mut self, agent: Agent, cx: &mut Context<Self>) {
        self.error = None;
        self.agy = agent == Agent::Antigravity;
        cx.notify();
        if !self.agy {
            let have = if self.codex_account(cx).is_some() { Agent::Codex } else { Agent::Claude };
            if have != agent {
                let accts = self.app.read(cx).accounts();
                match accts.iter().find(|a| a.agent == agent) {
                    Some(a) => self.pick_account(a, cx),
                    None => self.account = None,
                }
            }
            return;
        }
        self.adding = false;
        // (it has no Auto: a computer where it is ready, else the first that knows of it)
        let next = {
            let snap = &self.app.read(cx).snap;
            let known = |m: &&sb_core::Machine| m.antigravity.is_some() && !m.is_offline();
            if snap.machine(&self.machine).is_some_and(|m| known(&m)) {
                None
            } else {
                let ready =
                    |m: &&sb_core::Machine| m.antigravity.as_ref().is_some_and(|a| a.state() == AgyState::Ready);
                let all = || snap.machines.iter().filter(known);
                all().find(ready).or_else(|| all().next()).map(|m| m.name.clone())
            }
        };
        if let Some(m) = next {
            self.set_machine(m, cx);
        }
    }

    /// Claude, Codex, Antigravity. None while the server doesn't offer Antigravity: the sheet is as it always was.
    pub(super) fn agent_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        if !app.snap.antigravity_on() {
            return None;
        }
        let codex = app.accounts().iter().any(|a| a.agent == Agent::Codex);
        let now = if self.agy {
            Agent::Antigravity
        } else if self.codex_account(cx).is_some() {
            Agent::Codex
        } else {
            Agent::Claude
        };
        let agents = [Agent::Claude, Agent::Codex, Agent::Antigravity];
        let row = agents.into_iter().filter(|a| codex || *a != Agent::Codex).fold(ui::seg_box(t), |row, a| {
            let on = a == now;
            // (the sheet's own word for Claude Code is Claude)
            let name = if a == Agent::Claude { "Claude" } else { a.name() };
            row.child(
                ui::seg_btn(t, gpui::SharedString::from(format!("nw-agent-{name}")), on, false)
                    .child(au::outline_mark(t, a, 14., if on { t.ink } else { t.dim }))
                    .child(name)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_agent(a, cx))),
            )
        });
        Some(row.into_any_element())
    }

    /// What stands in the way on the computer picked, and what clears it. None when a chat can start there.
    pub(super) fn agy_box(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        if self.offline(cx) {
            return None; // (the foot says so)
        }
        let why = self.agy_why_not(cx)?;
        let here = self.agy_here(cx).unwrap_or_default();
        let app = self.app.read(cx);
        let (opening, checking) =
            (app.agy_opening(&self.machine), app.setup_checking(&self.machine, Agent::Antigravity));
        let mut acts = div().flex().flex_wrap().items_center().gap(px(8.));
        let mut command = None;
        if let Some((run, label, cmd)) = here.fix() {
            command = cmd.map(str::to_string);
            let signing = app.agy_signing(&self.machine);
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
                    this.app.update(cx, |s, cx| s.agy_open(m, run, cx));
                }))
            });
        }
        let b = ui::ghost(t, "nw-agy-check", Some(if checking { "Checking" } else { "Check again" }), None);
        acts = acts.child(b.when(checking, |b| b.opacity(ui::OFF)).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                let m = this.machine.clone();
                this.app.update(cx, |s, cx| s.setup_check(m, Agent::Antigravity, cx));
            },
        )));
        if let Some(page) = here.install.as_ref().and_then(|i| i.page.clone()).filter(|p| p.starts_with("https://")) {
            acts = acts.child(
                ui::ghost(t, "nw-agy-page", Some("Google's instructions"), None)
                    .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, &page)),
            );
        }
        let asked = app.setup_asks(&self.machine, Agent::Antigravity).cloned();
        if let Some(op) = asked.as_ref().map(|a| a.op) {
            acts = acts.child(ui::line_btn(t, "nw-agy-anyway", 30.).child(op.anyway()).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    let m = this.machine.clone();
                    this.app.update(cx, |s, cx| s.setup_run(m, Agent::Antigravity, op, true, cx));
                },
            )));
        }
        let no_sign_in = here.state() == AgyState::SignedOut && !here.may_sign_in();
        let dim = |text: String| ui::wrap(text).text_size(px(12.)).line_height(relative(1.45)).text_color(t.dim);
        Some(
            div()
                .p(px(12.))
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(t.line2)
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(ui::wrap(why).text_size(px(13.)).line_height(relative(1.45)).text_color(t.ink))
                .when(no_sign_in, |d| d.child(dim(talk::NO_SIGN_IN.into())))
                .when_some(command, |d, c| {
                    d.child(dim(format!("This runs on {}, in a terminal you see here:", self.label(cx)))).child(
                        ui::wrap(c).font_family(NUM).text_size(px(12.)).line_height(relative(1.45)).text_color(t.ink2),
                    )
                })
                .children(asked.map(|a| dim(a.why)))
                .child(acts)
                .into_any_element(),
        )
    }

    pub(super) fn agy_request(&self, folder: String, create: bool, prompt: String, trust: bool) -> NewRequest {
        NewRequest {
            machine: self.machine.clone(),
            folder,
            create,
            prompt,
            mode: "normal".into(),
            trust,
            agent: Some(talk::ANTIGRAVITY.into()),
            ..Default::default()
        }
    }

    /// The id for this start, and what it asks for (kept to know the same start again).
    pub(super) fn agy_once(&self, req: &NewRequest, cx: &App) -> (String, String) {
        let body = serde_json::to_string(req).unwrap_or_default();
        (start_id(self.app.read(cx).settings.unsure_start.as_ref(), &body, AppState::now()), body)
    }

    /// `msg` went out as an Antigravity start and nobody knows if it arrived: starting it again counts once.
    pub(super) fn agy_doubt(&self, msg: &str, cx: &App) -> bool {
        let app = self.app.read(cx);
        let now = AppState::now();
        app.snap.antigravity_on()
            && app.settings.unsure_start.as_ref().is_some_and(|u| {
                let body = serde_json::from_str::<serde_json::Value>(&u.body).unwrap_or_default();
                now >= u.at && now - u.at < SAME_START && body["prompt"].as_str().map(str::trim) == Some(msg.trim())
            })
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
            s.agy = true; // (it was picked, and then the server's switch went off)
            assert!(!s.agy_on(cx));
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
            assert_eq!(s.agy_why_not(cx).as_deref(), Some("Antigravity can't run on Tower."));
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
    fn a_start_with_no_answer_is_not_made_twice(cx: &mut gpui::TestAppContext) {
        let w = sheet(serde_json::json!({"state": "ok", "signed_in": true}), cx);
        let app = w.update(cx, |s, _, _| s.app.clone()).unwrap();
        let once = |w: &gpui::WindowHandle<NewSheet>, cx: &mut gpui::TestAppContext| {
            w.update(cx, |s, _, cx| {
                s.set_machine("studio".into(), cx);
                let req = s.agy_request("~/code".into(), false, "hello".into(), false);
                assert_eq!(req.agent.as_deref(), Some("antigravity"));
                s.agy_once(&req, cx)
            })
            .unwrap()
        };
        let first = once(&w, cx);
        assert_ne!(first.0, once(&w, cx).0, "nothing is waiting for an answer");
        app.update(cx, |a, _| a.agy_start_out(first.clone()));
        let lost = Err(CoreError::Timeout);
        let said = app.update(cx, |a, _| a.agy_start_said(&first.0, &lost));
        assert_eq!(said.as_deref(), Some(talk::MAYBE_STARTED));
        assert_eq!(once(&w, cx).0, first.0, "the same start again");
        // the sheet closed and opened again: still the same start, and it says so
        w.update(cx, |_, window, _| window.remove_window()).unwrap();
        let w = cx.add_window(|window, cx| NewSheet::new(app.clone(), None, window, cx));
        cx.run_until_parked();
        assert_eq!(once(&w, cx).0, first.0);
        w.update(cx, |s, _, cx| assert!(s.agy_doubt("hello", cx) && !s.agy_doubt("other", cx))).unwrap();
        // and so does the harbor's small box: Enter there leaves it alone
        let q = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
        cx.run_until_parked();
        q.update(cx, |s, window, cx| {
            s.set_machine("studio".into(), cx);
            s.agy = true;
            s.msg.update(cx, |m, cx| m.set_value("hello", window, cx));
            assert!(s.in_doubt(cx));
            s.start_quick(false, window, cx);
            assert!(!s.is_sending());
        })
        .unwrap();
        assert_eq!(app.update(cx, |a, _| a.agy_start_said(&first.0, &Ok(None))), None);
        assert_ne!(once(&w, cx).0, first.0);
    }
}
