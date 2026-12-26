//! Antigravity on setup's page of agents (#95): one sign-in on each computer, and no accounts of its own. Its card is
//! there only while the server's setting is on.

use sb_core::talk::{ANTIGRAVITY, AgyRun, AgyState, ApiAntigravity, NO_SIGN_IN};

use super::*;
use crate::state::AppState;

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
    machine: String,
    is: ApiAntigravity,
}

impl AgyHere {
    /// Signed in for sure. "ok" alone also means that nobody has looked yet.
    pub(super) fn ready(&self) -> bool {
        self.is.state() == AgyState::Ready && self.is.signed_in == Some(true)
    }
}

impl BoardView {
    /// None unless the setting is on and this computer can run it.
    pub(super) fn agy_here(app: &AppState) -> Option<AgyHere> {
        if app.prefs.as_ref()?.antigravity != Some(true) {
            return None;
        }
        let machine = Self::here_name(app)?;
        let is = app.snap.machine(&machine)?.antigravity.clone()?;
        Some(AgyHere { machine, is })
    }

    /// Its house in the picture.
    pub(super) fn agy_house(app: &AppState) -> Option<sb_scene::Account> {
        Self::agy_here(app).map(|a| if a.ready() { sb_scene::Account::On } else { sb_scene::Account::Off })
    }

    pub(super) fn agy_card(&self, c: &Ctx, s: &Setup, a: &AgyHere) -> AnyElement {
        let t = c.t;
        let name = Agent::Antigravity.name();
        let (opening, checking) = (c.app.agy_opening(&a.machine), c.app.setup_checking(&a.machine, Agent::Antigravity));
        let said = match a.is.state() {
            _ if a.ready() => "Signed in",
            AgyState::Ready => "It's on this computer. Check if it's signed in.",
            AgyState::SignedOut if !a.is.may_sign_in() => NO_SIGN_IN,
            AgyState::SignedOut => "Uses your Google account, one for each computer.",
            AgyState::Missing => "It isn't on this computer yet.",
            AgyState::Old => "The one on this computer is too old.",
            AgyState::Unknown => "It can't start here right now.",
        };
        let tab = c.app.setup_tab(&a.machine, Agent::Antigravity);
        let fix = a.is.fix();
        // Chats of it run here: the button goes on when it's pressed once more.
        let asked = c.app.setup_asks(&a.machine, Agent::Antigravity).map(|q| q.op.anyway());
        let why = c.app.setup_why(&a.machine, Agent::Antigravity).map(str::to_string);
        let command = fix.and_then(|f| f.2).map(str::to_string);
        let fix = fix.map(|(run, label, _)| {
            let (m, label) = (a.machine.clone(), asked.unwrap_or(label));
            let label = match label {
                _ if opening => "Opening",
                _ if tab => "In progress",
                l => l,
            };
            let b = named(ui::line_btn(&t, "setup-agy-fix", 32.), label);
            Self::seen(c, s, "setup-agy-fix", b)
                .px(px(14.))
                .aria_label(format!("{label}, {name}"))
                .when(opening || tab, |b| b.opacity(ui::OFF).cursor_default())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.agy_fix(m.clone(), run, cx)))
        });
        // Nothing looks by itself, because a look can bring up a question on that computer.
        let check = (!a.ready()).then(|| {
            let m = a.machine.clone();
            let b = named(ui::line_btn(&t, "setup-agy-check", 30.), if checking { "Checking" } else { "Check" });
            Self::seen(c, s, "setup-agy-check", b)
                .aria_label(format!("Check, {name}"))
                .when(checking, |b| b.opacity(ui::OFF).cursor_default())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.app.update(cx, |s, cx| s.setup_check(m.clone(), Agent::Antigravity, cx))
                }))
        });
        let page = a.is.install.as_ref().and_then(|i| i.page.clone()).filter(|p| p.starts_with("https://"));
        let page = page.filter(|_| matches!(a.is.state(), AgyState::Missing | AgyState::Old)).map(|p| {
            let b = named(ui::line_btn(&t, "setup-agy-page", 30.), "How to install");
            Self::seen(c, s, "setup-agy-page", b)
                .aria_label(format!("How to install {name}"))
                .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, &p))
        });
        let small = |s: gpui::SharedString| ui::wrap(s).text_size(px(12.5)).text_color(t.ink2);
        let body = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(a.ready(), |d| d.child(badge(t.warm, "check")))
            .child(small(said.into()).flex_1().min_w_0())
            .children(check);
        self.agent_box(&t, Agent::Antigravity, fix)
            .child(body)
            .children(command.map(|run| Self::runs(&t, run)))
            .children(why.map(|w| ui::wrap(w).text_size(px(12.5)).text_color(t.bad)))
            .children(page.map(|p| div().flex().child(p)))
            .into_any_element()
    }

    fn agy_fix(&mut self, machine: String, run: AgyRun, cx: &mut Context<Self>) {
        self.save_names(cx);
        // What setup has done lists it, once it worked.
        if let Some(s) = self.setup.as_mut().filter(|s| !s.tried.iter().any(|t| t == ANTIGRAVITY)) {
            s.tried.push(ANTIGRAVITY.into());
        }
        self.app.update(cx, |s, cx| match s.setup_asks(&machine, Agent::Antigravity).map(|q| q.op) {
            Some(op) => s.setup_run(machine, Agent::Antigravity, op, true, cx),
            None => s.agy_open(machine, run, cx),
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

    #[gpui::test]
    fn a_windows_computer_has_no_card_yet(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            a.prefs = Some(serde_json::from_value(serde_json::json!({"antigravity": true})).unwrap());
            for (os, there) in [("linux", true), ("windows", sb_core::talk::AGY_ON_WINDOWS)] {
                let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "os": os,
                    "online": true, "sessions": [], "antigravity": {"state": "missing"}}]});
                a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
                assert_eq!(BoardView::agy_here(a).is_some(), there, "{os}");
                assert_eq!(BoardView::agy_house(a).is_some(), there, "{os}");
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
                BoardView::agy_house(a)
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
}
