//! What the window for several computers draws (#721): the computers on the left all the way through, and the step on
//! the right.

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use sb_core::Machine;
use sb_core::accounts::Agent;
use sb_core::far::{self, Ask, Seen};

use super::{AgentsView, Going, Has, Step, Turn, TurnIs, blocked};
use crate::state::{self, AppState};
use crate::theme::{NUM, Theme, UI};
use crate::ui;

/// "Studio", "Studio and Laptop", "Studio, Laptop and Tower".
fn names(all: &[&str]) -> String {
    match all {
        [] => String::new(),
        [one] => one.to_string(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

fn os_word(os: &str) -> &'static str {
    match os {
        "mac" => "macOS",
        "windows" => "Windows",
        _ => "Linux",
    }
}

fn small(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(px(12.)).text_color(t.dim)
}

fn say(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(px(13.)).text_color(t.ink2)
}

fn head(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(px(18.)).font_weight(FontWeight::BOLD).text_color(t.ink)
}

fn command(t: &Theme, cmd: &str) -> Div {
    div()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(ui::R_CTRL))
        .bg(t.bg2)
        .font_family(NUM)
        .text_size(px(12.))
        .text_color(t.ink)
        .child(ui::wrap(cmd.to_string()))
}

fn note(t: &Theme, ic: &str, color: Hsla, text: impl IntoElement) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .text_size(px(12.5))
        .text_color(t.ink2)
        .child(div().flex_none().pt(px(2.)).child(ui::icon(ic, 13., color)))
        .child(div().flex_1().min_w_0().child(text))
}

fn waits(t: &Theme, text: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(ui::spinner("ag-wait", 13., t.accent))
        .child(small(t, text).text_color(t.ink2))
}

/// How a computer stands, in its row on the left.
struct Stand {
    /// None: it's at work.
    icon: Option<&'static str>,
    color: Hsla,
    line: String,
    faint: bool,
}

impl AgentsView {
    fn stand(&self, t: &Theme, m: &Machine, app: &AppState) -> Stand {
        let s =
            |icon: &'static str, color, line: &str| Stand { icon: Some(icon), color, line: line.into(), faint: false };
        let run = self.runs.get(&m.name).map(|r| (r.op, &r.is));
        match run {
            Some((op, Going::Asking | Going::Runs)) => {
                let line = if op == sb_core::setup::Op::Update { "Updating" } else { "Installing" };
                return Stand { icon: None, color: t.accent, line: line.into(), faint: false };
            }
            Some((_, Going::Asks(_))) => return s("warn", t.cold, "Chats are running there"),
            Some((_, Going::Failed(_))) => return s("warn", t.bad, "Didn't finish"),
            _ => {}
        }
        let of: Vec<&TurnIs> = self.queue.iter().filter(|x| x.machine == m.name).map(|x| &x.is).collect();
        let any = |f: fn(&TurnIs) -> bool| of.iter().any(|x| f(x));
        if any(|x| *x == TurnIs::Now) {
            return s("key", t.accent, "Signing in now");
        }
        if any(|x| *x == TurnIs::Next) {
            return s("clock", t.dim, if self.step == Step::Sign { "Waits for its turn" } else { "Not signed in" });
        }
        if any(|x| matches!(x, TurnIs::Failed(_))) {
            return s("warn", t.bad, "Not signed in");
        }
        if any(|x| matches!(x, TurnIs::Cant(_))) {
            return s("warn", t.cold, "Can't sign in from here");
        }
        if any(|x| *x == TurnIs::Skipped) {
            return s("clock", t.dim, "Skipped");
        }
        if !of.is_empty() {
            return s("check", t.warm, "Signed in");
        }
        if run.is_some() {
            return s("check", t.warm, "Installed");
        }
        match self.has(m, app) {
            Has::Away => Stand { icon: Some("clock"), color: t.faint, line: "Away".into(), faint: true },
            Has::SignedOut(_) if self.step == Step::Install => s("check", t.warm, "Already installed"),
            Has::Ready => s("check", t.warm, "Ready"),
            h => s("clock", t.dim, &h.line()),
        }
    }

