//! The Accounts window: every account on every computer as a ledger, grouped by agent. Each row has the account's
//! color on its edge, its state, its main limit and 5 hours as meters, when they reset, how many chats run on it
//! and its share this week. A row opens its details on the right: limits, use by day, budget, running chats, tied
//! folders and computers, with Sign out and Remove. Add account picks the agent, a name and a color, then runs the
//! agent's own sign-in in a terminal tab and waits for it to say it's signed in.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::accounts::{self as ac, Account, Agent, COLORS, Color, State, WinKind};

use crate::acct_ui as au;
use crate::state::{AppState, SignInState};
use crate::theme::{NUM, Theme};
use crate::ui;

const INSPECTOR_W: f32 = 380.;

/// An account on an API Switchboard reads no usage from (a custom endpoint): what stands in for its limits.
pub(crate) const QUIET_LINE: &str = "Its API doesn't report a balance or limits, so there is nothing to show here.";

/// Opens Accounts (with one account's details open), or brings it forward and shows that account.
pub fn open(focus: Option<String>, cx: &mut App) {
    open_with(focus, None, cx)
}

/// What a screenshot asks the window to show on top: Add account at a step, or Remove for an account.
#[derive(Clone, Debug)]
pub enum Show {
    /// The add flow at a step, for an account of that agent.
    Add(u8, Agent),
    /// Replace key for an account.
    Key(String),
    Remove(String),
}

pub fn open_with(focus: Option<String>, show: Option<Show>, cx: &mut App) {
    let app = crate::state::app(cx);
    if app.update(cx, |s, cx| s.needs_home(cx)) {
        return;
    }
    if let Some(h) = app.read(cx).accounts_win
        && h.downcast::<AccountsView>()
            .and_then(|w| {
                w.update(cx, |v, window, cx| {
                    window.activate_window();
                    v.focus(focus.clone(), show.clone(), window, cx);
                })
                .ok()
            })
            .is_some()
    {
        return;
    }
    let opts = crate::files::options("Accounts, Switchboard", 1180., 760., (860., 520.), cx);
    match cx.open_window(opts, |window, cx| {
        cx.new(|cx| {
            let mut v = AccountsView::new(window, cx);
            v.focus(focus, show, window, cx);
            v
        })
    }) {
        Ok(h) => app.update(cx, |s, cx| {
            s.accounts_win = Some(h.into());
            s.refresh_accounts(cx);
        }),
        Err(e) => log::error!("could not open Accounts: {e:#}"),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Agent,
    Name,
    SignIn,
    /// An API-key account: paste its key (also Replace key on a row).
    Key,
}

/// How a new account signs in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum How {
    /// The agent's own sign-in (Claude Code; Codex with ChatGPT).
    Plan,
    /// Codex's device code sign-in, for a computer without a browser at hand.
    Device,
    /// An API key, kept in the computer's keychain. No sign-in.
    Key,
}

impl How {
    fn label(self) -> &'static str {
        match self {
            How::Plan => "ChatGPT",
            How::Device => "Device code",
            How::Key => "API key",
        }
    }
}

/// Where a key goes: the computers as (name, label), the account's id and its name.
type KeyFor = (Vec<(String, String)>, String, String);

struct AddFlow {
    step: Step,
    agent: Agent,
    color: usize,
    machine: String,
    how: How,
    /// The Key step: (machines, account id, account name). Replace key goes to every computer the account is on.
    key_for: Option<KeyFor>,
    /// The Key step's field (masked). Each opening has its own, so however the step closes, the pasted key goes with
    /// it and can never be saved to the next account.
    key: Option<Entity<InputState>>,
    /// Replace key on a row: the Key step on its own.
    replace: bool,
    /// The SignIn step's own sign-in: (machine, account id).
    signing: Option<(String, String)>,
}

pub struct AccountsView {
    app: Entity<AppState>,
    /// The account whose details show.
    sel: Option<String>,
    /// The details were opened or closed here: the window stops opening them on the default account by itself.
    picked: bool,
    /// Bumped when the window opens or the details change account, so their meters fill in again.
    epoch: u64,
    add: Option<AddFlow>,
    /// Remove: the account, and whether its folder goes too.
    remove: Option<(String, bool)>,
    name: Entity<InputState>,
    tie: Entity<InputState>,
    tying: bool,
    /// Some account knows what it spent this week: the table has a This week column.
    spend: bool,
    scroll: ScrollHandle,
    ins_scroll: ScrollHandle,
    _subs: Vec<gpui::Subscription>,
}

