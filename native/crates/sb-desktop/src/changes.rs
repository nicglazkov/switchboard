//! A chat's code changes (#168): the line in an open chat with its branch, how much changed, and its pull request.
//! The words, and which links may open, are sb_core::changes. The chat's computer is asked only while the chat is on
//! screen, and again when a turn of its agent ended.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FontWeight, Hsla, IntoElement, ParentElement, Render,
    Role, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use sb_core::accounts::thousands;
use sb_core::changes::{self, Changes, FEATURE, Git, Pr, Pull, RowPr, Tone};
use sb_core::{CoreError, Session};

use crate::pull_form::PullForm;
use crate::state::{AppState, open_link};
use crate::theme::Theme;
use crate::ui;

pub const H: f32 = 28.;
/// The least time between two looks, by itself: after a turn ended, and while the agent works.
const REST: Duration = Duration::from_secs(20);
const WORKING: Duration = Duration::from_secs(60);
/// And after one that went wrong, and before GitHub is asked again for a pull request that isn't there yet.
const AGAIN: Duration = Duration::from_secs(60);

/// "3 files" in the line was pressed.
pub struct OpenChanges;

impl EventEmitter<OpenChanges> for Line {}

/// Text for the chat's own box, for the person to send.
pub struct AskChat(pub String);

impl EventEmitter<AskChat> for Line {}

/// What was read about one chat.
#[derive(Default)]
struct Seen {
    list: Option<Changes>,
    /// The chat's last activity when it was asked for, and whether its agent was working then.
    active: f64,
    working: bool,
    at: Option<Instant>,
    loading: bool,
    failed: bool,
    pull: Option<Pull>,
    /// The branch and commit it was asked for.
    pull_of: Option<(String, String)>,
    pull_at: Option<Instant>,
    failures: u8,
    pulling: bool,
    /// Moves when something newer is known: a question to GitHub from before is dropped.
    pull_no: u64,
}

fn retry_after(failures: u8) -> Duration {
    AGAIN * (1 << failures.saturating_sub(1).min(4))
}

pub struct Line {
    app: Entity<AppState>,
    key: Option<String>,
    theme: Option<Theme>,
    on_screen: bool,
    seen: Seen,
    /// Moves with the chat: an answer about another one is dropped.
    epoch: u64,
    /// The form to open a pull request. It is kept when it's closed, for what was typed in it.
    form: Option<Entity<PullForm>>,
    /// The computer it was made for.
    form_on: Option<String>,
    asking: bool,
    _app: Subscription,
}

fn split(key: &str) -> Option<(String, String)> {
    key.split_once(':').map(|(m, s)| (m.to_string(), s.to_string()))
}

pub fn tone(t: &Theme, tone: Tone) -> Hsla {
    match tone {
        Tone::Good => t.warm,
        Tone::Busy => t.cold,
        Tone::Bad => t.bad,
        Tone::Plain => t.ink2,
    }
}

/// "+120 −14", each in its color.
pub fn counts(t: &Theme, add: u64, del: u64, size: f32) -> gpui::Div {
    let n = |s: String, c: Hsla| div().text_color(c).child(s);
    div()
        .flex_none()
        .flex()
        .gap(px(6.))
        .text_size(crate::ui::font(size))
        .font_features(ui::tnum())
        .whitespace_nowrap()
        .when(add > 0, |d| d.child(n(format!("+{}", thousands(add as i64)), t.warm)))
        .when(del > 0, |d| d.child(n(format!("\u{2212}{}", thousands(del as i64)), t.bad)))
}

impl Line {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Line {
        let _app = cx.observe(&app, |l, _, cx| l.look(cx));
        Line {
            app,
            key: None,
            theme: None,
            on_screen: false,
            seen: Seen::default(),
            epoch: 0,
            form: None,
            form_on: None,
            asking: false,
            _app,
        }
    }

