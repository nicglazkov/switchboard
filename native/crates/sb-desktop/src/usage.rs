//! The usage panel under the header's usage chip: every account, the focused chat's first, each with its limit
//! windows in words (how full, when they reset), how many chats run on it, and labeled mini meters. A row opens that
//! account in the Accounts window; so does "Open Accounts", where each account's budget, extra usage and use by
//! day are.

use gpui::{
    AnyElement, ClickEvent, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use sb_core::accounts::{self as ac, Account, WinKind};

use crate::acct_ui as au;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// The panel's width, and the room its own header and footer take.
const W: f32 = 430.;
const FRAME_H: f32 = 100.;

impl BoardView {
    pub fn plan_popover(&self, c: &Ctx, right: f32, win_h: f32) -> impl IntoElement {
        use gpui::AnimationExt;
        let t = c.t;
        let cx = c.cx;
        c.app.usage_shown.set(c.now);
        c.app.accounts_shown.set(c.now);
        let accts = c.app.accounts_all();
        let focus = self.focus_account(c);
        let rows = ac::popover_order(&accts, focus.as_deref());
        // The "This chat" tag only when a chat is in focus and its account is listed; on the bare board (or for a
        // chat on an account not in the list) the default account stands in, untagged.
        let tagged = ac::focus_listed(&accts, focus.as_deref());
        let room = (win_h - ui::header() - 4. - 12. - FRAME_H).max(160.);
        let epoch = self.plan_epoch;
        let mut list = div().flex().flex_col().px(px(8.)).py(px(6.));
        for (i, a) in rows.iter().enumerate() {
            list = list.child(self.usage_row(c, a, i == 0, tagged && i == 0, i, epoch));
        }
        let panel = div()
            .id("plan")
            .w(px(W))
            .flex_shrink(1.)
            .min_w_0()
            .rounded(px(ui::R_POP))
            .bg(if t.dark { t.panel3 } else { t.panel2 })
            .shadow({
                let mut s = t.drop();
                s.push(Theme::ring(t.line2));
                s
            })
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(46.))
                    .flex_none()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child("Usage"))
                    .child(ui::spacer())
                    .when_some(c.app.accounts_err.as_ref().filter(|_| c.app.accounts_list.is_none()), |d, _| {
                        d.child(div().text_size(px(12.)).text_color(t.cold).child("Accounts not read yet"))
                    })
                    .child(div().text_size(px(12.)).text_color(t.dim).child(ac::count_words(accts.len())))
                    .child({
                        let asking = c.app.usage_asking;
                        ui::icon_btn(&t, "usage-refresh", "relaunch", 26.)
                            .when(asking, |d| d.opacity(0.5))
                            .tooltip(ui::tip("Check usage again"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| {
                                    s.refresh_usage(cx);
                                    s.refresh_accounts(cx);
                                });
                            }))
                    }),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("usage-scroll")
                            .max_h(px(room))
                            .overflow_y_scroll()
                            .track_scroll(&self.usage_scroll)
                            .child(list),
                    )
                    .child(ui::scrollbar(&self.usage_scroll)),
            )
            .child(
                div()
                    .flex_none()
                    .min_h(px(44.))
                    .px(px(16.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t.line)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(12.))
                    .child(
                        ui::wrap(if accts.iter().any(|a| a.windows.iter().any(|w| w.pace.is_some())) {
                            "The tick marks an even pace for the week"
                        } else {
                            "Limits come with each reply"
                        })
                        .flex_1()
                        .text_color(t.dim),
                    )
                    .when(accts.iter().any(|a| a.agent == ac::Agent::Claude && !a.metered), |d| {
                        d.child(
                            ui::link(&t, "usage-manage", "Manage on claude.ai")
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(ui::icon("out", 11., t.accent))
                                .on_click(|_: &ClickEvent, _, cx| cx.open_url("https://claude.ai/settings/usage")),
                        )
                    })
                    .child(ui::link(&t, "usage-add", "Add account").flex().items_center().gap(px(4.)).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.plan_open = false;
                            cx.notify();
                            cx.defer(|cx| {
                                crate::accounts::open_with(
                                    None,
                                    Some(crate::accounts::Show::Add(1, ac::Agent::Claude)),
                                    cx,
                                )
                            });
                        }),
                    ))
                    .child(
                        ui::link(&t, "usage-accounts", "Open Accounts")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ui::icon("chev", 11., t.accent))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.plan_open = false;
                                cx.notify();
                                cx.defer(|cx| crate::accounts::open(None, cx));
                            })),
                    ),
            );
        let panel = if au::reduce_motion() {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    SharedString::from(format!("plan-in-{epoch}")),
                    gpui::Animation::new(std::time::Duration::from_millis(240)).with_easing(au::ease),
                    // Grows from the chip: a little smaller and higher, then in place.
                    |d, k| d.opacity(k).mt(px(-6. * (1. - k))),
                )
                .into_any_element()
        };
        // Lined up under the chip, and kept inside the window.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_end()
            .items_start()
            .pt(px(ui::header() + 4.))
            .pr(px(right))
            .pl(px(8.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.plan_open = false;
                    cx.notify();
                }),
            )
            .child(panel)
    }

    /// One account: mark, name, plan, "This chat", a line per window, its chats, and the mini meters on the right.
    fn usage_row(&self, c: &Ctx, a: &Account, first: bool, this_chat: bool, i: usize, epoch: u64) -> AnyElement {
        let t = c.t;
        let now = c.now;
        let (hover, sel) = (t.hover, t.accent.alpha(if t.dark { 0.14 } else { 0.10 }));
        let id = a.id.clone();
        let is_acp = a.agent.is_acp();
        let mut lines = div().flex().flex_col().gap(px(3.)).text_size(px(12.5)).text_color(t.ink2);
        match a.state_line() {
            Some(l) => lines = lines.child(div().text_color(if a.state.alarm() { t.bad } else { t.dim }).child(l)),
            None if a.reports_nothing() => {
                let msg = if matches!(a.agent, ac::Agent::OpenCode | ac::Agent::Copilot) {
                    "Doesn't report usage"
                } else {
                    "No usage reported by its API"
                };
                lines = lines.child(div().text_color(t.dim).child(msg));
            }
            None if a.checking() => {
                lines = lines.child(
                    div()
                        .text_color(if a.usage_error.is_some() { t.cold } else { t.dim })
                        .child(a.usage_error.clone().unwrap_or_else(|| "Checking limits".into())),
                );
            }
            None => {
                if let Some(b) = &a.balance {
                    lines = lines.child(word_line(&t, "Balance", b.clone(), false));
                }
                let mut last_group: Option<&str> = None;
                for w in &a.windows {
                    if let Some(g) = w.group.as_deref()
                        && last_group != Some(g)
                    {
                        last_group = Some(g);
                        lines = lines.child(
                            div()
                                .pt(px(2.))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.dim)
                                .child(g.to_string()),
                        );
                    }
                    lines = lines.child(word_line(&t, w.label(), w.line(now), w.hit(now)));
                }
                if let Some(age) = a.usage_age(now) {
                    lines = lines.child(div().text_size(px(11.5)).text_color(t.dim).child(age));
                }
                if let Some(err) = &a.refresh_error {
                    lines = lines
                        .child(div().text_size(px(11.5)).text_color(t.cold).child(format!("Couldn't refresh: {err}")));
                }
            }
        }
        // Extra usage, when the account's own report has it (Claude plans).
        let usage = if a.default { c.app.usage.as_ref() } else { c.app.acct_usage.get(&a.id) };
        if let Some(x) = sb_core::usage::extra_view(usage.and_then(|u| u.account.as_ref())) {
            let words = match (&x.spent, &x.limit) {
                (Some(s), Some(l)) if x.on => format!("{s} of {l} this month"),
                (Some(s), None) if x.on => format!("{s} this month"),
                _ => x.state.to_string(),
            };
            lines = lines.child(word_line(&t, "Extra usage", words, matches!(x.tone, sb_core::Tone::Bad)));
        }
        if let Some((words, run)) = a.activity() {
            lines = lines.child(au::run_text(&t, words, run));
        }
        let sign_in_machine = (a.state == ac::State::SignedOut)
            .then(|| {
                if is_acp {
                    a.machines
                        .first()
                        .filter(|m| {
                            c.app.snap.machine(&m.machine).is_some_and(|x| {
                                x.online == Some(true) && x.acp(a.agent).is_some_and(|acp| acp.may_sign_in())
                            })
                        })
                        .map(|m| m.machine.clone())
                } else {
                    a.sign_in_on(|m| c.app.snap.machine(m).is_some_and(|x| x.online == Some(true)))
                }
            })
            .flatten();
        let mut gauges = div().flex_none().w(px(110.)).flex().flex_col().gap(px(6.));
        if let Some(m) = sign_in_machine {
            let acct_clone = a.clone();
            let agent = a.agent;
            gauges = gauges.child(
                ui::line_btn(&t, SharedString::from(format!("pop-signin-{}", a.id)), 26.).child("Sign in").on_click(
                    c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.plan_open = false;
                        cx.notify();
                        if agent.is_acp() {
                            let m = m.clone();
                            cx.defer(move |cx| crate::agents_win::open(Some(agent), Some(m), cx));
                        } else {
                            let acct = acct_clone.clone();
                            let m = m.clone();
                            let method = (agent == ac::Agent::Codex).then_some("chatgpt");
                            this.app.update(cx, |s, cx| s.start_sign_in(m, &acct, method, cx));
                        }
                    }),
                ),
            );
        } else if a.state.ok() && !a.checking() && !a.reports_nothing() {
            // (a plan paid in money with no known allowance has no meter: its line says what is left)
            for (k, w) in a.windows.iter().enumerate().filter(|(_, w)| !(a.metered && w.pct.is_none())) {
                let meter_label = match w.group.as_deref() {
                    Some("Gemini Models") => format!("Gemini {}", w.label()),
                    Some("Claude and GPT models") => format!("Claude/GPT {}", w.label()),
                    Some(g) => format!("{g} {}", w.label()),
                    None => w.label().to_string(),
                };
                gauges = gauges.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().text_size(px(11.)).text_color(t.dim).child(meter_label))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_1().child(au::win_meter(
                                    &t,
                                    format!("pop-{}-{k}", a.id),
                                    epoch,
                                    i as u64 * au::STAGGER_MS,
                                    w,
                                    5.,
                                )))
                                .child(div().w(px(36.)).flex().justify_end().child(au::value(
                                    &t,
                                    w.value(),
                                    w.tone(),
                                    11.5,
                                ))),
                        ),
                );
            }
        }
        div()
            .id(SharedString::from(format!("pop-row-{}", a.id)))
            .px(px(9.))
            .py(px(9.))
            .flex()
            .items_start()
            .gap(px(10.))
            .rounded(px(ui::R_CARD))
            .when(first, |d| d.bg(sel))
            .when(!first && i > 1, |d| d.border_t_1().border_color(t.line))
            .cursor_pointer()
            .when(!first, |d| d.hover(move |s| s.bg(hover)))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.plan_open = false;
                cx.notify();
                let focus = (!is_acp).then(|| id.clone());
                cx.defer(move |cx| crate::accounts::open(focus, cx));
            }))
            .child(au::acct_mark(&t, a, 26.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                ui::line(a.name.clone())
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .child(div().flex_none().text_size(px(12.)).text_color(t.dim).child(a.plan_short()))
                            .when(this_chat, |d| d.child(au::this_chat(&t))),
                    )
                    .child(lines),
            )
            .child(gauges)
            .into_any_element()
    }
}

/// "**5h** 34%, resets in 2h 10m"
fn word_line(t: &Theme, label: &'static str, rest: String, bad: bool) -> Div {
    div()
        .flex()
        .gap(px(4.))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if bad { t.bad } else { t.ink })
                .child(label),
        )
        .child(ui::line(rest).text_color(if bad { t.bad } else { t.ink2 }))
}

/// The window kinds in the order the details list them.
pub(crate) fn kind_title(k: WinKind) -> &'static str {
    match k {
        WinKind::Five => "5 hours",
        WinKind::Week => "Week",
        WinKind::Today => "Today",
        WinKind::Plan => "Plan",
    }
}
