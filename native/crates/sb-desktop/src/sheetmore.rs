//! The New sheet's More options (name, computer use, worktree, agent, fast mode, output style, extra instructions,
//! allowed and blocked tools) and a Codex chat's own options (approvals, sandbox, web search, worktree, profile,
//! more folders). Each one is a start flag or a field of POST /api/new; server/flags.py checks them again.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
    relative,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use sb_core::api::ApiNamed;
use sb_core::flags::{self, STYLES};
use sb_core::names;

use super::NewSheet;
use crate::theme::{NUM, Theme};
use crate::ui;

/// The width of the options' label column, and where a line under a control starts.
pub(super) const LABEL_W: f32 = 112.;
pub(super) const INDENT: f32 = LABEL_W + 10.;

/// Codex's approval and sandbox choices ("" leaves Codex's own config in charge).
const APPROVALS: [(&str, &str); 4] = [
    ("", "Codex default"),
    ("on-request", "Asks when needed"),
    ("auto", "Reviews its own requests"),
    ("never", "Never asks"),
];
const SANDBOXES: [(&str, &str); 4] = [
    ("", "Codex default"),
    ("read-only", "Read only"),
    ("workspace-write", "Can edit this folder"),
    ("danger-full-access", "Full access"),
];

/// The More options' own state: the typed fields, and what the computer's Claude Code has saved.
pub(super) struct More {
    pub open: bool,
    name: Entity<InputState>,
    wt: Entity<InputState>,
    agent: Entity<InputState>,
    append: Entity<TextareaState>,
    allowed: Entity<InputState>,
    blocked: Entity<InputState>,
    profile: Entity<InputState>,
    /// The agent is typed by name (Other name...) instead of picked from the list.
    agent_typed: bool,
    /// Computer use for this chat's folder.
    pub computer: bool,
    /// The computer's saved agents and output styles (GET /api/machines/<m>/mcp), and for which computer.
    agents: Vec<ApiNamed>,
    styles: Vec<ApiNamed>,
    named_for: String,
    /// The fields are set from the options on the next frame (setting a field needs the window).
    pub fill: bool,
    // A Codex chat's options.
    approval: &'static str,
    sandbox: &'static str,
    bypass: bool,
    search: bool,
    codex_wt: bool,
}

fn codex_chrome_note(auto: bool, status: Option<&sb_core::api::ApiChrome>) -> &'static str {
    if auto {
        return "Auto uses Chrome on the computer that runs Codex. Check Claude Code, Chrome and the signed-in Claude extension there.";
    }
    match status {
        None => "Check that Claude Code and Chrome are installed. Open Chrome and sign in to the Claude extension.",
        Some(c) if !c.installed => {
            "Chrome was not detected on this computer. Install or open Chrome and check the Claude extension."
        }
        Some(c) if !c.connector => {
            "The Chrome connector was not detected. Set up Claude in Chrome through Claude Code and enable the extension."
        }
        Some(c) if !c.connected => {
            "No connection detected. Open Chrome, enable the Claude extension and check its sign-in."
        }
        Some(_) => {
            "The connector is running. Check the Claude extension account and review site permissions before acting."
        }
    }
}

#[test]
fn chrome_probe_does_not_claim_sign_in() {
    let mut c = sb_core::api::ApiChrome::default();
    assert!(codex_chrome_note(true, None).contains("Auto"));
    assert!(codex_chrome_note(false, None).contains("Claude Code"));
    assert!(codex_chrome_note(false, Some(&c)).contains("not detected"));
    c.installed = true;
    assert!(codex_chrome_note(false, Some(&c)).contains("connector"));
    c.connector = true;
    assert!(codex_chrome_note(false, Some(&c)).contains("sign-in"));
    c.connected = true;
    assert!(codex_chrome_note(false, Some(&c)).contains("permissions"));
}

fn input(window: &mut Window, cx: &mut Context<NewSheet>, ph: &str) -> Entity<InputState> {
    let ph = ph.to_string();
    cx.new(|cx| InputState::new(window, cx).placeholder(ph))
}

fn on_change(cx: &mut Context<NewSheet>, e: &Entity<InputState>, set: fn(&mut NewSheet, String)) -> Subscription {
    cx.subscribe(e, move |this, input, ev: &InputEvent, cx| {
        if let InputEvent::Change = ev {
            let v = input.read(cx).value().to_string();
            set(this, v);
            this.error = None;
            cx.notify();
        }
    })
}