    /// The tab draws, with this chat.
    pub fn show(&mut self, key: Option<String>, theme: Option<Theme>, cx: &mut Context<Self>) {
        self.theme = theme;
        if self.key != key {
            // (the same chat goes on under another id after /clear, in the same folder. With no chat for a moment, as
            // when the list left it out once, what was typed waits for it.)
            if key.as_deref().and_then(split).is_some_and(|k| self.form_on.as_ref() != Some(&k.0)) {
                (self.form, self.asking) = (None, false);
            }
            self.key = key;
            self.seen = Seen::default();
            self.epoch += 1;
        }
        if !std::mem::replace(&mut self.on_screen, true) || self.seen.at.is_none() {
            self.look(cx);
        }
    }

    pub fn hide(&mut self) {
        self.on_screen = false;
    }

    fn session<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        self.app.read(cx).snap.session(self.key.as_deref()?)
    }

    /// Asks the chat's computer again when there may be something new.
    fn look(&mut self, cx: &mut Context<Self>) {
        let snap = &self.app.read(cx).snap;
        let Some(s) = self.key.as_deref().and_then(|k| snap.session(k)).filter(|_| self.on_screen) else { return };
        let up = snap
            .machine(&s.machine)
            .is_some_and(|m| m.online != Some(false) && m.features.iter().any(|f| f == FEATURE));
        let (active, working) = (s.active, s.working(AppState::now()));
        let v = &self.seen;
        let due = match v.at {
            None => true,
            Some(at) if v.failed => at.elapsed() >= AGAIN,
            Some(at) if working => active != v.active && at.elapsed() >= WORKING,
            Some(at) => (active != v.active || v.working) && at.elapsed() >= REST,
        };
        if up && due && !v.loading {
            self.load(active, working, cx);
        } else if up
            && !v.loading
            && !v.pulling
            && v.failures > 0
            && v.pull_at.is_some_and(|at| at.elapsed() >= retry_after(v.failures))
            && let Some(of) = v.pull_of.clone()
        {
            self.load_pull(of, true, cx);
        }
    }

    fn load(&mut self, active: f64, working: bool, cx: &mut Context<Self>) {
        let Some((m, sid)) = self.key.as_deref().and_then(split) else { return };
        let v = &mut self.seen;
        (v.active, v.working, v.at, v.loading) = (active, working, Some(Instant::now()), true);
        let (core, epoch) = (self.app.read(cx).core.clone(), self.epoch);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.changes(&m, &sid, "all") }).await;
            let _ = this.update(cx, |l, cx| l.loaded(epoch, res, cx));
        })
        .detach();
    }

    fn loaded(&mut self, epoch: u64, res: Result<Changes, CoreError>, cx: &mut Context<Self>) {
        if self.epoch != epoch {
            return;
        }
        let v = &mut self.seen;
        (v.loading, v.failed) = (false, res.is_err());
        // (what was read before stays when it can't be read again)
        if let Ok(c) = res {
            let of = c.branch.clone().filter(|_| c.repo).map(|b| (b, c.head.clone().unwrap_or_default()));
            v.list = Some(c);
            match of {
                None => (v.pull, v.pull_of) = (None, None),
                Some(of) => {
                    let known =
                        v.pull.as_ref().is_some_and(|p| p.default || p.pr.as_ref().is_some_and(|r| r.state == "open"));
                    let old = v.pull_of.as_ref();
                    if old.is_some_and(|o| o.0 != of.0) {
                        v.pull = None; // (another branch: its pull request isn't this one's)
                    }
                    let due = v.pull_at.is_none_or(|t| t.elapsed() >= retry_after(v.failures));
                    if old != Some(&of) || (v.failures > 0 || !known && !v.working) && due {
                        self.load_pull(of, false, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn load_pull(&mut self, of: (String, String), fresh: bool, cx: &mut Context<Self>) {
        let Some((m, sid)) = self.key.as_deref().and_then(split) else { return };
        if std::mem::replace(&mut self.seen.pulling, true) {
            return;
        }
        if self.seen.pull_of.as_ref() != Some(&of) {
            self.seen.failures = 0;
        }
        (self.seen.pull_of, self.seen.pull_at) = (Some(of), Some(Instant::now()));
        let (core, epoch, no) = (self.app.read(cx).core.clone(), self.epoch, self.seen.pull_no);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.pull(&m, &sid, fresh) }).await;
            let _ = this.update(cx, |l, cx| {
                if l.seen.pull_no == no {
                    l.pulled(epoch, res, cx)
                }
            });
        })
        .detach();
    }

    fn pulled(&mut self, epoch: u64, res: Result<Pull, CoreError>, cx: &mut Context<Self>) {
        if self.epoch != epoch {
            return;
        }
        let v = &mut self.seen;
        v.pulling = false;
        v.pull_at = Some(Instant::now());
        v.failures = match &res {
            Ok(p) if p.error.is_none() && p.gh.as_deref().is_none_or(|gh| gh == "ok") => 0,
            _ => v.failures.saturating_add(1),
        };
        if let Ok(mut p) = res {
            // A repeated page must not add another button or revive a finished fix.
            let mut seen = std::collections::HashSet::new();
            let closed: std::collections::HashSet<_> =
                p.watch_events.iter().filter(|e| e.preview.is_empty()).map(|e| e.id.clone()).collect();
            p.watch_events.retain(|e| (e.preview.is_empty() || !closed.contains(&e.id)) && seen.insert(e.id.clone()));
            if p.branch == v.list.as_ref().and_then(|c| c.branch.clone()) {
                v.pull = Some(p);
            } else {
                // the chat went to another branch meanwhile: both are asked for again
                (v.pull_of, v.active) = (None, 0.);
            }
        }
        cx.notify();
    }

    /// The form asked GitHub itself, just now.
    pub fn know(&mut self, p: Pull, cx: &mut Context<Self>) {
        self.seen.pull_no += 1;
        self.seen.pull = None;
        self.pulled(self.epoch, Ok(p), cx);
    }

    /// It is open: the form has done its work.
    pub fn opened(&mut self, branch: &str, pr: Pr, cx: &mut Context<Self>) {
        (self.seen.pull_no, self.seen.pulling) = (self.seen.pull_no + 1, false);
        if let Some(p) = self.seen.pull.as_mut().filter(|p| p.branch.as_deref() == Some(branch)) {
            p.pr = Some(pr);
        }
        (self.form, self.asking) = (None, false);
        cx.notify();
    }

    pub fn ids(&self) -> Option<(String, String)> {
        self.key.as_deref().and_then(split)
    }

    /// The form, while it's on screen: about this branch, which has no open pull request.
    pub fn form(&self, cx: &App) -> Option<Entity<PullForm>> {
        let f = self.form.as_ref().filter(|_| self.asking)?;
        let open = self.pr(cx).is_some_and(|p| p.state == "open");
        (!open && self.branch(cx).as_ref() == Some(&f.read(cx).branch)).then(|| f.clone())
    }

    /// There is a button that opens the form.
    pub fn can_ask(&self, cx: &App) -> bool {
        let p = self.seen.pull.as_ref().filter(|p| p.ready() && p.branch == self.branch(cx));
        p.is_some() && self.form(cx).is_none() && self.pr(cx).is_none_or(|p| p.state != "open")
    }

    pub fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.seen.pull.clone().filter(|_| self.can_ask(cx)) else { return };
        let branch = p.branch.clone().unwrap_or_default();
        if self.form.as_ref().is_none_or(|f| f.read(cx).branch != branch) {
            let (app, line) = (self.app.clone(), cx.weak_entity());
            let title = changes::plain(&p.title.unwrap_or_default());
            self.form = Some(cx.new(|cx| PullForm::new(app, line, branch, title, window, cx)));
            self.form_on = self.ids().map(|k| k.0);
        }
        self.asking = true;
        cx.notify();
    }

    /// Closed, with what was typed kept.
    pub fn unask(&mut self, cx: &mut Context<Self>) {
        self.asking = false;
        cx.notify();
    }

    /// The files as they were read last, and what GitHub said.
    pub fn list(&self) -> Option<&Changes> {
        self.seen.list.as_ref()
    }

    pub fn pull(&self) -> Option<&Pull> {
        self.seen.pull.as_ref()
    }

    /// The changes view read the files itself: the line shows the same, and asks GitHub again.
    pub fn took(&mut self, key: &str, list: Changes, cx: &mut Context<Self>) {
        if self.key.as_deref() != Some(key) {
            return;
        }
        let branch = list.branch.clone().filter(|_| list.repo);
        // A refresh supersedes pending reads even when the branch name stayed the same.
        self.epoch += 1;
        self.seen.loading = false;
        self.seen.pulling = false;
        if branch.is_none() || self.branch(cx) != branch {
            self.seen.pull = None;
            self.seen.pull_of = None;
        }
        if let Some(b) = branch {
            self.load_pull((b, list.head.clone().unwrap_or_default()), true, cx);
        }
        (self.seen.list, self.seen.at, self.seen.failed) = (Some(list), Some(Instant::now()), false);
        cx.notify();
    }

    /// Asks GitHub again for the current branch's pull request without replacing the full file list.
    pub fn watch_changed(&mut self, event: Option<&str>, cx: &mut Context<Self>) {
        // An older read could still contain the fix button. Only a fresh
        // server result can tell whether the request reached this chat.
        self.seen.pull_no += 1;
        self.seen.pulling = false;
        if let (Some(p), Some(id)) = (&mut self.seen.pull, event)
            && let Some(row) = p.watch_events.iter_mut().find(|e| e.id == id)
        {
            row.preview.clear();
            row.result = "Delivery unconfirmed. Refresh to check.".into();
        }
        self.refresh_pull(cx);
        cx.notify();
    }

    pub fn refresh_pull(&mut self, cx: &mut Context<Self>) {
        let of = self.seen.pull_of.clone().or_else(|| {
            self.seen
                .list
                .as_ref()
                .and_then(|c| c.branch.clone().filter(|_| c.repo).map(|b| (b, c.head.clone().unwrap_or_default())))
        });
        if let Some(of) = of {
            self.load_pull(of, true, cx);
        }
    }

    fn git<'a>(&self, cx: &'a App) -> Option<&'a Git> {
        self.session(cx)?.git.as_ref()
    }

    pub fn branch(&self, cx: &App) -> Option<String> {
        match &self.seen.list {
            Some(c) => c.branch.clone(),
            None => self.git(cx)?.branch.clone(),
        }
    }

    /// There is a line to draw.
    pub fn shows(&self, cx: &App) -> bool {
        match self.seen.list.as_ref().filter(|c| !c.repo) {
            Some(c) => self.no_repo(c).is_some(),
            None => self.seen.list.is_some() || self.branch(cx).is_some(),
        }
    }

    /// A chat outside a project says nothing. The rest are things to know, like git missing on that computer.
    fn no_repo(&self, c: &Changes) -> Option<String> {
        c.text.clone().filter(|x| !x.is_empty() && !matches!(c.why.as_deref(), Some("none" | "home")))
    }

    /// The pull request: the board's word on it is newer than what this asked for, when they mean the same one.
    pub fn pr(&self, cx: &App) -> Option<RowPr> {
        let row = self.git(cx).filter(|g| g.branch == self.branch(cx)).and_then(|g| g.pr.clone());
        let own = self.seen.pull.as_ref().and_then(|p| p.pr.as_ref()).map(RowPr::from);
        match (own, row) {
            (Some(o), Some(r)) if o.number == r.number && o.url == r.url => Some(r),
            (o, r) => o.or(r),
        }
    }

    /// How many other chats work in the folder, and that in words with their names, where they're known.
    pub fn shared(&self, cx: &App) -> Option<(String, String)> {
        let others = self.seen.list.as_ref().map(|c| c.shared.as_slice()).unwrap_or_default();
        let n = self.git(cx).and_then(|g| g.shared).map_or(others.len(), |n| n as usize);
        let word = changes::shared_word(n)?;
        let names = changes::shared_names(others).unwrap_or_else(|| format!("{word}. They can change the same files."));
        Some((word, names))
    }

    fn line(&self, w: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme.unwrap_or_else(|| Theme::get(cx));
        let list = self.seen.list.as_ref();
        let row = div()
            .id("changes-line")
            .debug_selector(|| "changes-line".into())
            .flex_none()
            .h(px(H))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.panel)
            .text_size(crate::ui::font(12.5))
            .text_color(t.dim);
        if let Some(c) = list.filter(|c| !c.repo) {
            let text = self.no_repo(c)?;
            return Some(row.child(ui::icon("branch", 13., t.faint)).child(ui::line(text)).into_any_element());
        }
        let branch = self.branch(cx);
        if branch.is_none() && list.is_none() {
            return None;
        }
        let name = branch.clone().unwrap_or_else(|| "Not on a branch".into());
        let shown = list.and_then(|c| c.shown.clone());
        let tip = shown.map_or_else(|| name.clone(), |f| format!("{name} in {f}"));
        let tight = w < 640.;
        Some(
            row.child(
                div()
                    .id("changes-branch")
                    .min_w(px(60.))
                    .max_w(px(if tight { 160. } else { 320. }))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui::icon("branch", 13., t.dim))
                    .child(ui::line(name).text_color(if branch.is_some() { t.ink } else { t.dim }))
                    .tooltip(ui::tip_text(tip)),
            )
            .when_some(list, |d, c| {
                let hover = t.hover;
                d.child(
                    ui::focusable_flat(div().id("changes-open"), &t)
                        .debug_selector(|| "changes-open".into())
                        .role(Role::Button)
                        .aria_label(format!("Show the code changes: {}", c.files_word()))
                        .flex_none()
                        .h(crate::ui::font(22.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .rounded(px(ui::R_ITEM))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(div().text_color(t.ink2).child(c.files_word()))
                        .child(counts(&t, c.add, c.del, 12.5))
                        .child(ui::icon("chev", 10., t.faint))
                        .tooltip(ui::tip("Show the code changes"))
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(OpenChanges))),
                )
            })
            .when_some(self.pr(cx), |d, p| d.child(self.pr_link(&t, &p, tight)))
            .when_some(self.shared(cx), |d, (word, names)| {
                d.child(ui::spacer()).child(
                    div()
                        .id("changes-shared")
                        .min_w(px(20.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_color(t.cold)
                        .child(ui::icon("warn", 12., t.cold))
                        .when(!tight, |d| d.child(ui::line(word)))
                        .tooltip(ui::tip_text(names)),
                )
            })
            .into_any_element(),
        )
    }

    /// "#412  Checks failed · Needs review", a link to GitHub.
    fn pr_link(&self, t: &Theme, p: &RowPr, tight: bool) -> AnyElement {
        let words = p.words();
        let all: Vec<_> = words.iter().map(|w| w.0).collect();
        let name = format!("Pull request {}: {}. {}", p.number, p.title, all.join(", "));
        let url = p.link().map(str::to_string);
        let (accent, hover) = (t.accent, t.hover);
        let dot = || div().flex_none().size(px(3.)).rounded_full().bg(t.faint);
        let b = div().id("changes-pr");
        let b = if url.is_some() { ui::focusable_flat(b, t).cursor_pointer().hover(move |s| s.bg(hover)) } else { b };
        words
            .into_iter()
            .take(if tight { 1 } else { 3 })
            .enumerate()
            .fold(
                b.role(Role::Link)
                    .aria_label(name.clone())
                    .flex_none()
                    .h(crate::ui::font(22.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(ui::R_ITEM))
                    .whitespace_nowrap()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(accent).child(format!("#{}", p.number))),
                |d, (i, (w, c))| d.when(i > 0, |d| d.child(dot())).child(div().text_color(tone(t, c)).child(w)),
            )
            .when_some(url, |d, url| {
                d.child(ui::icon("out", 11., t.faint)).on_click(move |_: &ClickEvent, _, cx| open_link(cx, &url))
            })
            .tooltip(ui::tip_text(name))
            .into_any_element()
    }
}

