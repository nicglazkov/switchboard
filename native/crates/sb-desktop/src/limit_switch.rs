//! Confirmation sheet for switching a chat stopped at a plan limit to another account (#167).
//!
//! Shows each of the person's other accounts on that computer with its current limits, reset times,
//! what comes along, what stays behind, and the estimated token cost. Nothing moves until the
//! person picks an account and explicitly clicks "Confirm switch".

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::*, px, relative,
};
use sb_core::accounts::Agent;
use sb_core::handover::Preview;
use sb_core::limit_switch::{self, Candidate, ConfirmRequest};
use sb_core::talk;

use crate::state::AppState;
use crate::theme::Theme;
use crate::ui;

#[derive(Clone)]
struct SwitchTarget {
    key: String,
    agent: String,
    label: String,
    title: String,
    seq: u64,
}

pub struct LimitSwitch {
    app: Entity<AppState>,
    pub open: bool,
    key: Option<String>,
    candidates: Vec<Candidate>,
    candidates_checked: Option<bool>,
    selected: Option<usize>,
    mode: Option<String>,
    preview: Option<Result<Preview, String>>,
    loading_preview: bool,
    sending: bool,
    error: Option<String>,
    once: String,
    look_seq: u64,
    preview_seq: u64,
    home_epoch: u64,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _sub: Subscription,
    #[cfg(feature = "shots")]
    shot_pick_first: bool,
    #[cfg(test)]
    pub(crate) confirm_sent: Vec<serde_json::Value>,
}