impl AccountsView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> AccountsView {
        let app = crate::state::app(cx);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Work"));
        let tie = cx.new(|cx| InputState::new(window, cx).placeholder("/Users/you/work"));
        let subs = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.subscribe(&name, |_, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    cx.notify();
                }
            }),
        ];
        AccountsView {
            app,
            sel: None,
            picked: false,
            epoch: 1,
            add: None,
            remove: None,
            name,
            tie,
            tying: false,
            spend: false,
            scroll: ScrollHandle::new(),
            ins_scroll: ScrollHandle::new(),
            _subs: subs,
        }
    }

    fn focus(&mut self, focus: Option<String>, show: Option<Show>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = focus {
            // sent here for another account than the one whose key is asked for: that step closes, key and all
            if self.add.as_ref().and_then(|f| f.key_for.as_ref()).is_some_and(|k| k.1 != id) {
                self.add = None;
            }
            self.select(Some(id), cx);
        }
        match show {
            Some(Show::Key(id)) => {
                if let Some(a) = self.app.read(cx).accounts_told().into_iter().find(|a| a.id == id) {
                    self.ask_key(&a, window, cx);
                }
            }
            Some(Show::Add(step, agent)) => {
                self.start_add(window, cx);
                if let Some(f) = self.add.as_mut() {
                    f.agent = agent;
                    f.how = if agent == Agent::Silk { How::Key } else { How::Plan };
                }
                if step >= 2 {
                    self.name.update(cx, |n, cx| n.set_value("Research", window, cx));
                    if let Some(f) = self.add.as_mut() {
                        f.step = Step::Name;
                        f.color = 2;
                    }
                }
                if step >= 3
                    && let Some(f) = self.add.as_mut()
                {
                    f.step = Step::SignIn;
                }
            }
            Some(Show::Remove(id)) => self.remove = Some((id, false)),
            None => {}
        }
        cx.notify();
    }

    fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.picked = true;
        if self.sel == id {
            return;
        }
        self.sel = id.clone();
        self.tying = false;
        self.epoch += 1;
        self.ins_scroll.set_offset(gpui::point(px(0.), px(0.)));
        if let Some(id) = id {
            self.app.update(cx, |s, cx| s.load_acct_usage(id, cx));
        }
        cx.notify();
    }

    /// The machines Accounts can add to: online, with a helper that knows accounts (and runs Codex, for a Codex
    /// account).
    fn add_machines(&self, cx: &App) -> Vec<(String, String)> {
        let codex = self.add.as_ref().is_some_and(|f| f.agent == Agent::Codex);
        self.machines_for(codex, cx)
    }

    fn machines_for(&self, codex: bool, cx: &App) -> Vec<(String, String)> {
        let app = self.app.read(cx);
        let can = |name: &str| {
            app.accounts_list
                .as_ref()
                .map(|l| l.machines.iter().any(|m| m.machine == name && m.can == Some(true)))
                .unwrap_or(false)
        };
        app.snap
            .machines
            .iter()
            .filter(|m| !m.is_offline() && can(&m.name))
            .filter(|m| !codex || m.features.iter().any(|f| f == "codex"))
            .map(|m| (m.name.clone(), m.label.clone()))
            .collect()
    }

    fn start_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machine = self.add_machines(cx).first().map(|m| m.0.clone()).unwrap_or_default();
        // A fresh name each time: the last one added would show as taken.
        self.name.update(cx, |n, cx| n.set_value("", window, cx));
        let used: Vec<Color> = self.app.read(cx).accounts().iter().map(|a| a.color).collect();
        let color = (0..COLORS.len()).find(|i| !used.contains(&Color::Named(*i))).unwrap_or(1);
        self.add = Some(AddFlow {
            step: Step::Agent,
            agent: Agent::Claude,
            color,
            machine,
            how: How::Plan,
            key_for: None,
            key: None,
            replace: false,
            signing: None,
        });
        self.app.update(cx, |s, _| s.acct_err = None);
        cx.notify();
    }

    fn add_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machines = self.add_machines(cx);
        if let Some(f) = self.add.as_mut()
            && !machines.iter().any(|m| m.0 == f.machine)
        {
            f.machine = machines.first().map(|m| m.0.clone()).unwrap_or_default();
        }
        let Some(f) = self.add.as_ref() else { return };
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || f.machine.is_empty() {
            return;
        }
        let mut body = serde_json::json!({
            "op": "add",
            "machine": f.machine,
            "name": name,
            "color": Color::Named(f.color).hex(),
            "agent": f.agent.key(),
            "auth": if f.how == How::Key { "api_key" } else { "plan" },
        });
        // Silk Compute is a Claude Code account on Silk's API (#96): the preset sets it up, then its key is saved.
        if f.agent == Agent::Silk {
            body["agent"] = "claude".into();
            body["preset"] = "silk".into();
            body["auth"] = "api_key".into();
        }
        let machine = f.machine.clone();
        let how = f.how;
        let method = match (f.agent, how) {
            (Agent::Codex, How::Device) => Some("device"),
            (Agent::Codex, _) => Some("chatgpt"),
            _ => None,
        };
        let me = cx.entity().downgrade();
        let window = window.window_handle();
        let app = self.app.downgrade();
        self.app.update(cx, |s, cx| {
            s.account_op(body, cx, move |res, cx| {
                let Ok(row) = res.map(|r| r.row()) else { return };
                let Some(row) = row else { return };
                let a = Account {
                    id: row.id.clone(),
                    name: row.name.clone(),
                    agent: Agent::parse(row.agent.as_deref()),
                    ..blank(&row.id)
                };
                let id = row.id.clone();
                if how == How::Key {
                    let (m, name) = (vec![(machine.clone(), String::new())], a.name.clone());
                    let _ = window.update(cx, |_, window, cx| {
                        me.update(cx, |v, cx| {
                            let key = key_field(window, cx);
                            if let Some(f) = v.add.as_mut() {
                                f.step = Step::Key;
                                f.key_for = Some((m, id.clone(), name));
                                f.key = Some(key);
                            }
                            v.select(Some(id), cx);
                        })
                    });
                    return;
                }
                let on = machine.clone();
                let _ = app.update(cx, |st, cx| st.start_sign_in(on, &a, method, cx));
                let _ = me.update(cx, |v, cx| {
                    if let Some(f) = v.add.as_mut() {
                        f.step = Step::SignIn;
                        f.signing = Some((machine, id.clone()));
                    }
                    v.select(Some(id), cx);
                });
            })
        });
    }

    /// Replace key: the Key step for an account that runs on an API key. The key goes to every computer the
    /// account is on (each keeps its own copy in its keychain), and the step says which.
    fn ask_key(&mut self, a: &Account, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.machine_for(a, cx) else { return };
        // (the computers that can take it now: online ones; an offline one gets it when Replace key runs again)
        let snap = &self.app.read(cx).snap;
        let on: Vec<(String, String)> = a
            .machines
            .iter()
            .filter(|x| snap.machine(&x.machine).is_some_and(|m| !m.is_offline()))
            .map(|x| (x.machine.clone(), x.label.clone()))
            .collect();
        self.add = Some(AddFlow {
            step: Step::Key,
            agent: a.agent,
            color: 0,
            machine: m.clone(),
            how: How::Key,
            key_for: Some((if on.is_empty() { vec![(m, String::new())] } else { on }, a.id.clone(), a.name.clone())),
            key: Some(key_field(window, cx)),
            replace: true,
            signing: None,
        });
        cx.notify();
    }

    /// Sends the pasted key (op key) to each computer the account is on: it goes into each one's keychain, and the
    /// step closes, with its field, once every one has saved it.
    fn save_key(&mut self, cx: &mut Context<Self>) {
        if self.app.read(cx).acct_busy > 0 {
            return;
        }
        let Some((machines, account, _)) = self.add.as_ref().and_then(|f| f.key_for.clone()) else { return };
        let Some(field) = self.add.as_ref().and_then(|f| f.key.as_ref()) else { return };
        let (step, key) = (field.entity_id(), field.read(cx).value().trim().to_string());
        if key.is_empty() || machines.is_empty() {
            return;
        }
        let left = std::rc::Rc::new(std::cell::Cell::new(machines.len()));
        let failed = std::rc::Rc::new(std::cell::Cell::new(false));
        for (machine, _) in machines {
            let body = serde_json::json!({"op": "key", "machine": machine, "account": account, "key": key});
            let me = cx.entity().downgrade();
            let (left, failed) = (left.clone(), failed.clone());
            self.app.update(cx, |s, cx| {
                s.account_op(body, cx, move |res, cx| {
                    if res.is_err() {
                        failed.set(true);
                    }
                    left.set(left.get().saturating_sub(1));
                    if left.get() > 0 || failed.get() {
                        return;
                    }
                    // After a failure the key stays, so trying again needs no second paste. A step opened since
                    // for another account is left alone.
                    let _ = me.update(cx, |v, cx| {
                        if v.add.as_ref().and_then(|f| f.key.as_ref()).is_some_and(|k| k.entity_id() == step) {
                            v.add = None;
                        }
                        cx.notify();
                    });
                })
            });
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        self.remove = None;
        self.app.update(cx, |s, _| s.acct_err = None);
        cx.notify();
    }

    /// The machine an account's sign-in, sign-out and changes go to: the first online one that has it.
    fn machine_for(&self, a: &Account, cx: &App) -> Option<String> {
        let snap = &self.app.read(cx).snap;
        a.machines
            .iter()
            .find(|m| snap.machine(&m.machine).is_some_and(|x| !x.is_offline()))
            .or(a.machines.first())
            .map(|m| m.machine.clone())
    }
}

/// A field to paste an API key into: masked, empty.
fn key_field(window: &mut Window, cx: &mut Context<AccountsView>) -> Entity<InputState> {
    let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste the key"));
    cx.subscribe(&key, |_, _, ev: &InputEvent, cx| {
        if let InputEvent::Change = ev {
            cx.notify();
        }
    })
    .detach();
    key
}

/// A stand-in account for one just added, until the list has it.
pub(crate) fn blank(id: &str) -> Account {
    Account {
        id: id.to_string(),
        name: id.to_string(),
        agent: Agent::Claude,
        color: Color::Named(5),
        default: false,
        api_key: false,
        plan: None,
        state: State::SignedOut,
        windows: Vec::new(),
        balance: None,
        running: 0,
        waiting: 0,
        folders: Vec::new(),
        machines: Vec::new(),
        week_cost: None,
        metered: false,
        models: Vec::new(),
        model_rows: Vec::new(),
        models_note: None,
        usage_error: None,
        listed: true,
    }
}

