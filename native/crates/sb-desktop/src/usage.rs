//! Usage by sign-in. Only the account list scrolls. Each window owns one line.

use gpui::{
    AnyElement, ClickEvent, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use sb_core::accounts::{self as ac, Account, WinKind};

use crate::acct_ui as au;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// The panel's width, and the room its own header and footer take.
const W: f32 = 480.;
const FRAME_H: f32 = 104.;

impl BoardView {
    pub fn plan_popover(&self, c: &Ctx, right: f32, win_h: f32) -> impl IntoElement {
        use gpui::AnimationExt;
        let t = c.t;
        let cx = c.cx;
        c.app.usage_shown.set(c.now);
        c.app.accounts_shown.set(c.now);
        let groups = c.app.usage_groups();
        let focus = self.focus_account(c, &groups);
        let accts = ac::usage_list(&groups, focus.as_deref());
        let rows = ac::popover_order(&accts, focus.as_deref());
        // The "This chat" tag only when a chat is in focus and its account is listed; on the bare board (or for a
        // chat on an account not in the list) the default account stands in, untagged.
        let tagged = ac::focus_listed(&accts, focus.as_deref());
        let room = (win_h - ui::header() - 4. - 12. - FRAME_H).max(48.);
        let epoch = self.plan_epoch;
        let mut list = div().flex().flex_col().p(px(8.));
        for (i, a) in rows.iter().enumerate() {
            if i > 0 {
                list = list.child(div().flex_none().h(px(1.)).my(px(4.)).ml(px(64.)).mr(px(8.)).bg(t.line));
            }
            let multiple = accts.iter().filter(|x| x.agent == a.agent).count() > 1;
            let Some(source) =
                groups.iter().flat_map(|g| &g.members).find(|x| x.agent == a.agent && ac::usage_key(x) == a.id)
            else {
                continue;
            };
            list = list.child(self.usage_row(c, a, source, tagged && i == 0, multiple, i));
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
                    .h(crate::ui::font(48.))
                    .flex_none()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(crate::ui::font(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child("Usage"),
                    )
                    .child(ui::spacer())
                    .when_some(c.app.accounts_err.as_ref().filter(|_| c.app.accounts_list.is_none()), |d, _| {
                        d.child(div().text_size(crate::ui::font(12.)).text_color(t.cold).child("Accounts not read yet"))
                    })
                    .child(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(ac::count_words(accts.len())))
                    .child({
                        let asking = c.app.usage_asking;
                        ui::icon_btn(&t, "usage-refresh", "relaunch", 32.)
                            .aria_label("Check usage again")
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
                    .min_h(crate::ui::font(48.))
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(t.line)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(crate::ui::font(12.))
                    .child(
                        ui::link(&t, "usage-add", "Add account")
                            .aria_label("Add account")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.plan_open = false;
                                cx.notify();
                                cx.defer(|cx| {
                                    crate::accounts::open_with(
                                        None,
                                        Some(crate::accounts::Show::Add(1, ac::Agent::Claude)),
                                        cx,
                                    )
                                });
                            })),
                    )
                    .child(ui::spacer())
                    .child(
                        ui::link(&t, "usage-accounts", "Open Accounts")
                            .aria_label("Open Accounts")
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
            .pr(px(right.min((self.win_w - W - 8.).max(8.))))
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

    fn usage_row(
        &self,
        c: &Ctx,
        a: &Account,
        source: &Account,
        this_chat: bool,
        multiple: bool,
        i: usize,
    ) -> AnyElement {
        let t = c.t;
        let now = c.now;
        let id = ac::usage_key(source);
        let is_acp = a.agent.is_acp();
        let mut lines =
            div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).text_size(crate::ui::font(12.)).text_color(t.ink2);
        let ref_now = forecast_now(&c.app.snap, now);
        for f in c.app.snap.forecasts.iter().filter(|f| f.applies(&source.id, source.agent.key(), false, ref_now)) {
            let period = forecast_period(f);
            let key = SharedString::from(format!("pace-{i}-{}-{}", f.window, f.group));
            lines = lines.child(
                div()
                    .id(key)
                    .role(Role::Button)
                    .cursor_pointer()
                    .aria_label(format!("{} {}. {}", source.name, forecast_line(f), period))
                    .child(ui::wrap(format!("{}, {}", source.agent.name(), forecast_line(f))))
                    .child(ui::wrap("How is this estimated?").text_color(t.accent))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.app.update(cx, |app, cx| app.toast(period.clone(), None, false, cx));
                    })),
            );
        }
        let mut heading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                ui::wrap(a.name.clone())
                    .text_size(crate::ui::font(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink),
            )
            .when(!is_acp, |d| d.child(ui::wrap(a.plan_short()).text_color(t.dim)))
            .when(this_chat, |d| d.child(au::this_chat(&t)));
        if let Some((words, _)) = a.activity() {
            heading = heading.child(ui::spacer()).child(div().flex_none().text_color(t.dim).child(words));
        }
        lines = lines.child(heading);
        if is_acp || a.agent == ac::Agent::Codex || a.machines.len() > 1 {
            let places = a.machines.iter().map(|m| m.label.as_str()).collect::<Vec<_>>().join(", ");
            lines = lines.child(ui::wrap(places).text_color(t.dim));
        }
        if let Some(line) = a.state_line() {
            lines = lines.child(ui::wrap(line).text_color(if a.state.alarm() { t.bad } else { t.dim }));
        } else if a.reports_nothing() {
            lines = lines.child(div().text_color(t.dim).child("No usage reported"));
        } else if a.checking() {
            lines = lines
                .child(ui::wrap(a.usage_error.clone().unwrap_or_else(|| "Checking limits".into())).text_color(t.dim));
        } else {
            let mut group = None;
            for (k, w) in a.usage_windows().enumerate() {
                if group != w.group.as_deref() {
                    group = w.group.as_deref();
                    if let Some(g) = group {
                        lines = lines.child(
                            div()
                                .pt(px(4.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.dim)
                                .child(g.replace("Gemini Models", "Gemini models")),
                        );
                    }
                }
                let reset = w.short_reset(now);
                let mut line = div()
                    .min_h(px(20.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_none().w(px(48.)).child(w.label()));
                if w.pct.is_some() {
                    let key = format!("pop-{}-{k}", a.id);
                    let words = w.spoken(now);
                    let tip = if w.pace.is_some() {
                        format!("{words}. The tick marks an even pace for the week.")
                    } else {
                        words.clone()
                    };
                    line = line
                        .child(
                            div()
                                .id(SharedString::from(format!("{key}-info")))
                                .role(Role::Image)
                                .aria_label(words)
                                .tooltip(ui::tip_text(tip))
                                .flex_1()
                                .min_w_0()
                                .py(px(8.))
                                .child(au::win_meter(&t, key, self.plan_epoch, i as u64 * au::STAGGER_MS, w, 4.)),
                        )
                        .child(div().flex_none().w(px(48.)).flex().justify_end().child(au::value(
                            &t,
                            w.value(),
                            w.tone(),
                            12.,
                        )));
                } else if let Some(sub) = &w.sub {
                    line = line
                        .child(div().flex_1().flex().justify_end().child(ui::wrap(sub.replace(" of the plan", ""))));
                }
                lines = lines.child(line.child(ui::wrap(reset).flex_none().w(px(120.)).text_color(t.dim)));
            }
            if let Some(b) = &a.balance {
                lines = lines.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pr(px(128.))
                        .child("Credits")
                        .child(ui::spacer())
                        .child(au::value(&t, b.trim_end_matches(" credits").to_owned(), sb_core::Tone::Ok, 12.)),
                );
            }
            if let Some(age) = a.usage_age(now) {
                lines = lines.child(div().text_color(t.dim).child(age));
            }
            if let Some(err) = &a.refresh_error {
                lines = lines.child(ui::wrap(format!("Couldn't refresh: {err}")).text_color(t.cold));
            }
        }
        if a.agent == ac::Agent::Claude && !a.metered {
            let usage = if a.default { c.app.usage.as_ref() } else { c.app.acct_usage.get(&a.id) };
            if let Some(x) = sb_core::usage::extra_view(usage.and_then(|u| u.account.as_ref())) {
                let words = match (&x.spent, &x.limit) {
                    (Some(s), Some(l)) if x.on => format!("{s} of {l} this month"),
                    (Some(s), None) if x.on => format!("{s} this month"),
                    _ => x.state.to_string(),
                };
                lines = lines.child(ui::wrap(format!("Extra usage: {words}")).text_color(t.dim));
            }
            lines = lines.child(
                div().flex().child(
                    ui::link(&t, SharedString::from(format!("usage-manage-{id}")), "Manage on claude.ai")
                        .aria_label("Manage usage on claude.ai")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(ui::icon("out", 12., t.accent))
                        .on_click(|_: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.open_url("https://claude.ai/settings/usage");
                        }),
                ),
            );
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
        if let Some(m) = sign_in_machine {
            let acct_clone = source.clone();
            let agent = a.agent;
            lines = lines.child(
                div().flex().child(
                    ui::line_btn(&t, SharedString::from(format!("pop-signin-{}", a.id)), 32.)
                        .aria_label(format!("Sign in to {}", a.name))
                        .child("Sign in")
                        .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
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
                        })),
                ),
            );
        }
        ui::focusable(div().id(SharedString::from(format!("pop-row-{}", a.id))), &t)
            .role(Role::Group)
            .aria_label(format!("Open {} in Accounts", a.name))
            .flex_none()
            .p(px(8.))
            .flex()
            .items_start()
            .gap(px(8.))
            .rounded(px(ui::R_CARD))
            .when(this_chat, |d| d.bg(t.accent.alpha(if t.dark { 0.14 } else { 0.10 })))
            .cursor_pointer()
            .when(!this_chat, |d| d.hover(move |s| s.bg(t.hover)))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.plan_open = false;
                cx.notify();
                let focus = (!is_acp).then(|| id.clone());
                cx.defer(move |cx| crate::accounts::open(focus, cx));
            }))
            .child(div().flex_none().w(px(48.)).child(au::usage_mark(&t, a.runs(), a.color, 24., multiple)))
            .child(lines)
            .into_any_element()
    }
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