    /// Set up and signed in, as far as this window went.
    fn ready(&self, m: &Machine, app: &AppState) -> bool {
        if self.runs.get(&m.name).is_some_and(|r| r.is != Going::Done) {
            return false;
        }
        let mut of = self.queue.iter().filter(|x| x.machine == m.name).peekable();
        match of.peek() {
            Some(_) => of.all(|x| x.is == TurnIs::Done),
            None => self.runs.contains_key(&m.name) || self.has(m, app) == Has::Ready,
        }
    }

    fn side(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.clone();
        let app = app.read(cx);
        let pick = self.step == Step::Pick;
        let now = match self.step {
            Step::Install => self.look.as_deref(),
            Step::Sign => self.queue.get(self.at).map(|x| x.machine.as_str()),
            _ => None,
        };
        let mut rows = vec![];
        for (i, m) in app.snap.machines.iter().filter(|m| pick || self.ticks.contains(&m.name)).enumerate() {
            let name = m.name.clone();
            let sel = now == Some(m.name.as_str());
            let (mark, line, faint, press) = if pick {
                let h = self.has(m, app);
                let may = h.can() || h == Has::Away;
                let on = may && self.ticks.contains(&m.name);
                (
                    ui::check_mark(t, on, false).when(!may, |d| d.opacity(ui::OFF)).into_any_element(),
                    h.line(),
                    !may,
                    may,
                )
            } else {
                let s = self.stand(t, m, app);
                let mark = match s.icon {
                    Some(ic) => ui::icon(ic, 14., s.color).into_any_element(),
                    None => ui::spinner(("ag-spin", i), 14., s.color),
                };
                (mark, s.line, s.faint, self.step == Step::Install && self.runs.contains_key(&m.name))
            };
            let (hover, down) = (t.hover, t.press);
            let row = div().id(("ag-pc", i));
            let row = if press { ui::focusable_flat(row, t) } else { row };
            rows.push(
                row.w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .rounded(px(ui::R_CTRL))
                    .when(sel, |d| d.bg(t.sel))
                    .when(press, |d| {
                        d.cursor_pointer()
                            .when(!sel, |d| d.hover(move |s| s.bg(hover)).active(move |s| s.bg(down)))
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| match v.step {
                                Step::Pick => v.tick(&name, cx),
                                _ => {
                                    v.look = Some(name.clone());
                                    cx.notify();
                                }
                            }))
                    })
                    .child(div().flex_none().pt(px(2.)).size(px(16.)).child(mark))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                ui::line(m.label.clone())
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if faint { t.dim } else { t.ink }),
                            )
                            .child(small(t, line)),
                    ),
            );
        }
        let list = div().flex().flex_col().gap(px(2.)).p(px(8.)).children(rows);
        div()
            .flex_none()
            .w(px(236.))
            .h_full()
            .relative()
            .bg(t.bg2)
            .border_r_1()
            .border_color(t.line)
            .child(div().id("ag-list").size_full().overflow_y_scroll().track_scroll(&self.list).child(list))
            .child(ui::scrollbar(&self.list))
            .into_any_element()
    }

    // ---------- pick ----------

    fn pick_view(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut seg = ui::seg_box(t);
        for f in self.agents(cx) {
            let b = ui::seg_btn(t, f.agent.key(), f.agent == self.far.agent, false).child(f.name);
            seg = seg.child(b.on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.pick_agent(f, cx))));
        }
        let mut col = div().flex().flex_col().gap(px(14.)).child(div().flex().child(seg));
        let app = self.app.read(cx);
        // The same command on several computers shows once.
        let mut cmds: Vec<(String, String, Vec<&str>)> = vec![];
        let (mut only, mut signs, mut notes) = (vec![], false, vec![]);
        for m in app.snap.machines.iter().filter(|m| self.ticks.contains(&m.name)) {
            match self.has(m, app) {
                Has::Install(_, cmd) => {
                    let os = ui::machine_os(&m.name);
                    match cmds.iter_mut().find(|c| c.0 == os && c.1 == cmd) {
                        Some(c) => c.2.push(&m.label),
                        None => cmds.push((os, cmd, vec![&m.label])),
                    }
                    match blocked(m, self.far) {
                        Some(why) => notes.push(format!("{}: {why}", m.label)),
                        None => signs = true,
                    }
                }
                Has::SignedOut(_) => {
                    only.push(m.label.as_str());
                    signs = true;
                }
                _ => {}
            }
        }
        if !signs && cmds.is_empty() {
            return col.child(say(t, "Tick the computers to set up.")).into_any_element();
        }
        if !cmds.is_empty() {
            col = col.child(say(t, "This runs on the computers you ticked, on all of them at once."));
            for (os, cmd, on) in &cmds {
                let who = format!("{}, {}", names(on), os_word(os));
                col = col.child(div().flex().flex_col().gap(px(6.)).child(small(t, who)).child(command(t, cmd)));
            }
        }
        if !only.is_empty() {
            let has = if only.len() == 1 { "has it already and only needs" } else { "have it already and only need" };
            col = col.child(say(t, format!("{} {has} a sign-in.", names(&only))));
        }
        col = col.children(notes.into_iter().map(|n| say(t, n)));
        if !signs {
            return col.into_any_element();
        }
        col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(small(t, "Then you sign in on each one from here, one after the other, with"))
                .child(command(t, self.far.cmd)),
        )
        .when(self.far.agent == Agent::Codex, |d| d.child(codes_note(t)))
        .into_any_element()
    }

    // ---------- install ----------

    fn install_view(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(name) = self.look.clone() else { return div().into_any_element() };
        let Some(r) = self.runs.get(&name) else { return div().into_any_element() };
        let app = self.app.read(cx);
        let label = app.snap.machines.iter().find(|m| m.name == name).map_or(name.clone(), |m| m.label.clone());
        let (line, again) = match &r.is {
            Going::Asking => (format!("Connecting to {label}"), None),
            Going::Runs => ("This can take a few minutes.".to_string(), None),
            Going::Done => ("It's installed.".into(), None),
            Going::Asks(why) => (why.clone(), Some("Go on")),
            Going::Failed(why) => (why.clone(), Some("Try again")),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(head(t, label))
            .child(div().flex().items_center().gap(px(12.)).child(say(t, line).flex_1()).children(again.map(|a| {
                let on = cx.listener(move |v, _: &ClickEvent, _, cx| v.install_again(&name, cx));
                ui::line_btn(t, "ag-again", 28.).child(a).on_click(on)
            })))
            .children(r.tab.as_ref().map(|(tab, _)| terminal(t, tab.clone())))
            .into_any_element()
    }

    // ---------- sign in ----------

    fn sign_view(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.queue.get(self.at) else { return div().into_any_element() };
        let label = &turn.label;
        let top = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(self.queue.len() > 1, |d| d.child(small(t, format!("{} of {}", self.at + 1, self.queue.len()))))
            .child(head(t, format!("Sign in on {label}")))
            .when(!turn.name.is_empty(), |d| d.child(say(t, format!("Account: {}", turn.name))));
        let strange = matches!(self.live.seen, Some(Seen::Strange));
        if self.term
            && let Some((tab, _)) = &self.live.tab
        {
            let why = "The sign-in showed something this window doesn't know. Read it here and decide yourself.";
            return div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(top)
                .when(strange, |d| d.child(note(t, "warn", t.cold, why)))
                .child(terminal(t, tab.clone()))
                .into_any_element();
        }
        let col = div().flex().flex_col().gap(px(16.)).child(top);
        if let TurnIs::Failed(why) = &turn.is {
            let i = self.at;
            let again = cx.listener(move |v, _: &ClickEvent, window, cx| v.sign_again(i, window, cx));
            return col
                .child(note(t, "warn", t.bad, ui::wrap(why.clone())))
                .when(self.far.agent == Agent::Codex, |d| d.child(codes_note(t)))
                .child(div().flex().child(ui::line_btn(t, "ag-sign-again", 30.).child("Try again").on_click(again)))
                .into_any_element();
        }
        let ended =
            self.live.tab.as_ref().is_some_and(|(x, _)| matches!(x.read(cx).phase, crate::term::Phase::Ended { .. }));
        let col = match &self.live.seen {
            Some(Seen::Ask(ask)) if !ended => self.ask_view(t, col, label, ask, cx),
            _ if ended => col.child(waits(t, format!("Asking {label} if it's signed in"))),
            _ => col.child(waits(t, format!("Starting the sign-in on {label}"))),
        };
        col.children(self.key_note(t, &turn.machine, label, cx)).into_any_element()
    }

    fn ask_view(&self, t: &Theme, col: Div, label: &str, ask: &Ask, cx: &mut Context<Self>) -> Div {
        let page = self.far.page;
        // Once it's open, what comes next has the accent.
        let open = cx.listener(|v, _: &ClickEvent, window, cx| v.open_page(window, cx));
        let open = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(ui::primary_btn(t, "ag-open", 32.).child(format!("Open {page}")).on_click(open))
            .child(small(t, "Opens in the browser on this computer"));
        if let Some(code) = &ask.code {
            let text = code.clone();
            let copy = cx.listener(move |v, _: &ClickEvent, _, cx| {
                state::copy_text(cx, text.clone());
                v.copied = true;
                cx.notify();
            });
            return col
                .child(codes_note(t))
                .child(open)
                .child(
                    div().flex().flex_col().gap(px(4.)).child(small(t, format!("Type this code on {page}"))).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(div().font_family(NUM).text_size(px(30.)).text_color(t.ink).child(code.clone()))
                            .child(
                                ui::line_btn(t, "ag-copy", 28.)
                                    .child(ui::icon(if self.copied { "check" } else { "copy" }, 13., t.ink2))
                                    .child(if self.copied { "Copied" } else { "Copy" })
                                    .on_click(copy),
                            ),
                    ),
                )
                .when(self.live.opened, |d| d.child(waits(t, format!("Waiting for {label} to say it's signed in"))));
        }
        let col = col.child(open);
        if self.live.sent >= ask.asked {
            return col.child(waits(t, format!("{label} is checking the code")));
        }
        let wrong = if self.odd {
            Some("That can't be the code. Copy it from the page again.")
        } else if self.live.sent > 0 {
            Some("That code didn't work. Copy it from the page again.")
        } else {
            None
        };
        let go = cx.listener(|v, _: &ClickEvent, window, cx| v.send_code(window, cx));
        let field = div()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(t.line2)
            .bg(t.bg)
            .text_size(px(13.))
            .text_color(t.ink)
            .overflow_hidden()
            .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.code)));
        col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(small(t, "Paste the code the page gives you"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(field)
                        .child(ui::line_btn(t, "ag-code", 32.).child("Continue").on_click(go)),
                )
                .children(wrong.map(|w| small(t, w).text_color(t.bad))),
        )
    }

    /// An API key set for every program there. Switchboard's own chats don't use it, so the sign-in still counts.
    fn key_note(&self, t: &Theme, machine: &str, label: &str, cx: &Context<Self>) -> Option<Div> {
        let m = self.app.read(cx).snap.machines.iter().find(|m| m.name == machine)?;
        let set = m.agent_setup.as_ref()?.get(self.far.agent.key())?.key_set == Some(true);
        (set && self.far.agent == Agent::Claude).then(|| {
            let why = format!(
                "{label} has an API key set for every program. Outside Switchboard, Claude Code uses that key before \
                 your plan."
            );
            note(t, "warn", t.dim, ui::wrap(why))
        })
    }

    // ---------- done ----------

    fn done_view(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.clone();
        let app = app.read(cx);
        let on: Vec<&Machine> = app.snap.machines.iter().filter(|m| self.ticks.contains(&m.name)).collect();
        let ready = on.iter().filter(|m| self.ready(m, app)).count();
        let title = match (ready, on.len()) {
            (1, 1) => format!("{} is ready", on[0].label),
            (a, b) if a == b => format!("All {b} are ready"),
            (a, b) => format!("{a} of {b} {} ready", if a == 1 { "is" } else { "are" }),
        };
        let mut col = div().flex().flex_col().gap(px(14.)).child(head(t, title));
        let row = |text: String, btn: Option<AnyElement>| {
            div().flex().items_center().gap(px(12.)).child(say(t, text).flex_1()).children(btn)
        };
        for m in on {
            let name = m.name.clone();
            match self.runs.get(&m.name).map(|r| &r.is) {
                Some(Going::Failed(why) | Going::Asks(why)) => {
                    let id = SharedString::from(format!("ag-back-{name}"));
                    let back = cx.listener(move |v, _: &ClickEvent, _, cx| {
                        (v.step, v.look) = (Step::Install, Some(name.clone()));
                        v.install_again(&name, cx);
                    });
                    let b = ui::line_btn(t, id, 28.).child("Try again").on_click(back).into_any_element();
                    col = col.child(row(format!("{}: {why}", m.label), Some(b)));
                    continue;
                }
                _ if self.queue.iter().any(|x| x.machine == m.name) => {}
                None if self.has(m, app).can() => {
                    let id = SharedString::from(format!("ag-up-{name}"));
                    let up = cx.listener(move |v, _: &ClickEvent, _, cx| v.set_up(&name, cx));
                    let b = ui::line_btn(t, id, 28.).child("Set up").on_click(up).into_any_element();
                    col = col.child(row(format!("{} is back.", m.label), Some(b)));
                }
                None if self.has(m, app) == Has::Away => {
                    col = col.child(row(format!("{} is away. You can set it up here when it's back.", m.label), None));
                }
                _ => {}
            }
            for (i, x) in self.queue.iter().enumerate().filter(|(_, x)| x.machine == m.name) {
                let who = who(x);
                let line = match &x.is {
                    TurnIs::Cant(why) => {
                        col = col.child(row(format!("{who}: {why}"), None));
                        continue;
                    }
                    TurnIs::Done | TurnIs::Now => continue,
                    TurnIs::Failed(why) => format!("{who}: {why}"),
                    TurnIs::Next | TurnIs::Skipped => format!("{who} isn't signed in."),
                };
                let go = cx.listener(move |v, _: &ClickEvent, window, cx| v.sign_again(i, window, cx));
                let b = ui::line_btn(t, ("ag-in", i), 28.).child("Sign in").on_click(go).into_any_element();
                col = col.child(row(line, Some(b)));
            }
        }
        col.into_any_element()
    }

    fn foot(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let bar = div()
            .flex_none()
            .h(px(52.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_t_1()
            .border_color(t.line);
        let close = |_: &ClickEvent, window: &mut Window, _: &mut gpui::App| window.remove_window();
        match self.step {
            Step::Pick => {
                let chosen = self.chosen(cx);
                let n = chosen.iter().filter(|(_, h)| matches!(h, Has::Install(..))).count();
                let text = match (n, chosen.len()) {
                    (0, 0) => "Install".to_string(),
                    (0, k) => format!("Sign in on {k}"),
                    (n, _) => format!("Install on {n}"),
                };
                let go = ui::primary_btn(t, "ag-go", 30.).child(text);
                let go = if chosen.is_empty() {
                    go.opacity(ui::OFF).cursor_default()
                } else {
                    go.on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.go(cx)))
                };
                bar.child(ui::spacer())
                    .child(ui::line_btn(t, "ag-cancel", 30.).child("Cancel").on_click(close))
                    .child(go)
            }
            Step::Install => {
                let busy = self.installing();
                let stop = cx.listener(|v, _: &ClickEvent, _, cx| v.stop_installs(cx));
                let go = ui::primary_btn(t, "ag-sign", 30.).child("Start signing in");
                let go = if busy {
                    go.opacity(ui::OFF).cursor_default()
                } else {
                    go.on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.start_signing(cx)))
                };
                bar.child(ui::spacer())
                    .when(busy, |d| d.child(ui::line_btn(t, "ag-stop", 30.).child("Stop").on_click(stop)))
                    .child(go)
            }
            Step::Sign => {
                let term = cx.listener(|v, _: &ClickEvent, _, cx| {
                    v.term = !v.term;
                    cx.notify();
                });
                let word = if self.term { "Hide terminal" } else { "Show terminal" };
                let more = self.queue.iter().any(|x| x.is == TurnIs::Next);
                let skip = cx.listener(|v, _: &ClickEvent, window, cx| v.skip(window, cx));
                let stop = cx.listener(|v, _: &ClickEvent, window, cx| v.cancel(window, cx));
                let failed = self.queue.get(self.at).is_some_and(|x| matches!(x.is, TurnIs::Failed(_)));
                let i = self.at;
                let again = cx.listener(move |v, _: &ClickEvent, window, cx| v.sign_again(i, window, cx));
                bar.when(self.live.tab.is_some(), |d| {
                    d.child(ui::ghost(t, "ag-term", Some(word), Some("term")).on_click(term))
                })
                .child(ui::spacer())
                .when(more, |d| d.child(ui::line_btn(t, "ag-skip", 30.).child("Skip for now").on_click(skip)))
                // (the card has its own, but the terminal lies over it)
                .when(failed && self.term && self.live.tab.is_some(), |d| {
                    d.child(ui::line_btn(t, "ag-term-again", 30.).child("Try again").on_click(again))
                })
                .child(
                    ui::line_btn(t, "ag-end", 30.)
                        .child(if failed { "Finish later" } else { "Cancel sign-in" })
                        .on_click(stop),
                )
            }
            Step::Done => {
                let app = self.app.read(cx);
                let on = app.snap.machines.iter().filter(|m| self.ticks.contains(&m.name));
                let all = on.into_iter().all(|m| self.ready(m, app));
                let word = if all { "Close" } else { "Finish later" };
                bar.child(ui::spacer()).child(ui::primary_btn(t, "ag-close", 30.).child(word).on_click(close))
            }
        }
    }
}