impl Render for AccountsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let now = AppState::now();
        let app = self.app.read(cx);
        app.accounts_shown.set(now);
        let accts = app.accounts_told();
        let err = app.acct_err.clone().or_else(|| app.accounts_err.clone().filter(|_| app.accounts_list.is_none()));
        let machines: std::collections::BTreeSet<&str> =
            accts.iter().flat_map(|a| a.machines.iter().map(|m| m.machine.as_str())).collect();
        let sub = match machines.len() {
            0 | 1 => ac::count_words(accts.len()),
            n => format!("{} on {n} computers", ac::count_words(accts.len())),
        };
        self.spend = accts.iter().any(|a| a.week_cost.is_some());
        // The window opens with the default account's details beside the list (a short list leaves the room for
        // them), until one is picked or closed here.
        if !self.picked
            && self.sel.is_none()
            && let Some(a) = accts.iter().find(|a| a.default).or(accts.first())
        {
            self.picked = true;
            self.sel = Some(a.id.clone());
            let (id, st) = (a.id.clone(), self.app.clone());
            cx.defer(move |cx| st.update(cx, |s, cx| s.load_acct_usage(id, cx)));
        }
        let sel = self.sel.as_ref().and_then(|id| accts.iter().find(|a| &a.id == id)).cloned();
        let w = f32::from(window.viewport_size().width);
        let narrow = sel.is_some() && w < 1240.;
        let header = div()
            .flex_none()
            .px(px(24.))
            .pt(px(20.))
            .pb(px(16.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(10.))
                    .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(t.ink).child("Accounts"))
                    .child(div().text_size(px(13.)).text_color(t.dim).child(sub)),
            )
            .child(ui::spacer())
            .child(
                ui::line_btn(&t, "acct-refresh", 32.)
                    .px(px(12.))
                    .text_size(px(13.))
                    .child(ui::icon("relaunch", 13., t.ink2))
                    .child("Check again")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.app.update(cx, |s, cx| s.refresh_accounts(cx));
                    })),
            )
            .when(self.app.read(cx).snap.machines.len() > 1, |d| {
                d.child(
                    ui::line_btn(&t, "acct-many", 32.)
                        .px(px(12.))
                        .text_size(px(13.))
                        .child("Several computers")
                        .on_click(|_: &ClickEvent, _, cx| crate::agents_win::open(None, None, cx)),
                )
            })
            .child(
                ui::primary_btn(&t, "acct-add", 32.)
                    .child(ui::icon("plus", 13., t.on_accent))
                    .child("Add account")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.start_add(window, cx))),
            );
        let mut table = div().flex().flex_col().px(px(24.)).pb(px(24.));
        if let Some(e) = err {
            table = table.child(
                div()
                    .mb(px(12.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(ui::R_CARD))
                    .bg(t.bad.alpha(0.08))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(t.bad)
                    .child(ui::icon("warn", 13., t.bad))
                    .child(ui::wrap(e)),
            );
        }
        table = table.child(self.head_row(&t, narrow));
        let mut i = 0u64;
        for agent in Agent::SHOWN {
            let group: Vec<&Account> = accts.iter().filter(|a| a.agent == agent).collect();
            if group.is_empty() {
                continue;
            }
            table = table.child(group_row(&t, agent));
            for a in group {
                table = table.child(self.acct_row(
                    &t,
                    a,
                    sel.as_ref().map(|s| s.id == a.id).unwrap_or(false),
                    narrow,
                    i,
                    now,
                    cx,
                ));
                i += 1;
            }
        }
        if accts.len() <= 1 {
            table = table.child(self.empty_card(&t, cx));
        }
        let main = div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(div().id("acct-scroll").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(table))
                .child(ui::scrollbar(&self.scroll)),
        );
        let mut body = div()
            .id("accounts")
            .size_full()
            .relative()
            .flex()
            .bg(t.bg)
            .text_color(t.ink)
            .font_family(crate::theme::UI)
            .child(main);
        if let Some(a) = sel {
            body = body.child(self.inspector(&t, &a, now, cx));
        }
        if self.add.is_some() {
            body = body.child(self.add_sheet(&t, window, cx));
        } else if let Some((id, del)) = self.remove.clone()
            && let Some(a) = accts.iter().find(|a| a.id == id)
        {
            body = body.child(self.remove_sheet(&t, a, del, cx));
        }
        crate::frame::framed(window, &t, "Accounts", body)
    }
}

/// The table's columns: (title, width). Profile takes what is left.
fn cols(narrow: bool, spend: bool) -> Vec<(&'static str, f32)> {
    // Narrow (details open on a smaller window): the meters give up some width, Resets and This week go.
    let mut v = if narrow {
        vec![("State", 132.), ("Main limit", 150.), ("5 hours", 120.)]
    } else {
        vec![("State", 132.), ("Main limit", 170.), ("5 hours", 150.)]
    };
    if !narrow {
        v.push(("Resets", 118.));
    }
    v.push(("Running", 84.));
    if !narrow && spend {
        v.push(("This week", 92.));
    }
    v
}

fn group_row(t: &Theme, agent: Agent) -> AnyElement {
    div()
        .h(px(40.))
        .mt(px(6.))
        .px(px(14.))
        .flex()
        .items_end()
        .pb(px(8.))
        .gap(px(8.))
        .child(au::outline_mark(t, agent, 15., t.ink2))
        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink2).child(agent.name()))
        .into_any_element()
}

