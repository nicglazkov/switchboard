//! Antigravity (#95), OpenCode (#715) and GitHub Copilot (#716) on setup's page of agents: no accounts of their own. Each card is there only
//! while the server's setting for it is on.

use sb_core::talk::{AgyRun, AgyState, ApiAcp, NO_SIGN_IN};

use super::*;
use crate::state::{AppState, setup_account};

/// The least a card needs, and what's between two.
const CARD: f32 = 290.;
pub(super) const GAP: f32 = 14.;

/// How many cards go side by side in `w`. Four are two and two, so none is left alone under three.
pub(super) fn across(n: usize, w: f32) -> u16 {
    let fit = (((w + GAP) / (CARD + GAP)) as usize).clamp(1, 3);
    if n == 4 && fit == 3 { 2 } else { n.min(fit).max(1) as u16 }
}

/// How it is on this computer.
pub(super) struct AgyHere {
    pub(super) agent: Agent,
    machine: String,
    is: ApiAcp,
}

impl AgyHere {
    /// Signed in for sure. "ok" alone also means that nobody has looked yet. (OpenCode needs no
    /// sign-in, and GitHub Copilot doesn't say.)
    pub(super) fn ready(&self) -> bool {
        self.is.state() == AgyState::Ready && (self.agent != Agent::Antigravity || self.is.signed_in == Some(true))
    }

    /// Counts as an account that's ready. GitHub Copilot needs a sign-in or a model of its own, and doesn't say if it has one.
    pub(super) fn counts(&self) -> bool {
        self.ready() && self.agent != Agent::Copilot
    }
}

impl BoardView {
    /// Those whose setting is on and that this computer can run.
    pub(super) fn acp_here(app: &AppState) -> Vec<AgyHere> {
        let Some(machine) = Self::here_name(app) else { return Vec::new() };
        let here = |agent: Agent| {
            let is = app.snap.machine(&machine)?.acp(agent)?.clone();
            (app.acp_chats(agent) == Some(true)).then(|| AgyHere { agent, machine: machine.clone(), is })
        };
        Agent::ACP.into_iter().filter_map(here).collect()
    }

    /// Their houses in the picture.
    pub(super) fn acp_houses(app: &AppState) -> Vec<(Agent, sb_scene::Account)> {
        let house = |a: AgyHere| (a.agent, if a.counts() { sb_scene::Account::On } else { sb_scene::Account::Off });
        Self::acp_here(app).into_iter().map(house).collect()
    }

