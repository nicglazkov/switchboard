//! The New sheet's model and effort for an Antigravity chat (#638), and the model for an OpenCode one: what that agent
//! lists on the computer picked, or why there is nothing to pick there.

use gpui::{
    AnyElement, App, ClickEvent, Context, IntoElement, MouseDownEvent, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use sb_core::accounts::Agent;
use sb_core::actions::ModelChoice;
use sb_core::handover;

use super::NewSheet;
use crate::provider_icons::maker;
use crate::theme::Theme;
use crate::ui;

const MENU: &str = "nw-agy-model";

#[derive(Debug, Default)]
enum List {
    #[default]
    Unasked,
    Reading,
    Have(Vec<ModelChoice>),
    Failed,
}

/// The model and effort picked ("" is the agent's own default), and the list they were picked from.
#[derive(Default)]
pub(super) struct AgyPick {
    /// Whose models these are. Nothing of it counts for another agent.
    agent: Option<Agent>,
    model: String,
    /// What the list it was picked from calls it.
    name: String,
    effort: String,
    /// The computer `list` is about.
    machine: String,
    list: List,
    /// Which reading is the last one asked for.
    seq: u64,
    /// The name of a model picked for another computer that this one doesn't have.
    gone: Option<String>,
}

impl AgyPick {
    pub(super) fn saved(&self) -> (String, String) {
        (self.model.clone(), self.effort.clone())
    }

    pub(super) fn restore(&mut self, agent: Agent, model: String, effort: String) {
        self.is_for(Some(agent));
        (self.model, self.effort) = (model, effort);
        self.name.clear();
    }

    /// `agent` is picked: what was picked for another one is dropped, and so is its list if that is still on its way.
    pub(super) fn is_for(&mut self, agent: Option<Agent>) {
        if agent.is_some() && self.agent != agent {
            *self = AgyPick { agent, seq: self.seq + 1, ..Default::default() };
        }
    }

    fn row(&self) -> Option<&ModelChoice> {
        let List::Have(l) = &self.list else { return None };
        l.iter().find(|m| m.id == self.model)
    }

    /// The model's name, for people.
    fn shown(&self) -> String {
        match self.row() {
            Some(m) => m.name.clone(),
            None if self.model.is_empty() => "Default".into(),
            None if self.name.is_empty() => handover::id_name(self.agent.unwrap_or(Agent::Antigravity), &self.model),
            None => self.name.clone(),
        }
    }

    /// What the start sends. With no list to check against, what was picked before stays: the server checks it.
    fn sends(&self) -> (Option<String>, Option<String>) {
        let some = |v: &str| Some(v.to_string()).filter(|v| !v.is_empty());
        match (&self.list, self.row()) {
            (List::Have(_), None) => (None, None),
            (_, Some(m)) => (some(&self.model), some(&self.effort).filter(|e| m.efforts.contains(e))),
            _ => (some(&self.model), some(&self.effort).filter(|_| !self.model.is_empty())),
        }
    }

    fn got(&mut self, l: Option<Vec<ModelChoice>>) {
        self.list = match l.filter(|l| !l.is_empty()) {
            Some(l) => List::Have(l),
            None => List::Failed,
        };
        if matches!(self.list, List::Have(_)) && !self.model.is_empty() && self.row().is_none() {
            self.gone = Some(self.shown());
            self.model.clear();
            self.effort.clear();
        }
    }
}

impl NewSheet {
    fn agy_takes_model(&self, cx: &App) -> bool {
        let Some(agent) = self.agy.filter(|a| self.agy_pick.agent == Some(*a)) else { return false };
        self.offers("model", cx)
            && self.app.read(cx).snap.machine(&self.machine).is_some_and(|m| handover::takes_model(m, agent))
    }

    /// Reads the models of the computer picked, once for each computer.
    pub(super) fn agy_models_load(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = self.acp(cx).filter(|_| self.agy_takes_model(cx)) else { return };
        let p = &mut self.agy_pick;
        if p.machine == self.machine && !matches!(p.list, List::Unasked) {
            return;
        }
        if p.machine != self.machine {
            p.gone = None;
        }
        (p.machine, p.list) = (self.machine.clone(), List::Reading);
        p.seq += 1;
        let (seq, machine) = (p.seq, self.machine.clone());
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let ask = async move { core.models_for(agent.key(), &machine) };
            let got = cx.background_executor().spawn(ask).await;
            let _ = this.update(cx, |s, cx| {
                if s.agy_pick.seq == seq {
                    s.agy_pick.got(got.map(|l| handover::listed(agent, &l)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The model and effort of the start.
    pub(super) fn agy_sends(&self, cx: &App) -> (Option<String>, Option<String>) {
        if self.agy_takes_model(cx) { self.agy_pick.sends() } else { (None, None) }
    }

    fn picked_here(&self) -> bool {
        let p = &self.agy_pick;
        self.agy == p.agent && p.machine == self.machine && !p.model.is_empty()
    }

    /// A model is picked, and nobody knows yet if this computer has it.
    pub(super) fn agy_model_waits(&self, cx: &App) -> bool {
        let p = &self.agy_pick;
        if !self.offers("model", cx) {
            return false;
        }
        let known = p.machine == self.machine && matches!(p.list, List::Have(_) | List::Failed);
        if self.agy_takes_model(cx) { !p.model.is_empty() && !known } else { self.picked_here() }
    }

    /// ", Gemini Neon, high effort" for the line that says where the chat starts.
    pub(super) fn agy_model_words(&self, cx: &App) -> String {
        let (Some(_), effort) = self.agy_sends(cx) else { return String::new() };
        let effort = effort.map(|e| format!(", {} effort", sb_core::actions::effort_word(&e).to_lowercase()));
        format!(", {}{}", self.agy_pick.shown(), effort.unwrap_or_default())
    }

    /// A start that may have arrived asked for these: the same start again has to ask for the same.
    pub(super) fn agy_pick_back(&mut self, cx: &App) {
        let last = self.app.read(cx).settings.unsure_start.as_ref();
        let body = last.and_then(|u| serde_json::from_str::<serde_json::Value>(&u.body).ok()).unwrap_or_default();
        let word = |k: &str| body[k].as_str().unwrap_or_default().to_string();
        self.agy_pick.is_for(self.agy);
        (self.agy_pick.model, self.agy_pick.effort) = (word("model"), word("effort"));
        self.agy_pick.name.clear();
    }

    fn agy_use_model(&mut self, id: String, cx: &mut Context<Self>) {
        let p = &mut self.agy_pick;
        (p.model, p.gone) = (id, None);
        p.name = p.row().map(|m| m.name.clone()).unwrap_or_default();
        if !p.row().is_some_and(|m| m.efforts.contains(&p.effort)) {
            p.effort.clear();
        }
        self.error = None;
        cx.notify();
    }

    fn agy_use_effort(&mut self, effort: String, _: &mut Window, cx: &mut Context<Self>) {
        self.agy_pick.effort = effort;
        self.error = None;
        cx.notify();
    }

    /// Screenshots (SB_SHOT=antigravity=<machine>/<model>/<effort>, "menu" as the model: the menu open).
    pub fn shot_agy(&mut self, model: &str, effort: &str, cx: &mut Context<Self>) {
        if model == "menu" {
            self.drop.toggle(MENU);
        } else {
            (self.agy_pick.model, self.agy_pick.effort) = (model.into(), effort.into());
        }
        cx.notify();
    }

    /// The model, its effort, and what there is to say about the list. None while a chat can't start there at all.
    pub(super) fn agy_model_field(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let agent = self.agy?;
        if self.offline(cx) || self.agy_why_not(cx).is_some() {
            return None;
        }
        let dim =
            |text: String| ui::wrap(text).text_size(crate::ui::font(12.)).line_height(relative(1.4)).text_color(t.dim);
        if !self.agy_takes_model(cx) {
            if self.picked_here() {
                let reset = ui::line_btn(t, "nw-agy-default", 28.)
                    .role(Role::Button)
                    .child("Use default")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.agy_use_model(String::new(), cx)));
                let note = dim(format!("Can’t check {} on {} right now.", self.agy_pick.shown(), self.label(cx)));
                return Some(
                    Self::field(t, "Model", div().flex().flex_col().child(note).child(reset)).into_any_element(),
                );
            }
            let m = self.app.read(cx).snap.machine(&self.machine)?;
            return Some(Self::field(t, "Model", dim(handover::no_pick(m, agent))).into_any_element());
        }
        let p = &self.agy_pick;
        let model = match &p.list {
            List::Unasked | List::Reading => dim("Reading its models".into()).into_any_element(),
            _ => self.agy_model_menu(agent, t, cx),
        };
        let levels = p.row().map(|m| m.efforts.clone()).filter(|l| self.offers("effort", cx) && !l.is_empty());
        let note = match &p.list {
            List::Failed => Some(
                div().flex().items_center().gap(px(8.)).child(dim(handover::unread(agent)).flex_1()).child(
                    ui::line_btn(t, "nw-agy-models-again", 28.)
                        .role(Role::Button)
                        .aria_label(format!("Read {}'s models again", agent.name()))
                        .child("Try again")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.agy_pick.list = List::Unasked;
                            this.agy_models_load(cx);
                            cx.notify();
                        })),
                ),
            ),
            _ => p.gone.as_ref().map(|m| {
                dim(format!(
                    "{m} isn't available on {}. Switchboard selected {}'s default model.",
                    self.label(cx),
                    agent.name()
                ))
            }),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(Self::field(t, "Model", model).children(note))
                .children(levels.map(|l| {
                    let cur = p.effort.as_str();
                    let row =
                        ui::effort_seg(t, cx, "nw-agy-effort", &l, true, cur, false, || None, Self::agy_use_effort);
                    Self::field(t, "Effort", row)
                }))
                .into_any_element(),
        )
    }

    fn agy_model_menu(&self, agent: Agent, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let p = &self.agy_pick;
        let open = self.drop.is_open(MENU);
        let shown = p.shown();
        let trigger = ui::dropdown(t, MENU, None, shown.clone(), open)
            .role(Role::Button)
            .aria_label(format!("Model: {shown}"))
            .aria_expanded(open)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.drop.toggle(MENU);
                cx.notify();
            }));
        let menu = open.then(|| {
            let default = ModelChoice {
                name: "Default".into(),
                desc: match agent {
                    Agent::Antigravity => "Antigravity picks the model and the effort".into(),
                    a => format!("{} picks the model", a.name()),
                },
                ..Default::default()
            };
            let list = if let List::Have(l) = &p.list { l.as_slice() } else { &[] };
            let items = [&default].into_iter().chain(list).map(|m| {
                let id = m.id.clone();
                ui::DropItem {
                    label: m.name.clone().into(),
                    on: m.id == p.model,
                    off: false,
                    pick: Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.drop.close();
                        this.agy_use_model(id.clone(), cx);
                    })),
                    sub: Some(m.desc.clone()).filter(|d| !d.is_empty()).map(SharedString::from),
                    fold: None,
                    about: m.about.clone().map(|a| (agent.into(), a)),
                    icon: maker(&m.name, t.dark, 14.),
                }
            });
            ui::drop_menu(
                t,
                MENU,
                items.collect(),
                Some(&self.drop.scroll),
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.drop.close_out();
                    cx.notify();
                }),
            )
        });
        div().relative().flex_none().child(trigger).children(menu).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(id: &str, efforts: &[&str]) -> ModelChoice {
        let efforts = efforts.iter().map(|e| e.to_string()).collect();
        ModelChoice { id: id.into(), name: id.into(), efforts, ..Default::default() }
    }

    fn some(m: &str, e: &str) -> (Option<String>, Option<String>) {
        let o = |v: &str| (!v.is_empty()).then(|| v.to_string());
        (o(m), o(e))
    }

    #[test]
    fn only_what_the_list_has_is_sent() {
        let mut p = AgyPick::default();
        p.got(Some(vec![choice("neon", &["low", "high"]), choice("helium", &[])]));
        assert_eq!(p.sends(), some("", ""));
        (p.model, p.effort) = ("neon".into(), "low".into());
        assert_eq!(p.sends(), some("neon", "low"));
        p.effort = "max".into();
        assert_eq!(p.sends(), some("neon", ""));
        (p.model, p.effort) = ("".into(), "low".into());
        assert_eq!(p.sends(), some("", ""), "the server refuses an effort alone");
    }

    #[test]
    fn a_model_the_next_computer_lacks_is_said_and_not_sent() {
        let mut p = AgyPick {
            model: "gemini-4-neon".into(),
            name: "Gemini 4 Neon".into(),
            effort: "low".into(),
            ..Default::default()
        };
        p.got(Some(vec![choice("helium", &[])]));
        assert_eq!((p.sends(), p.gone.as_deref()), (some("", ""), Some("Gemini 4 Neon")));
    }

    #[test]
    fn no_list_and_an_empty_one_are_both_a_failure() {
        for l in [None, Some(vec![])] {
            let mut p = AgyPick { model: "neon".into(), effort: "low".into(), ..Default::default() };
            p.got(l);
            assert!(matches!(p.list, List::Failed));
            assert_eq!(p.sends(), some("neon", "low"), "a start that may have arrived stays the same one");
        }
    }

    /// The sheet on Antigravity on a computer that has `features` and runs `os`.
    fn sheet(
        features: &[&str],
        os: &str,
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<crate::state::AppState>, gpui::WindowHandle<NewSheet>) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "os": os,
                "sessions": [], "features": features, "antigravity": {"state": "ok", "signed_in": true}}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        });
        let w = cx.add_window(|window, cx| NewSheet::new(app.clone(), None, window, cx));
        w.update(cx, |s, _, cx| {
            s.set_machine("studio".into(), cx);
            s.pick_agent(Agent::Antigravity, cx);
        })
        .unwrap();
        (app, w)
    }

    #[gpui::test]
    fn quick_chat_restores_the_last_acp_request(cx: &mut gpui::TestAppContext) {
        let (app, _w) = sheet(&[handover::AGY_MODEL], "windows", cx);
        app.update(cx, |a, _| {
            a.settings.last_acp_request = true;
            a.settings.last_chat = Some((
                "studio".into(),
                String::new(),
                Agent::Antigravity.key().into(),
                None,
                "chosen".into(),
                "low".into(),
            ));
        });
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, _, cx| {
            s.agy_pick.got(Some(vec![choice("chosen", &["low"])]));
            assert_eq!(s.agy_sends(cx), some("chosen", "low"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_new_chat_takes_the_model_and_effort_picked(cx: &mut gpui::TestAppContext) {
        let (_, w) = sheet(&[handover::AGY_MODEL], "windows", cx);
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            assert!(matches!(s.agy_pick.list, List::Failed), "no server here, and that is said");
            assert!(s.agy_model_field(&Theme::dark(), cx).is_some());
            s.agy_pick.got(Some(vec![choice("gemini-4-neon", &["low", "high"]), choice("gemini-helium", &[])]));
            s.agy_use_model("gemini-4-neon".into(), cx);
            s.agy_pick.effort = "low".into();
            let ask = |s: &NewSheet, cx: &App| {
                let r = s.agy_request(Agent::Antigravity, "~/code".into(), false, "hello".into(), false, cx);
                (r.model, r.effort)
            };
            assert_eq!(ask(s, cx), some("gemini-4-neon", "low"));
            assert_eq!(s.agy_model_words(cx), ", gemini-4-neon, low effort");
            s.agy_use_model("gemini-helium".into(), cx);
            assert_eq!(ask(s, cx), some("gemini-helium", ""));
            // the list of another computer is on its way: nothing goes out unseen
            s.agy_pick.list = List::Reading;
            assert!(s.agy_model_waits(cx));
        })
        .unwrap();
    }

    /// Every agent's own chat, with nothing picked and with a model picked. One agent's pick is never another's.
    #[gpui::test]
    fn each_agent_sends_only_its_own_model(cx: &mut gpui::TestAppContext) {
        let (app, w) = sheet(&[handover::AGY_MODEL, handover::OPENCODE_MODEL], "linux", cx);
        app.update(cx, |a, _| {
            let m = a.snap.machines.iter_mut().find(|m| m.name == "studio").unwrap();
            m.opencode = Some(serde_json::from_value(serde_json::json!({"state": "ok", "signed_in": true})).unwrap());
        });
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            let ask = |s: &NewSheet, cx: &App| {
                let r = s.agy_request(s.agy.unwrap(), "~/code".into(), false, "hello".into(), false, cx);
                (r.agent.unwrap(), (r.model, r.effort))
            };
            for (agent, model, efforts, sent) in [
                (Agent::Antigravity, "gemini-4-neon", &["low", "high"][..], "low"),
                (Agent::OpenCode, "opencode/big-pickle", &[][..], ""),
                (Agent::Antigravity, "gemini-4-neon", &["low", "high"][..], "low"),
            ] {
                s.pick_agent(agent, cx);
                assert!(s.agy_on(cx) && s.agy_takes_model(cx), "{agent:?}");
                assert_eq!(ask(s, cx), (agent.key().to_string(), some("", "")), "nothing is left of the one before");
                assert!(!matches!(s.agy_pick.list, List::Have(_)), "nor of its list");
                s.agy_pick.got(Some(vec![choice(model, efforts)]));
                s.agy_use_model(model.into(), cx);
                s.agy_pick.effort = "low".into();
                assert_eq!(ask(s, cx), (agent.key().to_string(), some(model, sent)));
            }
            // Claude and Codex have fields of their own, and this one says nothing there
            for agent in [Agent::Claude, Agent::Codex] {
                s.pick_agent(agent, cx);
                assert!(!s.agy_on(cx) && s.agy_model_field(&Theme::dark(), cx).is_none(), "{agent:?}");
                assert_eq!((s.agy_sends(cx), s.agy_model_words(cx)), (some("", ""), String::new()));
            }
        })
        .unwrap();
    }

    #[gpui::test]
    fn losing_the_windows_list_does_not_start_on_a_different_model(cx: &mut gpui::TestAppContext) {
        let (app, w) = sheet(&[handover::AGY_MODEL], "windows", cx);
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            s.agy_pick.got(Some(vec![choice("neon", &["low"])]));
            s.agy_use_model("neon".into(), cx);
            assert!(!s.agy_model_waits(cx));
        })
        .unwrap();
        app.update(cx, |a, _| {
            a.snap.machines.iter_mut().find(|m| m.name == "studio").unwrap().features.clear();
        });
        w.update(cx, |s, _, cx| {
            assert!(s.agy_model_waits(cx));
            assert!(s.agy_model_field(&Theme::dark(), cx).is_some());
            s.agy_use_model(String::new(), cx);
            assert!(!s.agy_model_waits(cx));
            assert_eq!(s.agy_sends(cx), some("", ""));
        })
        .unwrap();
    }

    #[gpui::test]
    fn windows_without_a_list_explains_how_to_get_one(cx: &mut gpui::TestAppContext) {
        let (app, w) = sheet(&[], "windows", cx);
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            s.agy_pick.model = "gemini-4-neon".into();
            assert_eq!(s.agy_sends(cx), some("", ""));
            assert!(!s.agy_model_waits(cx) && matches!(s.agy_pick.list, List::Unasked));
            let app = app.read(cx);
            let said = handover::no_pick(app.snap.machine("studio").unwrap(), Agent::Antigravity);
            assert!(said.contains("Check again"), "{said}");
        })
        .unwrap();
    }
}