impl AccountsView {
    fn head_row(&self, t: &Theme, narrow: bool) -> AnyElement {
        let mut row = div()
            .h(px(32.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .child(div().flex_1().min_w(px(180.)).pl(px(41.)).child("Profile"));
        for (name, w) in cols(narrow, self.spend) {
            row = row.child(div().flex_none().w(px(w)).child(name));
        }
        row.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn acct_row(
        &self,
        t: &Theme,
        a: &Account,
        on: bool,
        narrow: bool,
        i: u64,
        now: f64,
        cx: &Context<Self>,
    ) -> AnyElement {
        let edge = au::color(a.color, t);
        let (hover, selbg) = (t.hover, t.accent.alpha(if t.dark { 0.12 } else { 0.08 }));
        let id = a.id.clone();
        let delay = i * au::STAGGER_MS;
        let epoch = self.epoch;
        let profile =
            div().flex_1().min_w(px(180.)).flex().items_center().gap(px(12.)).child(au::acct_mark(t, a, 28.)).child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                ui::line(a.name.clone())
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .when(a.default_tag(), |d| d.child(ui::tag(t, "Default"))),
                    )
                    .child(ui::line(a.plan_long()).text_size(px(12.)).text_color(t.dim)),
            );
        let mut row = div()
            .id(SharedString::from(format!("acct-{}", a.id)))
            .relative()
            .min_h(px(56.))
            .pl(px(14.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .when(on, |d| d.bg(selbg))
            .cursor_pointer()
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let next = if this.sel.as_deref() == Some(id.as_str()) { None } else { Some(id.clone()) };
                this.select(next, cx);
            }))
            .child(div().absolute().left_0().top(px(8.)).bottom(px(8.)).w(px(3.)).rounded_r(px(2.)).bg(edge))
            .child(profile)
            .child(div().flex_none().w(px(132.)).flex().child(au::state_pill(t, a, now)));
        let span: f32 = cols(narrow, self.spend).iter().skip(1).map(|c| c.1).sum::<f32>()
            + 12. * (cols(narrow, self.spend).len() - 2) as f32;
        // An account that can't show limits: one line and its one action across the cells.
        if let Some(line) = a.state_line() {
            let action = match a.state {
                State::SignedOut => a.sign_in_on(|m| self.is_on(m, cx)).map(|_| "Sign in"),
                State::NoKey | State::KeyRejected => Some("Replace key"),
                State::NotInstalled => Some("Get it"),
                _ => None,
            };
            let acct = a.clone();
            return row
                .child(
                    div()
                        .flex_none()
                        .w(px(span))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(ui::wrap(line).flex_1().text_size(px(12.5)).text_color(if a.state.alarm() {
                            t.bad
                        } else {
                            t.dim
                        }))
                        .children(action.map(|label| {
                            ui::line_btn(t, SharedString::from(format!("acct-act-{}", a.id)), 28.)
                                .text_size(px(12.5))
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.row_action(&acct, window, cx);
                                }))
                        })),
                )
                .into_any_element();
        }
        if a.checking() {
            return row
                .child(
                    div()
                        .flex_none()
                        .w(px(span))
                        .text_size(px(12.5))
                        .text_color(if a.usage_error.is_some() { t.bad } else { t.dim })
                        .child(a.unread_line()),
                )
                .into_any_element();
        }
        let main = a.main();
        let cw = cols(narrow, self.spend);
        row = row.child(div().flex_none().w(px(cw[1].1)).children(if a.metered {
            // An account that pays by credit: its balance in place of a meter, and what is left of its plan
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .font_family(NUM)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(13.))
                            .text_color(if a.balance.is_some() { t.ink } else { t.faint })
                            .child(a.balance.clone().unwrap_or_else(|| "--".into())),
                    )
                    .children(
                        main.and_then(|w| w.sub.clone()).map(|x| div().text_size(px(12.)).text_color(t.dim).child(x)),
                    )
                    .into_any_element(),
            )
        } else {
            main.map(|w| cell_meter(t, format!("tbl-{}-main", a.id), epoch, delay, w, w.long_label(), now))
        }));
        let five = a.five();
        row = row.child(div().flex_none().w(px(cw[2].1)).child(match five {
            Some(w) if !w.absent => cell_meter(t, format!("tbl-{}-five", a.id), epoch, delay, w, "", now),
            _ => div().text_size(px(12.5)).text_color(t.faint).child("Not on this plan").into_any_element(),
        }));
        if !narrow {
            let reset = main.map(|w| w.reset_cell(now)).unwrap_or_default();
            row = row.child(
                div()
                    .flex_none()
                    .w(px(118.))
                    .text_size(px(12.5))
                    .text_color(if a.limit(now).is_some() { t.bad } else { t.ink2 })
                    .child(reset),
            );
        }
        row = row.child(div().flex_none().w(px(84.)).child(match a.activity() {
            Some((words, run)) => au::run_text(t, words, run).into_any_element(),
            None => div().text_size(px(12.5)).text_color(t.faint).child("Idle").into_any_element(),
        }));
        if !narrow && self.spend {
            row =
                row.child(div().flex_none().w(px(92.)).font_family(NUM).text_size(px(12.5)).text_color(t.ink2).child(
                    match a.week_cost {
                        Some(c) => format!("${c:.2}"),
                        None => "--".into(),
                    },
                ));
        }
        row.into_any_element()
    }

    fn row_action(&mut self, a: &Account, window: &mut Window, cx: &mut Context<Self>) {
        match a.state {
            State::NotInstalled => cx.open_url(a.agent.install_url()),
            State::NoKey | State::KeyRejected => self.ask_key(a, window, cx),
            // (start_sign_in leaves a try that is still waiting alone: no second tab)
            State::SignedOut => {
                if let Some(m) = a.sign_in_on(|m| self.is_on(m, cx)) {
                    self.sign_in(a, m, cx);
                }
            }
            _ => self.select(Some(a.id.clone()), cx),
        }
    }

    fn sign_in(&self, a: &Account, machine: String, cx: &mut Context<Self>) {
        let method = (a.agent == Agent::Codex).then_some("chatgpt");
        self.app.update(cx, |s, cx| s.start_sign_in(machine, a, method, cx));
    }

    fn is_on(&self, machine: &str, cx: &App) -> bool {
        self.app.read(cx).snap.machine(machine).is_some_and(|m| !m.is_offline())
    }

    fn empty_card(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let marks = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(au::outline_mark(t, Agent::Claude, 22., t.dim))
            .child(au::outline_mark(t, Agent::Codex, 22., t.dim));
        div()
            .mt(px(20.))
            .px(px(24.))
            .py(px(28.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .child(marks)
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink)
                    .child("Only the default account so far."),
            )
            .child(
                ui::wrap("Add a second account, like Work, to keep its chats, limits and budget apart.")
                    .text_size(px(13.))
                    .text_color(t.dim),
            )
            .child(
                ui::line_btn(t, "acct-add-empty", 32.)
                    .mt(px(4.))
                    .px(px(14.))
                    .text_size(px(13.))
                    .child(ui::icon("plus", 13., t.ink2))
                    .child("Add account")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.start_add(window, cx))),
            )
            .into_any_element()
    }
}

/// A table cell's meter: the bar and its value, and the window's name under it when given.
fn cell_meter(t: &Theme, id: String, epoch: u64, delay: u64, w: &ac::Win, label: &'static str, now: f64) -> AnyElement {
    let _ = now;
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(au::win_meter(t, id, epoch, delay, w, 6.)))
                .child(div().w(px(38.)).flex().justify_end().child(au::value(t, w.value(), w.tone(), 12.5))),
        )
        .when(!label.is_empty(), |d| d.child(div().text_size(px(11.5)).text_color(t.dim).child(label)))
        .children(w.sub.clone().map(|s| div().text_size(px(11.5)).text_color(t.dim).child(s)))
        .into_any_element()
}

// ---------- details ----------

