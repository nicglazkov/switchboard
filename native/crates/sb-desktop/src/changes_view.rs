//! A chat's code changes to read (#168): the changed files, the lines of one of them, and the pull request with its
//! checks. It lies over the chat's tab, which isn't drawn meanwhile, so no key or click here reaches the program in
//! it. Both lists draw only the rows on screen, so a huge change scrolls like a small one.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, Hsla, IntoElement,
    KeyBinding, ListHorizontalSizingBehavior, ParentElement, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, actions, div, prelude::*, px,
};
use sb_core::CoreError;
use sb_core::changes::{self, Changes, Diff, File, Tone};

use crate::changes::{Line, counts, tone};
use crate::state::{AppState, open_link};
use crate::theme::{NUM, Theme, mix};
use crate::ui;
use crate::view::{FocusNext, FocusPrev};

actions!(changes, [CloseChanges, NextFile, PrevFile, PageDown, PageUp]);

pub fn bind_keys(cx: &mut App) {
    let c = Some("Changes");
    cx.bind_keys([
        KeyBinding::new("escape", CloseChanges, c),
        KeyBinding::new("down", NextFile, c),
        KeyBinding::new("up", PrevFile, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("tab", FocusNext, c),
        KeyBinding::new("shift-tab", FocusPrev, c),
    ]);
}

const FILE_H: f32 = 30.;
const ROW_H: f32 = 19.;
const LIST_W: f32 = 300.;
/// In a window this narrow the files are above the lines.
const NARROW: f32 = 760.;
const PAGE: usize = 24;
/// Files kept after they were read. Each may be a few hundred kilobytes.
const KEEP: usize = 12;

struct Lines {
    diff: Diff,
    /// Kind, the two line numbers, and the text as it's drawn.
    rows: Vec<(char, u32, u32, SharedString)>,
    /// The widest row, which says how far the lines scroll sideways.
    widest: usize,
}

impl Lines {
    fn new(mut diff: Diff) -> Lines {
        let (mut widest, mut most) = (0, 0);
        let patch = std::mem::take(&mut diff.patch);
        let rows: Vec<_> = patch
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let text = changes::plain(&r.3);
                // (wide letters take the room of two)
                let w = text.chars().map(|c| 1 + usize::from(c >= '\u{1100}')).sum::<usize>();
                if w > most {
                    (widest, most) = (i, w);
                }
                (if r.0 == "gap" { 'g' } else { r.0.chars().next().unwrap_or('c') }, r.1, r.2, text.into())
            })
            .collect();
        Lines { diff, rows, widest }
    }
}

enum Read {
    Going,
    Done(Rc<Lines>),
    Failed(String),
}

pub enum ChangesEvent {
    /// `esc`: with the key, which may still be down.
    Close { esc: bool },
}

pub struct View {
    core: std::sync::Arc<sb_core::Core>,
    line: Entity<Line>,
    pub key: String,
    pub from_job: bool,
    pub focus: FocusHandle,
    /// Only what isn't committed yet.
    uncommitted: bool,
    list: Option<Changes>,
    loading: bool,
    error: Option<String>,
    cur: Option<String>,
    read: HashMap<String, Read>,
    /// Moves with every fresh look: what was asked for before it is dropped.
    epoch: u64,
    files: UniformListScrollHandle,
    lines: UniformListScrollHandle,
    /// The form to open a pull request was on screen when this was drawn last.
    formed: bool,
    watch_busy: bool,
    _line: Subscription,
}

impl EventEmitter<ChangesEvent> for View {}

impl View {
    pub fn new(app: Entity<AppState>, line: Entity<Line>, key: String, cx: &mut Context<Self>) -> View {
        let _line = cx.observe(&line, |_, _, cx| cx.notify());
        let list = line.read(cx).list().cloned();
        let core = app.read(cx).page_core.clone();
        let mut v = View {
            core,
            line,
            key,
            from_job: false,
            focus: cx.focus_handle(),
            uncommitted: false,
            list,
            loading: false,
            error: None,
            cur: None,
            read: HashMap::new(),
            epoch: 0,
            files: UniformListScrollHandle::new(),
            lines: UniformListScrollHandle::new(),
            formed: false,
            watch_busy: false,
            _line,
        };
        v.refresh(cx);
        v
    }

