//! The New sheet's account switcher: one button that says which account and model the chat starts on ("Work, Opus
//! 5.5"), and a two-pane menu under it. Accounts on the left, grouped by agent, each with its week; the model and
//! effort for the picked account on the right. A folder tied to an account opens on it, with a lock and a line
//! saying a different pick is for this chat only.

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, canvas, div, prelude::*, px, relative,
};
use sb_core::accounts::{self as ac, Account, Agent};
use sb_core::flags;
use sb_core::setup::{CodexThere, codex_there};

use super::NewSheet;
use crate::acct_ui as au;
use crate::modelcard::with_card;
use crate::modelswitch::{effort_buttons, model_button};
use crate::theme::Theme;
use crate::ui;

const ID: &str = "nw-acct";
const MENU_GAP: f32 = 6.;
const MENU_MARGIN: f32 = 12.;
const MENU_MAX_H: f32 = 460.;
const BANNER_H: f32 = 52.;
const RIGHT_CHROME_H: f32 = 104.;
const RIGHT_NOTE_H: f32 = 34.;

/// Vertical room for the account menu below its trigger button: `(panel_max, left_max, models_max)`.
/// Keeps `MENU_GAP` under the button and `MENU_MARGIN` above the window's bottom edge so the menu
/// scrolls inside instead of jumping up over the button.
fn menu_room(win_h: f32, bottom: f32, has_banner: bool, has_note: bool) -> (f32, f32, f32) {
    let panel = if win_h > 0. && bottom > 0. {
        (win_h - bottom - MENU_GAP - MENU_MARGIN).clamp(40., MENU_MAX_H)
    } else {
        MENU_MAX_H
    };
    let banner = if has_banner { BANNER_H } else { 0. };
    let body = (panel - banner).max(64.);
    let left = body.min(404.);
    let right_chrome = RIGHT_CHROME_H + if has_note { RIGHT_NOTE_H } else { 0. };
    let models = (body - right_chrome).clamp(40., 344.);
    (panel, left, models)
}

impl NewSheet {
    pub(super) fn all_accounts(&self, cx: &App) -> Vec<Account> {
        let app = self.app.read(cx);
        let mut accounts = app.accounts();
        if self.is_auto() {
            for a in accounts.iter_mut().filter(|a| a.agent == Agent::Codex) {
                a.model_rows.clear();
                a.models.clear();
            }
        } else if let Some(machine) = app.snap.machine(&self.machine) {
            // The fleet list merges equal account IDs. A folder tie belongs to just one computer.
            for a in &mut accounts {
                a.folders = a.folders_on(&self.machine);
            }
            for a in accounts.iter_mut().filter(|a| a.agent == Agent::Codex || a.metered) {
                a.model_rows = machine
                    .accounts
                    .iter()
                    .find(|row| row.id == a.id)
                    .map(|row| row.models.clone())
                    .unwrap_or_default();
                a.models = a
                    .model_rows
                    .iter()
                    .map(|m| (m.id.clone(), m.label.clone().unwrap_or_else(|| m.id.clone())))
                    .collect();
            }
        }
        accounts
    }

    /// The picked folder as a full path, for matching it against the folders accounts are tied to.
    fn folder_path(&self, cx: &App) -> Option<String> {
        if self.is_auto() {
            return None;
        }
        let (f, _) = self.target(cx)?;
        let root = self.root.clone()?;
        let path = if f.is_empty() {
            root.clone()
        } else if sb_core::places::is_outside(&f) {
            f
        } else {
            format!("{}/{f}", root.trim_end_matches('/'))
        };
        let home_work = self
            .app
            .read(cx)
            .snap
            .machines
            .iter()
            .find(|m| m.name == self.machine)
            .and_then(|m| m.home_work.as_deref());
        Some(ac::effective_folder(&path, home_work, Some(&root)))
    }

    /// The account the folder is tied to, if any.
    fn tied_account(&self, accts: &[Account], cx: &App) -> Option<String> {
        let path = self.folder_path(cx)?;
        ac::tied(accts, &path).map(|a| a.id.clone())
    }