impl Render for Line {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = f32::from(window.viewport_size().width);
        self.line(w, cx).unwrap_or_else(|| div().into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_retries_back_off() {
        assert_eq!([1, 2, 3, 5, 255].map(|n| retry_after(n).as_secs()), [60, 120, 240, 960, 960]);
    }
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;

    const KEY: &str = "studio:a1";

    struct Page(Entity<Line>);
    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |l, cx| l.show(Some(KEY.into()), None, cx));
            div().size_full().child(self.0.clone())
        }
    }

    fn board(app: &Entity<AppState>, git: serde_json::Value, active: f64, cx: &mut VisualTestContext) {
        app.update(cx, |a, cx| {
            let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "features": ["changes"],
                "sessions": [{"sid": "a1", "title": "Shop", "status": "idle", "active": active, "git": git}]}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            cx.notify();
        });
        cx.run_until_parked();
    }

    /// The line of one chat on Studio. (No server here: what it asks for by itself fails.)
    fn line(
        git: serde_json::Value,
        cx: &mut TestAppContext,
    ) -> (Entity<Line>, Entity<AppState>, &mut VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        let (mut made, a) = (None, app.clone());
        let (_, vcx) = cx.add_window_view(|_, cx| {
            let l = cx.new(|cx| Line::new(a, cx));
            made = Some(l.clone());
            Page(l)
        });
        board(&app, git, 1791782300., vcx);
        (made.unwrap(), app, vcx)
    }

    fn list(v: serde_json::Value) -> Result<Changes, CoreError> {
        Ok(serde_json::from_value(v).unwrap())
    }

    fn pull(v: serde_json::Value) -> Result<Pull, CoreError> {
        Ok(serde_json::from_value(v).unwrap())
    }

    fn pr(n: u64, checks: &str) -> serde_json::Value {
        json!({"number": n, "url": format!("https://github.com/ada/shop/pull/{n}"), "title": "Faster cart",
            "state": "open", "review": "none", "checks": {"state": checks, "items": []}})
    }

    #[gpui::test]
    fn the_line_shows_what_the_board_knows_then_the_rest(cx: &mut TestAppContext) {
        let row =
            json!({"number": 4, "url": "https://github.com/ada/shop/pull/4", "state": "open", "checks": "running"});
        let (l, _, cx) = line(json!({"branch": "fix/cart", "shared": 1, "pr": row}), cx);
        assert!(cx.debug_bounds("changes-line").is_some());
        l.update(cx, |l, cx| {
            assert_eq!(l.branch(cx).as_deref(), Some("fix/cart"));
            assert_eq!(l.pr(cx).unwrap().words(), [("Checks running", Tone::Busy)]);
            assert!(l.shared(cx).unwrap().0.starts_with("Another chat"));
            let own = json!({"repo": true, "branch": "fix/cart", "head": "c1", "count": 1, "add": 3, "files": [],
                "shared": [{"sid": "b1", "title": "Icons"}]});
            l.loaded(l.epoch, list(own), cx);
            assert!(l.shared(cx).unwrap().1.contains("Icons"));
            // the row is newer about the same pull request, and says nothing about another one
            l.pulled(l.epoch, pull(json!({"repo": true, "branch": "fix/cart", "pr": pr(4, "passed")})), cx);
            assert_eq!(l.pr(cx).unwrap().checks, "running");
            l.pulled(l.epoch, pull(json!({"repo": true, "branch": "fix/cart", "pr": pr(5, "passed")})), cx);
            assert_eq!((l.pr(cx).unwrap().number, l.pr(cx).unwrap().checks.as_str()), (5, "passed"));
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("changes-line").is_some());
    }

    #[gpui::test]
    fn pull_numbers_belong_to_one_repository(cx: &mut TestAppContext) {
        let mut row = pr(4, "running");
        row["url"] = json!("https://github.com/example/other/pull/4");
        row["checks"] = json!("running");
        let (l, _, cx) = line(json!({"branch":"main", "pr":row}), cx);
        l.update(cx, |l, cx| {
            l.loaded(l.epoch, list(json!({"repo":true, "branch":"main", "files":[]})), cx);
            let own = pr(4, "passed");
            l.pulled(l.epoch, pull(json!({"repo":true, "branch":"main", "pr":own})), cx);
            assert_eq!(l.pr(cx).unwrap().url, own["url"].as_str().unwrap());
        });
    }

    #[gpui::test]
    fn a_chat_outside_a_project_has_no_line(cx: &mut TestAppContext) {
        let (l, _, cx) = line(json!(null), cx);
        assert!(cx.debug_bounds("changes-line").is_none(), "nothing is known yet");
        let say = |why: &str| json!({"repo": false, "why": why, "text": "Some words."});
        l.update(cx, |l, cx| l.loaded(l.epoch, list(say("none")), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("changes-line").is_none());
        l.update(cx, |l, cx| l.loaded(l.epoch, list(say("no_git")), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("changes-line").is_some(), "git is missing there: worth knowing");
    }

    #[gpui::test]
    fn watch_replay_keeps_one_outcome_and_lost_delivery_refreshes(cx: &mut TestAppContext) {
        let (l, _, cx) = line(json!({"branch":"fix"}), cx);
        l.update(cx, |l, cx| {
            l.loaded(l.epoch, list(json!({"repo":true,"branch":"fix","head":"a","count":0,"files":[]})), cx);
            let event = |id, preview, result| json!({"id":id,"label":"Check","preview":preview,"result":result});
            let ready = event("a", "Review", "Ready");
            let failed = event("a", "", "Fix failed");
            for events in [json!([ready, failed, ready]), json!([failed, ready])] {
                l.pulled(l.epoch, pull(json!({"branch":"fix","watch_events":events})), cx);
                let rows = &l.seen.pull.as_ref().unwrap().watch_events;
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].result, "Fix failed");
                assert!(rows[0].preview.is_empty());
            }
            l.pulled(l.epoch, pull(json!({"branch":"fix","watch_events":[ready,ready]})), cx);
            let before = l.seen.pull_no;
            l.watch_changed(Some("a"), cx);
            assert_ne!(before, l.seen.pull_no);
            let rows = &l.seen.pull.as_ref().unwrap().watch_events;
            assert_eq!(rows.len(), 1);
            assert!(rows[0].preview.is_empty());
        });
    }

    #[gpui::test]
    fn another_branch_drops_the_old_pull_request_and_another_chat_drops_all(cx: &mut TestAppContext) {
        let (l, _, cx) = line(json!({"branch": "fix/cart"}), cx);
        l.update(cx, |l, cx| {
            let on = |b: &str| list(json!({"repo": true, "branch": b, "head": "c1", "count": 0, "files": []}));
            l.loaded(l.epoch, on("fix/cart"), cx);
            l.pulled(l.epoch, pull(json!({"repo": true, "branch": "fix/cart", "pr": pr(4, "passed")})), cx);
            assert_eq!(l.pr(cx).unwrap().number, 4);
            l.loaded(l.epoch, on("other"), cx);
            assert!(l.pr(cx).is_none());
            l.pulled(l.epoch, pull(json!({"repo": true, "branch": "fix/cart", "pr": pr(4, "passed")})), cx);
            assert!(l.pr(cx).is_none(), "a late answer about the branch before");
            let before = l.epoch;
            l.show(Some("studio:zz".into()), None, cx);
            l.loaded(before, on("fix/cart"), cx);
            assert!(l.seen.list.is_none(), "a late answer about the chat before");
        });
    }

    #[gpui::test]
    fn refresh_supersedes_a_pending_read_on_the_same_branch(cx: &mut TestAppContext) {
        let (l, _, cx) = line(json!({"branch": "main"}), cx);
        l.update(cx, |l, cx| {
            let read = |head: &str| list(json!({"repo":true,"branch":"main","head":head,"files":[],"count":0}));
            let before = l.epoch;
            l.loaded(before, read("old"), cx);
            l.took(KEY, read("new").unwrap(), cx);
            l.loaded(before, read("old"), cx);
            l.pulled(before, pull(json!({"repo":true,"branch":"main","pr":pr(4, "passed")})), cx);
            assert_eq!(l.list().unwrap().head.as_deref(), Some("new"));
            assert!(l.pull().is_none());
        });
    }

    #[gpui::test]
    fn refreshing_after_detaching_drops_the_old_pull_request(cx: &mut TestAppContext) {
        let (l, _, cx) = line(json!({"branch": "main"}), cx);
        l.update(cx, |l, cx| {
            let old = || list(json!({"repo":true,"branch":"main","files":[],"count":0}));
            l.loaded(l.epoch, old(), cx);
            l.pulled(l.epoch, pull(json!({"repo":true,"branch":"main","pr":pr(4, "passed")})), cx);
            assert!(l.pr(cx).is_some());
            let before = l.epoch;
            let detached = list(json!({"repo":true,"files":[],"count":0})).unwrap();
            l.took(KEY, detached, cx);
            assert!(l.pr(cx).is_none() && l.seen.pull_of.is_none());
            l.loaded(before, old(), cx);
            assert!(l.branch(cx).is_none());
        });
    }

    #[gpui::test]
    fn an_idle_chat_retries_a_failed_check_and_stops_after_success(cx: &mut TestAppContext) {
        let (l, _, cx) = line(json!({"branch": "fix/cart"}), cx);
        l.update(cx, |l, cx| {
            l.loaded(l.epoch, list(json!({"repo":true,"branch":"fix/cart","head":"c1","files":[],"count":0})), cx);
            l.pulled(l.epoch, pull(json!({"branch":"fix/cart","gh":"unsure","error":"offline"})), cx);
            assert_eq!(l.seen.failures, 1);
            l.seen.pull_at = Instant::now().checked_sub(AGAIN);
            l.seen.at = Some(Instant::now());
            l.look(cx);
            assert!(l.seen.pulling);
            l.pulled(l.epoch, pull(json!({"branch":"fix/cart","gh":"ok"})), cx);
            assert_eq!(l.seen.failures, 0);
        });
    }

    #[gpui::test]
    fn it_looks_again_after_a_turn_and_never_off_screen(cx: &mut TestAppContext) {
        let (l, app, cx) = line(json!({"branch": "main"}), cx);
        let long = Instant::now().checked_sub(Duration::from_secs(30)).unwrap();
        let ready = |l: &mut Line| {
            (l.seen.loading, l.seen.failed, l.seen.at, l.seen.active) = (false, false, Some(long), 1791782300.);
        };
        l.update(cx, |l, _| ready(l));
        board(&app, json!({"branch": "main"}), 1791782300., cx);
        assert_eq!(l.read_with(cx, |l, _| l.seen.at), Some(long), "nothing happened in the chat");
        l.update(cx, |l, _| l.hide());
        l.update(cx, |l, cx| {
            l.seen.active = 1.;
            l.look(cx);
            assert_eq!(l.seen.at, Some(long), "off screen");
            l.on_screen = true;
            l.look(cx);
            assert_ne!(l.seen.at, Some(long));
        });
    }
}
