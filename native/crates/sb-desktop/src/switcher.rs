//! The New sheet's account switcher: one button that says which account and model the chat starts on ("Work, Opus
//! 5.5"), and a two-pane menu under it. Accounts on the left, grouped by agent, each with its week; the model and
//! effort for the picked account on the right. A folder tied to an account opens on it, with a lock and a line
//! saying a different pick is for this chat only. With only the default account the sheet keeps its plain Model
//! menu.

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::accounts::{self as ac, Account, Agent};
use sb_core::flags;
use sb_core::setup::{CodexThere, codex_there};

use super::NewSheet;
use crate::acct_ui as au;
use crate::modelcard::with_card;
use crate::theme::Theme;
use crate::ui;

const ID: &str = "nw-acct";

/// Codex's reasoning efforts, as the switcher offers them ("" is the account's own default).
/// Only a stand-in until the account's Codex lists its models with their levels.
const CODEX_EFFORTS: [(&str, &str); 5] =
    [("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high")];

impl NewSheet {
    fn all_accounts(&self, cx: &App) -> Vec<Account> {
        self.app.read(cx).accounts()
    }

    /// The picked folder as a full path, for matching it against the folders accounts are tied to.
    fn folder_path(&self, cx: &App) -> Option<String> {
        if self.is_auto() {
            return None;
        }
        let (f, _) = self.target(cx)?;
        let root = self.root.clone()?;
        Some(if f.is_empty() {
            root
        } else if sb_core::places::is_outside(&f) {
            f
        } else {
            format!("{}/{f}", root.trim_end_matches('/'))
        })
    }

    /// The account the folder is tied to, if any.
    fn tied_account(&self, accts: &[Account], cx: &App) -> Option<String> {
        let path = self.folder_path(cx)?;
        ac::tied(accts, &path).map(|a| a.id.clone())
    }

    /// The account the chat starts on: the one picked here while it is still listed, else the folder's, else the
    /// default. (A pick of an account removed since gives way to the folder's tie.)
    fn shown_account(&self, accts: &[Account], cx: &App) -> Option<Account> {
        let folder = self.folder_path(cx);
        ac::start_account(accts, self.account.as_deref(), folder.as_deref()).cloned()
    }

    /// Clears a model the shown account can't take: a Claude model on an account on its own API (a tied folder or a
    /// setup can bring one), or that API's model back on a Claude plan account. Its default stands in.
    pub(super) fn fit_model(&mut self, cx: &App) {
        if self.model.is_empty() {
            return;
        }
        let accts = self.all_accounts(cx);
        if let Some(a) = self.shown_account(&accts, cx)
            && !ac::model_fits(&accts, &a, &self.model)
        {
            self.model = String::new();
        }
    }

    /// The account the chat starts on, when it is a Codex one.
    pub(super) fn codex_account(&self, cx: &App) -> Option<Account> {
        let accts = self.all_accounts(cx);
        self.shown_account(&accts, cx).filter(|a| a.agent == Agent::Codex)
    }

    /// The chat starts on Codex: on an account of it, or none is there yet and the sheet says what is missing.
    pub(super) fn on_codex(&self, cx: &App) -> bool {
        !self.agy_on(cx) && (self.codex_bare || self.codex_account(cx).is_some())
    }

    /// Codex on the computer picked. None when the chat doesn't start on Codex, or no computer is picked.
    pub(super) fn codex_here(&self, cx: &App) -> Option<CodexThere> {
        if !self.on_codex(cx) {
            return None;
        }
        let want = self.codex_account(cx).map(|a| a.id);
        let there = codex_there(self.app.read(cx).snap.machine(&self.machine)?, want.as_deref());
        // (another account is ready there: picking the computer takes it, and until then this one can't start)
        Some(match (there, want) {
            (CodexThere::Ready(id), Some(w)) if id != w => CodexThere::No(
                format!(
                    "This Codex account isn't available on {}. Choose an account on that computer or select another computer.",
                    self.label(cx)
                ),
                Some("Use that one"),
            ),
            (there, _) => there,
        })
    }