    pub(super) fn agy_card(&self, c: &Ctx, s: &Setup, a: &AgyHere) -> AnyElement {
        let t = c.t;
        let (agent, name) = (a.agent, a.agent.name());
        let id = |what: &str| format!("setup-{}-{what}", agent.key());
        let (opening, checking) = (c.app.setup_opening(&a.machine, agent), c.app.setup_checking(&a.machine, agent));
        let said = match a.is.state() {
            _ if a.ready() && agent == Agent::OpenCode => {
                "Ready. You can use OpenCode's free models without signing in."
            }
            _ if a.ready() && agent == Agent::Copilot => {
                "Installed. Sign in to GitHub in Settings or use a model you've configured yourself."
            }
            _ if a.ready() => "Signed in",
            AgyState::Ready => "Installed. Choose Check to see whether you're signed in.",
            AgyState::SignedOut if !a.is.may_sign_in() => NO_SIGN_IN,
            AgyState::SignedOut => {
                "Sign in with a Google account on this computer. Antigravity uses one account per computer."
            }
            AgyState::Missing => "This agent isn't installed on this computer.",
            AgyState::Old => "The installed version is too old. Update the agent, then check again.",
            AgyState::Unknown => "The agent didn't start. Check that it opens on this computer, then try again.",
        };
        let tab = c.app.setup_tab(&a.machine, agent);
        let fix = a.is.fix();
        // Chats of it run here: the button goes on when it's pressed once more.
        let asked = c.app.setup_asks(&a.machine, agent).map(|q| q.op.anyway());
        let why = c.app.setup_why(&a.machine, agent).map(str::to_string);
        let command = fix.and_then(|f| f.2).map(str::to_string);
        let fix = fix.map(|(run, label, _)| {
            let (m, label) = (a.machine.clone(), asked.unwrap_or(label));
            let label = match label {
                _ if opening => "Opening terminal",
                _ if tab => "Running",
                l => l,
            };
            let b = named(ui::line_btn(&t, id("fix"), 32.), label);
            Self::seen(c, s, &id("fix"), b)
                .px(px(14.))
                .aria_label(format!("{label}, {name}"))
                .when(opening || tab, |b| b.opacity(ui::OFF).cursor_default())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.agy_fix(m.clone(), agent, run, cx)))
        });
        // Nothing looks by itself, because a look can bring up a question on that computer.
        let check = (!a.ready()).then(|| {
            let m = a.machine.clone();
            let b = named(ui::line_btn(&t, id("check"), 30.), if checking { "Checking" } else { "Check" });
            Self::seen(c, s, &id("check"), b)
                .aria_label(format!("Check, {name}"))
                .when(checking, |b| b.opacity(ui::OFF).cursor_default())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.app.update(cx, |s, cx| s.setup_check(m.clone(), agent, cx))
                }))
        });
        let page = a.is.install.as_ref().and_then(|i| i.page.clone()).filter(|p| p.starts_with("https://"));
        let page = page.filter(|_| matches!(a.is.state(), AgyState::Missing | AgyState::Old)).map(|p| {
            let b = named(ui::line_btn(&t, id("page"), 30.), "Open installation instructions");
            Self::seen(c, s, &id("page"), b)
                .aria_label(format!("Open installation instructions for {name}"))
                .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, &p))
        });
        let small = |s: gpui::SharedString| ui::wrap(s).text_size(crate::ui::font(12.5)).text_color(t.ink2);
        let body = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(a.counts(), |d| d.child(badge(t.warm, "check")))
            .child(small(said.into()).flex_1().min_w_0())
            .children(check);
        self.agent_box(&t, agent, fix)
            .child(body)
            .children(command.map(|run| Self::runs(&t, run)))
            .children(why.map(|w| ui::wrap(w).text_size(crate::ui::font(12.5)).text_color(t.bad)))
            .children(page.map(|p| div().flex().child(p)))
            .children(self.setup_never_ask(c, agent))
            .into_any_element()
    }

    fn agy_fix(&mut self, machine: String, agent: Agent, run: AgyRun, cx: &mut Context<Self>) {
        self.save_names(cx);
        // What setup has done lists it, once it worked.
        if let Some(s) = self.setup.as_mut().filter(|s| !s.tried.contains(&setup_account(agent))) {
            s.tried.push(setup_account(agent));
        }
        self.app.update(cx, |s, cx| match s.setup_asks(&machine, agent).map(|q| q.op) {
            Some(op) => s.setup_run(machine, agent, op, true, cx),
            None => s.acp_open(machine, agent, run, cx),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb_scene::Account::{Off, On};

    #[test]
    fn the_cards_fill_their_rows() {
        let wide = |n| across(n, 1040.);
        assert_eq!([1, 2, 3, 4, 5, 6].map(wide), [1, 2, 3, 2, 3, 3]);
        assert_eq!([2, 3, 4].map(|n| across(n, 700.)), [2, 2, 2]);
        assert_eq!([1, 3, 4].map(|n| across(n, 400.)), [1, 1, 1]);
    }

    #[test]
    fn github_copilot_is_no_account_that_is_ready() {
        let is: ApiAcp = serde_json::from_value(serde_json::json!({"state": "ok"})).unwrap();
        let of = |agent| AgyHere { agent, machine: "studio".into(), is: is.clone() };
        assert!(of(Agent::OpenCode).counts());
        assert!(of(Agent::Copilot).ready() && !of(Agent::Copilot).counts());
    }

    #[gpui::test]
    fn a_windows_computer_has_the_card_too(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            a.prefs = Some(serde_json::from_value(serde_json::json!({"antigravity": true})).unwrap());
            for os in ["linux", "windows"] {
                let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "os": os,
                    "online": true, "sessions": [], "antigravity": {"state": "missing"}}]});
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
                assert_eq!(BoardView::acp_here(a).len(), 1, "{os}");
                assert_eq!(BoardView::acp_houses(a).len(), 1, "{os}");
            }
        });
    }

    #[gpui::test]
    fn antigravity_has_a_card_only_while_its_setting_is_on(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let mut house = |on: Option<bool>, agy: serde_json::Value| {
            app.update(cx, |a, _| {
                a.prefs = Some(serde_json::from_value(serde_json::json!({"antigravity": on})).unwrap());
                let raw = serde_json::json!({"machines": [
                    {"name": "studio", "label": "Studio", "online": true, "sessions": [], "antigravity": agy}]});
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
                BoardView::acp_houses(a).first().map(|h| h.1)
            })
        };
        assert_eq!(house(Some(true), serde_json::Value::Null), None);
        let ready = || serde_json::json!({"state": "ok", "signed_in": true});
        assert_eq!([house(Some(false), ready()), house(None, ready())], [None, None], "the setting decides");
        assert_eq!(house(Some(true), ready()), Some(On));
        assert_eq!(
            house(Some(true), serde_json::json!({"state": "ok", "signed_in": null})),
            Some(Off),
            "nobody has looked"
        );
        assert_eq!(house(Some(true), serde_json::json!({"state": "missing"})), Some(Off));
    }

    #[gpui::test]
    fn opencode_is_ready_without_a_sign_in(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            a.prefs =
                Some(serde_json::from_value(serde_json::json!({"antigravity": false, "opencode": true})).unwrap());
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
                "sessions": [], "antigravity": {"state": "ok"}, "opencode": {"state": "ok", "signed_in": null}}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            assert_eq!(BoardView::acp_houses(a), [(Agent::OpenCode, On)]);
        });
    }
}