pub(crate) fn forecast_now(snap: &sb_core::model::Snapshot, now: f64) -> f64 {
    snap.server_now.map(|at| at + (now - snap.fetched_at).max(0.)).unwrap_or(now)
}

pub(crate) fn local_date(at: f64) -> String {
    chrono::DateTime::from_timestamp(at as i64, 0)
        .map(|v| v.with_timezone(&chrono::Local).format("%a %b %d %Y %H:%M:%S %:z").to_string())
        .unwrap_or_default()
}

pub(crate) fn forecast_period(f: &sb_core::api::Forecast) -> String {
    format!("Based on usage from {} to {}.", local_date(f.first), local_date(f.last))
}

pub(crate) fn reset_start(account: &Account, kind: &str, now: f64) -> Option<f64> {
    if account.metered || account.agent.is_acp() {
        return None;
    }
    let window = match kind {
        "five" => WinKind::Five,
        "week" => WinKind::Week,
        _ => return None,
    };
    let at = account.windows.iter().find(|w| w.kind == window && w.group.is_none() && !w.absent)?.reset?;
    (at > now && at.is_finite()).then_some(at + 60.)
}

pub(crate) fn forecast_line(f: &sb_core::api::Forecast) -> String {
    let date = local_date;
    let window = if f.window == "five" { "5-hour" } else { "Weekly" };
    let pace = if f.reached {
        "Limit reached".into()
    } else {
        format!("At this pace, about {} (last {:.0} min)", date(f.at), (f.last - f.first) / 60.)
    };
    let prefix = if f.group.is_empty() { String::new() } else { format!("{}, ", f.group) };
    format!("{prefix}{window}, {pace}, resets {}", date(f.reset))
}

#[test]
fn forecast_uses_the_server_instants_for_the_window_and_explanation() {
    let mut f = sb_core::api::Forecast {
        first: 1_800_000_000.,
        last: 1_800_007_200.,
        at: 1_800_014_400.,
        reset: 1_800_018_000.,
        window: "five".into(),
        ..Default::default()
    };
    for at in [f.first, f.last] {
        assert!(forecast_period(&f).contains(&local_date(at)));
    }
    for at in [f.at, f.reset] {
        assert!(forecast_line(&f).contains(&local_date(at)));
    }
    f.reached = true;
    assert!(forecast_line(&f).contains("Limit reached"));
}
