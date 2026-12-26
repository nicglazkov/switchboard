//! Settings > Computers, one computer: Claude Code, Codex and Antigravity there, with Install, Update and Sign in
//! (#95). Install and Update show the command first; it then runs in a terminal tab, where the person sees it.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    canvas, div, prelude::*, px, relative,
};
use sb_core::accounts::Agent;
use sb_core::api::ApiMachineRow;
use sb_core::setup::Op;
use sb_core::talk::{self, AgyRun, AgyState};

use super::SettingsView;
use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

/// The room kept under the row for answering Antigravity's questions when the page is scrolled to it.
const ANSWERS_MARGIN: f32 = 40.;

/// An agent on one computer, as its row shows it.
#[derive(Debug, Default, PartialEq)]
struct AgentRow {
    line: String,
    /// Install or Update, and the command it runs.
    run: Option<(Op, String)>,
    /// The accounts signed out there, by id and name. Antigravity has one of its own and no name for it.
    sign_in: Vec<(String, String)>,
    page: Option<String>,
    /// It is there but didn't answer in time.
    slow: bool,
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

fn agent_row(m: &sb_core::Machine, agent: Agent) -> Option<AgentRow> {
    let page = |p: &Option<String>| p.clone().filter(|p| p.starts_with("https://"));
    if agent == Agent::Antigravity {
        let a = m.antigravity.as_ref()?;
        let mut line = match (a.state(), &a.version) {
            (AgyState::Ready, Some(v)) => format!("Version {v}."),
            (AgyState::Ready, None) => "Installed.".into(),
            _ => a.why_not(&m.label).unwrap_or_default(),
        };
        let mut r = AgentRow { page: a.install.as_ref().and_then(|i| page(&i.page)), ..Default::default() };
        match a.fix() {
            Some((AgyRun::SignIn, ..)) => r.sign_in.push((talk::ANTIGRAVITY.into(), String::new())),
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
    let here = s.slow() || !matches!(run, Some((Op::Install, _)));
    let sign_in = m.accounts.iter().filter(out).filter(|_| here).map(|a| (a.id.clone(), a.name.clone())).collect();
    Some(AgentRow { line: s.line(), run, sign_in, page: page(&s.page), slow: s.slow() })
}

/// The Agents group has Claude Code's version there, read by that computer itself, so no other row needs it.
pub(super) fn says_claude(m: &sb_core::Machine) -> bool {
    agent_row(m, Agent::Claude).is_some()
}

/// The line under the switch: what it does, where it doesn't, and what is still needed when no row of Antigravity's own
/// says so.
fn agy_note(all: &[sb_core::Machine], m: &sb_core::Machine, on: bool) -> String {
    let held = |m: &sb_core::Machine| sb_core::talk::agy_held_back(m.os.as_deref());
    let mut says =
        String::from("Start and follow chats with Google's Antigravity from Switchboard, on all your computers.");
    if all.iter().any(held) {
        says += " Not on Windows yet.";
    }
    if on && m.antigravity.is_none() && !held(m) {
        says += &if m.is_offline() {
            format!(" {} is offline, so what it needs isn't known.", m.label)
        } else {
            format!(
                " {} hasn't said yet whether Antigravity is there. If this stays, update Switchboard there.",
                m.label
            )
        };
    }
    says
}

/// What turning it off does, said before it happens.
fn agy_off_says(all: usize, working: usize, asks: usize, queued: bool) -> String {
    let chats =
        if all == 1 { "Your Antigravity chat stays".into() } else { format!("Your {all} Antigravity chats stay") };
    let takes = if all == 1 { "takes" } else { "take" };
    let now = match working {
        0 => String::new(),
        1 => " 1 is working now: its answer goes on, but any question it asks gets a no.".into(),
        n => format!(" {n} are working now: their answers go on, but any question they ask gets a no."),
    };
    let ask = match asks {
        0 => String::new(),
        1 => " 1 is waiting for your answer: its question can only get a no.".into(),
        n => format!(" {n} are waiting for your answer: their questions can only get a no."),
    };
    let late = if queued { " Messages already waiting there still go out." } else { "" };
    format!("{chats} in the list, but {takes} no new messages until you turn this on again.{now}{ask}{late}")
}

/// Whether the switch for answering is on, and the words under it. None where it does nothing, unless it was left on.
fn agy_answers_row(m: &ApiMachineRow, chats: bool) -> Option<(bool, String)> {
    let on = m.agy_answers?;
    if !m.has("agy_answers") || !(chats || on) || talk::agy_held_back(m.os.as_deref()) {
        return None;
    }
    let what = format!(
        "When an Antigravity chat on {} asks for permission, you can answer in the desktop app, also from another \
         computer. Anyone who can open this Switchboard can answer too. Phones can't answer yet.",
        m.label
    );
    let now = if m.answer_file {
        "It's on because of the file answer.on in Switchboard's folder there."
    } else {
        "When this is off, every question gets a no."
    };
    Some((on, format!("{what} {now}")))
}

impl SettingsView {
    /// Nothing when the server says nothing of agents there: the page is as it was.
    pub(super) fn agents_group(&self, t: &Theme, machine: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let m = app.snap.machine(machine)?;
        let row = |a| Some(self.agent_el(t, m, a, agent_row(m, a)?, cx));
        let rows = [
            row(Agent::Claude),
            row(Agent::Codex),
            self.agy_switch(t, m, cx),
            row(Agent::Antigravity),
            self.agy_answers(t, m, cx),
        ];
        let rows: Vec<AnyElement> = rows.into_iter().flatten().collect();
        (!rows.is_empty()).then(|| Self::group(t, "Agents", None, rows))
    }

    /// Google Antigravity chats, on or off. One setting for every computer, beside the row of the agent it is about.
    fn agy_switch(&self, t: &Theme, m: &sb_core::Machine, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let on = app.agy_chats()?;
        let sw = ui::switch(t, "st-agy-chats", on, false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.agy_off_ask = on && this.app.read(cx).agy_chat_count().0 > 0;
            if !this.agy_off_ask {
                this.app.update(cx, |s, cx| s.set_agy_chats(!on, cx));
            }
            cx.notify();
        }));
        let row = Self::crow(
            t,
            "Google Antigravity chats",
            Some(agy_note(&app.snap.machines, m, on)),
            Some(sw.into_any_element()),
        );
        let (all, working, asks, queued) = app.agy_chat_count();
        let ask = (on && self.agy_off_ask && all > 0).then(|| {
            div()
                .p(px(12.))
                .rounded(px(ui::R_CARD))
                .bg(t.bg2)
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    ui::wrap(agy_off_says(all, working, asks, queued))
                        .text_size(px(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.ink2),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            ui::primary_btn(t, "st-agy-off", 30.)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Turn off")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.agy_off_ask = false;
                                    this.app.update(cx, |s, cx| s.set_agy_chats(false, cx));
                                })),
                        )
                        .child(ui::ghost(t, "st-agy-keep", Some("Cancel"), None).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.agy_off_ask = false;
                                cx.notify();
                            },
                        ))),
                )
        });
        let err = app.agy_chats_err.as_ref().map(|e| {
            let why = format!("Couldn't save that. {}", crate::term::ensure_stop(e));
            ui::wrap(why).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.bad)
        });
        Some(div().w_full().flex().flex_col().gap(px(10.)).child(row).children(err).children(ask).into_any_element())
    }

    /// Answering its Antigravity chats' questions from Switchboard: one switch for each computer, off until it's turned on here.
    fn agy_answers(&self, t: &Theme, m: &sb_core::Machine, cx: &Context<Self>) -> Option<AnyElement> {
        let row = self.row_of(&m.name)?;
        let (on, says) = agy_answers_row(&row, self.app.read(cx).agy_chats() == Some(true))?;
        let name = m.name.clone();
        let ctl = if row.answer_file {
            div().text_size(px(13.)).text_color(t.dim).child("On").into_any_element()
        } else {
            ui::switch(t, "st-agy-answers", on, false)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.send(serde_json::json!({"op": "agy_answers", "machine": name, "agy_answers": !on}), cx)
                }))
                .into_any_element()
        };
        let row = Self::crow(t, "Answer Antigravity's questions", Some(says), Some(ctl));
        // The chat's "Open Settings" leads to this row: it is brought into sight once it has been laid out.
        let place = self.answers_reveal.then(|| {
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
        if !std::mem::take(&mut self.answers_reveal) {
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
                        "Opening"
                    } else if tab {
                        "In a tab"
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
        if online && (agent == Agent::Antigravity || r.slow) {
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
        if let Some(page) = r.page.clone() {
            acts = acts.child(
                ui::ghost(t, id("page"), Some("Instructions"), None)
                    .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, &page)),
            );
        }
        let line = if r.sign_in.is_empty() || agent == Agent::Antigravity {
            r.line.clone()
        } else {
            format!("{} Signed out.", r.line)
        };
        let row = Self::crow(t, agent.name(), Some(line), Some(acts.into_any_element()));
        let said = sign_in_said(app, &m.name, &r.sign_in);
        let card = match (&r.run, &asked) {
            (_, Some(ask)) if online => Some((ask.op, ask.why.clone(), None, ask.op.anyway())),
            (Some((op, cmd)), None) if open && online => {
                let what = if *op == Op::Update { "This looks for a newer version. It" } else { "This" };
                let say = format!("{what} runs on {}, in a terminal you see here:", m.label);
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
                said.into_iter().map(|s| ui::wrap(s).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.bad)),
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
                    .child(ui::wrap(say).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.ink2))
                    .children(cmd.map(|c| {
                        ui::wrap(c).font_family(NUM).text_size(px(12.)).line_height(relative(1.45)).text_color(t.ink)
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
            if agent == Agent::Antigravity {
                return s.agy_open(m, AgyRun::SignIn, cx);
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

    fn machine(v: serde_json::Value) -> sb_core::Machine {
        let mut m = serde_json::json!({"name": "studio", "label": "Studio", "online": true, "sessions": []});
        m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        let raw = serde_json::from_value(serde_json::json!({"machines": [m]})).unwrap();
        sb_core::model::normalize(&raw, 1791782400.).machines.remove(0)
    }

    #[test]
    fn a_server_that_says_nothing_of_agents_adds_no_rows() {
        let m = machine(serde_json::json!({}));
        assert!([Agent::Claude, Agent::Codex, Agent::Antigravity].iter().all(|a| agent_row(&m, *a).is_none()));
    }

    #[test]
    fn answering_is_a_switch_of_its_own_for_each_computer() {
        let of = |v: serde_json::Value| -> ApiMachineRow {
            let mut m = serde_json::json!({"name": "studio", "label": "Studio", "features": ["agy_answers"]});
            m.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(m).unwrap()
        };
        let (off, on) = (of(serde_json::json!({"agy_answers": false})), of(serde_json::json!({"agy_answers": true})));
        let (is, says) = agy_answers_row(&off, true).unwrap();
        assert!(
            !is && says.contains("on Studio asks for permission") && says.contains("every question gets a no"),
            "{says}"
        );
        assert!(says.contains("Anyone who can open this Switchboard can answer too."), "{says}");
        assert!(agy_answers_row(&on, true).unwrap().0);
        assert!(agy_answers_row(&off, false).is_none(), "no Antigravity chats, nothing to answer");
        assert!(agy_answers_row(&on, false).is_some(), "one that is on never hides");
        assert!(agy_answers_row(&of(serde_json::json!({})), true).is_none(), "an older server");
        assert!(
            agy_answers_row(&of(serde_json::json!({"agy_answers": false, "features": []})), true).is_none(),
            "an older helper"
        );
        let file = agy_answers_row(&of(serde_json::json!({"agy_answers": false, "answer_file": true})), true).unwrap();
        assert!(file.1.contains("answer.on") && !file.1.contains("When this is off"), "{}", file.1);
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
        for reveal in [false, true] {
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
                assert!(!s.answers_reveal, "once, then the page stays where the person scrolls it");
                // (at the top it stands at its heading, just under the page's edge)
                assert_eq!(s.scroll.offset().y < px(-60.), reveal, "{:?}", s.scroll.offset());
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
                s.set_agy_chats(!was, cx);
                assert_eq!((s.agy_chats(), s.agy_chats_err.clone()), (Some(!was), None));
                s.set_agy_chats(was, cx);
                assert_eq!(s.agy_chats(), Some(!was), "one save at a time");
            });
            // there is no server in a test: nothing can be saved
            cx.run_until_parked();
            app.read_with(cx, |s, _| {
                assert_eq!(s.agy_chats(), Some(was));
                assert!(s.agy_chats_err.is_some());
            });
        }
    }

    #[gpui::test]
    fn an_older_server_has_no_switch(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &[]);
        app.update(cx, |s, cx| {
            s.prefs = serde_json::from_str("{}").ok();
            s.set_agy_chats(true, cx);
            assert_eq!((s.agy_chats(), s.agy_busy.len()), (None, 0), "and nothing is sent");
        });
    }

    #[gpui::test]
    fn turning_it_off_says_what_happens_to_the_chats(cx: &mut gpui::TestAppContext) {
        let app = with_agy(cx, &["busy", "waiting", "idle"]);
        assert_eq!(app.read_with(cx, |s, _| s.agy_chat_count()), (3, 1, 1, false));
        let says = agy_off_says(3, 2, 1, true);
        assert!(says.contains("3 Antigravity chats stay in the list") && says.contains("no new messages"), "{says}");
        assert!(says.contains("2 are working now") && says.contains("gets a no"), "{says}");
        assert!(says.contains("1 is waiting for your answer"), "{says}");
        assert!(says.contains("already waiting there still go out"), "{says}");
        let quiet = agy_off_says(1, 0, 0, false);
        assert!(!quiet.contains("working") && !quiet.contains("waiting"), "{quiet}");
        app.update(cx, |s, _| s.snap.machines[0].sessions[0].queued = 1);
        assert!(app.read_with(cx, |s, _| s.agy_chat_count()).3);
        assert_eq!(with_agy(cx, &[]).read_with(cx, |s, _| s.agy_chat_count()).0, 0, "nothing to ask about");
    }

    #[test]
    fn the_switch_says_what_is_needed_until_the_agents_own_row_does() {
        let none = machine(serde_json::json!({}));
        assert!(agy_note(&[], &none, true).contains("Studio hasn't said yet"));
        assert!(!agy_note(&[], &none, false).contains("Studio"));
        let there = machine(serde_json::json!({"antigravity": {"state": "missing"}}));
        assert!(!agy_note(&[], &there, true).contains("Studio"), "its row says it isn't installed");

        let tower = machine(serde_json::json!({"os": "windows", "label": "Tower"}));
        assert!(!agy_note(std::slice::from_ref(&tower), &there, true).contains("Windows"));
        assert!(agy_note(std::slice::from_ref(&tower), &tower, true).contains("Tower hasn't said yet"));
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
        assert!(r.slow && r.line.contains("didn't answer in time") && !r.line.contains("Not installed"), "{}", r.line);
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
            ("Not installed, or it doesn't start.", Some((Op::Install, "get codex".into())))
        );
        assert!(codex.sign_in.is_empty(), "nothing to sign in to before it is there");
        assert!(agent_row(&m, Agent::Antigravity).is_none(), "its setting is off");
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
            assert!(r.line.contains("doesn't know") && !r.line.contains("installed"), "{}", r.line);
            assert_eq!(r.run.is_some(), word == "unknown");
        }
    }
}