impl More {
    pub fn new(window: &mut Window, cx: &mut Context<NewSheet>) -> (More, Vec<Subscription>) {
        let name = input(window, cx, "Named from the first message");
        let wt = input(window, cx, "Picked by Claude Code");
        let agent = input(window, cx, "The agent's name");
        let append = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("Added to Claude's instructions for this chat.").auto_grow(2, 5)
        });
        let allowed = input(window, cx, "Bash(git *) Read");
        let blocked = input(window, cx, "WebFetch");
        let profile = input(window, cx, "From your Codex config");
        let subs = vec![
            on_change(cx, &name, |_, _| {}),
            on_change(cx, &wt, |s, v| {
                s.opt.worktree_name = v;
                s.touched = true;
            }),
            on_change(cx, &agent, |s, v| {
                s.opt.agent = v;
                s.touched = true;
            }),
            on_change(cx, &allowed, |s, v| {
                s.opt.allowed = v;
                s.touched = true;
            }),
            on_change(cx, &blocked, |s, v| {
                s.opt.blocked = v;
                s.touched = true;
            }),
            on_change(cx, &profile, |_, _| {}),
            cx.subscribe(&append, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.opt.append = input.read(cx).value().to_string();
                    this.touched = true;
                    cx.notify();
                }
            }),
        ];
        let m = More {
            open: false,
            name,
            wt,
            agent,
            append,
            allowed,
            blocked,
            profile,
            agent_typed: false,
            computer: false,
            agents: Vec::new(),
            styles: Vec::new(),
            named_for: String::new(),
            fill: false,
            approval: "",
            sandbox: "",
            bypass: false,
            search: false,
            codex_wt: false,
        };
        (m, subs)
    }
}