impl LimitSwitch {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let home_epoch = app.read(cx).prefs_epoch;
        let sub = cx.observe(&app, |sheet, app, cx| {
            if sheet.home_epoch != app.read(cx).prefs_epoch {
                sheet.close(cx);
                sheet.key = None;
                sheet.candidates.clear();
                sheet.preview = None;
                sheet.home_epoch = app.read(cx).prefs_epoch;
            }
            cx.notify();
        });
        Self {
            app,
            open: false,
            key: None,
            candidates: Vec::new(),
            candidates_checked: None,
            selected: None,
            mode: None,
            preview: None,
            loading_preview: false,
            sending: false,
            error: None,
            once: talk::new_id(),
            look_seq: 0,
            preview_seq: 0,
            home_epoch,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _sub: sub,
            #[cfg(feature = "shots")]
            shot_pick_first: false,
            #[cfg(test)]
            confirm_sent: Vec::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn show(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.home_epoch = self.app.read(cx).prefs_epoch;
        self.open = true;
        self.key = Some(key.clone());
        self.selected = None;
        self.preview = None;
        self.loading_preview = false;
        self.sending = false;
        self.error = None;
        self.once = talk::new_id();
        self.look_seq += 1;
        self.preview_seq += 1;

        let (cands, core, machine, sid) = {
            let st = self.app.read(cx);
            let now = AppState::now();
            let cands = st
                .snap
                .session(&key)
                .map(|s| limit_switch::candidates_from_snapshot(&st.snap, s, now))
                .unwrap_or_default();
            let (m, sid) = key.split_once(':').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
            (cands, st.page_core.clone(), m, sid)
        };
        self.candidates = cands;
        self.candidates_checked = (machine.is_empty() || sid.is_empty()).then_some(false);
        self.mode = None;
        self.focus.focus(window, cx);
        cx.notify();

        if !machine.is_empty() && !sid.is_empty() {
            let seq = self.look_seq;
            cx.spawn(async move |this, cx| {
                let res =
                    cx.background_executor().spawn(async move { core.limit_switch_options(&machine, &sid) }).await;
                let _ = this.update(cx, |this, cx| {
                    if !this.open || this.sending || this.look_seq != seq {
                        return;
                    }
                    this.candidates_checked = Some(res.is_ok());
                    cx.notify();
                    if let Ok(opts) = res {
                        this.apply_refreshed_candidates(opts.candidates);
                        #[cfg(feature = "shots")]
                        if this.shot_pick_first {
                            this.shot_pick_first = false;
                            if let Some(i) = this.candidates.iter().position(|c| c.available) {
                                this.pick(i, cx);
                            }
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// Updates candidates from the server without letting a reordered list silently point `selected` at another account.
    fn apply_refreshed_candidates(&mut self, next: Vec<Candidate>) {
        let prev = self.selected.and_then(|i| self.candidates.get(i)).map(|c| (c.agent.clone(), c.id.clone()));
        self.candidates = next;
        if let Some((agent, id)) = prev {
            self.selected = self.candidates.iter().position(|c| c.available && c.agent == agent && c.id == id);
            if self.selected.is_none() {
                self.preview_seq += 1;
                self.loading_preview = false;
                self.preview = None;
                self.mode = None;
            }
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.sending = false;
        self.loading_preview = false;
        self.error = None;
        #[cfg(feature = "shots")]
        {
            self.shot_pick_first = false;
        }
        cx.notify();
    }

    #[cfg(feature = "shots")]
    pub fn shot_show(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.shot_pick_first = true;
        self.show(key, window, cx);
    }

    fn pick(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(c) = self.candidates.get(idx).cloned() else { return };
        if !c.available || self.sending {
            return;
        }
        self.selected = Some(idx);
        self.mode = None;
        self.preview = None;
        self.error = None;
        self.once = talk::new_id();
        self.loading_preview = true;
        self.preview_seq += 1;
        let seq = self.preview_seq;
        let Some((machine, sid)) = self.key.as_deref().and_then(|k| k.split_once(':')) else { return };
        let body = serde_json::json!({
            "op": "preview",
            "machine": machine,
            "sid": sid,
            "agent": c.agent,
            "account": c.id,
        });
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.limit_switch_preview(&body) }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.open || this.preview_seq != seq {
                    return;
                }
                this.loading_preview = false;
                if let Ok(p) = &res
                    && !p.choices.is_empty()
                {
                    this.mode = Some(p.default_mode());
                }
                this.preview = Some(res.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn accepted(&mut self, job: String, target: SwitchTarget, cx: &mut Context<Self>) {
        let SwitchTarget { key, agent, label, title, seq } = target;
        let Some((machine, _)) = key.split_once(':') else { return };
        let machine = machine.to_string();
        let talks = Agent::known(Some(&agent)).filter(|a| a.is_acp());
        // Track a confirmed switch even if the person left the sheet for another chat.
        let show = self.open && self.look_seq == seq && self.key.as_ref() == Some(&key);
        if show {
            self.close(cx);
        }
        self.app.update(cx, |s, cx| {
            s.handed_over(job, key, machine, label, title, talks, show, cx);
        });
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.home_epoch != self.app.read(cx).prefs_epoch || self.sending || !matches!(self.preview, Some(Ok(_))) {
            return;
        }
        let Some(idx) = self.selected else { return };
        let Some(c) = self.candidates.get(idx).cloned() else { return };
        if !c.available {
            return;
        }
        let Some((machine, sid)) = self.key.as_deref().and_then(|k| k.split_once(':')) else { return };
        let mut req = ConfirmRequest::confirmed(
            machine.to_string(),
            sid.to_string(),
            c.agent.clone(),
            Some(c.id.clone()),
            "Carry on where you left off.".into(),
        );
        req.mode = self.mode.clone();
        #[cfg(test)]
        {
            if let Ok(v) = serde_json::to_value(&req) {
                self.confirm_sent.push(v);
            }
        }
        self.sending = true;
        self.error = None;
        let body = serde_json::json!(req);
        let once = self.app.read(cx).work_id("Switch account", &body, self.once.clone());
        let core = self.app.read(cx).page_core.clone();
        let label =
            self.app.read(cx).snap.machine(machine).map(|m| m.label.clone()).unwrap_or_else(|| machine.to_string());
        let title = self
            .app
            .read(cx)
            .snap
            .session(self.key.as_deref().unwrap_or(""))
            .map(|s| s.title.clone())
            .unwrap_or_else(|| "Chat".into());
        let target = SwitchTarget { key: format!("{machine}:{sid}"), agent: c.agent, label, title, seq: self.look_seq };
        let epoch = self.app.read(cx).prefs_epoch;
        let receipt = self.app.update(cx, |s, cx| {
            s.remember_work("Switch account", format!("{} · {}", target.title, c.name), body, &once);
            cx.notify();
            s.track_settings()
        });
        let sheet = cx.entity();
        cx.spawn(async move |_, cx| {
            let sent = once.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::save::before_send(receipt)?;
                    core.limit_switch_confirm(&req, &sent)
                })
                .await;
            sheet.update(cx, |this, cx| {
                this.app.update(cx, |s, cx| {
                    s.settle_work(
                        &once,
                        matches!(res, Ok(None)) || matches!(talk::outcome(&res), talk::Outcome::Unsure),
                        cx,
                    );
                });
                if this.app.read(cx).prefs_epoch != epoch {
                    return;
                }
                match res {
                    Ok(Some(job)) => this.accepted(job, target, cx),
                    _ if !this.open || this.look_seq != target.seq => {
                        this.app.update(cx, |s, cx| s.refresh(cx));
                    }
                    Ok(None) => {
                        this.close(cx);
                        this.app.update(cx, |s, cx| s.refresh(cx));
                    }
                    Err(e) => {
                        this.sending = false;
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn candidate_row(&self, t: &Theme, now: f64, idx: usize, c: &Candidate, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.selected == Some(idx);
        let lim = limit_switch::limits_line(c, now);
        let prov = limit_switch::agent_name(&c.agent);
        let title = if c.name.eq_ignore_ascii_case(prov) { c.name.clone() } else { format!("{} · {prov}", c.name) };
        let mut row = div()
            .id(SharedString::from(format!("ls-cand-{idx}")))
            .w_full()
            .p(px(10.))
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(if picked { t.accent } else { t.line2 })
            .bg(if picked { t.accent.alpha(if t.dark { 0.14 } else { 0.08 }) } else { t.panel })
            .flex()
            .flex_col()
            .gap(px(3.))
            .when(!c.available, |d| d.opacity(0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child(title),
                    )
                    .when(c.available, |d| {
                        d.child(
                            div()
                                .text_size(crate::ui::font(11.5))
                                .text_color(if picked { t.accent } else { t.dim })
                                .child(if picked { "Selected" } else { "Available" }),
                        )
                    }),
            )
            .child(div().text_size(crate::ui::font(12.)).text_color(if c.at_limit { t.bad } else { t.dim }).child(lim))
            .child(
                ui::wrap(c.why.clone().unwrap_or_else(|| c.cost_note.clone()))
                    .text_size(crate::ui::font(11.5))
                    .line_height(relative(1.35))
                    .text_color(if c.why.is_some() { t.bad } else { t.faint }),
            );
        if c.available {
            row = row.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.pick(idx, cx);
            }));
        }
        row.into_any_element()
    }
}

fn empty_accounts(checked: Option<bool>) -> &'static str {
    match checked {
        None => "Checking accounts on this computer...",
        Some(false) => "Couldn't check accounts. Check the connection and reopen the account switcher.",
        Some(true) => "No other signed-in accounts are available on this computer.",
    }
}

impl Focusable for LimitSwitch {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LimitSwitch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let t = Theme::get(cx);
        let now = AppState::now();
        let chosen = self.selected.and_then(|i| self.candidates.get(i));
        let can_confirm = chosen.is_some_and(|c| c.available) && matches!(self.preview, Some(Ok(_))) && !self.sending;

        let mut body = div()
            .id("ls-body")
            .max_h(px(480.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.));

        if self.candidates.is_empty() {
            body = body.child(
                ui::wrap(empty_accounts(self.candidates_checked)).text_size(crate::ui::font(12.5)).text_color(t.dim),
            );
        } else {
            for (idx, c) in self.candidates.iter().enumerate() {
                body = body.child(self.candidate_row(&t, now, idx, c, cx));
            }
        }

        if let Some(c) = chosen {
            let mut details = div()
                .p(px(10.))
                .rounded(px(ui::R_CTRL))
                .border_1()
                .border_color(t.line2)
                .bg(t.bg)
                .flex()
                .flex_col()
                .gap(px(6.));
            if self.loading_preview {
                details = details.child(
                    div()
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim)
                        .child("Checking transcript size and what comes along..."),
                );
            } else if let Some(Ok(p)) = &self.preview {
                details = details.child(
                    ui::wrap(limit_switch::cost_line(p, c))
                        .text_size(crate::ui::font(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.ink),
                );
                if !p.choices.is_empty() {
                    let chosen_mode = self.mode.as_deref().unwrap_or("summary");
                    details = details.child(div().flex().flex_col().gap(px(4.)).children(p.choices.iter().map(|ch| {
                        let picked = ch.available && chosen_mode == ch.mode;
                        let mode_id = ch.mode.clone();
                        let title = if p.recommended_mode() == Some(ch.mode.as_str()) {
                            format!("{} (Recommended)", ch.label)
                        } else {
                            ch.label.clone()
                        };
                        let mut box_el = div()
                            .id(SharedString::from(format!("ls-mode-{}", ch.mode)))
                            .role(gpui::Role::RadioButton)
                            .aria_selected(picked)
                            .aria_label(title.clone())
                            .p(px(7.))
                            .rounded(px(ui::R_CTRL))
                            .border_1()
                            .border_color(if picked { t.accent } else { t.line2 })
                            .bg(if picked { t.accent.alpha(if t.dark { 0.14 } else { 0.08 }) } else { t.panel })
                            .when(!ch.available, |d| d.opacity(0.55))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(crate::ui::font(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink)
                                    .child(title),
                            )
                            .child(
                                ui::wrap(ch.reason.clone().unwrap_or_else(|| ch.line.clone()))
                                    .text_size(crate::ui::font(11.5))
                                    .text_color(if ch.available { t.dim } else { t.bad }),
                            );
                        if ch.available {
                            box_el =
                                box_el.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if this.sending || this.mode.as_ref() == Some(&mode_id) {
                                        return;
                                    }
                                    this.once = talk::new_id();
                                    this.mode = Some(mode_id.clone());
                                    cx.notify();
                                }));
                        }
                        box_el
                    })));
                }
                if !p.carries.is_empty() {
                    details = details
                        .child(
                            div()
                                .text_size(crate::ui::font(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.dim)
                                .child("Comes along"),
                        )
                        .children(p.carries.iter().map(|line| {
                            ui::wrap(format!("• {line}")).text_size(crate::ui::font(11.5)).text_color(t.dim)
                        }));
                }
                if !p.lost.is_empty() {
                    details = details
                        .child(
                            div()
                                .text_size(crate::ui::font(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.dim)
                                .child("Stays behind"),
                        )
                        .children(p.lost.iter().map(|line| {
                            ui::wrap(format!("• {line}")).text_size(crate::ui::font(11.5)).text_color(t.faint)
                        }));
                }
            } else if let Some(Err(e)) = &self.preview {
                details = details.child(
                    ui::wrap(format!("Could not read preview: {e}")).text_size(crate::ui::font(12.)).text_color(t.bad),
                );
            }
            body = body.child(details);
        }

        if let Some(err) = &self.error {
            body = body.child(ui::wrap(err.clone()).text_size(crate::ui::font(12.)).text_color(t.bad));
        }

        let card = div()
            .id("ls-card")
            .track_focus(&self.focus)
            .w(px(460.))
            .max_w(relative(0.94))
            .rounded(px(ui::R_POP))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .shadow(vec![Theme::ring(t.line2)])
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(t.rule)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(crate::ui::font(13.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink)
                                    .child("Switch account for this chat"),
                            )
                            .child(
                                div()
                                    .text_size(crate::ui::font(12.))
                                    .text_color(t.dim)
                                    .child("Pick another account to carry on. Nothing switches by itself."),
                            ),
                    )
                    .child(ui::icon_btn(&t, "ls-x", "x", 24.).aria_label("Close account switcher").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.close(cx);
                        }),
                    )),
            )
            .child(div().relative().child(body).child(ui::scrollbar(&self.scroll)))
            .child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t.rule)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        ui::ghost(&t, "ls-cancel", None, None)
                            .aria_label("Cancel")
                            .h(crate::ui::font(30.))
                            .px(px(12.))
                            .text_size(crate::ui::font(12.5))
                            .text_color(t.dim)
                            .role(Role::Button)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                    )
                    .child(
                        ui::primary_btn(&t, "ls-confirm", 30.)
                            .px(px(12.))
                            .text_size(crate::ui::font(12.5))
                            .role(Role::Button)
                            .aria_label("Confirm switch")
                            .when(!can_confirm, |d| d.opacity(ui::OFF).cursor_default())
                            .child(if self.sending { "Switching..." } else { "Confirm switch" })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm(cx))),
                    ),
            );

        div()
            .id("ls-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::black().alpha(0.32))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn an_empty_snapshot_needs_confirmation() {
        assert!(empty_accounts(None).starts_with("Checking"));
        assert!(empty_accounts(Some(false)).starts_with("Couldn't check"));
        assert!(empty_accounts(Some(true)).starts_with("No other"));
    }

    fn snap_with_limit() -> sb_core::Snapshot {
        let now = AppState::now();
        let raw = serde_json::json!({
            "now": now,
            "summary": {"five_hour": 100.0, "five_hour_reset": now + 3600.0, "seven_day": 80.0},
            "machines": [{
                "name": "studio",
                "label": "Studio",
                "online": true,
                "features": ["handover", "accounts"],
                "accounts": [
                    {"id": "default", "name": "Personal", "agent": "claude", "signed_in": true},
                    {"id": "work", "name": "Work", "agent": "claude", "signed_in": true,
                     "limits": {"five_hour": 20.0, "five_hour_reset": now + 7200.0, "seven_day": 35.0, "seven_day_reset": now + 86400.0}},
                    {"id": "full", "name": "Full", "agent": "claude", "signed_in": true,
                     "limits": {"five_hour": 100.0, "five_hour_reset": now + 1800.0, "seven_day": 50.0}}
                ],
                "sessions": [{
                    "sid": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                    "title": "Refactor API",
                    "kind": "background",
                    "status": "idle",
                    "agent": "claude",
                    "account": "default",
                    "active": now - 60.0,
                    "at_limit": {"window": "five", "at": now + 3600.0}
                }]
            }]
        });
        sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), now)
    }

    #[gpui::test]
    fn accepted_limit_switch_follows_the_job_and_remembers_the_agent(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let (ls, vcx) = cx.add_window_view(|_, cx| LimitSwitch::new(app, cx));
        ls.update(vcx, |w, cx| {
            w.open = true;
            w.key = Some("studio:chat".into());
            let target = SwitchTarget {
                key: "studio:chat".into(),
                agent: "antigravity".into(),
                label: "Studio".into(),
                title: "Chat".into(),
                seq: w.look_seq,
            };
            w.accepted("switch".into(), target.clone(), cx);
            let second = SwitchTarget { agent: "opencode".into(), ..target };
            w.accepted("switch".into(), second, cx);
            assert_eq!(w.app.read(cx).jobs.len(), 1);
            assert!(!w.open);
            let state = w.app.read(cx);
            assert_eq!(state.job_for("studio:chat").unwrap().id, "switch");
            assert_eq!(state.talk_job("switch"), Some(Agent::Antigravity));
        });
    }

    #[gpui::test]
    fn late_switch_tracks_the_original_chat_without_closing_a_new_sheet(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let (ls, vcx) = cx.add_window_view(|_, cx| LimitSwitch::new(app, cx));
        ls.update(vcx, |w, cx| {
            let target = SwitchTarget {
                key: "studio:first".into(),
                agent: "codex".into(),
                label: "Studio".into(),
                title: "Chat".into(),
                seq: w.look_seq,
            };
            w.close(cx);
            w.look_seq += 1;
            w.open = true;
            w.key = Some("studio:next".into());
            w.accepted("late".into(), target, cx);
            assert!(w.open);
            let state = w.app.read(cx);
            assert_eq!(state.job_for("studio:first").unwrap().id, "late");
            assert!(state.job_for("studio:next").is_none());
        });
    }

    #[gpui::test]
    fn changing_home_retires_the_switch_sheet(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let (ls, vcx) = cx.add_window_view(|_, cx| LimitSwitch::new(app, cx));
        ls.update(vcx, |w, cx| {
            w.open = true;
            w.sending = true;
            w.key = Some("studio:first".into());
            w.app.update(cx, |s, cx| {
                s.prefs_epoch += 1;
                cx.notify();
            });
        });
        vcx.run_until_parked();
        assert!(ls.read_with(vcx, |w, _| !w.open && !w.sending && w.key.is_none()));
    }

    #[gpui::test]
    fn opening_limit_switch_requires_explicit_confirm(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| a.snap = snap_with_limit());
        let (ls, vcx) = cx.add_window_view(|_, cx| LimitSwitch::new(app, cx));
        ls.update_in(vcx, |w, window, cx| w.show("studio:aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(), window, cx));
        vcx.run_until_parked();

        // Opening sends nothing automatically.
        assert!(ls.read_with(vcx, |w, _| w.confirm_sent.is_empty()));
        assert_eq!(ls.read_with(vcx, |w, _| w.candidates.len()), 2);

        // Selecting the available account (Work) still sends no confirm.
        ls.update(vcx, |w, cx| w.pick(0, cx));
        assert!(ls.read_with(vcx, |w, _| w.confirm_sent.is_empty()));

        // Clicking an unavailable account at its limit does not change selection.
        ls.update(vcx, |w, cx| w.pick(1, cx));
        assert_eq!(ls.read_with(vcx, |w, _| w.selected), Some(0));

        ls.update(vcx, |w, cx| w.confirm(cx));
        assert!(ls.read_with(vcx, |w, _| w.confirm_sent.is_empty()));
        ls.update(vcx, |w, _| {
            w.loading_preview = false;
            w.preview = Some(Ok(Preview::default()));
        });

        // Explicit confirm sends confirmed: true for Work.
        ls.update(vcx, |w, cx| w.confirm(cx));
        let sent = ls.read_with(vcx, |w, _| w.confirm_sent.clone());
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["op"], "confirm");
        assert_eq!(sent[0]["confirmed"], true);
        assert_eq!(sent[0]["account"], "work");
    }

    #[gpui::test]
    fn a_fast_pick_keeps_the_account_refresh_alive(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| a.snap = snap_with_limit());
        let (ls, vcx) = cx.add_window_view(|_, cx| LimitSwitch::new(app, cx));
        ls.update_in(vcx, |w, window, cx| {
            w.show("studio:aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(), window, cx);
            let list = w.look_seq;
            w.pick(0, cx);
            assert_eq!(w.look_seq, list);
            let preview = w.preview_seq;
            assert!(w.loading_preview);
            w.apply_refreshed_candidates(Vec::new());
            assert_ne!(w.preview_seq, preview);
            assert!(!w.loading_preview && w.selected.is_none());
        });
    }

    #[gpui::test]
    fn refreshed_candidates_never_silently_retarget_another_account(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| a.snap = snap_with_limit());
        let (ls, vcx) = cx.add_window_view(|_, cx| LimitSwitch::new(app, cx));
        ls.update_in(vcx, |w, window, cx| w.show("studio:aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(), window, cx));
        vcx.run_until_parked();

        // User selects index 0 ("work").
        ls.update(vcx, |w, cx| w.pick(0, cx));
        // Server refresh returns reordered list where "other" is now at index 0 and "work" moved to index 1.
        ls.update(vcx, |w, _| {
            let mut other = w.candidates[0].clone();
            other.id = "other".into();
            other.name = "Other".into();
            let work = w.candidates[0].clone();
            w.apply_refreshed_candidates(vec![other, work]);
        });
        // Selection followed "work" to index 1 instead of silently targeting "other" at index 0.
        assert_eq!(ls.read_with(vcx, |w, _| w.selected), Some(1));
        assert_eq!(ls.read_with(vcx, |w, _| w.candidates[1].id.clone()), "work");

        // If "work" becomes unavailable on refresh, selection clears instead of confirming another account.
        ls.update(vcx, |w, _| {
            let mut work_down = w.candidates[1].clone();
            work_down.available = false;
            let other = w.candidates[0].clone();
            w.apply_refreshed_candidates(vec![other, work_down]);
        });
        assert_eq!(ls.read_with(vcx, |w, _| w.selected), None);
    }
}