    /// The account the chat starts on: the one picked here while it is still listed, else the folder's, else the
    /// default. (A pick of an account removed since gives way to the folder's tie.)
    pub(super) fn shown_account(&self, accts: &[Account], cx: &App) -> Option<Account> {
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
        self.extra.is_none() && !self.agy_on(cx) && (self.codex_bare || self.codex_account(cx).is_some())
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
                .child(
                    ui::wrap(why).text_size(crate::ui::font(13.)).line_height(gpui::relative(1.45)).text_color(t.ink),
                )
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

    /// The first computer that could install Codex.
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
        self.extra = None;
        // Claude's model names mean nothing on another API, and its models mean nothing on Claude's
        let was_metered = self.metered_account(cx).is_some();
        if was_metered || a.metered {
            self.model = String::new();
        }
        if a.agent == Agent::Codex && self.account.as_ref() != Some(&a.id) {
            self.codex_model.clear();
            self.codex_effort.clear();
        }
        self.account = Some(a.id.clone());
        self.codex_bare = false;
        if a.metered && self.mode == "ultracode" {
            self.mode = "normal";
        }
        if a.agent == Agent::Codex && !self.is_auto() {
            self.load_codex_list(a, cx);
            if self.is_auto() && self.app.read(cx).snap.auto_ready_for(Agent::Codex, Some(&a.id)) {
                self.preview(cx);
            } else {
                let ok = self.codex_machines(a, cx);
                if self.upload_batches == 0
                    && !self.has_uploads(cx)
                    && !ok.contains(&self.machine)
                    && let Some(m) = ok.first().cloned().or_else(|| self.codex_first(cx))
                {
                    self.set_machine(m, cx);
                }
            }
        } else if self.is_auto() {
            self.preview(cx);
        }
        self.scroll_model.set(true);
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
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let (i2, there) = (id.clone(), machine.clone());
            let res = cx.background_executor().spawn(async move { core.models_of_on(&i2, &there) }).await;
            let _ = this.update(cx, |s, cx| {
                if s.machine != machine {
                    return;
                }
                // (an older server answers with Claude's for an account it doesn't know)
                if let Some(l) = res.filter(|l| sb_core::handover::is_of(l, Agent::Codex)) {
                    s.codex_list = Some((id, l));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Only levels reported for this model, or for the account's default.
    fn codex_efforts(&self, a: &Account) -> Vec<(String, String)> {
        let rows = self.codex_rows(a);
        let model = rows
            .iter()
            .find(|m| if self.codex_model.is_empty() { m.default == Some(true) } else { m.id == self.codex_model });
        let list = sb_core::api::ApiModels {
            efforts: model.map(|m| m.efforts.clone()).unwrap_or_default(),
            models: rows,
            agent: None,
            more: Vec::new(),
        };
        sb_core::actions::effort_choices(Some(&list), &self.codex_model, &[], false)
    }

    pub(super) fn codex_selection_valid(&self, a: &Account) -> bool {
        (self.codex_model.is_empty() || self.codex_rows(a).iter().any(|m| m.id == self.codex_model))
            && self.codex_efforts(a).iter().any(|(id, _)| id == &self.codex_effort)
    }

    fn choose_model(&mut self, codex: bool, model: String, effort: String, cx: &mut Context<Self>) {
        if codex {
            (self.codex_model, self.codex_effort) = (model, effort);
        } else {
            self.model = model;
            if !flags::effort_locked(self.mode) {
                self.opt.effort = effort;
            }
        }
        self.touched = true;
        cx.notify();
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
        if self.drop.is_open(ID) {
            self.scroll_acct.set(true);
            self.scroll_model.set(true);
        }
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

    /// A single picker even when there is only one account.
    pub(super) fn switcher(
        &self,
        t: &Theme,
        menu: &[sb_core::actions::ModelChoice],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let account_on = self.offers("account", cx);
        let model_on = self.offers("model", cx);
        if !account_on && !model_on {
            return None;
        }
        let accts = self.all_accounts(cx);
        let shown = self.shown_account(&accts, cx)?;
        let tied = self.tied_account(&accts, cx).filter(|_| account_on);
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
        let level = if shown.agent == Agent::Codex { &self.codex_effort } else { &self.opt.effort };
        let suffix = if level.is_empty() || !self.offers("effort", cx) {
            String::new()
        } else {
            format!(" · {}", sb_core::actions::effort_word(level))
        };
        let title = if !account_on {
            format!("{model}{suffix}")
        } else if !model_on {
            shown.name.clone()
        } else {
            format!("{}, {model}{suffix}", shown.name)
        };
        let accent = t.accent;
        let (bot, win_h) = (self.switch_bottom.clone(), self.switch_win_h.clone());
        let sheet = cx.entity().downgrade();
        let trigger = ui::focusable(div().id(ID), t)
            .debug_selector(|| "start-switcher".into())
            .role(gpui::Role::Button)
            .aria_label(if account_on && model_on { format!("Account and model, {title}") } else { title.clone() })
            .aria_expanded(open)
            .relative()
            .h(crate::ui::font(32.))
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
            .child(ui::line(title).text_size(crate::ui::font(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink))
            .when(lock, |d| d.child(ui::icon("lock", 12., t.dim)))
            .child(ui::icon("down", 11., t.faint))
            .child(
                canvas(
                    move |b, window, cx| {
                        // The popup was built with the preceding frame's bounds. A resize or
                        // a moving sheet can change the room below an already open button.
                        let bottom = f32::from(b.bottom());
                        let height = f32::from(window.viewport_size().height);
                        let changed = height != win_h.get() || bottom != bot.get();
                        bot.set(bottom);
                        win_h.set(height);
                        if open && changed {
                            cx.defer(move |cx| {
                                let _ = sheet.update(cx, |s, cx| {
                                    if s.drop.is_open(ID) {
                                        s.scroll_acct.set(true);
                                        s.scroll_model.set(true);
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.drop.toggle(ID);
                if this.drop.is_open(ID) {
                    // Reveal room below the button when the sheet itself has scrolled.
                    let bottom = this.switch_bottom.get();
                    let h = this.switch_win_h.get();
                    if h > 0. && bottom > 0. {
                        let top = f32::from(this.body_scroll.bounds().top());
                        let off = this.body_scroll.offset();
                        let available = f32::from(this.body_scroll.max_offset().y + off.y).max(0.);
                        let shift = (bottom + MENU_GAP + MENU_MARGIN + 230. - h)
                            .clamp(0., (bottom - top - 44.).max(0.).min(available));
                        if shift > 0. {
                            this.body_scroll.set_offset(gpui::point(off.x, off.y - px(shift)));
                            this.switch_bottom.set(bottom - shift);
                        }
                    }
                    this.scroll_acct.set(true);
                    this.scroll_model.set(true);
                }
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
                            .text_size(crate::ui::font(12.))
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
        let has_banner = tied.and_then(|id| accts.iter().find(|a| a.id == id)).is_some();
        let (panel_max, left_max, models_max) =
            menu_room(self.switch_win_h.get(), self.switch_bottom.get(), has_banner, shown.models_note.is_some());
        // Left: the accounts, grouped by agent.
        let mut left = div()
            .id("start-accounts")
            .max_h(px(left_max))
            .overflow_y_scroll()
            .track_scroll(&self.acct_scroll)
            .flex_1()
            .min_w_0()
            .p(px(6.))
            .flex()
            .flex_col();
        let (mut left_idx, mut picked_acct) = (0usize, None);
        for agent in Agent::SHOWN {
            let group: Vec<&Account> = accts.iter().filter(|a| a.agent == agent).collect();
            if group.is_empty() {
                continue;
            }
            left = left.child(
                div()
                    .h(crate::ui::font(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(au::outline_mark(t, agent, 13., t.dim))
                    .child(
                        div()
                            .text_size(crate::ui::font(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.dim)
                            .child(agent.name()),
                    ),
            );
            left_idx += 1;
            for a in group {
                if a.id == shown.id {
                    picked_acct = Some(left_idx);
                }
                left = left.child(self.switch_row(t, a, a.id == shown.id, tied == Some(a.id.as_str()), now, cx));
                left_idx += 1;
            }
        }
        // An agent with no account here yet: one quiet row that adds one (never a greyed list of what is missing).
        for agent in Agent::SHOWN.into_iter().filter(|g| *g != Agent::Claude) {
            if accts.iter().any(|a| a.agent == agent) {
                continue;
            }
            let hover = t.hover;
            left = left.child(
                ui::focusable_flat(div().id(SharedString::from(format!("sw-add-{}", agent.name()))), t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Add a {} account", agent.name()))
                    .h(crate::ui::font(34.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(|d| d.opacity(0.8))
                    .text_size(crate::ui::font(12.5))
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
        let mut models = div()
            .id("start-models")
            .flex_shrink(1.)
            .min_h(crate::ui::font(40.))
            .max_h(px(models_max))
            .overflow_y_scroll()
            .track_scroll(&self.model_scroll)
            .flex()
            .flex_col();
        let metered = shown.metered && !codex;
        let choices: Vec<_> = if codex {
            let rows = self.codex_rows(shown);
            let mut items = vec![sb_core::actions::ModelChoice { name: "Default".into(), ..Default::default() }];
            if let Some(default) = rows.iter().find(|r| r.default == Some(true)) {
                items[0].efforts = default.efforts.clone();
            }
            let list = sb_core::api::ApiModels { models: rows, agent: Some("codex".into()), ..Default::default() };
            items.extend(sb_core::handover::listed(Agent::Codex, &list));
            items
        } else if metered {
            std::iter::once((String::new(), "Default".to_string()))
                .chain(shown.models.iter().cloned())
                .map(|(id, name)| sb_core::actions::ModelChoice { id, name, ..Default::default() })
                .collect()
        } else {
            menu.to_vec()
        };
        let (mut model_idx, mut picked_model) = (0usize, None);
        for (i, c) in choices.iter().enumerate() {
            let on = if codex {
                self.codex_model == c.id
            } else if locked {
                c.id == sb_core::actions::ULTRA_MODEL
            } else {
                c.id == self.model
            };
            if on {
                picked_model = Some(model_idx);
            }
            let id = SharedString::from(format!("start-model-{i}"));
            let model = c.id.clone();
            let row = model_button(t, id.clone(), &c.name, on, false)
                .flex_none()
                .when(locked && !on, |d| d.opacity(ui::OFF))
                .when(!locked, |d| {
                    d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.choose_model(codex, model.clone(), String::new(), cx);
                    }))
                });
            models = models.child(with_card(
                row,
                SharedString::from(format!("{id}-card")),
                &c.name,
                shown.agent,
                c.about.as_ref(),
            ));
            model_idx += 1;
            if self.offers("effort", cx) && !c.efforts.is_empty() {
                let model = c.id.clone();
                let cur = if codex { &self.codex_effort } else { &self.opt.effort };
                let buttons = effort_buttons(
                    t,
                    cx,
                    &id,
                    &c.name,
                    &c.efforts,
                    on.then_some(cur.as_str()),
                    !codex && flags::effort_locked(self.mode),
                    || None,
                    move |this, level, cx| this.choose_model(codex, model.clone(), level, cx),
                );
                models = models.child(buttons.flex_none());
                model_idx += 1;
            }
        }
        // Scroll only after both lists have laid out their children, even on the first opening.
        let account = picked_acct.filter(|_| self.scroll_acct.replace(false));
        let model = picked_model.filter(|_| self.scroll_model.replace(false));
        let acct_scroll = self.acct_scroll.clone();
        let model_scroll = self.model_scroll.clone();
        let right = div()
            .flex_none()
            .w(px(276.))
            .id("start-model-options")
            .max_h(px(left_max))
            .overflow_y_scroll()
            .p(px(6.))
            .border_l_1()
            .border_color(t.line)
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(pane_head(
                t,
                if self.offers("account", cx) { format!("Model for {}", shown.name) } else { "Model".into() },
            ))
            .children(shown.models_note.clone().map(|n| {
                ui::wrap(n)
                    .px(px(8.))
                    .pb(px(4.))
                    .text_size(crate::ui::font(11.5))
                    .line_height(relative(1.35))
                    .text_color(t.dim)
            }))
            .child(models)
            .child(
                ui::wrap(if self.offers("effort", cx) {
                    "Choose a model for default effort, or choose an effort below it."
                } else {
                    "Choose a model."
                })
                .px(px(8.))
                .pt(px(8.))
                .text_size(crate::ui::font(11.5))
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
                .text_size(crate::ui::font(12.))
                .text_color(t.ink2)
                .child(ui::icon("lock", 12., t.dim))
                .child(ui::wrap(format!(
                    "{folder} always opens on {}. Another account here is for this chat only.",
                    a.name
                )))
        });
        let panel = div()
            .id("nw-acct-menu")
            .debug_selector(|| "start-switcher-menu".into())
            .w(px(580.))
            .max_h(px(panel_max))
            .overflow_y_scroll()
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
            .child(
                div()
                    .flex()
                    .items_start()
                    .when(self.offers("account", cx), |d| d.child(left))
                    .when(self.offers("model", cx), |d| d.child(right)),
            )
            .when(account.is_some() || model.is_some(), |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, cx| {
                            if let Some(i) = account {
                                acct_scroll.scroll_to_item(i);
                            }
                            if let Some(i) = model {
                                model_scroll.scroll_to_item(i);
                            }
                            window.defer(cx, |window, _| window.refresh());
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            });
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
            .min_h(crate::ui::font(44.))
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
                                    .text_size(crate::ui::font(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .when(tied, |d| d.child(ui::icon("lock", 11., t.dim))),
                    )
                    .child(ui::line(sub).text_size(crate::ui::font(11.5)).text_color(if bad { t.bad } else { t.dim })),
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
            .role(gpui::Role::RadioButton)
            .aria_label(format!("{} account, {}", a.agent.name(), a.name))
            .aria_selected(on)
            .cursor_pointer()
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .active(|d| d.opacity(0.8))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_account(&acct, cx)))
            .into_any_element()
    }
}

fn pane_head(t: &Theme, text: String) -> impl IntoElement {
    div()
        .px(px(8.))
        .pt(px(8.))
        .pb(px(4.))
        .text_size(crate::ui::font(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.dim)
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn home_preview_and_start_follow_only_the_chosen_computers_ties(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let machines: Vec<_> = ["desk", "tower"]
            .into_iter()
            .map(|name| {
                let work = if name == "desk" { "~/Desktop/Claude" } else { "~/other" };
                serde_json::json!({"name":name,"label":name,"online":true,"sessions":[],
                "home_work":"~/Desktop/Claude","accounts":[
                    {"id":"home","name":"Home","folders":["~"]},
                    {"id":"work","name":"Work","folders":[work]}]})
            })
            .collect();
        let raw = serde_json::from_value(serde_json::json!({"machines":machines})).unwrap();
        app.update(cx, |a, _| a.snap = sb_core::model::normalize(&raw, 1.));
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, cx| {
            s.root = Some("~".into());
            for (machine, folder, pick, expected) in [
                ("desk", "", None, "work"),
                ("tower", "", None, "home"),
                ("tower", "other/src", None, "work"),
                ("desk", "other/src", None, "home"),
                ("desk", "Desktop/Claude/src", None, "work"),
                ("desk", "", Some("home"), "home"),
            ] {
                s.folder = folder.into();
                s.machine = machine.into();
                s.account = pick.map(str::to_owned);
                assert_eq!(s.shown_account(&s.all_accounts(cx), cx).unwrap().id, expected);
                assert_eq!(s.account_to_send(cx).as_deref(), Some(expected));
            }
        })
        .unwrap();
    }

    #[gpui::test]
    fn small_switcher_scrolls_both_choices_into_view_in_both_themes(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let rows: Vec<_> = (0..25)
            .map(|i| {
                serde_json::json!({
                    "id":format!("a{i}"),"name":format!("Plan {i}"),"agent":"claude","signed_in":true
                })
            })
            .collect();
        let raw = serde_json::from_value(serde_json::json!({"machines":[
            {"name":"desk","label":"Desk","online":true,"accounts":rows,"sessions":[]}
        ]}))
        .unwrap();
        app.update(cx, |a, _| a.snap = sb_core::model::normalize(&raw, 1.));
        let (sheet, v) = cx.add_window_view(|window, cx| NewSheet::new(app, None, window, cx));
        for (width, height) in [(800., 640.), (1440., 900.)] {
            v.simulate_resize(gpui::size(px(width), px(height)));
            v.run_until_parked();
            for theme in [Theme::light(), Theme::dark()] {
                let index = sheet.update_in(v, |s, _, cx| {
                    theme.install(cx);
                    s.machine = "desk".into();
                    let accounts = s.all_accounts(cx);
                    let group: Vec<_> = accounts.iter().filter(|a| a.agent == Agent::Claude).collect();
                    s.account = Some(group.last().unwrap().id.clone());
                    s.local_models = Some(sb_core::api::ApiModels {
                        models: (0..25)
                            .map(|i| sb_core::api::ApiModel { id: format!("m{i}"), ..Default::default() })
                            .collect(),
                        ..Default::default()
                    });
                    s.model = "m24".into();
                    s.acct_scroll.set_offset(Default::default());
                    s.model_scroll.set_offset(Default::default());
                    cx.notify();
                    group.len() // one heading before the first account
                });
                v.run_until_parked();
                let trigger = v.debug_bounds("start-switcher").unwrap();
                v.simulate_click(trigger.center(), Default::default());
                v.run_until_parked();
                let panel = v.debug_bounds("start-switcher-menu").unwrap();
                assert!(panel.top() >= v.debug_bounds("start-switcher").unwrap().bottom() - px(1.));
                assert!(panel.bottom() <= px(height - MENU_MARGIN + 1.));
                assert!(panel.left() >= px(0.) && panel.right() <= px(width));
                sheet.read_with(v, |s, _| {
                    for (handle, at) in [(&s.acct_scroll, index), (&s.model_scroll, 25)] {
                        let (bounds, off) = (handle.bounds(), handle.offset().y);
                        let row = handle.bounds_for_item(at).unwrap();
                        assert!(handle.max_offset().y > px(0.) && off < px(0.));
                        assert!(bounds.top() >= px(s.switch_bottom.get()));
                        assert!(bounds.bottom() <= px(height - MENU_MARGIN + 1.));
                        assert!(row.top() + off >= bounds.top() - px(1.));
                        assert!(row.bottom() + off <= bounds.bottom() + px(1.));
                    }
                });
                if height == 900. {
                    // Shrink while open. There is no second click to size the menu again.
                    v.simulate_resize(gpui::size(px(width), px(640.)));
                    v.run_until_parked();
                    let panel = v.debug_bounds("start-switcher-menu").unwrap();
                    assert!(panel.top() >= v.debug_bounds("start-switcher").unwrap().bottom() - px(1.));
                    assert!(panel.bottom() <= px(640. - MENU_MARGIN + 1.));
                    sheet.read_with(v, |s, _| {
                        for (handle, at) in [(&s.acct_scroll, index), (&s.model_scroll, 25)] {
                            let row = handle.bounds_for_item(at).unwrap();
                            assert!(row.bottom() + handle.offset().y <= handle.bounds().bottom() + px(1.));
                        }
                    });
                    v.simulate_resize(gpui::size(px(width), px(height)));
                    v.run_until_parked();
                }
                sheet.update_in(v, |s, _, cx| s.shot_switcher("", cx));
                v.run_until_parked();
            }
        }
        cx.update(|_| {});
    }

    #[test]
    fn menu_room_fits_below_trigger_with_bottom_margin() {
        // 1440x900 window with trigger button ending around y = 500: leaves 12px margin at bottom.
        let (panel, left, models) = menu_room(900., 500., false, false);
        assert_eq!(panel, 382.);
        assert!(500. + MENU_GAP + panel + MENU_MARGIN <= 900. + 0.01);
        assert!(left <= panel && models < left);

        // With a tied-folder banner, the scrollable panes shrink so the whole menu still fits below.
        let (panel_b, left_b, models_b) = menu_room(900., 500., true, true);
        assert_eq!(panel_b, panel);
        assert!(left_b < left && models_b < models);

        // Small window (height 640, trigger ending at 400): shrinks cleanly instead of snapping over the button.
        let (panel_s, left_s, models_s) = menu_room(640., 400., false, false);
        assert_eq!(panel_s, 222.);
        assert!(400. + MENU_GAP + panel_s + MENU_MARGIN <= 640. + 0.01);
        assert!(left_s <= panel_s && models_s >= 40.);

        // A minimum panel height must not push the popup back over its trigger.
        let (tiny, _, _) = menu_room(480., 420., true, true);
        assert_eq!(tiny, 42.);
        assert!(420. + MENU_GAP + tiny + MENU_MARGIN <= 480.);

        // Even when the trigger sits at the bottom edge of the window, the menu never collapses to 0px.
        let (bottom_edge, _, _) = menu_room(480., 470., true, true);
        assert_eq!(bottom_edge, 40.);

        // Before the first paint (0, 0), uses the full default cap.
        let (panel_0, left_0, models_0) = menu_room(0., 0., false, false);
        assert_eq!((panel_0, left_0, models_0), (MENU_MAX_H, 404., 344.));
    }
}