impl AccountsView {
    fn inspector(&self, t: &Theme, a: &Account, now: f64, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let epoch = self.epoch;
        let head = div()
            .flex_none()
            .px(px(20.))
            .pt(px(18.))
            .pb(px(14.))
            .flex()
            .items_start()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.line)
            .child(au::acct_mark(t, a, 36.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::line(a.name.clone()).text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(t.ink))
                    .child(
                        ui::line(format!("{}, {}", a.agent.name(), a.plan_long()))
                            .text_size(px(12.5))
                            .text_color(t.dim),
                    )
                    .child(div().pt(px(4.)).flex().child(au::state_pill(t, a, now))),
            )
            .child(ui::icon_btn(t, "ins-close", "close", 13.).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.select(None, cx);
            })));
        let mut body = div().flex().flex_col().px(px(20.)).pb(px(20.));
        // A model of its API went away or moved up lately: what replaced it.
        if let Some(n) = &a.models_note {
            body = body.child(
                div()
                    .mt(px(14.))
                    .px(px(11.))
                    .py(px(9.))
                    .rounded(px(ui::R_CARD))
                    .bg(t.panel2)
                    .border_1()
                    .border_color(t.line)
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(t.ink2)
                    .child(ui::icon("info", 13., t.dim))
                    .child(ui::wrap(n.clone()).flex_1()),
            );
        }
        // Limits
        if a.state.ok() && !a.checking() {
            let mut lim = section(t, "Limits");
            if a.reports_nothing() {
                lim = lim.child(ui::wrap(QUIET_LINE).text_size(px(12.5)).text_color(t.dim));
            }
            if let Some(b) = &a.balance {
                lim = lim.child(big_line(t, "Balance", b.clone(), None));
            }
            for (k, w) in a.windows.iter().enumerate() {
                // (a plan paid in money with no known allowance: what is left and when it renews, no meter)
                if a.metered && w.pct.is_none() {
                    let left = w.sub.clone().unwrap_or_else(|| "No plan active".into());
                    lim = lim.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(big_line(t, "Plan", left.replace(" of the plan left", " left"), None))
                            .when(!w.absent, |d| {
                                d.child(div().text_size(px(12.)).text_color(t.dim).child(w.reset_words(now)))
                            }),
                    );
                    continue;
                }
                let mut col = div().flex().flex_col().gap(px(7.)).child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink)
                                .child(crate::usage::kind_title(w.kind)),
                        )
                        .child(ui::spacer())
                        .child(au::value(t, w.value(), w.tone(), 13.)),
                );
                col = col.child(au::win_meter(t, format!("ins-{}-{k}", a.id), epoch, k as u64 * au::STAGGER_MS, w, 8.));
                let mut note = w.reset_words(now);
                if let Some(p) = w.pace {
                    note = format!("{note}. On pace for {}%", (p * 100.).round() as i64);
                }
                if w.absent {
                    note = "Not on this plan".into();
                }
                col =
                    col.child(div().text_size(px(12.)).text_color(if w.hit(now) { t.bad } else { t.dim }).child(note));
                lim = lim.child(col);
            }
            body = body.child(lim);
        } else {
            let line = a.state_line().unwrap_or_else(|| a.unread_line());
            body = body.child(section(t, "Limits").child(ui::wrap(line).text_size(px(12.5)).text_color(t.dim)));
        }
        // Use by day
        let usage = if a.default { app.usage.as_ref() } else { app.acct_usage.get(&a.id) };
        if let Some(u) = usage {
            let offset = chrono::Local::now().offset().local_minus_utc();
            let reset = a.windows.iter().find(|w| w.kind == WinKind::Week).and_then(|w| w.reset);
            let days = sb_core::usage::week_days(u, reset, now, offset);
            if !days.is_empty() {
                body = body.child(section(t, "Use by day").child(day_bars(t, a, &days, epoch)));
            }
        }
        // This week: budget
        let budget = if a.default { app.snap.budget.clone() } else { app.acct_budget.get(&a.id).cloned() };
        let mut week = section(t, "This week");
        let mut stats = div().flex().gap(px(12.));
        if let Some(c) = a.week_cost {
            stats = stats.child(stat(t, "Spend", format!("${c:.2}")));
        }
        let metered = a.metered || budget.as_ref().is_some_and(|b| b.status().metered == Some(true));
        if metered {
            // It pays by credit: the server's one line on it, and no budget numbers or settings.
            let line =
                budget.as_ref().and_then(|b| b.status().summary).filter(|x| !x.trim().is_empty()).unwrap_or_else(
                    || "This account pays by credit on its API, so it has no plan limits to budget.".into(),
                );
            if a.week_cost.is_some() {
                week = week.child(stats);
            }
            week = week.child(ui::wrap(line).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.dim));
        } else {
            let (daily, hard, today) = match &budget {
                Some(b) => {
                    let (s, st) = (b.settings(), b.status());
                    (
                        st.daily.or(s.daily).map(|d| format!("{}%", sb_core::usage::pts(d))),
                        match s.hard().on {
                            Some(true) => "On".to_string(),
                            _ => "Off".to_string(),
                        },
                        st.today.map(|x| format!("{}%", sb_core::usage::pts(x))),
                    )
                }
                None => (None, "Off".into(), None),
            };
            stats = stats
                .child(stat(t, "Today", today.unwrap_or_else(|| "--".into())))
                .child(stat(t, "Daily budget", daily.unwrap_or_else(|| "None".into())))
                .child(stat(t, "Hard stop", hard));
            week = week.child(stats);
            if a.default {
                week =
                    week.child(ui::link(t, "ins-budget", "Budget settings").text_size(px(12.)).on_click(
                        |_: &ClickEvent, _, cx| crate::settings::open_at(crate::settings::Section::Budget, cx),
                    ));
            }
        }
        body = body.child(week);
        // Extra usage, from the account's own usage report
        if let Some(x) = sb_core::usage::extra_view(usage.and_then(|u| u.account.as_ref())) {
            let mut ex = section(t, "Extra usage").child(
                div()
                    .text_size(px(12.5))
                    .text_color(match x.tone {
                        sb_core::Tone::Bad => t.bad,
                        sb_core::Tone::Warn => t.cold,
                        sb_core::Tone::Ok => t.ink2,
                    })
                    .child(x.state),
            );
            let mut st = div().flex().gap(px(12.));
            st = st.child(stat(t, "Spent this month", x.spent.clone().unwrap_or_else(|| "--".into())));
            st = st.child(stat(t, "Monthly limit", x.limit.clone().unwrap_or_else(|| "None set".into())));
            if let Some(b) = &x.balance {
                st = st.child(stat(t, "Balance", b.clone()));
            }
            ex = ex.child(st);
            body = body.child(ex);
        }
        // Running now
        let chats: Vec<(String, String, bool)> = app
            .snap
            .sessions()
            .into_iter()
            .filter(|s| s.alive && ac::account_of(s) == a.id)
            .map(|s| (s.topic.clone(), s.machine_label.clone(), s.activity == sb_core::model::Activity::Working))
            .take(6)
            .collect();
        let mut run = section(t, "Running now");
        if chats.is_empty() {
            run = run.child(div().text_size(px(12.5)).text_color(t.faint).child("No chats running on it."));
        }
        for (topic, label, working) in chats {
            run = run.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .child(div().flex_none().size(px(6.)).rounded_full().bg(if working { t.run } else { t.faint }))
                    .child(ui::line(topic).flex_1().text_color(t.ink2))
                    .child(div().flex_none().text_color(t.dim).child(label)),
            );
        }
        body = body.child(run);
        // Tied folders
        body = body.child(self.folders_section(t, a, cx));
        // Computers
        let mut comps = section(t, "Computers");
        for m in &a.machines {
            comps = comps.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .child(ui::icon("desktop", 13., t.dim))
                    .child(ui::line(m.label.clone()).flex_1().text_color(t.ink2))
                    .child(
                        div().flex_none().text_color(if m.state.alarm() { t.bad } else { t.dim }).child(a.word_on(m)),
                    ),
            );
        }
        body = body.child(comps);
        // Footer
        let acct = a.clone();
        let acct2 = a.clone();
        let mut foot = div()
            .flex_none()
            .px(px(20.))
            .py(px(12.))
            .border_t_1()
            .border_color(t.line)
            .flex()
            .items_center()
            .gap(px(8.));
        if let Some((word, on)) = a.sign_button(|m| self.is_on(m, cx)) {
            let out = word == "Sign out";
            let b = ui::line_btn(t, if out { "ins-signout" } else { "ins-signin" }, 30.).px(px(12.)).child(word);
            foot = foot.child(b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if out {
                    this.app.update(cx, |s, cx| s.sign_out(on.clone(), &acct, cx));
                } else {
                    this.sign_in(&acct, on.clone(), cx);
                }
            })));
        }
        foot = foot.child(ui::spacer());
        if !a.default {
            let bad = t.bad;
            foot = foot.child(ui::ghost(t, "ins-remove", Some("Remove"), None).text_color(bad).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.remove = Some((acct2.id.clone(), false));
                    cx.notify();
                },
            )));
        }
        let panel = div()
            .id("acct-ins")
            .flex_none()
            .w(px(INSPECTOR_W))
            .h_full()
            .flex()
            .flex_col()
            .bg(t.panel)
            .border_l_1()
            .border_color(t.line)
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("ins-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.ins_scroll)
                            .child(body),
                    )
                    .child(ui::scrollbar(&self.ins_scroll)),
            )
            .child(foot);
        if au::reduce_motion() {
            return panel.into_any_element();
        }
        use gpui::AnimationExt;
        panel
            .with_animation(
                SharedString::from(format!("ins-in-{epoch}")),
                gpui::Animation::new(std::time::Duration::from_millis(420)).with_easing(au::ease),
                |d, k| d.opacity(k).mr(px(-24. * (1. - k))),
            )
            .into_any_element()
    }

    fn folders_section(&self, t: &Theme, a: &Account, cx: &Context<Self>) -> gpui::Div {
        let mut s = section(t, "Tied folders");
        if a.folders.is_empty() {
            s = s.child(
                div()
                    .text_size(px(12.5))
                    .text_color(t.faint)
                    .child("New chats in a tied folder start on this account."),
            );
        }
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (i, f) in a.folders.iter().enumerate() {
            let (acct, gone) = (a.clone(), f.clone());
            chips = chips.child(
                div()
                    .h(px(26.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(ui::R_CHIP))
                    .bg(t.chip_bg)
                    .text_size(px(12.))
                    .text_color(t.ink2)
                    .child(ui::icon("lock", 11., t.dim))
                    .child(ui::line(sb_core::fmt::last_seg(f)).max_w(px(200.)))
                    .child(ui::icon_btn(t, SharedString::from(format!("untie-{i}")), "close", 10.).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            // Only the computers that have it, each with its own folders.
                            this.app.update(cx, |s, cx| s.untie_folder(&acct, &gone, cx));
                        }),
                    )),
            );
        }
        s = s.child(chips);
        if self.tying {
            let acct = a.clone();
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(30.))
                            .px(px(8.))
                            .rounded(px(ui::R_CTRL))
                            .shadow(vec![Theme::ring(t.line2)])
                            .flex()
                            .items_center()
                            .text_size(px(12.5))
                            .child(gpui_base::Input::new(&self.tie)),
                    )
                    .child(ui::line_btn(t, "tie-go", 30.).px(px(12.)).child("Tie").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let f = this.tie.read(cx).value().trim().to_string();
                            if f.is_empty() {
                                return;
                            }
                            let Some(m) = this.machine_for(&acct, cx) else { return };
                            this.tying = false;
                            this.app.update(cx, |s, cx| s.tie_folder(&acct, &m, &f, cx));
                        },
                    ))),
            );
        } else {
            s = s.child(ui::link(t, "tie-open", "Tie a folder").text_size(px(12.5)).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.tying = true;
                    cx.notify();
                },
            )));
        }
        s
    }
}