    /// With Codex picked, a computer brings its own Codex account when the one shown isn't there.
    pub(super) fn codex_fits(&mut self, cx: &mut Context<Self>) {
        if !self.on_codex(cx) {
            return;
        }
        let want = self.codex_account(cx).map(|a| a.id);
        let Some(m) = self.app.read(cx).snap.machine(&self.machine) else { return };
        if let CodexThere::Ready(id) = codex_there(m, want.as_deref())
            && Some(&id) != want.as_ref()
            && let Some(a) = self.all_accounts(cx).into_iter().find(|a| a.id == id)
        {
            self.codex_bare = false;
            self.load_codex_list(&a, cx);
            self.account = Some(id);
            cx.notify();
        }
    }

    /// What keeps a Codex chat from starting on the computer picked, with the button that sets it up there.
    pub(super) fn codex_box(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let Some(CodexThere::No(why, fix)) = self.codex_here(cx) else { return None };
        if self.offline(cx) {
            return None; // (the foot says so)
        }
        let windows = self.app.read(cx).snap.machine(&self.machine).is_some_and(|m| m.os.as_deref() == Some("windows"));
        let checking = self.app.read(cx).setup_checking(&self.machine, Agent::Codex);
        let fix = fix.map(|word| {
            ui::line_btn(t, "nw-codex-fix", 30.).child(word).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    if word == "Use that one" {
                        return this.codex_fits(cx);
                    }
                    let m = this.machine.clone();
                    cx.defer(move |cx| crate::agents_win::open(Some(Agent::Codex), Some(m), cx));
                },
            ))
        });
        let check = ui::ghost(t, "nw-codex-check", Some(if checking { "Checking" } else { "Check again" }), None)
            .when(checking, |b| b.opacity(ui::OFF))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let m = this.machine.clone();
                this.app.update(cx, |s, cx| s.setup_check(m, Agent::Codex, cx));
            }));
        let acts = div().flex().flex_wrap().items_center().gap(px(8.)).children(fix).child(check);
        Some(
            div()
                .p(px(12.))
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(t.line2)
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(ui::wrap(why).text_size(px(13.)).line_height(gpui::relative(1.45)).text_color(t.ink))
                .children((!windows).then_some(acts))
                .into_any_element(),
        )
    }

    /// The computers a chat on Codex account `a` can start on: online, with a helper that runs Codex, and the
    /// account there.
    pub(super) fn codex_machines(&self, a: &Account, cx: &App) -> Vec<String> {
        let snap = &self.app.read(cx).snap;
        snap.machines
            .iter()
            .filter(|m| codex_there(m, Some(&a.id)) == CodexThere::Ready(a.id.clone()))
            .map(|m| m.name.clone())
            .collect()
    }

    /// Codex has no Auto: with that picked, the first computer that is on, one that may get Codex before the others.
    pub(super) fn codex_first(&self, cx: &App) -> Option<String> {
        if !self.is_auto() {
            return None;
        }
        let on = || self.app.read(cx).snap.machines.iter().filter(|m| !m.is_offline());
        let may = |m: &&sb_core::Machine| !matches!(codex_there(m, None), CodexThere::No(_, None));
        on().find(may).or_else(|| on().next()).map(|m| m.name.clone())
    }

    /// Pick an account here. A Codex one moves the sheet to a computer it can run on.
    pub(super) fn pick_account(&mut self, a: &Account, cx: &mut Context<Self>) {
        // Claude's model names mean nothing on another API, and its models mean nothing on Claude's
        let was_metered = self.metered_account(cx).is_some();
        if was_metered || a.metered {
            self.model = String::new();
        }
        self.account = Some(a.id.clone());
        self.codex_bare = false;
        if a.metered && self.mode == "ultracode" {
            self.mode = "normal";
        }
        if a.agent == Agent::Codex {
            self.load_codex_list(a, cx);
            let ok = self.codex_machines(a, cx);
            if !ok.contains(&self.machine)
                && let Some(m) = ok.first().cloned().or_else(|| self.codex_first(cx))
            {
                self.set_machine(m, cx);
            }
        }
        cx.notify();
    }

    /// A Codex account's models as its Codex lists them (GET /api/models?account=, else the account row's), each
    /// with its effort levels. Empty before any machine's Codex has listed them.
    fn codex_rows(&self, a: &Account) -> Vec<sb_core::api::ApiModel> {
        if let Some((id, l)) = &self.codex_list
            && *id == a.id
        {
            return l.models.clone();
        }
        a.model_rows
            .iter()
            .map(|m| sb_core::api::ApiModel {
                id: m.id.clone(),
                label: m.label.clone().unwrap_or_default(),
                efforts: m.efforts.clone(),
                default_effort: m.default_effort.clone(),
                default: m.default,
                ..Default::default()
            })
            .collect()
    }

    /// Reads a Codex account's models from the server, in the background, when it is picked.
    pub(super) fn load_codex_list(&mut self, a: &Account, cx: &mut Context<Self>) {
        if self.codex_list.as_ref().is_some_and(|(id, _)| *id == a.id) {
            return;
        }
        let core = self.app.read(cx).core.clone();
        let id = a.id.clone();
        cx.spawn(async move |this, cx| {
            let i2 = id.clone();
            let res = cx.background_executor().spawn(async move { core.models_of(&i2) }).await;
            let _ = this.update(cx, |s, cx| {
                // (an older server answers with Claude's for an account it doesn't know)
                if let Some(l) = res.filter(|l| sb_core::handover::is_of(l, Agent::Codex)) {
                    s.codex_list = Some((id, l));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The effort menu for a Codex chat: the levels the picked model takes (else any of the account's models), as
    /// Codex lists them; a stand-in before it has.
    fn codex_efforts(&self, a: &Account) -> Vec<(String, String)> {
        let rows = self.codex_rows(a);
        let list = sb_core::api::ApiModels {
            efforts: rows.iter().flat_map(|m| m.efforts.clone()).fold(Vec::new(), |mut v, e| {
                if !v.contains(&e) {
                    v.push(e);
                }
                v
            }),
            models: rows,
            agent: None,
            more: Vec::new(),
        };
        sb_core::actions::effort_choices(Some(&list), &self.codex_model, &CODEX_EFFORTS, false)
    }

    /// Codex models to offer: Codex's own default, then what its Codex lists (or, before it has, the ones its chats
    /// here have run on).
    fn codex_models(&self, cx: &App) -> Vec<(String, String)> {
        if let Some(a) = self.codex_account(cx) {
            let rows = self.codex_rows(&a);
            if !rows.is_empty() {
                return rows
                    .into_iter()
                    .map(|m| {
                        let l = if m.label.is_empty() { m.id.clone() } else { m.label.clone() };
                        (m.id, l)
                    })
                    .collect();
            }
        }
        let mut out: Vec<String> = Vec::new();
        for s in self.app.read(cx).snap.sessions() {
            if s.is_codex()
                && let Some(m) = s.flags.model.clone().filter(|m| !m.is_empty())
                && !out.contains(&m)
            {
                out.push(m);
            }
        }
        if !self.codex_model.is_empty() && !out.contains(&self.codex_model) {
            out.push(self.codex_model.clone());
        }
        out.sort();
        out.truncate(6);
        out.into_iter().map(|m| (m.clone(), m)).collect()
    }

    /// Screenshots: the switcher open, on `folder` when given (a tied one shows the lock), or with account `@id`
    /// picked.
    pub fn shot_switcher(&mut self, folder: &str, cx: &mut Context<Self>) {
        if let Some(id) = folder.strip_prefix('@') {
            if let Some(a) = self.all_accounts(cx).into_iter().find(|a| a.id == id) {
                self.pick_account(&a, cx);
            }
        } else if !folder.is_empty() {
            self.folder = folder.to_string();
        }
        self.drop.toggle(ID);
        cx.notify();
    }

    /// What Start sends: only an account picked here (the server ties folders to accounts by itself).
    pub(super) fn account_to_send(&self, cx: &App) -> Option<String> {
        let accts = self.all_accounts(cx);
        // With more than one account the start always names the one shown (the server checks a model against it).
        if accts.len() > 1 {
            return self.shown_account(&accts, cx).map(|a| a.id);
        }
        let id = self.account.clone()?;
        accts.iter().any(|a| a.id == id).then_some(id)
    }

    /// The account the chat starts on, when it pays by credit on its own API (Silk Compute): its models replace
    /// Claude's.
    pub(super) fn metered_account(&self, cx: &App) -> Option<Account> {
        let accts = self.all_accounts(cx);
        self.shown_account(&accts, cx).filter(|a| a.metered)
    }

    /// The switcher in place of the Model menu, or None with only the default account.
    pub(super) fn switcher(
        &self,
        t: &Theme,
        menu: &[sb_core::actions::ModelChoice],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let accts = self.all_accounts(cx);
        if accts.len() < 2 {
            return None;
        }
        let shown = self.shown_account(&accts, cx)?;
        let tied = self.tied_account(&accts, cx);
        let lock = tied.as_deref() == Some(shown.id.as_str());
        let open = self.drop.is_open(ID);
        let locked_model = self.locked().then_some(sb_core::actions::ULTRA_MODEL);
        let model = if shown.agent == Agent::Codex {
            if self.codex_model.is_empty() { "Default".to_string() } else { self.codex_model.clone() }
        } else if shown.metered {
            // the API's own label, else the id as given
            shown
                .models
                .iter()
                .find(|m| m.0 == self.model)
                .map(|m| m.1.clone())
                .unwrap_or_else(|| if self.model.is_empty() { "Default".into() } else { self.model.clone() })
        } else {
            sb_core::actions::model_menu_name(menu, locked_model.unwrap_or(&self.model))
        };
        let accent = t.accent;
        let trigger = ui::focusable(div().id(ID), t)
            .h(px(32.))
            .pl(px(7.))
            .pr(px(10.))
            .max_w(px(360.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(ui::R_CTRL))
            .bg(if open { t.press } else { t.panel })
            .shadow(vec![if open {
                gpui::BoxShadow { spread_radius: px(2.), ..Theme::ring(accent) }
            } else {
                Theme::ring(t.line2)
            }])
            .cursor_pointer()
            .hover({
                let h = t.hover;
                move |s| s.bg(h)
            })
            .child(au::acct_mark(t, &shown, 18.))
            .child(
                ui::line(format!("{}, {model}", shown.name))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink),
            )
            .when(lock, |d| d.child(ui::icon("lock", 12., t.dim)))
            .child(ui::icon("down", 11., t.faint))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.drop.toggle(ID);
                cx.notify();
            }));
        let pop = open.then(|| self.switch_menu(t, &accts, &shown, tied.as_deref(), menu, cx));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().relative().flex_none().child(trigger).children(pop))
                .when_some(tied.as_ref().filter(|id| self.account.as_ref().is_some_and(|a| a != *id)), |d, id| {
                    let name = accts.iter().find(|a| a.id == *id).map(|a| a.name.clone()).unwrap_or_default();
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(t.dim)
                            .child(format!("This folder opens on {name}. {} is for this chat only.", shown.name)),
                    )
                })
                .into_any_element(),
        )
    }

    fn switch_menu(
        &self,
        t: &Theme,
        accts: &[Account],
        shown: &Account,
        tied: Option<&str>,
        menu: &[sb_core::actions::ModelChoice],
        cx: &Context<Self>,
    ) -> AnyElement {
        let now = crate::state::AppState::now();
        // Left: the accounts, grouped by agent.
        let mut left = div().flex_1().min_w_0().p(px(6.)).flex().flex_col();
        for agent in Agent::SHOWN {
            let group: Vec<&Account> = accts.iter().filter(|a| a.agent == agent).collect();
            if group.is_empty() {
                continue;
            }
            left = left.child(
                div()
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(au::outline_mark(t, agent, 13., t.dim))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.dim)
                            .child(agent.name()),
                    ),
            );
            for a in group {
                left = left.child(self.switch_row(t, a, a.id == shown.id, tied == Some(a.id.as_str()), now, cx));
            }
        }
        // An agent with no account here yet: one quiet row that adds one (never a greyed list of what is missing).
        for agent in Agent::SHOWN.into_iter().filter(|g| *g != Agent::Claude) {
            if accts.iter().any(|a| a.agent == agent) {
                continue;
            }
            let hover = t.hover;
            left = left.child(
                div()
                    .id(SharedString::from(format!("sw-add-{}", agent.name())))
                    .h(px(34.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_size(px(12.5))
                    .text_color(t.ink2)
                    .child(div().flex_none().w(px(24.)).flex().justify_center().child(ui::icon("plus", 13., t.dim)))
                    .child(format!("Add a {} account", if agent == Agent::Codex { "Codex" } else { agent.name() }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.drop.close();
                        cx.notify();
                        cx.defer(move |cx| {
                            crate::accounts::open_with(None, Some(crate::accounts::Show::Add(1, agent)), cx)
                        });
                    })),
            );
        }
        // Right: model and effort for the picked account.
        let codex = shown.agent == Agent::Codex;
        let locked = self.locked() && !codex;
        let mut models = div().flex().flex_col();
        if codex {
            let codex_about: Vec<(String, sb_core::api::ApiModelAbout)> =
                self.codex_rows(shown).into_iter().filter_map(|m| Some((m.id, m.about?))).collect();
            for (m, label) in std::iter::once((String::new(), "Default".to_string())).chain(self.codex_models(cx)) {
                let on = self.codex_model == m;
                let (id, name) = (format!("sw-cm-{m}"), label.clone());
                let about = codex_about.iter().find(|x| x.0 == m).map(|x| &x.1);
                let row = pane_item(t, id.clone(), label, on, false).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.codex_model = m.clone();
                        cx.notify();
                    },
                ));
                models = models.child(with_card(row, SharedString::from(id + "-card"), &name, Agent::Codex, about));
            }
        }
        let metered = shown.metered && !codex;
        if metered {
            // One without a maker's icon keeps its room beside those that have one, so the names stay in line.
            let makers = shown.models.iter().any(|m| crate::provider_icons::maker(&m.0, t.dark, 14.).is_some());
            let list = std::iter::once((String::new(), "Default".to_string())).chain(shown.models.iter().cloned());
            for (id, label) in list.take(9) {
                let on = self.model == id;
                let icon = crate::provider_icons::maker(&id, t.dark, 14.).map(|d| d.into_any_element());
                let icon = icon.or_else(|| makers.then(|| div().flex_none().size(px(14.)).into_any_element()));
                models = models.child(pane_row(t, format!("sw-am-{id}"), icon, label, on, false).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.model = id.clone();
                        cx.notify();
                    }),
                ));
            }
        }
        for c in menu.iter().filter(|c| !c.more && !codex && !metered) {
            let on = if locked { c.id == sb_core::actions::ULTRA_MODEL } else { c.id == self.model };
            let id = c.id.clone();
            let row = pane_item(t, format!("sw-m-{}", c.id), c.name.clone(), on, locked && !on).when(!locked, |d| {
                d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.model = id.clone();
                    cx.notify();
                }))
            });
            let card = SharedString::from(format!("sw-m-{}-card", c.id));
            models = models.child(with_card(row, card, &c.name, Agent::Claude, c.about.as_ref()));
        }
        let eff_locked = flags::effort_locked(self.mode) && !codex;
        let mut efforts = div().flex().flex_col();
        for (v, label) in self.codex_efforts(shown).into_iter().filter(|_| codex) {
            let on = self.codex_effort == v;
            efforts = efforts.child(pane_item(t, format!("sw-ce-{v}"), label, on, false).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.codex_effort = v.clone();
                    cx.notify();
                },
            )));
        }
        for (v, label) in self.effort_menu(cx).into_iter().filter(|_| !codex) {
            let on = self.opt.effort == v;
            efforts =
                efforts.child(pane_item(t, format!("sw-e-{v}"), label, on, eff_locked && !on).when(!eff_locked, |d| {
                    d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.opt.effort = v.clone();
                        this.touched = true;
                        cx.notify();
                    }))
                }));
        }
        let right = div()
            .flex_none()
            .w(px(200.))
            .p(px(6.))
            .border_l_1()
            .border_color(t.line)
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(pane_head(t, format!("Model for {}", shown.name)))
            .children(shown.models_note.clone().map(|n| {
                ui::wrap(n).px(px(8.)).pb(px(4.)).text_size(px(11.5)).line_height(relative(1.35)).text_color(t.dim)
            }))
            .child(models)
            .child(pane_head(t, "Effort".into()))
            .child(efforts)
            .child(
                ui::wrap("Model and effort never change the account.")
                    .px(px(8.))
                    .pt(px(8.))
                    .text_size(px(11.5))
                    .line_height(relative(1.35))
                    .text_color(t.faint),
            );
        let banner = tied.and_then(|id| accts.iter().find(|a| a.id == id)).map(|a| {
            let folder = self.folder_path(cx).map(|f| sb_core::fmt::last_seg(&f)).unwrap_or_default();
            div()
                .px(px(14.))
                .py(px(9.))
                .border_b_1()
                .border_color(t.line)
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(t.ink2)
                .child(ui::icon("lock", 12., t.dim))
                .child(ui::wrap(format!(
                    "{folder} always opens on {}. Another account here is for this chat only.",
                    a.name
                )))
        });
        let panel = div()
            .id("nw-acct-menu")
            .w(px(580.))
            .rounded(px(ui::R_POP))
            .bg(t.panel2)
            .shadow({
                let mut s = t.drop();
                s.push(Theme::ring(t.line2));
                s
            })
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                this.drop.close_out();
                cx.notify();
            }))
            .flex()
            .flex_col()
            .children(banner)
            .child(div().flex().items_start().child(left).child(right));
        let panel = if au::reduce_motion() {
            panel.into_any_element()
        } else {
            use gpui::AnimationExt;
            panel
                .with_animation(
                    "nw-acct-in",
                    gpui::Animation::new(std::time::Duration::from_millis(240)).with_easing(au::ease),
                    |d, k| d.opacity(k).mt(px(-6. * (1. - k))),
                )
                .into_any_element()
        };
        div()
            .absolute()
            .top_full()
            .left_0()
            .child(
                gpui::deferred(
                    gpui::anchored()
                        .offset(gpui::point(px(0.), px(6.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(panel),
                )
                .with_priority(1),
            )
            .into_any_element()
    }

    fn switch_row(&self, t: &Theme, a: &Account, on: bool, tied: bool, now: f64, cx: &Context<Self>) -> AnyElement {
        // Claude Code and Codex start chats here; the other agents come with their own support.
        let why_not = match a.agent {
            // (Silk Compute is a Claude Code account on Silk's API)
            Agent::Claude | Agent::Silk => None,
            // (picked where it can't start, the sheet says why and what helps)
            Agent::Codex => None,
            _ => Some("Coming soon".to_string()),
        };
        let usable = (a.state.ok() || a.agent == Agent::Codex) && why_not.is_none();
        let acct = a.clone();
        let (hover, sel) = (t.hover, t.accent.alpha(if t.dark { 0.14 } else { 0.10 }));
        let week = a.main().filter(|w| !w.absent && w.pct.is_some());
        let sub = match (why_not, a.state_line(), a.limit_words(now)) {
            (Some(w), _, _) => w,
            (None, Some(l), _) => l,
            (None, None, Some(l)) => l,
            (None, None, None) if a.metered => a.balance.clone().unwrap_or_else(|| a.plan_short()),
            (None, None, None) => a.plan_short(),
        };
        let bad = a.state.alarm() || a.limit(now).is_some();
        let row = div()
            .id(SharedString::from(format!("sw-{}", a.id)))
            .min_h(px(44.))
            .px(px(8.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(ui::R_ITEM))
            .when(on, |d| d.bg(sel))
            .when(!usable, |d| d.opacity(0.5))
            .child(au::acct_mark(t, a, 24.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                ui::line(a.name.clone())
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .when(tied, |d| d.child(ui::icon("lock", 11., t.dim))),
                    )
                    .child(ui::line(sub).text_size(px(11.5)).text_color(if bad { t.bad } else { t.dim })),
            )
            .children(week.map(|w| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(div().w(px(84.)).child(au::win_meter(t, format!("sw-{}", a.id), 0, 0, w, 5.)))
                    .child(div().w(px(34.)).flex().justify_end().child(au::value(t, w.value(), w.tone(), 11.5)))
            }))
            .child(div().flex_none().w(px(14.)).when(on, |d| d.child(ui::icon("check", 13., t.accent))));
        if !usable {
            return row.into_any_element();
        }
        ui::focusable(row, t)
            .cursor_pointer()
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_account(&acct, cx)))
            .into_any_element()
    }
}

fn pane_head(t: &Theme, text: String) -> impl IntoElement {
    div()
        .px(px(8.))
        .pt(px(8.))
        .pb(px(4.))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.dim)
        .child(text)
}

fn pane_item(t: &Theme, id: String, label: String, on: bool, off: bool) -> gpui::Stateful<gpui::Div> {
    pane_row(t, id, None, label, on, off)
}

fn pane_row(
    t: &Theme,
    id: String,
    icon: Option<AnyElement>,
    label: String,
    on: bool,
    off: bool,
) -> gpui::Stateful<gpui::Div> {
    let hover = t.hover;
    div()
        .id(SharedString::from(id))
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(ui::R_ITEM))
        .text_size(px(12.5))
        .text_color(if off {
            t.faint
        } else if on {
            t.ink
        } else {
            t.ink2
        })
        .when(on, |d| d.font_weight(FontWeight::SEMIBOLD))
        .when(!off, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
        .children(icon)
        .child(ui::line(label).flex_1())
        .child(div().flex_none().w(px(13.)).when(on, |d| d.child(ui::icon("check", 12., t.accent))))
}