/// "Laptop", or "Work on Laptop" where the account has a name.
fn who(x: &Turn) -> String {
    if x.name.is_empty() { x.label.clone() } else { format!("{} on {}", x.name, x.label) }
}

/// Without that switch ChatGPT refuses the code, and only its own settings can turn it on.
fn codes_note(t: &Theme) -> Div {
    let open = |_: &ClickEvent, _: &mut Window, cx: &mut gpui::App| state::open_link(cx, far::DEVICE_CODE_HELP);
    let text = "First turn on device codes in ChatGPT's security settings, or it refuses the code.";
    note(
        t,
        "key",
        t.dim,
        div()
            .child(ui::wrap(text))
            .child(div().flex().child(ui::link(t, "ag-codes", "How to turn it on").on_click(open))),
    )
}

fn terminal(t: &Theme, tab: gpui::Entity<crate::term::TermTab>) -> Div {
    div().flex_1().min_h(px(120.)).rounded(px(ui::R_CTRL)).border_1().border_color(t.line).overflow_hidden().child(tab)
}

impl Render for AgentsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        // A terminal takes the height there is; everything else scrolls.
        let fills = match self.step {
            Step::Install => true,
            Step::Sign => self.term && self.live.tab.is_some(),
            _ => false,
        };
        let step = match self.step {
            Step::Pick => self.pick_view(&t, cx),
            Step::Install => self.install_view(&t, cx),
            Step::Sign => self.sign_view(&t, cx),
            Step::Done => self.done_view(&t, cx),
        };
        let pane = div().px(px(24.)).py(px(20.));
        let pane = if fills {
            div().flex_1().min_w_0().h_full().child(pane.size_full().child(step))
        } else {
            let scroll: &ScrollHandle = &self.scroll;
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .relative()
                .child(div().id("ag-pane").size_full().overflow_y_scroll().track_scroll(scroll).child(pane.child(step)))
                .child(ui::scrollbar(scroll))
        };
        let body = div()
            .id("agents")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.panel)
            .text_color(t.ink)
            .font_family(UI)
            .child(div().flex_1().min_h_0().flex().child(self.side(&t, cx)).child(pane))
            .child(self.foot(&t, cx));
        crate::frame::framed(window, &t, "Set up an agent", body)
    }
}