fn section(t: &Theme, title: &str) -> gpui::Div {
    div().pt(px(16.)).flex().flex_col().gap(px(10.)).child(
        div()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .child(SharedString::from(title.to_string())),
    )
}

fn big_line(t: &Theme, label: &str, value: String, sub: Option<String>) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.))
        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(label.to_string()))
        .child(ui::spacer())
        .child(div().font_family(NUM).font_weight(FontWeight::BOLD).text_size(px(13.)).text_color(t.ink).child(value))
        .children(sub.map(|s| div().text_size(px(12.)).text_color(t.dim).child(s)))
}

fn stat(t: &Theme, name: &'static str, value: String) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(div().text_size(px(11.5)).text_color(t.dim).child(name))
        .child(
            div()
                .when(value.starts_with(|c: char| c.is_ascii_digit() || c == '$'), |d| d.font_family(NUM))
                .text_size(px(14.))
                .font_weight(FontWeight::BOLD)
                .text_color(t.ink)
                .child(value),
        )
}

/// Seven bars, Monday to Sunday, in the account's color; today at full strength.
fn day_bars(t: &Theme, a: &Account, days: &[sb_core::usage::DaySlot], epoch: u64) -> AnyElement {
    let c: Hsla = au::color(a.color, t);
    let top = sb_core::usage::day_scale(days);
    let h = 64.;
    let mut row = div().h(px(h + 18.)).flex().items_end().gap(px(6.));
    for (i, d) in days.iter().enumerate() {
        let frac = (d.used.unwrap_or(0.0) / top).clamp(0.0, 1.0) as f32;
        let bar_h = if d.future || d.used.is_none() { 2. } else { (h * frac).max(3.) };
        let color = if d.today { c } else { c.alpha(0.45) };
        let bar = div().w_full().h(px(bar_h)).rounded_t(px(3.)).bg(if d.future { t.track } else { color });
        let bar = if au::reduce_motion() || d.future {
            bar.into_any_element()
        } else {
            use gpui::AnimationExt;
            bar.with_animation(
                SharedString::from(format!("day-{}-{i}-{epoch}", a.id)),
                gpui::Animation::new(au::FILL).with_easing(au::ease),
                move |b, k| b.h(px((bar_h * k).max(2.))),
            )
            .into_any_element()
        };
        row = row.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(div().w_full().h(px(h)).flex().flex_col().justify_end().child(bar))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(if d.today { FontWeight::BOLD } else { FontWeight::NORMAL })
                        .text_color(if d.today { t.ink } else { t.dim })
                        .child(d.label),
                ),
        );
    }
    row.into_any_element()
}

// ---------- add and remove ----------