    fn scope(&self) -> &'static str {
        if self.uncommitted { "uncommitted" } else { "all" }
    }

    fn ids(&self) -> Option<(String, String)> {
        self.key.split_once(':').map(|(m, s)| (m.to_string(), s.to_string()))
    }

    /// The tab's chat goes on under another id (after /clear): what's here is about the same folder.
    pub fn follow(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.key != key {
            self.key = key.to_string();
            self.watch_busy = false;
            self.refresh(cx);
        }
    }

    fn watch_action(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        if self.watch_busy || self.key.split_once(':') != body["machine"].as_str().zip(body["sid"].as_str()) {
            return;
        }
        let event = body["event"].as_str().map(str::to_owned);
        if !self.line.read(cx).pull().is_some_and(|p| {
            p.pr.as_ref().is_some_and(|pr| Some(pr.url.as_str()) == body["url"].as_str())
                && event.as_deref().is_none_or(|id| p.watch_events.iter().any(|e| e.id == id && !e.preview.is_empty()))
        }) {
            return;
        }
        self.watch_busy = true;
        cx.notify();
        let core = self.core.clone();
        let key = self.key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.watch_pull(&body) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.key == key {
                    v.watch_busy = false;
                    v.line.update(cx, |l, cx| l.watch_changed(event.as_deref(), cx));
                    match result {
                        Ok(()) => {
                            v.error = None;
                            v.refresh(cx);
                        }
                        Err(e) => {
                            v.error = Some(e.to_string());
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some((m, sid)) = self.ids() else { return };
        self.epoch += 1;
        self.loading = true;
        let (epoch, scope, core) = (self.epoch, self.scope(), self.core.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.changes(&m, &sid, scope) }).await;
            let _ = this.update(cx, |v, cx| v.loaded(epoch, res, cx));
        })
        .detach();
        cx.notify();
    }

    fn loaded(&mut self, epoch: u64, res: Result<Changes, CoreError>, cx: &mut Context<Self>) {
        if self.epoch != epoch {
            return;
        }
        self.loading = false;
        match res {
            Ok(c) => {
                self.read.clear();
                if !self.uncommitted {
                    let (key, list) = (self.key.clone(), c.clone());
                    self.line.update(cx, |l, cx| l.took(&key, list, cx));
                }
                if !c.files.iter().any(|f| Some(&f.path) == self.cur.as_ref()) {
                    self.cur = None;
                }
                (self.list, self.error) = (Some(c), None);
                let cur = self.cur.clone().or_else(|| Some(self.list.as_ref()?.files.first()?.path.clone()));
                if let Some(p) = cur {
                    self.pick(p, cx);
                }
            }
            Err(e) => {
                self.error = Some(e.to_string());
                // What was read stands. An answer still on its way is dropped, so its file is asked for again.
                self.read.retain(|_, r| matches!(r, Read::Done(_)));
                if let Some(p) = self.cur.clone() {
                    self.pick(p, cx);
                }
            }
        }
        cx.notify();
    }

    fn only(&mut self, uncommitted: bool, cx: &mut Context<Self>) {
        if self.uncommitted != uncommitted {
            self.uncommitted = uncommitted;
            (self.list, self.error) = (None, None);
            self.refresh(cx);
        }
    }

    fn all(&self) -> &[File] {
        self.list.as_ref().map(|c| c.files.as_slice()).unwrap_or_default()
    }

    fn at(&self) -> Option<usize> {
        self.all().iter().position(|f| Some(&f.path) == self.cur.as_ref())
    }

    fn pick(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(f) = self.all().iter().find(|f| f.path == path).cloned() else { return };
        if self.cur.as_ref() != Some(&path) {
            self.cur = Some(path.clone());
            self.lines = UniformListScrollHandle::new();
        }
        cx.notify();
        if matches!(self.read.get(&path), Some(Read::Going | Read::Done(_))) {
            return;
        }
        // (a list that is being read again names the files as they'll be: its answer picks this one)
        let Some((m, sid)) = self.ids().filter(|_| !self.loading) else { return };
        if self.read.len() >= KEEP {
            self.read.retain(|_, r| matches!(r, Read::Going));
        }
        self.read.insert(path.clone(), Read::Going);
        let (epoch, scope, core) = (self.epoch, self.scope(), self.core.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.change_file(&m, &sid, &f, scope) }).await;
            let _ = this.update(cx, |v, cx| v.took(epoch, path, res, cx));
        })
        .detach();
    }

    fn took(&mut self, epoch: u64, path: String, res: Result<Diff, CoreError>, cx: &mut Context<Self>) {
        if self.epoch == epoch {
            if self.read.len() >= KEEP && self.cur.as_ref() != Some(&path) {
                self.read.remove(&path);
                return;
            }
            let r = match res {
                Ok(d) => Read::Done(Rc::new(Lines::new(d))),
                Err(e) => Read::Failed(e.to_string()),
            };
            self.read.insert(path, r);
            cx.notify();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.all().len();
        if n == 0 {
            return;
        }
        let to = self.at().map_or(0, |i| i.saturating_add_signed(by).min(n - 1));
        self.files.scroll_to_item(to, ScrollStrategy::Center);
        self.pick(self.all()[to].path.clone(), cx);
    }

    /// The first line on screen.
    fn top(&self) -> usize {
        (f32::from(-self.lines.0.borrow().base_handle.offset().y).max(0.) / ROW_H).round() as usize
    }

    fn page(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(Read::Done(l)) = self.cur.as_ref().and_then(|c| self.read.get(c)) else { return };
        let top = self.top();
        let to = if down { (top + PAGE).min(l.rows.len().saturating_sub(1)) } else { top.saturating_sub(PAGE) };
        self.lines.scroll_to_item_strict(to, ScrollStrategy::Top);
        cx.notify();
    }

    /// The arrows go through the files, but not while the person writes in the form.
    fn keyed(&mut self, window: &Window, cx: &mut Context<Self>, f: impl Fn(&mut Self, &mut Context<Self>)) {
        if !self.line.read(cx).form(cx).is_some_and(|p| p.read(cx).focus.contains_focused(window, cx)) {
            f(self, cx);
        }
    }

    // ---------- drawing ----------

    fn head(&self, t: &Theme, w: f32, cx: &mut Context<Self>) -> Div {
        let list = self.list.as_ref();
        let branch = list.and_then(|c| c.branch.clone()).or_else(|| self.line.read(cx).branch(cx));
        let base = list.and_then(|c| c.base.clone());
        let seg = |id: &'static str, only: bool, word: String, cx: &mut Context<Self>| {
            ui::seg_btn(t, id, self.uncommitted == only, false)
                .role(Role::Button)
                .aria_selected(self.uncommitted == only)
                .child(word)
                .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.only(only, cx)))
        };
        let since = base.filter(|_| w >= NARROW).map_or("All changes".to_string(), |b| format!("Since {b}"));
        let scope = ui::seg_box(t)
            .flex_shrink(1.)
            .min_w_0()
            .overflow_hidden()
            .child(seg("changes-all", false, since, cx))
            .child(seg("changes-own", true, "Not committed".into(), cx));
        div()
            .flex_none()
            .h(crate::ui::font(44.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(
                ui::icon_btn(t, "changes-back", "back", 28.)
                    .role(Role::Button)
                    .aria_label(if self.from_job { "Back to the job" } else { "Back to the chat" })
                    .tooltip(ui::tip(if self.from_job { "Back to the job (Esc)" } else { "Back to the chat (Esc)" }))
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ChangesEvent::Close { esc: false }))),
            )
            .when(w >= NARROW, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(crate::ui::font(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Code changes"),
                )
            })
            .when_some(branch, |d, b| {
                d.child(
                    div()
                        .min_w(px(40.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.ink2)
                        .child(ui::icon("branch", 13., t.dim))
                        .child(ui::line(b)),
                )
            })
            .when_some(list.filter(|c| c.repo && w >= NARROW), |d, c| {
                d.child(div().flex_none().text_size(crate::ui::font(12.5)).text_color(t.dim).child(c.files_word()))
                    .child(counts(t, c.add, c.del, 12.5))
            })
            .child(ui::spacer())
            .child(scope)
            .child(match self.loading {
                true => {
                    div().flex_none().w(px(28.)).flex().justify_center().child(ui::spinner("changes-spin", 14., t.dim))
                }
                false => div().flex_none().child(
                    ui::icon_btn(t, "changes-again", "relaunch", 28.)
                        .role(Role::Button)
                        .aria_label("Refresh changes")
                        .tooltip(ui::tip("Refresh changes"))
                        .on_click(cx.listener(|v, _: &ClickEvent, window, cx| {
                            // (the spinner takes the button's place: the keys stay with the view)
                            window.focus(&v.focus, cx);
                            v.refresh(cx)
                        })),
                ),
            })
    }

    /// The pull request: its title, how its checks and review stand, and a link to each check that failed or runs.
    fn pull(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self.line.read(cx);
        let row = || {
            div()
                .flex_none()
                .px(px(14.))
                .py(px(8.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.))
                .gap_y(px(4.))
                .border_b_1()
                .border_color(t.line)
                .text_size(crate::ui::font(12.5))
                .text_color(t.dim)
        };
        let ask = |cx: &mut Context<Self>| {
            ui::line_btn(t, "changes-ask", 26.)
                .debug_selector(|| "changes-ask".into())
                .role(Role::Button)
                .child("Open a pull request")
                .on_click(cx.listener(|v, _: &ClickEvent, window, cx| {
                    v.line.update(cx, |l, cx| l.ask(window, cx));
                    if let Some(f) = v.line.read(cx).form(cx) {
                        f.update(cx, |f, cx| f.focus(window, cx));
                    }
                }))
        };
        let known = line.pull();
        let Some(pr) = line.pr(cx) else {
            if let Some(e) = known.and_then(|p| p.error.clone()) {
                return Some(row().child(ui::wrap(format!("Pull request: {e}"))).into_any_element());
            }
            return line.can_ask(cx).then(|| row().child("No pull request yet.").child(ask(cx)).into_any_element());
        };
        let can = line.can_ask(cx);
        let url = pr.link().map(str::to_string);
        let title = if pr.title.is_empty() { "Pull request".to_string() } else { pr.title.clone() };
        let full = known.and_then(|p| p.pr.as_ref()).filter(|p| p.number == pr.number);
        let checks = full.map(|p| p.checks.clone()).unwrap_or_default();
        let mut d = row().child(
            ui::link(t, "changes-pr-open", format!("#{}", pr.number))
                .font_weight(FontWeight::SEMIBOLD)
                .role(Role::Link)
                .aria_label(format!("Open pull request {} on GitHub", pr.number))
                .tooltip(ui::tip("Open pull request on GitHub"))
                .when_some(url, |d, u| d.on_click(move |_: &ClickEvent, _, cx| open_link(cx, &u))),
        );
        d = d.child(ui::line(title).max_w(px(520.)).text_color(t.ink));
        for (w, c) in pr.words() {
            d = d.child(ui::state_pill(t, w, tone(t, c)));
        }
        if let Some(p) = known.filter(|p| p.watch_status.is_some() && full.is_some())
            && let Some((machine, sid)) = self.ids()
        {
            let action = if p.watching { "stop" } else { "watch" };
            let body = serde_json::json!({"machine":machine,"sid":sid,"url":pr.url,"watch_action":action});
            let status = p.watch_status.as_deref().unwrap_or_default();
            d = d.child(ui::wrap(format!(
                "{} · {} · {} · {status}",
                p.github.as_deref().unwrap_or_default(),
                p.branch.as_deref().unwrap_or_default(),
                self.key
            )));
            if p.watching || (status.is_empty() && pr.state == "open") {
                let req = body.clone();
                d = d.child(
                    ui::line_btn(t, "pr-watch", 32.)
                        .aria_label(if p.watching { "Stop watching pull request" } else { "Watch pull request" })
                        .child(if p.watching { "Stop watching" } else { "Watch" })
                        .when(self.watch_busy, |b| b.opacity(ui::OFF))
                        .when(!self.watch_busy, |b| {
                            b.on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.watch_action(req.clone(), cx)))
                        }),
                );
            }
            let mut events =
                div().id("watch-events").flex().flex_col().gap(px(6.)).w_full().max_h(px(140.)).overflow_y_scroll();
            for (index, event) in p.watch_events.iter().enumerate() {
                let number = index + 1;
                events = events.child(ui::wrap(format!("{}: {} {}", event.label, event.result, event.preview)));
                if let Some(dest) = &event.destination {
                    let key = format!("{machine}:{dest}");
                    let origin = self.key.clone();
                    events = events.child(
                        ui::line_btn(t, SharedString::from(format!("chat-{}", event.id)), 32.)
                            .aria_label(format!("Open fix chat for event {number}, {}", event.label))
                            .child("Open fix chat")
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                if v.key != origin {
                                    return;
                                }
                                cx.emit(ChangesEvent::Close { esc: false });
                                if key != origin {
                                    crate::state::app(cx).update(cx, |_, cx| {
                                        cx.emit(crate::state::AppEvent::OpenTerm { key: key.clone(), resume: false });
                                    });
                                }
                            })),
                    );
                }
                if let Some(url) = event.source.as_deref().and_then(changes::github).map(str::to_string) {
                    events = events.child(
                        ui::line_btn(t, SharedString::from(format!("source-{}", event.id)), 32.)
                            .aria_label(format!("View event {number}, {} on GitHub", event.label))
                            .child("View on GitHub")
                            .on_click(move |_: &ClickEvent, _, cx| open_link(cx, &url)),
                    );
                }
                if !event.preview.is_empty() {
                    let mut req = body.clone();
                    req["watch_action"] = "fix".into();
                    req["event"] = event.id.clone().into();
                    events = events.child(
                        ui::line_btn(t, SharedString::from(format!("fix-{}", event.id)), 32.)
                            .aria_label(format!("Start fix for event {number}, {}, {}", event.label, event.preview))
                            .child("Start fix")
                            .when(self.watch_busy, |b| b.opacity(ui::OFF))
                            .when(!self.watch_busy, |b| {
                                b.on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.watch_action(req.clone(), cx)))
                            }),
                    );
                }
            }
            if !p.watch_events.is_empty() {
                d = d.child(events);
            }
        }
        if pr.state == "open" {
            for (i, c) in
                checks.items.iter().filter(|c| c.state == "failed" || c.state == "running").take(6).enumerate()
            {
                let color = tone(t, if c.state == "failed" { Tone::Bad } else { Tone::Busy });
                let text = format!("{} {}", c.name, if c.state == "failed" { "failed" } else { "is running" });
                let url = c.url.as_deref().and_then(changes::github).map(str::to_string);
                let dot = div().flex_none().size(px(6.)).rounded_full().bg(color);
                let item = div().id(("changes-check", i)).flex().items_center().gap(px(5.)).max_w(px(280.));
                d = d.child(match url {
                    Some(u) => ui::focusable_flat(item, t)
                        .role(Role::Link)
                        .aria_label(text.clone())
                        .rounded(px(ui::R_MIN))
                        .cursor_pointer()
                        .child(dot)
                        .child(ui::line(text).text_color(t.accent))
                        .on_click(move |_: &ClickEvent, _, cx| open_link(cx, &u)),
                    None => item.child(dot).child(ui::line(text)),
                });
            }
            if checks.passed > 0 {
                d = d.child(format!("{} passed", checks.passed));
            }
        }
        Some(d.when(can, |d| d.child(ask(cx))).into_any_element())
    }

    fn file_list(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let n = self.all().len();
        let more = self.list.as_ref().is_some_and(|c| c.more);
        let t = *t;
        let rows = gpui::uniform_list(
            "changes-files",
            n,
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range.filter_map(|i| v.all().get(i).cloned().map(|f| v.file_row(&t, i, f, cx))).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.files)
        .size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().relative().flex_1().min_h_0().child(rows).child(ui::scrollbar(&self.files)))
            .when(more, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(t.line)
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim)
                        .child(format!("Only the first {n} files are listed.")),
                )
            })
            .into_any_element()
    }

    fn file_row(&self, t: &Theme, i: usize, f: File, cx: &mut Context<Self>) -> AnyElement {
        let on = self.cur.as_ref() == Some(&f.path);
        let (mark, word, c) = mark(t, &f);
        let (dir, name) = f.path.rsplit_once('/').map_or(("", f.path.as_str()), |(d, n)| (d, n));
        let tip = match &f.old {
            Some(o) => format!("{} (was {o})", f.path),
            None => f.path.clone(),
        };
        let (hover, sel) = (t.hover, t.sel);
        let path = f.path.clone();
        let (name, dir) = (changes::plain(name), changes::plain(dir));
        ui::focusable_flat(div().id(("changes-file", i)), t)
            .role(Role::Button)
            .aria_label(format!("{word}: {}", f.path))
            .aria_selected(on)
            .h(px(FILE_H))
            .w_full()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .text_size(crate::ui::font(12.5))
            .when(on, |d| d.bg(sel))
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .child(
                div()
                    .flex_none()
                    .w(px(12.))
                    .font_family(NUM)
                    .text_size(crate::ui::font(11.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c)
                    .child(mark),
            )
            .child(ui::line(name).flex_shrink(0.).max_w(px(190.)).text_color(t.ink))
            .child(ui::line(dir).flex_1().text_size(crate::ui::font(11.5)).text_color(t.faint))
            .child(counts(t, f.add.unwrap_or(0), f.del.unwrap_or(0), 11.5))
            .tooltip(ui::tip_text(tip))
            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.pick(path.clone(), cx)))
            .into_any_element()
    }

    fn file(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = self.at().map(|i| self.all()[i].clone()) else { return div().into_any_element() };
        let title = div()
            .flex_none()
            .h(crate::ui::font(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(t.line)
            .text_size(crate::ui::font(12.5))
            .child(ui::line(changes::plain(&f.path)).text_color(t.ink).font_weight(FontWeight::SEMIBOLD))
            .when_some(f.old.as_deref(), |d, o| {
                d.child(ui::line(format!("was {}", changes::plain(o))).text_color(t.dim))
            })
            .child(ui::spacer())
            .child(div().flex_none().text_color(t.dim).child(mark(t, &f).1));
        let say = |text: String| {
            div()
                .flex_1()
                .flex()
                .justify_center()
                .p(px(28.))
                .child(ui::wrap(text).text_size(crate::ui::font(13.)).text_color(t.dim))
        };
        let body = match self.read.get(&f.path) {
            None | Some(Read::Going) => div().p(px(18.)).child(ui::loading(t, "changes-read", "Reading the file")),
            Some(Read::Failed(e)) => {
                let path = f.path.clone();
                div()
                    .p(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(crate::ui::font(13.))
                    .child(ui::wrap(e.clone()).text_color(t.dim))
                    .child(
                        ui::line_btn(t, "changes-retry", 26.)
                            .aria_label("Reload changes")
                            .child("Reload changes")
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                v.read.remove(&path);
                                v.pick(path.clone(), cx)
                            })),
                    )
            }
            Some(Read::Done(l)) if l.rows.is_empty() => say(l.diff.instead().unwrap_or_default().into()),
            Some(Read::Done(l)) => self.code(t, l.clone()),
        };
        div().size_full().flex().flex_col().child(title).child(body).into_any_element()
    }

    fn code(&self, t: &Theme, l: Rc<Lines>) -> Div {
        let after = l.after();
        let (t, n, widest) = (*t, l.rows.len(), l.widest);
        // The numbers get the room the largest one needs.
        let top = l.rows.iter().rev().find(|r| r.0 != 'g').map_or(0, |r| r.1.max(r.2));
        let gutter = 14. + 7.4 * top.max(100).to_string().len() as f32;
        let rows = gpui::uniform_list("changes-lines", n, move |range: std::ops::Range<usize>, _, _| {
            range.map(|i| code_row(&t, &l.rows[i], gutter)).collect::<Vec<_>>()
        })
        .with_width_from_item(Some(widest))
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&self.lines)
        .size_full();
        let bars = div().absolute().inset_0().child(gpui_base::Scrollbar::new(&self.lines));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().relative().flex_1().min_h_0().child(rows).child(bars))
            .when(!after.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(t.line)
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim)
                        .child(ui::wrap(after.join(" "))),
                )
            })
    }

    fn body(&self, t: &Theme, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let say = |text: String| {
            div()
                .flex_1()
                .p(px(28.))
                .flex()
                .justify_center()
                .text_size(crate::ui::font(13.))
                .text_color(t.dim)
                .child(ui::wrap(text))
        };
        let Some(c) = &self.list else {
            return match &self.error {
                Some(e) => say(e.clone()).into_any_element(),
                None => div()
                    .flex_1()
                    .p(px(18.))
                    .child(ui::loading(t, "changes-list", "Reading the changes"))
                    .into_any_element(),
            };
        };
        if !c.repo {
            let text = c.text.clone().unwrap_or_else(|| "This folder has no Git history to show.".into());
            return say(text).into_any_element();
        }
        if c.files.is_empty() {
            let text = if self.uncommitted { "Everything is committed." } else { "No code changes yet." };
            return say(text.into()).into_any_element();
        }
        let files = div().flex_none().child(self.file_list(t, cx)).border_color(t.line);
        let files = match narrow {
            true => files.w_full().h(px(FILE_H * 5.5)).border_b_1(),
            false => files.h_full().w(px(LIST_W)).border_r_1(),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .when(narrow, |d| d.flex_col())
            .child(files)
            .child(div().flex_1().min_w_0().min_h_0().child(self.file(t, cx)))
            .into_any_element()
    }

    /// What to know about the list as a whole.
    fn notes(&self, cx: &App) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        if let Some(e) = self.error.as_ref().filter(|_| self.list.is_some()) {
            out.push((format!("This is what was read before. {e}"), true));
        }
        if let Some((_, names)) = self.line.read(cx).shared(cx) {
            out.push((names, true));
        }
        let has = |n: &str| self.list.as_ref().is_some_and(|c| c.notes.iter().any(|x| x == n));
        if has("new_skipped") {
            out.push(("New files aren't all listed, because there are too many.".into(), false));
        }
        if has("counts_skipped") {
            out.push(("The numbers don't count every file, because there are too many.".into(), false));
        }
        out
    }
}