impl NewSheet {
    /// The name typed for the chat: None when empty, Err when it can't be one.
    pub(super) fn chat_name(&self, cx: &App) -> Option<Result<String, &'static str>> {
        let v = self.more.name.read(cx).value().trim().to_string();
        if v.is_empty() {
            return None;
        }
        Some(names::name_wrong(&v).map_or(Ok(v), Err))
    }

    /// What is wrong with the More options (or a Codex chat's), in words, or None.
    pub(super) fn more_error(&self, cx: &App) -> Option<String> {
        if let Some(Err(why)) = self.chat_name(cx) {
            return Some(why.into());
        }
        if self.codex_account(cx).is_some() {
            let p = self.more.profile.read(cx).value().trim().to_string();
            let ok = p.chars().count() <= 32 && p.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
            return (!ok).then(|| "A profile's name uses letters, digits, - and _ (32 at most).".into());
        }
        if self.offers("worktree", cx) {
            return self.opt.more_error();
        }
        let mut options = self.opt.clone();
        options.worktree = false;
        options.worktree_name.clear();
        options.more_error()
    }

    /// Fill the typed fields from the options (after a setup was picked), on a frame with the window.
    pub(super) fn fill_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.more.fill) {
            return;
        }
        let o = self.opt.clone();
        for (e, v) in [
            (&self.more.wt, &o.worktree_name),
            (&self.more.agent, &o.agent),
            (&self.more.allowed, &o.allowed),
            (&self.more.blocked, &o.blocked),
        ] {
            if e.read(cx).value() != v.as_str() {
                e.update(cx, |n, cx| n.set_value(v.clone(), window, cx));
            }
        }
        if self.more.append.read(cx).value() != o.append.as_str() {
            self.more.append.update(cx, |n, cx| n.set_value(o.append.clone(), window, cx));
        }
        if !o.agent.is_empty() {
            self.more.agent_typed = !self.more.agents.iter().any(|a| a.name == o.agent);
        }
        if o.more_set() > 0 {
            self.more.open = true;
        }
    }

    /// The computer changed: its saved agents and output styles, in the background.
    pub(super) fn load_named(&mut self, cx: &mut Context<Self>) {
        let machine = self.machine.clone();
        if self.more.named_for == machine {
            return;
        }
        self.more.named_for = machine.clone();
        self.more.agents.clear();
        self.more.styles.clear();
        self.more.computer = false;
        let ok = self.app.read(cx).snap.machine(&machine).is_some_and(|m| m.features.iter().any(|f| f == "mcp"));
        if self.is_auto() || !ok {
            return;
        }
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let m2 = machine.clone();
            let res = cx.background_executor().spawn(async move { core.machine_mcp(&m2) }).await;
            let _ = this.update(cx, |s, cx| {
                if let Ok(r) = res
                    && s.machine == machine
                {
                    s.more.agents = r.agents;
                    s.more.styles = r.styles;
                    s.more.agent_typed =
                        !s.opt.agent.is_empty() && !s.more.agents.iter().any(|a| a.name == s.opt.agent);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Screenshots: More options open with a few of them set, or a Codex chat's options set.
    pub fn shot_more(&mut self, codex: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.body_scroll.scroll_to_bottom();
        // on the first online Mac, so Computer use and its saved agents show
        let mac = self
            .app
            .read(cx)
            .snap
            .machines
            .iter()
            .find(|m| m.online != Some(false) && m.os.as_deref() == Some("mac"))
            .map(|m| m.name.clone());
        if let Some(m) = mac {
            self.set_machine(m, cx);
        }
        if let Some(id) = codex {
            if let Some(a) = self.app.read(cx).accounts().into_iter().find(|a| a.id == id) {
                self.pick_account(&a, cx);
            }
            self.more.approval = "auto";
            self.more.sandbox = "workspace-write";
            self.more.search = true;
            self.more.name.update(cx, |n, cx| n.set_value("Fix the upload tests", window, cx));
            return cx.notify();
        }
        self.more.open = true;
        self.opt.fast = true;
        self.opt.style = "Explanatory".into();
        self.opt.worktree = true;
        self.more.computer = true;
        self.opt.agent = self.more.agents.first().map(|a| a.name.clone()).unwrap_or_else(|| "code-reviewer".into());
        self.opt.append = "Explain each change before you make it.".into();
        self.opt.allowed = "Bash(git *) Read".into();
        self.more.fill = true;
        self.more.name.update(cx, |n, cx| n.set_value("Tidy the settings page", window, cx));
        cx.notify();
    }

    /// The machine can take the settings Switchboard passes as --settings (fast mode, an output style).
    fn settings_ok(&self, cx: &App) -> bool {
        self.is_auto()
            || self
                .app
                .read(cx)
                .snap
                .machine(&self.machine)
                .is_none_or(|m| m.features.iter().any(|f| f == "settings_flags"))
    }

    /// What Start sends for the More options: the flags (fast mode left out on an account with no fast mode), the
    /// name and computer use.
    pub(super) fn more_flags(&self, cx: &App) -> Vec<Vec<String>> {
        let metered = self.metered_account(cx).is_some();
        let mut f = self.opt.flags();
        f.retain(|x| !(metered && x[0] == "--fast-mode"));
        f
    }

    pub(super) fn computer_to_send(&self, cx: &App) -> Option<bool> {
        (self.more.computer && !self.is_auto() && self.computer_offered(cx).is_some_and(|why| why.is_none()))
            .then_some(true)
    }

    /// Computer use is offered on a Mac (or a computer whose helper says it has it): Some(None) when it can be
    /// turned on, Some(why not) when it is shown but can't, None when it is not shown.
    fn computer_offered(&self, cx: &App) -> Option<Option<String>> {
        if self.is_auto() {
            return None;
        }
        let snap = &self.app.read(cx).snap;
        let m = snap.machine(&self.machine)?;
        let has = m.computer_use.as_ref().is_some_and(|c| c.supported);
        if m.os.as_deref() != Some("mac") && !has {
            return None;
        }
        Some(crate::flagsui::computer_use_blocker(Some(m)))
    }

    /// A text field in the options' style.
    fn more_field(&self, t: &Theme, e: &Entity<InputState>, focused: bool, bad: bool, w: Option<f32>) -> gpui::Div {
        let well = if t.dark { t.bg2 } else { t.bg };
        div()
            .when_some(w, |d, w| d.w(px(w)).flex_none())
            .when(w.is_none(), |d| d.flex_1().min_w_0())
            .h(crate::ui::font(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(if bad {
                t.bad
            } else if focused {
                t.accent
            } else {
                t.line
            })
            .bg(well)
            .text_size(crate::ui::font(12.5))
            .text_color(t.ink)
            .child(gpui_base::Input::new(e))
    }

    /// A dropdown over a list known only at run time (the computer's agents and styles).
    #[allow(clippy::too_many_arguments)]
    fn named_pick(
        &self,
        t: &Theme,
        cx: &Context<Self>,
        id: &'static str,
        shown: String,
        items: Vec<(String, String, Option<String>)>,
        cur: &str,
        disabled: bool,
        pick: fn(&mut NewSheet, String, &mut Context<NewSheet>),
    ) -> AnyElement {
        ui::pick_owned(t, cx, id, self.drop.is_open(id), shown, items, cur, disabled, |v| &mut v.drop, pick)
    }

    fn row(t: &Theme, label: &str, body: impl IntoElement) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .w(px(LABEL_W))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.label)
                    .child(label.to_string()),
            )
            .child(body)
    }

    fn note(t: &Theme, text: impl Into<SharedString>) -> gpui::Div {
        div()
            .pl(px(INDENT))
            .mt(px(-3.))
            .text_size(crate::ui::font(11.5))
            .line_height(relative(1.35))
            .text_color(t.faint)
            .child(ui::wrap(text.into()))
    }

    /// The folded "More options" row and, open, its controls (a Claude Code chat).
    pub(super) fn more_section(&self, t: &Theme, window: &Window, cx: &Context<Self>) -> AnyElement {
        let set = self.opt.more_set()
            + usize::from(self.chat_name(cx).is_some())
            + usize::from(self.computer_to_send(cx).is_some());
        let open = self.more.open;
        let head = ui::focusable(div().id("nw-more"), t)
            .role(gpui::Role::Button)
            .aria_label(if open { "Hide more options" } else { "Show more options" })
            .aria_expanded(open)
            .rounded(px(ui::R_CTRL))
            .bg(t.bg2)
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(sb_core::chat_states::GAP))
            .h(crate::ui::font(32.))
            .cursor_pointer()
            .text_size(crate::ui::font(12.))
            .text_color(t.dim)
            .child(ui::icon(if open { "down" } else { "chev" }, 12., t.faint))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("More options"))
            .child(div().min_w_0().flex_1().truncate().child("Name, instructions and tools"))
            .when(set > 0, |d| {
                d.child(
                    div().rounded(px(ui::R_CHIP)).bg(t.panel).px(px(6.)).text_color(t.ink2).child(format!("{set} set")),
                )
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.more.open = !this.more.open;
                cx.notify();
            }));
        if !open {
            return head.into_any_element();
        }
        let foc = |e: &Entity<InputState>| e.focus_handle(cx).is_focused(window);
        let metered = self.metered_account(cx).is_some();
        let settings_ok = self.settings_ok(cx);
        let mut body = div().flex().flex_col().gap(px(9.)).child(head);
        let bad_name = matches!(self.chat_name(cx), Some(Err(_)));
        body = body.child(Self::row(
            t,
            "Name",
            self.more_field(t, &self.more.name, foc(&self.more.name), bad_name, Some(300.)),
        ));
        if let Some(why) = self.computer_offered(cx) {
            let on = self.more.computer && why.is_none();
            let chip =
                ui::check_chip(t, "nw-cu", on, why.is_some(), "desktop", "Computer use").when(why.is_none(), |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.more.computer = !this.more.computer;
                        cx.notify();
                    }))
                });
            body = body.child(Self::row(t, "Screen", chip)).child(Self::note(
                t,
                why.unwrap_or_else(|| format!("Claude can see and use {}'s screen.", self.label(cx))),
            ));
        }
        let wt_on = self.opt.worktree;
        let wt_bad =
            wt_on && !self.opt.worktree_name.trim().is_empty() && !flags::is_word(self.opt.worktree_name.trim(), 64);
        if self.offers("worktree", cx) {
            body = body.child(
                Self::row(
                    t,
                    "Worktree",
                    ui::check_chip(t, "nw-wt", wt_on, false, "fcode", "Work in a new git worktree").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.opt.worktree = !this.opt.worktree;
                            this.touched = true;
                            cx.notify();
                        }),
                    ),
                )
                .when(wt_on, |d| d.child(self.more_field(t, &self.more.wt, foc(&self.more.wt), wt_bad, Some(190.)))),
            );
        }
        // Agent: None, the computer's saved ones, or one typed by name.
        let mut agents: Vec<(String, String, Option<String>)> = vec![(String::new(), "None".into(), None)];
        agents.extend(self.more.agents.iter().map(|a| (a.name.clone(), a.name.clone(), Some(a.description.clone()))));
        agents.push(("\u{1}".into(), "Other name...".into(), Some("A project's own agent, by name".into())));
        let typed = self.more.agent_typed;
        let cur = if typed { "\u{1}".to_string() } else { self.opt.agent.clone() };
        let shown = if typed {
            "Other name".to_string()
        } else if self.opt.agent.is_empty() {
            "None".to_string()
        } else {
            self.opt.agent.clone()
        };
        let ag_bad = !self.opt.agent.trim().is_empty() && !flags::is_word(self.opt.agent.trim(), 64);
        body = body.child(
            Self::row(
                t,
                "Agent",
                self.named_pick(t, cx, "nw-agent", shown, agents, &cur, false, |s, v, _| {
                    s.touched = true;
                    if v == "\u{1}" {
                        s.more.agent_typed = true;
                        s.opt.agent.clear();
                        s.more.fill = true;
                    } else {
                        s.more.agent_typed = false;
                        s.opt.agent = v;
                    }
                }),
            )
            .when(typed, |d| d.child(self.more_field(t, &self.more.agent, foc(&self.more.agent), ag_bad, Some(190.)))),
        );
        if !metered {
            let chip = ui::check_chip(t, "nw-fast", self.opt.fast && settings_ok, !settings_ok, "bolt", "Fast mode")
                .when(settings_ok, |d| {
                    d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.opt.fast = !this.opt.fast;
                        this.touched = true;
                        cx.notify();
                    }))
                });
            body = body
                .child(Self::row(t, "Speed", chip))
                .child(Self::note(t, "Faster replies, billed from usage credits."));
        }
        let mut styles: Vec<(String, String, Option<String>)> =
            STYLES.iter().map(|(v, l)| (v.to_string(), l.to_string(), None)).collect();
        for s in &self.more.styles {
            if !styles.iter().any(|x| x.0 == s.name) {
                styles.push((s.name.clone(), s.name.clone(), Some(s.description.clone())));
            }
        }
        let style_shown = styles
            .iter()
            .find(|s| s.0 == self.opt.style)
            .map(|s| s.1.clone())
            .unwrap_or_else(|| self.opt.style.clone());
        body = body.child(Self::row(
            t,
            "Output style",
            self.named_pick(
                t,
                cx,
                "nw-style",
                style_shown,
                styles,
                &self.opt.style.clone(),
                !settings_ok,
                |s, v, _| {
                    s.opt.style = v;
                    s.touched = true;
                },
            ),
        ));
        if !settings_ok {
            body = body.child(Self::note(
                t,
                format!("Update Switchboard on {} to set fast mode or an output style from here.", self.label(cx)),
            ));
        }
        let well = if t.dark { t.bg2 } else { t.bg };
        let ap_focus = self.more.append.focus_handle(cx).is_focused(window);
        body = body.child(
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .w(px(LABEL_W))
                        .pt(px(7.))
                        .text_size(crate::ui::font(12.))
                        .text_color(t.label)
                        .child("Extra instructions"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(if ap_focus { t.accent } else { t.line })
                        .bg(well)
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.ink)
                        .child(gpui_base::Textarea::new(&self.more.append)),
                ),
        );
        let al_bad = self.opt.more_error().is_some_and(|e| e.starts_with("Allowed"));
        let bl_bad = self.opt.more_error().is_some_and(|e| e.starts_with("Blocked"));
        body = body
            .child(Self::row(
                t,
                "Allowed tools",
                self.more_field(t, &self.more.allowed, foc(&self.more.allowed), al_bad, None).font_family(NUM),
            ))
            .child(Self::row(
                t,
                "Blocked tools",
                self.more_field(t, &self.more.blocked, foc(&self.more.blocked), bl_bad, None).font_family(NUM),
            ))
            .child(Self::note(t, "Allowed tools run without asking. Blocked tools are never used in this chat."));
        if let Some(e) = self.more_error(cx) {
            body = body.child(div().pl(px(INDENT)).text_size(crate::ui::font(12.)).text_color(t.bad).child(e));
        }
        body.into_any_element()
    }

    /// A Codex chat's own options, under the message.
    pub(super) fn codex_options(&self, t: &Theme, window: &Window, cx: &Context<Self>) -> AnyElement {
        let m = &self.more;
        let approvals = ui::choice(
            t,
            cx,
            "nw-cx-appr",
            self.drop.is_open("nw-cx-appr"),
            &APPROVALS,
            m.approval,
            m.bypass,
            None,
            |v| &mut v.drop,
            |v, a, _| {
                v.more.approval = a;
                // Codex reviews its own requests only inside the workspace sandbox
                if a == "auto" && !matches!(v.more.sandbox, "" | "workspace-write") {
                    v.more.sandbox = "";
                }
            },
        );
        let sandboxes = ui::choice(
            t,
            cx,
            "nw-cx-sand",
            self.drop.is_open("nw-cx-sand"),
            &SANDBOXES,
            m.sandbox,
            m.bypass,
            Some("danger-full-access"),
            |v| &mut v.drop,
            |v, s, _| {
                v.more.sandbox = s;
                if v.more.approval == "auto" && !matches!(s, "" | "workspace-write") {
                    v.more.approval = "";
                }
            },
        );
        let chip = |id: &'static str, on: bool, ic: &str, label: &str, flip: fn(&mut More)| {
            ui::check_chip(t, id, on, false, ic, label).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                flip(&mut this.more);
                cx.notify();
            }))
        };
        let bypass = chip("nw-cx-bypass", m.bypass, "warn", "Skip approvals and the sandbox", |m| m.bypass = !m.bypass)
            .when(m.bypass, |d| d.border_color(t.bad.alpha(0.7)).text_color(t.bad));
        let label = |text: &str| {
            div().flex_none().w(px(LABEL_W)).text_size(crate::ui::font(12.)).text_color(t.label).child(text.to_string())
        };
        let foc = m.profile.focus_handle(cx).is_focused(window);
        let name_foc = m.name.focus_handle(cx).is_focused(window);
        let bad_name = matches!(self.chat_name(cx), Some(Err(_)));
        let p = m.profile.read(cx).value().trim().to_string();
        let p_bad = !p.is_empty() && self.more_error(cx).is_some();
        div()
            .flex_none()
            .px(px(22.))
            .pt(px(12.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .border_t_1()
            .border_color(t.rule)
            .child(Self::row(t, "Name", self.more_field(t, &m.name, name_foc, bad_name, Some(300.))))
            .when(self.offers("mode", cx), |d| {
                d.child(div().flex().items_center().gap(px(10.)).child(label("Approvals")).child(approvals))
                    .child(div().flex().items_center().gap(px(10.)).child(label("Sandbox")).child(sandboxes))
                    .child(div().flex().items_center().gap(px(10.)).child(label("")).child(bypass))
                    .when(m.bypass, |d| {
                        d.child(Self::note(
                            t,
                            "Codex runs every command without asking and with full access to this computer.",
                        ))
                    })
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(label("Tools"))
                    .child(chip("nw-cx-search", m.search, "globe", "Web search", |m| m.search = !m.search))
                    .when(self.offers("worktree", cx), |d| {
                        d.child(chip("nw-cx-wt", m.codex_wt, "fcode", "Work in a new git worktree", |m| {
                            m.codex_wt = !m.codex_wt
                        }))
                    }),
            )
            .child(div().flex().items_center().gap(px(10.)).child(label("Browser")).child(
                ui::check_chip(t, "nw-cx-chrome", self.opt.chrome, false, "globe", "Claude in Chrome").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.opt.chrome = !this.opt.chrome;
                        cx.notify();
                    }),
                ),
            ))
            .when(self.opt.chrome, |d| {
                let status = self.app.read(cx).snap.machine(&self.machine).and_then(|m| m.chrome.as_ref());
                d.child(Self::note(t, codex_chrome_note(self.is_auto(), status)))
            })
            .child(div().flex().items_center().gap(px(10.)).child(label("Profile")).child(self.more_field(
                t,
                &m.profile,
                foc,
                p_bad,
                Some(220.),
            )))
            .child(div().flex().items_center().gap(px(10.)).child(label("Also open")).child(self.dirs_row(t, cx)))
            .when_some(self.more_error(cx), |d, e| {
                d.child(div().pl(px(INDENT)).text_size(crate::ui::font(12.)).text_color(t.bad).child(e))
            })
            .into_any_element()
    }

    /// What Start sends for a Codex chat, beyond its model and effort.
    pub(super) fn codex_opts(&self, cx: &App) -> sb_core::net::CodexOptions {
        let m = &self.more;
        let s = |v: &str| (!v.is_empty()).then(|| v.to_string());
        let p = m.profile.read(cx).value().trim().to_string();
        sb_core::net::CodexOptions {
            model: s(&self.codex_model),
            effort: s(&self.codex_effort),
            approval: if m.bypass { None } else { s(m.approval) },
            sandbox: if m.bypass { None } else { s(m.sandbox) },
            bypass: m.bypass,
            search: m.search,
            profile: s(&p),
            add_dirs: self.opt.dirs.clone(),
            worktree: m.codex_wt,
            chrome: self.opt.chrome,
        }
    }
}