impl AccountsView {
    fn scrim(&self, t: &Theme, card: gpui::Stateful<gpui::Div>, cx: &Context<Self>) -> AnyElement {
        let card = card
            .w(px(480.))
            .rounded(px(ui::R_SHEET))
            .bg(if t.dark { t.panel3 } else { t.panel2 })
            .shadow({
                let mut s = t.drop();
                s.push(Theme::ring(t.line2));
                s
            })
            .occlude();
        let card = if au::reduce_motion() {
            card.into_any_element()
        } else {
            use gpui::AnimationExt;
            card.with_animation(
                "acct-sheet-in",
                gpui::Animation::new(std::time::Duration::from_millis(420)).with_easing(au::ease),
                |d, k| d.opacity(k).mt(px(-14. * (1. - k))),
            )
            .into_any_element()
        };
        div()
            .id("acct-scrim")
            .absolute()
            .inset_0()
            .bg(gpui::black().alpha(if t.dark { 0.45 } else { 0.18 }))
            .flex()
            .justify_center()
            .items_start()
            .pt(px(96.))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.add.as_ref().is_none_or(|f| f.step != Step::SignIn) {
                        this.add = None;
                        this.remove = None;
                        cx.notify();
                    }
                }),
            )
            .child(card)
            .into_any_element()
    }

    fn add_sheet(&self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let f = self.add.as_ref().expect("add flow");
        let step = f.step;
        let n = match step {
            Step::Agent => 1,
            Step::Name => 2,
            Step::SignIn | Step::Key => 3,
        };

        let head = div()
            .px(px(22.))
            .pt(px(20.))
            .pb(px(6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(t.ink).child(if f.replace {
                "Replace key"
            } else {
                "Add account"
            }))
            .child(ui::spacer())
            .when(!f.replace, |d| d.child(div().text_size(px(12.)).text_color(t.dim).child(format!("Step {n} of 3"))));
        let mut body = div().px(px(22.)).pb(px(20.)).flex().flex_col().gap(px(14.));
        let mut foot =
            div().px(px(22.)).py(px(14.)).border_t_1().border_color(t.line).flex().items_center().gap(px(8.));
        match step {
            Step::Agent => {
                body = body.child(div().text_size(px(13.)).text_color(t.dim).child("Which agent is the account for?"));
                let mut grid = div().flex().flex_wrap().gap(px(10.));
                let codex_here = !self.machines_for(true, cx).is_empty();
                for agent in Agent::SHOWN {
                    let on = f.agent == agent;
                    // (a Codex account needs a computer that runs Codex)
                    let ready = agent.ready() && (agent != Agent::Codex || codex_here);
                    let accent = t.accent;
                    let hover = t.hover;
                    let tile = div()
                        .id(SharedString::from(format!("add-agent-{}", agent.key())))
                        .w(px(209.))
                        .h(px(64.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(ui::R_CARD))
                        .shadow(vec![if on {
                            gpui::BoxShadow { spread_radius: px(2.), ..Theme::ring(accent) }
                        } else {
                            Theme::ring(t.line2)
                        }])
                        .when(!ready, |d| d.opacity(0.5))
                        .child(au::mark(t, agent, Color::Named(if on { 0 } else { 5 }), 26.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink)
                                        .child(agent.name()),
                                )
                                .child(div().text_size(px(11.5)).text_color(t.dim).child(match agent {
                                    Agent::Claude => "Its own sign-in",
                                    Agent::Codex if codex_here => "ChatGPT or an API key",
                                    Agent::Codex => "No computer here runs it yet",
                                    Agent::Silk => "Claude Code with an API key",
                                    _ => "Coming soon",
                                })),
                        );
                    grid = grid.child(if ready {
                        tile.cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(f) = this.add.as_mut() {
                                    f.agent = agent;
                                    // (Silk Compute takes an API key, never a sign-in)
                                    f.how = if agent == Agent::Silk { How::Key } else { How::Plan };
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    } else {
                        tile.into_any_element()
                    });
                }
                body = body.child(grid);
                foot = foot.child(ui::spacer()).child(cancel_btn(t, cx)).child(
                    ui::primary_btn(t, "add-next", 30.).child("Next").on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            if let Some(f) = this.add.as_mut() {
                                f.step = Step::Name;
                            }
                            this.name.update(cx, |n, cx| n.focus(window, cx));
                            cx.notify();
                        },
                    )),
                );
            }
            Step::Name => {
                let machines = self.add_machines(cx);
                let picked = if machines.iter().any(|m| m.0 == f.machine) {
                    f.machine.clone()
                } else {
                    machines.first().map(|m| m.0.clone()).unwrap_or_default()
                };
                let typed = self.name.read(cx).value().trim().to_string();
                // (names are per computer: the same account goes on a second computer by the same name)
                let taken = ac::name_taken(&self.app.read(cx).accounts(), &typed, &picked);
                body = body
                    .child(field_lbl(t, "Name"))
                    .child(
                        div()
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .shadow(vec![Theme::ring(if taken { t.bad } else { t.line2 })])
                            .bg(t.panel)
                            .flex()
                            .items_center()
                            .text_size(px(13.5))
                            .child(gpui_base::Input::new(&self.name)),
                    )
                    .when(taken, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(t.bad)
                                .child("There is already an account with that name on this computer."),
                        )
                    })
                    .child(field_lbl(t, "Color"));
                let mut sw = div().flex().gap(px(10.));
                for i in 0..COLORS.len() {
                    let on = f.color == i;
                    let c = au::color(Color::Named(i), t);
                    let ink = t.ink;
                    sw = sw.child(
                        div()
                            .id(SharedString::from(format!("add-color-{i}")))
                            .size(px(28.))
                            .rounded_full()
                            .bg(c)
                            .cursor_pointer()
                            .when(on, |d| {
                                d.shadow(vec![
                                    gpui::BoxShadow { spread_radius: px(2.), ..Theme::ring(t.bg) },
                                    gpui::BoxShadow { spread_radius: px(4.), ..Theme::ring(ink) },
                                ])
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(f) = this.add.as_mut() {
                                    f.color = i;
                                }
                                cx.notify();
                            })),
                    );
                }
                body = body.child(sw);
                if machines.len() > 1 {
                    let mut seg = ui::seg_box(t);
                    for (name, label) in machines.iter().cloned() {
                        let on = picked == name;
                        seg = seg.child(
                            ui::seg_btn(t, SharedString::from(format!("add-m-{name}")), on, false)
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(f) = this.add.as_mut() {
                                        f.machine = name.clone();
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                    body = body.child(field_lbl(t, "Computer")).child(seg);
                } else if machines.is_empty() {
                    body = body.child(
                        ui::wrap("No computer can add accounts yet. Update Switchboard on one first.")
                            .text_size(px(12.5))
                            .text_color(t.bad),
                    );
                }
                if f.agent == Agent::Codex {
                    let mut seg = ui::seg_box(t);
                    for how in [How::Plan, How::Device, How::Key] {
                        seg = seg.child(
                            ui::seg_btn(t, SharedString::from(format!("add-how-{}", how.label())), f.how == how, false)
                                .child(how.label())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(f) = this.add.as_mut() {
                                        f.how = how;
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                    let hint = match f.how {
                        How::Plan => "Codex's own sign-in opens in a terminal tab and finishes in your browser.",
                        How::Device => "Codex shows a code to enter on another device. Good for a computer far away.",
                        How::Key => "The key goes into that computer's keychain and nowhere else.",
                    };
                    body = body
                        .child(field_lbl(t, "Sign in with"))
                        .child(seg)
                        .child(ui::wrap(hint).text_size(px(12.)).line_height(relative(1.4)).text_color(t.faint));
                }
                if f.agent == Agent::Silk {
                    body = body.child(
                        ui::wrap(
                            "Claude Code runs on Silk Compute's models and pays from its credit. Paste the API key \
                             from your Silk Compute account in the next step.",
                        )
                        .text_size(px(12.))
                        .line_height(relative(1.4))
                        .text_color(t.faint),
                    );
                }
                // a preview of the row it makes
                let preview = Account {
                    name: if typed.is_empty() { "Work".into() } else { typed.clone() },
                    color: Color::Named(f.color),
                    agent: f.agent,
                    ..blank("new")
                };
                body = body.child(
                    div()
                        .mt(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .text_size(px(12.5))
                        .text_color(t.dim)
                        .child(au::acct_mark(t, &preview, 22.))
                        .child(format!("{} on {}", preview.name, f.agent.name())),
                );
                let busy = self.app.read(cx).acct_busy > 0;
                let can = !typed.is_empty() && !taken && !machines.is_empty() && !busy;
                if let Some(e) = self.app.read(cx).acct_err.clone() {
                    body = body.child(ui::wrap(e).text_size(px(12.5)).text_color(t.bad));
                }
                foot = foot
                    .child(ui::link(t, "add-back", "Back").text_size(px(12.5)).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(f) = this.add.as_mut() {
                                f.step = Step::Agent;
                            }
                            cx.notify();
                        },
                    )))
                    .child(ui::spacer())
                    .child(cancel_btn(t, cx))
                    .child(
                        ui::primary_btn(t, "add-go", 30.)
                            .when(!can, |d| d.opacity(0.5).cursor_default())
                            .when(busy, |d| d.child(ui::spinner("add-spin", 12., t.on_accent)))
                            .child(if f.how == How::Key { "Add" } else { "Add and sign in" })
                            .when(can, |d| {
                                d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add_account(window, cx)))
                            }),
                    );
            }
            Step::Key => {
                let (on, _, name) = f.key_for.clone().unwrap_or_default();
                let typed = f.key.as_ref().is_some_and(|k| !k.read(cx).value().trim().is_empty());
                let busy = self.app.read(cx).acct_busy > 0;
                let labels: Vec<String> = on.iter().map(|m| m.1.clone()).filter(|l| !l.is_empty()).collect();
                let where_to = match labels.as_slice() {
                    [] | [_] if on.len() <= 1 => "that computer's keychain".to_string(),
                    [] => "the keychain of each computer it's on".to_string(),
                    [l] => format!("the keychain on {l}"),
                    [rest @ .., last] => format!("the keychain on {} and {last}", rest.join(", ")),
                };
                body = body
                    .child(
                        ui::wrap(format!("Paste {name}'s API key. It goes into {where_to} and nowhere else."))
                            .text_size(px(13.))
                            .line_height(relative(1.45))
                            .text_color(t.dim),
                    )
                    .child(
                        div()
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .shadow(vec![Theme::ring(t.line2)])
                            .bg(t.panel)
                            .flex()
                            .items_center()
                            .text_size(px(13.5))
                            .children(f.key.as_ref().map(gpui_base::Input::new)),
                    );
                if let Some(e) = self.app.read(cx).acct_err.clone() {
                    body = body.child(ui::wrap(e).text_size(px(12.5)).text_color(t.bad));
                }
                let can = typed && !busy;
                foot = foot.child(ui::spacer()).child(cancel_btn(t, cx)).child(
                    ui::primary_btn(t, "key-save", 30.)
                        .when(!can, |d| d.opacity(0.5).cursor_default())
                        .when(busy, |d| d.child(ui::spinner("key-spin", 12., t.on_accent)))
                        .child("Save key")
                        .when(can, |d| d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_key(cx)))),
                );
            }
            Step::SignIn => {
                let of = f.signing.as_ref();
                let si = of.and_then(|(m, a)| self.app.read(cx).sign_in_of(m, a)).cloned();
                let name = si.as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "Work".into());
                let agent = si.as_ref().map(|s| s.agent).unwrap_or(f.agent);
                match si.map(|s| s.state).unwrap_or(SignInState::Waiting) {
                    SignInState::Waiting => {
                        body = body
                            .child(
                                div()
                                    .mt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(ui::spinner("signin-spin", 18., t.accent))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink)
                                            .child(format!("Waiting for {} to say it's signed in", agent.name())),
                                    ),
                            )
                            .child(
                                ui::wrap(format!(
                                    "{}'s own sign-in is open in a terminal tab in the main window. Finish it there and this updates by itself.",
                                    agent.name()
                                ))
                                .text_size(px(12.5))
                                .line_height(relative(1.45))
                                .text_color(t.dim),
                            );
                        foot = foot.child(ui::spacer()).child(
                            ui::line_btn(t, "signin-later", 30.).px(px(12.)).child("Finish later").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.add = None;
                                    cx.notify();
                                }),
                            ),
                        );
                    }
                    SignInState::Done => {
                        body = body.child(
                            div()
                                .mt(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(ui::icon("check", 18., t.warm))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink)
                                        .child(format!("{name} is signed in")),
                                ),
                        );
                        foot = foot.child(ui::spacer()).child(
                            ui::primary_btn(t, "signin-done", 30.).child("Done").on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    this.add = None;
                                    cx.notify();
                                },
                            )),
                        );
                    }
                    SignInState::Failed(why) => {
                        body = body
                            .child(
                                div()
                                    .mt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(ui::icon("warn", 18., t.bad))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink)
                                            .child(why),
                                    ),
                            )
                            .child(
                                ui::wrap(format!(
                                    "{name} was added. Sign in to it from here or from its row any time."
                                ))
                                .text_size(px(12.5))
                                .text_color(t.dim),
                            );
                        foot = foot.child(ui::spacer()).child(cancel_btn(t, cx)).child(
                            ui::primary_btn(t, "signin-again", 30.).child("Try again").on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    let of = this.add.as_ref().and_then(|f| f.signing.as_ref());
                                    let si = of.and_then(|(m, a)| this.app.read(cx).sign_in_of(m, a)).cloned();
                                    let Some(si) = si else { return };
                                    let a = this
                                        .app
                                        .read(cx)
                                        .accounts()
                                        .into_iter()
                                        .find(|a| a.id == si.account)
                                        .unwrap_or_else(|| Account { name: si.name.clone(), ..blank(&si.account) });
                                    this.app.update(cx, |s, cx| s.start_sign_in(si.machine.clone(), &a, si.method, cx));
                                },
                            )),
                        );
                    }
                }
            }
        }
        let _ = window;
        let card = div().id("add-card").flex().flex_col().child(head).child(body).child(foot);
        self.scrim(t, card, cx)
    }

    fn remove_sheet(&self, t: &Theme, a: &Account, delete: bool, cx: &Context<Self>) -> AnyElement {
        let busy = self.app.read(cx).acct_busy > 0;
        let err = self.app.read(cx).acct_err.clone();
        let acct = a.clone();
        let check = div()
            .id("rm-delete")
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(t.ink2)
            .child(
                div()
                    .size(px(16.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(delete, |d| d.bg(t.bad))
                    .when(!delete, |d| d.shadow(vec![Theme::ring(t.line2)]))
                    .when(delete, |d| d.child(ui::icon("check", 11., gpui::white()))),
            )
            .child("Also delete the account folder")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(r) = this.remove.as_mut() {
                    r.1 = !r.1;
                }
                cx.notify();
            }));
        let bad = t.bad;
        let card = div()
            .id("rm-card")
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(22.))
                    .pt(px(20.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(au::acct_mark(t, a, 26.))
                            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(t.ink).child(format!("Remove {}?", a.name))),
                    )
                    .child(
                        ui::wrap(format!(
                            "Switchboard stops using it on every computer. Its chats stay in its folder unless you delete that too.{}",
                            if a.running > 0 { " Stop its running chats first." } else { "" }
                        ))
                        .text_size(px(13.))
                        .line_height(relative(1.45))
                        .text_color(t.dim),
                    )
                    .child(check)
                    .children(err.map(|e| ui::wrap(e).text_size(px(12.5)).text_color(t.bad))),
            )
            .child(
                div()
                    .px(px(22.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(t.line)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::spacer())
                    .child(cancel_btn(t, cx))
                    .child(
                        ui::primary_btn(t, "rm-go", 30.)
                            .bg(bad)
                            .hover(move |s| s.bg(bad.alpha(0.9)))
                            .text_color(gpui::white())
                            .when(busy, |d| d.child(ui::spinner("rm-spin", 12., gpui::white())))
                            .child("Remove")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                // One remove at a time: a second click would send it again and fail after it worked.
                                if this.app.read(cx).acct_busy > 0 {
                                    return;
                                }
                                let machines: Vec<String> = acct.machines.iter().map(|m| m.machine.clone()).collect();
                                let id = acct.id.clone();
                                // The sheet closes once every computer has answered, and stays with the error if one failed.
                                let left = std::rc::Rc::new(std::cell::Cell::new(machines.len()));
                                let failed = std::rc::Rc::new(std::cell::Cell::new(false));
                                for m in machines {
                                    let body = serde_json::json!({"op": "remove", "machine": m, "account": id, "delete": delete});
                                    let me = cx.entity().downgrade();
                                    let id2 = id.clone();
                                    let (left, failed) = (left.clone(), failed.clone());
                                    this.app.update(cx, |s, cx| {
                                        s.account_op(body, cx, move |res, cx| {
                                            if res.is_err() {
                                                failed.set(true);
                                            }
                                            left.set(left.get().saturating_sub(1));
                                            if left.get() > 0 || failed.get() {
                                                return;
                                            }
                                            let _ = me.update(cx, |v, cx| {
                                                v.remove = None;
                                                if v.sel.as_deref() == Some(id2.as_str()) {
                                                    v.sel = None;
                                                }
                                                cx.notify();
                                            });
                                        })
                                    });
                                }
                            })),
                    ),
            );
        self.scrim(t, card, cx)
    }
}