impl std::ops::Deref for Lines {
    type Target = Diff;
    fn deref(&self) -> &Diff {
        &self.diff
    }
}

/// A file's letter, its word and its color.
fn mark(t: &Theme, f: &File) -> (&'static str, &'static str, Hsla) {
    match f.state.as_str() {
        "new" => ("A", "New", t.warm),
        "deleted" => ("D", "Deleted", t.bad),
        "renamed" => ("R", "Renamed", t.run),
        "conflict" => ("!", "Has conflicts", t.bad),
        _ => ("M", "Changed", t.cold),
    }
}

fn code_row(t: &Theme, (kind, old, new, text): &(char, u32, u32, SharedString), gutter: f32) -> AnyElement {
    let row = div().h(px(ROW_H)).min_w_full().flex().items_center().font_family(NUM).text_size(crate::ui::font(12.));
    if *kind == 'g' {
        return row.bg(t.bg2).child(div().pl(px(gutter)).text_color(t.faint).child("\u{22ef}")).into_any_element();
    }
    let (sign, c) = match kind {
        'a' => ("+", Some(t.warm)),
        'd' => ("\u{2212}", Some(t.bad)),
        _ => ("", None),
    };
    let n = |n: u32| {
        div()
            .flex_none()
            .w(px(gutter))
            .pr(px(8.))
            .flex()
            .justify_end()
            .text_size(crate::ui::font(11.))
            .text_color(t.faint)
            .child(if n > 0 { n.to_string() } else { String::new() })
    };
    row.when_some(c, |d, c| d.bg(mix(t.bg, c, if t.dark { 0.14 } else { 0.10 })))
        .child(n(*old))
        .child(n(*new))
        .child(div().flex_none().w(px(16.)).text_color(c.unwrap_or(t.faint)).child(sign))
        .child(div().flex_none().pr(px(24.)).whitespace_nowrap().text_color(t.ink).child(text.clone()))
        .into_any_element()
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let w = f32::from(window.viewport_size().width);
        let head = self.head(&t, w, cx);
        let pull = self.pull(&t, cx);
        let form = self.line.read(cx).form(cx);
        if let Some(f) = &form {
            f.update(cx, |f, cx| f.fit(window, cx));
        }
        if std::mem::replace(&mut self.formed, form.is_some()) && form.is_none() {
            window.focus(&self.focus, cx); // (it had the keyboard)
        }
        let notes = self.notes(cx);
        div()
            .id("changes-view")
            .debug_selector(|| "changes-view".into())
            .key_context("Changes")
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &CloseChanges, _, cx| match v.line.read(cx).form(cx).is_some() {
                true => v.line.update(cx, |l, cx| l.unask(cx)),
                false => cx.emit(ChangesEvent::Close { esc: true }),
            }))
            .on_action(cx.listener(|v, _: &NextFile, window, cx| v.keyed(window, cx, |v, cx| v.step(1, cx))))
            .on_action(cx.listener(|v, _: &PrevFile, window, cx| v.keyed(window, cx, |v, cx| v.step(-1, cx))))
            .on_action(cx.listener(|v, _: &PageDown, window, cx| v.keyed(window, cx, |v, cx| v.page(true, cx))))
            .on_action(cx.listener(|v, _: &PageUp, window, cx| v.keyed(window, cx, |v, cx| v.page(false, cx))))
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrev, window, cx| window.focus_prev(cx))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.ink)
            .child(head)
            .children(pull)
            .children(form)
            .children(notes.into_iter().map(|(text, warn)| {
                let c = if warn { t.cold } else { t.dim };
                div()
                    .flex_none()
                    .px(px(14.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .border_b_1()
                    .border_color(t.line)
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.ink2)
                    .child(ui::icon(if warn { "warn" } else { "info" }, 13., c))
                    .child(ui::wrap(text))
            }))
            .child(self.body(&t, w < NARROW, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use serde_json::json;

    struct Page(Entity<View>);
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    /// The changes of a chat on Studio. (No server here: the answers are put in by hand.)
    fn view(cx: &mut TestAppContext) -> (Entity<View>, &mut VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        let mut made = None;
        let (_, vcx) = cx.add_window_view(|window, cx| {
            let line = cx.new(|cx| Line::new(app.clone(), cx));
            let v = cx.new(|cx| View::new(app, line, "studio:a1".into(), cx));
            v.read(cx).focus.clone().focus(window, cx);
            made = Some(v.clone());
            Page(v)
        });
        vcx.run_until_parked();
        (made.unwrap(), vcx)
    }

    fn files(paths: &[&str]) -> Result<Changes, CoreError> {
        let f: Vec<_> = paths.iter().map(|p| json!({"path": p, "state": "changed", "add": 1, "del": 0})).collect();
        Ok(serde_json::from_value(json!({"repo": true, "branch": "fix", "count": f.len(), "files": f})).unwrap())
    }

    fn diff(path: &str, rows: usize) -> Result<Diff, CoreError> {
        let rows: Vec<_> = (1..=rows).map(|i| json!(["a", 0, i, format!("line {i}")])).collect();
        Ok(serde_json::from_value(json!({"path": path, "state": "changed", "patch": rows})).unwrap())
    }

    fn cur(v: &Entity<View>, cx: &VisualTestContext) -> Option<String> {
        v.read_with(cx, |v, _| v.cur.clone())
    }

    #[gpui::test]
    fn the_arrows_go_through_the_files_and_stop_at_the_ends(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |v, cx| v.loaded(v.epoch, files(&["a.py", "b.py", "c.py"]), cx));
        assert_eq!(cur(&v, cx).as_deref(), Some("a.py"), "the first one is open at once");
        cx.simulate_keystrokes("down down down");
        assert_eq!(cur(&v, cx).as_deref(), Some("c.py"));
        cx.simulate_keystrokes("up");
        assert_eq!(cur(&v, cx).as_deref(), Some("b.py"));
        // a fresh look keeps the file, and one that is gone gives way to the first
        v.update(cx, |v, cx| v.loaded(v.epoch, files(&["b.py", "z.py"]), cx));
        assert_eq!(cur(&v, cx).as_deref(), Some("b.py"));
        v.update(cx, |v, cx| v.loaded(v.epoch, files(&["z.py"]), cx));
        assert_eq!(cur(&v, cx).as_deref(), Some("z.py"));
    }

    #[gpui::test]
    fn a_watch_click_cannot_follow_a_replaced_chat(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |v, cx| {
            let (machine, sid) = v.key.split_once(':').unwrap();
            let old = json!({
                "machine":machine, "sid":sid, "watch_action":"watch", "url":"https://github.com/example/repo/pull/2"
            });
            let pull = json!({"repo":true, "pr":{"number":2,"url":old["url"]}});
            v.line.update(cx, |line, cx| line.know(serde_json::from_value(pull).unwrap(), cx));
            assert!(v.line.read(cx).pull().unwrap().pr.is_some());
            let mut stale = old.clone();
            stale["url"] = json!("https://github.com/example/other/pull/2");
            v.watch_action(stale, cx);
            assert!(!v.watch_busy);
            v.follow("other:replacement", cx);
            v.watch_action(old, cx);
            assert!(!v.watch_busy);
        });
    }

    #[gpui::test]
    fn an_answer_from_before_the_last_look_is_dropped(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |v, cx| {
            v.loaded(v.epoch, files(&["a.py"]), cx);
            let before = v.epoch;
            v.only(true, cx);
            assert!(v.list.is_none() && v.loading);
            v.loaded(before, files(&["old.py"]), cx);
            v.took(before, "a.py".into(), diff("a.py", 2), cx);
            assert!(v.list.is_none(), "that was the other list");
            v.loaded(v.epoch, files(&["a.py"]), cx);
            assert!(!matches!(v.read.get("a.py"), Some(Read::Done(_))));
        });
    }

    #[gpui::test]
    fn a_look_that_fails_keeps_what_was_read(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |v, cx| v.loaded(v.epoch, files(&["a.py", "b.py"]), cx));
        cx.run_until_parked();
        v.update(cx, |v, cx| {
            v.took(v.epoch, "a.py".into(), diff("a.py", 2), cx);
            v.refresh(cx);
            v.loaded(v.epoch, Err(CoreError::Unreachable), cx);
            assert!(matches!(v.read.get("a.py"), Some(Read::Done(_))));
            // one picked while the list was on its way is asked for then
            v.refresh(cx);
            v.pick("b.py".into(), cx);
            assert!(!v.read.contains_key("b.py"));
            v.loaded(v.epoch, Err(CoreError::Unreachable), cx);
            assert!(matches!(v.read.get("b.py"), Some(Read::Going)));
        });
    }

    #[gpui::test]
    fn the_form_has_the_keys_while_it_is_open_and_esc_closes_only_it(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        let line = v.read_with(cx, |v, _| v.line.clone());
        v.update(cx, |v, cx| v.loaded(v.epoch, files(&["a.py", "b.py"]), cx));
        line.update(cx, |l, cx| {
            l.show(Some("studio:a1".into()), None, cx);
            l.took("studio:a1", files(&["a.py"]).unwrap(), cx);
            let p = json!({"repo": true, "branch": "fix", "github": "ada/shop", "from": "ada/shop:fix", "base": "main",
                "head": "c1", "sent": "c1", "account": "ada", "confirm": "This opens it.", "gh": "ok", "pushed": "yes"});
            l.know(serde_json::from_value(p).unwrap(), cx);
        });
        cx.run_until_parked();
        let at = cx.debug_bounds("changes-ask").expect("there is a button").center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("pull-form").is_some());
        cx.simulate_keystrokes("down");
        assert_eq!(cur(&v, cx).as_deref(), Some("a.py"), "the person is writing");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("pull-form").is_none() && cx.debug_bounds("changes-view").is_some());
        cx.simulate_keystrokes("down");
        assert_eq!(cur(&v, cx).as_deref(), Some("b.py"), "the files have the keys again");
    }

    #[gpui::test]
    fn late_files_cannot_fill_the_diff_cache(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |v, cx| {
            v.cur = Some("0".into());
            for n in 0..KEEP * 2 {
                v.read.insert(n.to_string(), Read::Going);
            }
            for n in 0..KEEP * 2 {
                v.took(v.epoch, n.to_string(), diff(&n.to_string(), 1), cx);
            }
            assert!(v.read.len() <= KEEP);
            assert!(matches!(v.read.get("0"), Some(Read::Done(_))));
        });
    }

    #[gpui::test]
    fn a_huge_change_draws_only_what_is_on_screen(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        let many: Vec<String> = (0..300).map(|i| format!("data/{i}.json")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        v.update(cx, |v, cx| v.loaded(v.epoch, files(&many), cx));
        cx.run_until_parked(); // (what it asked for itself has failed)
        v.update(cx, |v, cx| v.took(v.epoch, "data/0.json".into(), diff("data/0.json", 3000), cx));
        cx.run_until_parked();
        let shown = v.read_with(cx, |v, _| v.lines.0.borrow().last_item_size.unwrap());
        assert!(shown.contents.height > shown.item.height * 5., "it scrolls instead of growing");
        cx.simulate_keystrokes("pagedown pagedown");
        cx.run_until_parked();
        assert_eq!(v.read_with(cx, |v, _| v.top()), 2 * PAGE);
        // what was read is kept for a while only
        for p in &many[1..40] {
            v.update(cx, |v, cx| {
                v.pick(p.to_string(), cx);
                v.took(v.epoch, p.to_string(), diff(p, 1), cx);
                assert!(v.read.len() <= KEEP);
            });
        }
    }
}