fn field_lbl(t: &Theme, text: &'static str) -> gpui::Div {
    div().mt(px(2.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.dim).child(text)
}

fn cancel_btn(t: &Theme, cx: &Context<AccountsView>) -> gpui::Stateful<gpui::Div> {
    ui::line_btn(t, "acct-cancel", 30.)
        .px(px(12.))
        .child("Cancel")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use sb_core::accounts::OnMachine;

    fn account(id: &str) -> Account {
        let on = OnMachine { machine: "studio".into(), label: "Studio".into(), state: State::NoKey, folders: vec![] };
        Account { machines: vec![on], api_key: true, state: State::NoKey, ..blank(id) }
    }

    fn typed(v: &AccountsView, cx: &App) -> Option<String> {
        v.add.as_ref().and_then(|f| f.key.as_ref()).map(|k| k.read(cx).value().to_string())
    }

    fn paste(v: &AccountsView, text: &str, window: &mut Window, cx: &mut Context<AccountsView>) {
        let field = v.add.as_ref().and_then(|f| f.key.clone()).expect("the key step is open");
        field.update(cx, |k, cx| k.set_value(text.to_string(), window, cx));
    }

    #[gpui::test]
    fn a_key_pasted_for_one_account_never_shows_for_another(cx: &mut TestAppContext) {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(AccountsView::new);
        w.update(cx, |v, window, cx| {
            v.ask_key(&account("work"), window, cx);
            paste(v, "pasted for work", window, cx);
            v.cancel(cx);
            assert_eq!(typed(v, cx), None);
            v.ask_key(&account("personal"), window, cx);
            assert_eq!(typed(v, cx).as_deref(), Some(""));

            // straight to another account, with no Cancel between
            paste(v, "pasted for personal", window, cx);
            v.ask_key(&account("work"), window, cx);
            assert_eq!(typed(v, cx).as_deref(), Some(""));

            // the window is asked to show another account
            paste(v, "pasted for work", window, cx);
            v.focus(Some("work".into()), None, window, cx);
            assert_eq!(typed(v, cx).as_deref(), Some("pasted for work"), "the same account: it stays");
            v.focus(Some("personal".into()), None, window, cx);
            assert_eq!(typed(v, cx), None);

            // Add account starts over
            v.ask_key(&account("work"), window, cx);
            paste(v, "pasted for work", window, cx);
            v.start_add(window, cx);
            assert_eq!(typed(v, cx), None);
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_key_that_was_not_saved_stays_for_another_try(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(AccountsView::new);
        w.update(cx, |v, window, cx| {
            v.ask_key(&account("work"), window, cx);
            paste(v, "pasted for work", window, cx);
            v.save_key(cx);
        })
        .unwrap();
        // there is no server in a test, so the save fails
        cx.run_until_parked();
        assert!(app.read_with(cx, |s, _| s.acct_err.is_some() && s.acct_busy == 0));
        w.update(cx, |v, _, cx| assert_eq!(typed(v, cx).as_deref(), Some("pasted for work"))).unwrap();
    }
}
