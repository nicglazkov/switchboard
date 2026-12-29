//! History's Messages: everything that was said in every chat (#169), and beside it the chat a match is in, open at that
//! message. A chat is only read here: nothing starts it. Its text stays in memory and goes into no log.

use std::collections::HashSet;
use std::ops::Range;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, StyledText, Window,
    div, prelude::*, px, relative,
};
use sb_core::api::ApiBrowseRow;
use sb_core::fmt;
use sb_core::said::{self, Chat, Found, Hit, Line, Query};
use sb_core::talk::Page;

use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

/// While a computer still reads its older chats, the same search is made again after this long, this many times.
const AGAIN: Duration = Duration::from_secs(5);
const AGAINS: u8 = 24;

#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Around the message that was found.
    Hit,
    Earlier,
    Later,
}

/// The chat on the right.
struct Open {
    chat: Chat,
    hit: Hit,
    page: Page,
    focus: Option<usize>,
    marks: Vec<Range<usize>>,
    /// There is more after what is here.
    newer: bool,
    going: Option<Way>,
    /// What went wrong, and with which of them: it stands at that button.
    error: Option<(Way, String)>,
    /// The messages whose long paste was opened whole.
    whole: HashSet<u64>,
}

pub struct SaidView {
    app: Entity<AppState>,
    pub(crate) query: Query,
    /// A search, or a chat, asked for since makes an older answer count for nothing.
    repeat: std::sync::Arc<()>,
    seq: u64,
    open_seq: u64,
    found: Found,
    /// The answer to `query` is here.
    here: bool,
    loading: bool,
    error: Option<String>,
    /// The next page didn't come. What is here stays.
    more_error: Option<String>,
    agains: u8,
    /// It was drawn since it last changed: a search nobody sees is not made again.
    drawn: bool,
    open: Option<Open>,
    list: gpui::ListState,
    side: ScrollHandle,
}

fn paste_button(whole: bool, text: &str) -> &'static str {
    if whole {
        "Show less"
    } else if sb_core::find::is_cut(text) {
        "Show start and end"
    } else {
        "Show full message"
    }
}

// Refresh and scroll restoration need only chat identity and order. Leave message text in the list.
fn positions(chats: &[Chat]) -> Found {
    let chats = chats
        .iter()
        .map(|c| Chat { machine: c.machine.clone(), sid: c.sid.clone(), last: c.last, ..Default::default() })
        .collect();
    Found { chats, ..Default::default() }
}

// A click needs one match, not a copy of every other match for each button.
fn preview_chat(c: &Chat) -> Chat {
    Chat {
        machine: c.machine.clone(),
        sid: c.sid.clone(),
        label: c.label.clone(),
        agent: c.agent.clone(),
        title: c.title.clone(),
        folder: c.folder.clone(),
        ..Default::default()
    }
}

impl SaidView {
    pub fn leave_messages(&mut self) {
        self.repeat = Default::default();
        self.seq += 1;
        self.loading = false;
    }

    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> SaidView {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        SaidView {
            app,
            query: Query::default(),
            repeat: Default::default(),
            seq: 0,
            open_seq: 0,
            found: Found::default(),
            here: false,
            loading: false,
            error: None,
            more_error: None,
            agains: 0,
            drawn: false,
            open: None,
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(600.)),
            side: ScrollHandle::new(),
        }
    }

    /// What History's header says beside the search.
    pub fn count(&self) -> String {
        match self.found.total {
            _ if self.loading => "Searching".into(),
            _ if !self.here => String::new(),
            1 => "1 chat".into(),
            n => format!("{n} chats"),
        }
    }

    pub fn ask(&mut self, query: Query, cx: &mut Context<Self>) {
        if self.loading && query == self.query {
            return;
        }
        self.repeat = Default::default();
        self.agains = 0;
        self.more_error = None;
        self.query = query;
        if self.query.text.is_empty() {
            self.seq += 1;
            self.open_seq += 1;
            (self.found, self.here, self.loading, self.error, self.open) = (Found::default(), false, false, None, None);
            self.list.reset(0);
            return cx.notify();
        }
        self.loading = true;
        self.run(None, false, cx);
    }

    /// History is shown again: a computer that was still reading may have more by now.
    pub fn shown_again(&mut self, cx: &mut Context<Self>) {
        if self.here && !self.loading && self.found.partial() {
            self.agains = 0;
            self.run(None, true, cx);
        }
    }

    /// The next page, also after it failed.
    fn show_more(&mut self, cx: &mut Context<Self>) {
        if !self.loading && self.found.next.is_some() {
            (self.loading, self.more_error) = (true, None);
            self.run(self.found.next.clone(), false, cx)
        }
    }

    /// `quiet`: the same search again, as far down as the list goes now. Its answer moves nothing the person is reading.
    fn run(&mut self, before: Option<String>, quiet: bool, cx: &mut Context<Self>) {
        self.seq += 1;
        self.repeat = Default::default();
        let wanted = std::sync::Arc::downgrade(&self.repeat);
        let (seq, more, q) = (self.seq, before.is_some(), self.query.clone());
        let had = if quiet { positions(&self.found.chats).chats } else { Vec::new() };
        let core = self.app.read(cx).core.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ask = move || match quiet {
                true => said::again(&q, &had, |q, before| {
                    wanted.upgrade().ok_or(sb_core::CoreError::Unreachable)?;
                    core.search_said(q, before)
                }),
                false => core.search_said(&q, before.as_deref()),
            };
            let res = cx.background_executor().spawn(async move { ask() }).await;
            let _ = this.update(cx, |s, cx| {
                if s.seq == seq {
                    s.came(res, more, quiet, cx);
                }
            });
        })
        .detach();
    }

    fn came(&mut self, res: Result<Found, sb_core::CoreError>, more: bool, quiet: bool, cx: &mut Context<Self>) {
        self.loading = false;
        if let Ok(page) = &res
            && self.open.as_ref().is_some_and(|o| page.disabled(&o.chat.machine))
        {
            self.open = None;
            self.open_seq += 1;
        }
        match res {
            Ok(f) if more => {
                let had = self.found.chats.len();
                let removed = self.found.chats.iter().any(|c| f.disabled(&c.machine));
                self.found.add(f);
                if removed {
                    self.list.reset(self.found.chats.len());
                } else {
                    self.list.splice(had..had, self.found.chats.len() - had);
                }
                self.again_soon(cx);
            }
            Ok(f) if quiet => {
                let mut top = self.list.logical_scroll_top();
                let old = (top.item_ix > 0 || top.offset_in_item > px(0.)).then(|| positions(&self.found.chats));
                self.found.renew(f);
                // (somebody at the very top wants to see what is newest)
                if let Some(old) = old {
                    top.item_ix = old.place_in(top.item_ix, &self.found.chats);
                }
                self.list.reset(self.found.chats.len());
                self.list.scroll_to(top);
                self.again_soon(cx);
            }
            Ok(f) => {
                (self.found, self.here, self.error) = (f, true, None);
                self.list.reset(self.found.chats.len());
                let first = self.found.chats.first().and_then(|c| Some((preview_chat(c), c.hits.first()?.clone())));
                match first {
                    Some((chat, hit)) => self.show(chat, hit, cx),
                    None => self.open = None,
                }
                self.again_soon(cx);
            }
            Err(_) if quiet => self.again_soon(cx),
            Err(e) if more => {
                self.more_error = Some(said::wrong(&e));
                self.again_soon(cx);
            }
            Err(e) => {
                self.error = Some(said::wrong(&e));
                (self.found, self.here, self.open) = (Found::default(), false, None);
                self.list.reset(0);
            }
        }
        self.drawn = false;
        cx.notify();
    }

    fn again_soon(&mut self, cx: &mut Context<Self>) {
        if !self.found.partial() || self.agains >= AGAINS {
            return;
        }
        let seq = self.seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGAIN).await;
            let _ = this.update(cx, |s, cx| {
                if s.seq == seq && s.drawn {
                    s.agains += 1;
                    s.run(None, true, cx);
                }
            });
        })
        .detach();
    }

    /// Opens the chat at the message that was found.
    fn show(&mut self, chat: Chat, hit: Hit, cx: &mut Context<Self>) {
        self.open = Some(Open {
            chat,
            hit,
            page: Page::default(),
            focus: None,
            marks: Vec::new(),
            newer: false,
            going: None,
            error: None,
            whole: HashSet::new(),
        });
        self.read(Way::Hit, cx);
    }

    fn read(&mut self, way: Way, cx: &mut Context<Self>) {
        let Some(o) = self.open.as_mut().filter(|o| way == Way::Hit || o.going.is_none()) else { return };
        let (what, at) = match way {
            Way::Hit => ("at", Some(o.hit.o)),
            Way::Earlier => ("before", o.page.before()),
            Way::Later => ("from", o.page.after()),
        };
        let Some(at) = at else { return };
        (o.going, o.error) = (Some(way), None);
        self.open_seq += 1;
        let seq = self.open_seq;
        let (m, sid) = (o.chat.machine.clone(), o.chat.sid.clone());
        let core = self.app.read(cx).core.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.transcript_from(&m, &sid, what, at) }).await;
            let _ = this.update(cx, |s, cx| {
                if s.open_seq == seq {
                    s.was_read(way, at, res, cx);
                }
            });
        })
        .detach();
    }

    fn was_read(
        &mut self,
        way: Way,
        at: u64,
        res: Result<sb_core::talk::ApiTranscript, sb_core::CoreError>,
        cx: &mut Context<Self>,
    ) {
        let Some(o) = self.open.as_mut() else { return };
        o.going = None;
        match res {
            Err(e) => {
                o.error = Some((
                    way,
                    format!(
                        "Couldn't load this chat from {}. {e} Check that the computer is online and try again.",
                        place_label(&o.chat)
                    ),
                ));
            }
            Ok(t) => {
                if way != Way::Earlier {
                    o.newer = t.newer == Some(true);
                }
                let had = said::lines(&o.page, o.hit.o).0.len();
                match way {
                    Way::Hit => o.page.take(None, t),
                    Way::Later => o.page.take(Some(at), t),
                    Way::Earlier => o.page.take_older(at, t),
                }
                let (lines, hit) = said::lines(&o.page, o.hit.o);
                let hit = said::line_of(&o.hit, &lines, hit);
                o.focus = hit;
                o.marks = hit.map(|n| o.hit.marks(lines[n].text())).unwrap_or_default();
                // (the first child is the button for what came before)
                let first = usize::from(o.page.before().is_some());
                match way {
                    Way::Hit => self.side.scroll_to_top_of_item(hit.map_or(0, |n| n + first)),
                    Way::Earlier => self.side.scroll_to_top_of_item(lines.len().saturating_sub(had) + first),
                    Way::Later => {}
                }
            }
        }
        cx.notify();
    }

    /// A long paste is opened whole, or cut again.
    fn fold(&mut self, o: u64, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut() {
            if !open.whole.remove(&o) {
                open.whole.insert(o);
            }
            cx.notify();
        }
    }

    /// What stands where the matches would be, and whether it is an error.
    fn words(&self) -> Option<(String, bool)> {
        if let Some(e) = &self.error {
            return Some((format!("Couldn't search your messages. {e} Check the connection and try again."), true));
        }
        let text = match self.here {
            _ if !self.found.chats.is_empty() => return None,
            true => "No matching messages. Try fewer words. Each message must contain every word you enter.",
            false => {
                "Search messages you and your agents wrote. Older helpers search only Claude Code and Codex chats."
            }
        };
        Some((text.into(), false))
    }

    // ---------- drawing ----------

    fn hit(&self, t: &Theme, chat: &Chat, n: usize, h: &Hit, now: f64, cx: &Context<Self>) -> AnyElement {
        let key = chat.key();
        let on = self.open.as_ref().is_some_and(|o| &o.hit == h && o.chat.key() == key);
        let (text, marks) = h.line();
        let who = if h.yours() { "You" } else { chat.agent_name() };
        let hover = t.hover;
        let (c2, h2) = (preview_chat(chat), h.clone());
        ui::focusable(div().id(SharedString::from(format!("said-{key}-{n}-{}", h.o))), t)
            .debug_selector(move || format!("said-hit-{n}"))
            .role(Role::Button)
            .aria_label(format!("{who}: {text}"))
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .flex()
            .items_start()
            .gap(px(10.))
            .rounded(px(ui::R_ITEM))
            .cursor_pointer()
            .text_size(crate::ui::font(12.5))
            .line_height(relative(1.45))
            .when(on, |d| d.bg(t.sel))
            .when(!on, |d| d.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show(c2.clone(), h2.clone(), cx)))
            .child(div().flex_none().w(px(46.)).text_color(t.faint).child(who))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(if on { t.ink } else { t.ink2 })
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(marked(t, text, marks)),
            )
            .child(when(t, h.ts, now))
            .into_any_element()
    }

    fn chat(&self, t: &Theme, i: usize, now: f64, cx: &Context<Self>) -> Div {
        let Some(c) = self.found.chats.get(i) else { return div() };
        let more = match c.more() {
            0 => None,
            1 => Some("1 earlier match in this chat".to_string()),
            n => Some(format!("{n} earlier matches in this chat")),
        };
        div()
            .pt(px(if i == 0 { 10. } else { 14. }))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .px(px(10.))
                    .pb(px(2.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(crate::acct_ui::said_mark(t, self.runs(c, cx), 13.5 * 1.35))
                    .child(
                        named(t, c)
                            .flex_1()
                            .text_size(crate::ui::font(13.5))
                            .line_height(relative(1.35))
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.45))
                            .text_size(crate::ui::font(12.))
                            .line_height(crate::ui::font(13.5 * 1.35))
                            .text_color(t.faint)
                            .line_clamp(1)
                            .text_ellipsis()
                            .child(place(c)),
                    ),
            )
            .children(c.hits.iter().enumerate().map(|(n, h)| self.hit(t, c, n, h, now, cx)))
            .children(more.map(|m| div().pl(px(66.)).text_size(crate::ui::font(12.)).text_color(t.faint).child(m)))
    }

    fn runs(&self, c: &Chat, cx: &App) -> sb_core::accounts::Runs {
        let app = self.app.read(cx);
        match app.snap.session(&c.key()) {
            Some(s) => app.runs(s),
            None => {
                let rows = app.snap.machine(&c.machine).map(|m| m.accounts.as_slice()).unwrap_or_default();
                sb_core::accounts::past_runs(c.agent.as_deref(), c.model.as_deref(), rows)
            }
        }
    }

    /// Which computers the results lack something of.
    fn gaps(&self, t: &Theme) -> Option<Div> {
        let gaps = self.found.gaps();
        (!gaps.is_empty()).then(|| {
            div()
                .flex_none()
                .mx(px(10.))
                .mt(px(10.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(ui::R_CTRL))
                .bg(t.chip_bg)
                .flex()
                .flex_col()
                .gap(px(3.))
                .text_size(crate::ui::font(12.5))
                .line_height(relative(1.4))
                .text_color(t.chip_ink)
                .children(gaps.into_iter().map(ui::wrap))
        })
    }

    fn reader(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let Some(o) = &self.open else { return div().into_any_element() };
        let row = ApiBrowseRow {
            machine: o.chat.machine.clone(),
            sid: o.chat.sid.clone(),
            label: Some(o.chat.label.clone()),
            title: Some(o.chat.title().to_string()),
            agent: o.chat.agent.clone(),
            ..Default::default()
        };
        let action = if sb_core::accounts::Agent::known(row.agent.as_deref()).is_some_and(|a| a.is_acp()) {
            "Open chat"
        } else {
            "Open terminal"
        };
        let mut sub = place(&o.chat);
        if let Some(ts) = o.hit.ts {
            sub.push_str(&format!(" · {}, {}", fmt::md(ts), fmt::time(ts)));
        }
        let head = div()
            .flex_none()
            .px(px(20.))
            .py(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.rule)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(named(t, &o.chat).text_size(crate::ui::font(14.5)).font_weight(FontWeight::BOLD))
                    .child(
                        div()
                            .text_size(crate::ui::font(12.))
                            .text_color(t.dim)
                            .line_clamp(1)
                            .text_ellipsis()
                            .child(sub),
                    ),
            )
            .child(
                ui::line_btn(t, "said-term", 30.)
                    .px(px(12.))
                    .text_size(crate::ui::font(12.5))
                    .child(ui::icon("term", 13., t.dim))
                    .aria_label(action)
                    .child(action)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        crate::browser::open_chat(&this.app.clone(), &row, cx)
                    })),
            );
        let (lines, _) = said::lines(&o.page, o.hit.o);
        let step = |id: &'static str, label: &'static str, way: Way| {
            let label = if o.going == Some(way) { "Loading" } else { label };
            let error = o.error.as_ref().filter(|(w, _)| *w == way).map(|(_, e)| beside(t, id, e));
            div().flex_none().flex().flex_col().items_center().gap(px(4.)).children(error).child(
                ui::ghost(t, id, Some(label), None)
                    .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.read(way, cx))),
            )
        };
        let mut col = div()
            .id("said-page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.side)
            .px(px(20.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.));
        if o.page.before().is_some() {
            col = col.child(step("said-earlier", "Show earlier", Way::Earlier));
        }
        let none = lines.is_empty();
        for (n, line) in lines.into_iter().enumerate() {
            let on = o.focus == Some(n);
            let text = |s: String| {
                let marks = if on { o.marks.clone() } else { Vec::new() };
                marked(t, s, marks)
            };
            // The message that was found: a line down its side.
            let found = |d: Div| if on { d.border_l_2().border_color(t.accent).pl(px(12.)) } else { d };
            col = col.child(match line {
                Line::You(s) => found(div()).flex_none().w_full().flex().justify_end().child(
                    div()
                        .min_w_0()
                        .max_w(relative(0.86))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(ui::R_CARD))
                        .bg(t.sel)
                        .text_size(crate::ui::font(13.5))
                        .line_height(relative(1.5))
                        .child(text(s)),
                ),
                Line::Pasted { o: from, text } => {
                    let marks = if on { o.marks.clone() } else { Vec::new() };
                    let whole = o.whole.contains(&from);
                    let cut = said::short(&text, &marks);
                    let button = cut.is_some().then(|| {
                        ui::ghost(t, ("said-paste", from), Some(paste_button(whole, &text)), None)
                            .debug_selector(move || format!("said-paste-{from}"))
                            .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| s.fold(from, cx)))
                    });
                    let (text, marks) = cut.filter(|_| !whole).unwrap_or((text, marks));
                    found(div()).flex_none().w_full().flex().justify_end().child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.86))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(ui::R_CARD))
                            .border_1()
                            .border_color(t.rule)
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(4.))
                            .child(div().text_size(crate::ui::font(11.5)).text_color(t.faint).child("Pasted"))
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .text_size(crate::ui::font(12.5))
                                    .line_height(relative(1.5))
                                    .text_color(t.ink2)
                                    .child(marked(t, text, marks)),
                            )
                            .children(button),
                    )
                }
                Line::Agent(s) => found(div())
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .text_size(crate::ui::font(13.5))
                    .line_height(relative(1.55))
                    .child(text(s)),
                Line::Note(s) | Line::Steps(s) => div()
                    .flex_none()
                    .w_full()
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.dim)
                    .line_clamp(1)
                    .text_ellipsis()
                    .child(s),
            });
        }
        if o.newer {
            col = col.child(step("said-later", "Show later", Way::Later));
        }
        if let Some((Way::Hit, e)) = &o.error {
            col = col.child(note(t, e.clone(), true));
        } else if o.going == Some(Way::Hit) && none {
            col = col.child(
                ui::loading(t, "said-read", format!("Loading messages from {}", o.chat.label))
                    .text_size(crate::ui::font(12.5)),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(div().relative().flex_1().min_h_0().child(col).child(ui::scrollbar(&self.side)))
            .into_any_element()
    }
}

/// A chat's name on one line, with the tag it has ("fresh").
fn named(t: &Theme, c: &Chat) -> Div {
    let (topic, tag) = sb_core::names::split(c.title());
    let topic = div().min_w_0().line_clamp(1).text_ellipsis().child(topic.to_string());
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_color(t.ink)
        .child(topic)
        .children(tag.map(|x| ui::tag(t, &x)))
}

fn place_label(c: &Chat) -> &str {
    if c.label.is_empty() { &c.machine } else { &c.label }
}

/// "Studio · ~/code/site"
fn place(c: &Chat) -> String {
    let label = place_label(c);
    match c.folder.as_deref().filter(|f| !f.is_empty()) {
        Some(f) => format!("{label} · {f}"),
        None => label.to_string(),
    }
}

fn when(t: &Theme, ts: Option<f64>, now: f64) -> Div {
    div()
        .flex_none()
        .w(px(34.))
        .flex()
        .justify_end()
        .font_family(NUM)
        .text_size(crate::ui::font(11.5))
        .text_color(t.faint)
        .children(ts.map(|x| fmt::sago(x, now)))
}

fn note(t: &Theme, text: impl Into<SharedString>, bad: bool) -> Div {
    ui::wrap(text)
        .px(px(10.))
        .py(px(18.))
        .text_size(crate::ui::font(13.))
        .line_height(relative(1.45))
        .text_color(if bad { t.bad } else { t.dim })
}

/// Why a button's page didn't come. It stands at that button, which tries again.
fn beside(t: &Theme, id: &'static str, text: &str) -> Div {
    ui::wrap(text.to_string())
        .debug_selector(move || format!("{id}-error"))
        .text_size(crate::ui::font(12.5))
        .line_height(relative(1.45))
        .text_color(t.bad)
}

fn marked(t: &Theme, text: String, marks: Vec<Range<usize>>) -> StyledText {
    let (over, _) = crate::find::mark(t, false);
    let look = HighlightStyle { background_color: Some(over), ..Default::default() };
    StyledText::new(text).with_highlights(marks.into_iter().map(|r| (r, look)))
}

impl Render for SaidView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = true;
        let t = Theme::get(cx);
        let words = self.words().map(|(text, bad)| {
            if self.loading && !bad {
                ui::loading(&t, "said-load", "Searching chat messages").px(px(10.)).py(px(18.))
            } else {
                note(&t, text, bad)
            }
        });
        let more = self.found.next.is_some() && self.error.is_none();
        let n = self.found.chats.len() + usize::from(more);
        if self.list.item_count() != n {
            let had = self.list.item_count();
            if n > had { self.list.splice(had..had, n - had) } else { self.list.splice(n..had, 0) }
        }
        let list = gpui::list(
            self.list.clone(),
            cx.processor(move |this, ix: usize, _, cx| {
                let t = Theme::get(cx);
                let line = if ix < this.found.chats.len() {
                    this.chat(&t, ix, AppState::now(), cx)
                } else {
                    let b = ui::line_btn(&t, "said-more", 30.).px(px(12.)).text_size(crate::ui::font(12.5));
                    let error =
                        this.more_error.as_ref().map(|e| format!("Couldn't load more results. {e} Choose Try again."));
                    let label = match &error {
                        _ if this.loading => "Loading more",
                        Some(_) => "Try again",
                        None => "Show more",
                    };
                    div()
                        .py(px(14.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .children(error.map(|e| beside(&t, "said-more", &e)))
                        .child(
                            b.debug_selector(|| "said-more".into())
                                .child(label)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_more(cx))),
                        )
                };
                div().px(px(10.)).child(line).into_any_element()
            }),
        )
        .size_full();
        let left = div().flex_1().min_w_0().h_full().flex().flex_col().children(self.gaps(&t));
        let left = match words {
            Some(w) => left.child(div().px(px(10.)).child(w)),
            None => left.child(div().relative().flex_1().min_h_0().child(list).child(ui::scrollbar(&self.list))),
        };
        div().size_full().flex().text_color(t.ink).child(left).children(self.open.is_some().then(|| {
            div().flex_1().min_w_0().h_full().border_l_1().border_color(t.rule).bg(t.panel).child(self.reader(&t, cx))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn shortened_paste_is_never_called_whole() {
        assert_eq!(paste_button(false, "before\n[...]\nafter"), "Show start and end");
        assert_eq!(paste_button(false, "short"), "Show full message");
    }

    #[gpui::test]
    fn leaving_messages_stops_repeats(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, _| {
            let old = std::sync::Arc::downgrade(&s.repeat);
            s.leave_messages();
            assert!(old.upgrade().is_none());
        });
    }

    fn found(v: serde_json::Value) -> Found {
        serde_json::from_value(v).unwrap()
    }

    fn two() -> serde_json::Value {
        serde_json::json!({"total": 2, "chats": [
            {"machine": "studio", "label": "Studio", "sid": "a", "title": "Shop", "last": 9, "count": 2, "hits": [
                {"o": 40, "ts": 9, "who": "you", "parts": [["the ", false], ["header", true]]},
                {"o": 5, "ts": 8, "who": "agent", "parts": [["header", true]]}]},
            {"machine": "tower", "label": "Tower", "sid": "b", "title": "Site", "agent": "codex", "last": 7, "count": 1,
             "hits": [{"o": 1, "ts": 7, "who": "agent", "parts": [["header", true]]}]}]})
    }

    fn view(cx: &mut TestAppContext) -> (Entity<SaidView>, &mut gpui::VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        // (nobody answers there: a test tells the view itself what came)
        let servers = vec!["http://127.0.0.1:1".to_string()];
        app.update(cx, |s, _| {
            let cache_dir = s.core.cache_dir();
            let core = sb_core::Core::new(sb_core::CoreConfig { servers, cache_dir, ..Default::default() });
            s.core = std::sync::Arc::new(core);
        });
        cx.add_window_view(|_, cx| SaidView::new(app, cx))
    }

    fn at(v: &Entity<SaidView>, cx: &mut gpui::VisualTestContext) -> Option<(String, u64)> {
        v.read_with(cx, |s, _| s.open.as_ref().map(|o| (o.chat.key(), o.hit.o)))
    }

    #[gpui::test]
    fn the_newest_match_opens_and_a_click_opens_another(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| s.came(Ok(found(two())), false, false, cx));
        cx.run_until_parked();
        assert_eq!(at(&v, cx), Some(("studio:a".into(), 40)));
        let b = cx.debug_bounds("said-hit-1").expect("the chat's second match");
        cx.simulate_click(b.center(), Default::default());
        cx.run_until_parked();
        assert_eq!(at(&v, cx), Some(("studio:a".into(), 5)));
        // the same search again, with more by now: what the person opened stays
        v.update(cx, |s, cx| s.came(Ok(found(two())), false, true, cx));
        assert_eq!(at(&v, cx), Some(("studio:a".into(), 5)));
    }

    #[gpui::test]
    fn an_older_answer_and_an_emptied_box_leave_nothing(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| {
            s.came(Ok(found(two())), false, false, cx);
            let old = s.open_seq;
            s.ask(Query::default(), cx);
            assert!(s.found.chats.is_empty() && s.open.is_none() && s.count().is_empty());
            assert_ne!(s.open_seq, old, "a chat still being read is not opened anymore");
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_opened_chat_reads_on_both_ways(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        let slice = |v: serde_json::Value| Ok(serde_json::from_value(v).unwrap());
        v.update(cx, |s, cx| {
            s.came(Ok(found(two())), false, false, cx);
            let t = serde_json::json!({"start": 30, "end": 50, "more": true, "newer": true,
                "items": [{"k": "user", "o": 40, "text": "the header"}]});
            s.was_read(Way::Hit, 40, slice(t), cx);
            let t = serde_json::json!({"start": 50, "end": 60, "items": [{"k": "text", "o": 50, "text": "Done"}]});
            s.was_read(Way::Later, 50, slice(t), cx);
            let t = serde_json::json!({"start": 0, "end": 30, "items": [{"k": "text", "o": 0, "text": "Hello"}]});
            s.was_read(Way::Earlier, 30, slice(t), cx);
            let o = s.open.as_ref().unwrap();
            let (lines, at) = said::lines(&o.page, 40);
            assert_eq!(
                lines,
                [Line::Agent("Hello".into()), Line::You("the header".into()), Line::Agent("Done".into())]
            );
            assert_eq!(o.focus, Some(1));
            assert_eq!(o.marks, vec![4..10]);
            assert_eq!((at, o.newer, o.page.before()), (1..2, false, None));
        });
        cx.run_until_parked();
    }

    /// `n` chats from the `from`th on, and what the page after them asks with.
    fn some(from: usize, n: usize, next: Option<&str>) -> Found {
        let chat = |i: usize| {
            serde_json::json!({"machine": "studio", "label": "Studio", "sid": format!("s{i:03}"), "title": "Shop",
                "last": 1000 - i, "count": 1, "hits": [{"o": 1, "who": "you", "parts": [["header", true]]}]})
        };
        let chats: Vec<_> = (from..from + n).map(chat).collect();
        found(serde_json::json!({"total": 90, "chats": chats, "next": next}))
    }

    #[test]
    fn a_refresh_and_preview_leave_other_matches_in_the_list() {
        let results = some(10, 30, None);
        let old = positions(&results.chats);
        assert_eq!(old.place_in(2, &some(5, 35, None).chats), 7);
        assert_eq!(old.chats[29].last, results.chats[29].last);
        assert!(old.chats.iter().all(|c| c.hits.is_empty()));
        let first = &results.chats[0];
        let preview = preview_chat(first);
        assert_eq!(preview.key(), first.key());
        assert_eq!(preview.title(), first.title());
        assert!(preview.hits.is_empty() && !first.hits.is_empty());
    }

    fn reading(mut f: Found) -> Found {
        f.reading = vec![said::Reading { machine: "tower".into(), partial: true, ..Default::default() }];
        f
    }

    fn failed() -> Result<Found, sb_core::CoreError> {
        Err(sb_core::CoreError::Timeout)
    }

    #[gpui::test]
    fn turning_search_off_also_closes_the_preview(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| {
            s.came(Ok(some(0, 2, Some("n"))), false, false, cx);
            assert!(s.open.is_some());
            let off = found(serde_json::json!({"chats": [], "missing": [{"machine":"studio","why":"off"}]}));
            s.came(Ok(off), true, false, cx);
            assert!(s.open.is_none() && s.found.chats.is_empty());
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_failed_show_more_keeps_the_matches_and_can_be_tried_again(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| {
            s.came(Ok(some(0, 2, Some("n"))), false, false, cx);
            s.loading = true;
            s.came(failed(), true, false, cx);
            assert_eq!((s.found.chats.len(), s.words()), (2, None));
        });
        cx.run_until_parked();
        cx.debug_bounds("said-hit-0").expect("the matches are still there");
        cx.debug_bounds("said-more-error").expect("the error is at the button");
        v.update(cx, |s, cx| {
            s.show_more(cx);
            assert!(s.loading && s.more_error.is_none());
            let mut f = some(2, 2, None);
            f.missing = vec![said::Missing { label: "Laptop".into(), ..Default::default() }];
            s.came(Ok(f), true, false, cx);
            assert_eq!((s.found.chats.len(), s.found.gaps().len()), (4, 1), "a later page names its computers");
        });
    }

    #[gpui::test]
    fn the_list_goes_on_filling_after_show_more_and_keeps_its_place(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| {
            s.came(Ok(reading(some(10, 30, Some("n")))), false, false, cx);
            s.loading = true;
            s.came(Ok(some(40, 30, Some("m"))), true, false, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(AGAIN + Duration::from_secs(1));
        cx.run_until_parked();
        v.update(cx, |s, cx| {
            assert_eq!(s.agains, 1, "it asks again after Show more too");
            assert_eq!(s.found.chats.len(), 60, "an answer that didn't come takes nothing away");
            let top = gpui::ListOffset { item_ix: 35, offset_in_item: px(7.) };
            s.list.scroll_to(top);
            // five more came in above
            s.came(Ok(reading(some(5, 65, Some("m")))), false, true, cx);
            let now = s.list.logical_scroll_top();
            assert_eq!((s.found.chats.len(), now.item_ix, now.offset_in_item), (65, 40, px(7.)));
            // a failed page doesn't end it either
            s.came(failed(), true, false, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(AGAIN + Duration::from_secs(1));
        cx.run_until_parked();
        v.read_with(cx, |s, _| assert!(s.agains >= 2));
    }

    #[gpui::test]
    fn a_failed_show_earlier_says_so_at_its_button(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| {
            s.came(Ok(found(two())), false, false, cx);
            let t = serde_json::json!({"start": 30, "end": 50, "more": true,
                "items": [{"k": "user", "o": 40, "text": "the header\n".repeat(40)}]});
            s.was_read(Way::Hit, 40, Ok(serde_json::from_value(t).unwrap()), cx);
            s.open_seq += 1; // (the read that `came` began counts for nothing)
            s.was_read(Way::Earlier, 30, Err(sb_core::CoreError::Timeout), cx);
        });
        cx.run_until_parked();
        cx.debug_bounds("said-earlier-error").expect("the error is at the button");
        v.read_with(cx, |s, _| assert_eq!(s.open.as_ref().unwrap().page.before(), Some(30), "it can be tried again"));
    }

    #[gpui::test]
    fn a_pasted_text_is_shown_and_opens_whole(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        v.update(cx, |s, cx| {
            s.came(Ok(found(two())), false, false, cx);
            let paste = "line\n".repeat(60) + "the header";
            let t = serde_json::json!({"start": 40, "end": 50, "items": [{"k": "user", "o": 40, "text": "", "paste": paste}]});
            s.was_read(Way::Hit, 40, Ok(serde_json::from_value(t).unwrap()), cx);
            s.open_seq += 1;
        });
        cx.run_until_parked();
        let b = cx.debug_bounds("said-paste-40").expect("the button that opens it");
        cx.simulate_click(b.center(), Default::default());
        cx.run_until_parked();
        v.read_with(cx, |s, _| assert!(s.open.as_ref().unwrap().whole.contains(&40)));
        let whole = cx.debug_bounds("said-paste-40").expect("it can be cut again");
        assert!(whole.top() > b.top() + px(300.), "all 61 lines are there");
    }

    #[gpui::test]
    fn it_says_which_chats_it_looks_through(cx: &mut TestAppContext) {
        let (v, cx) = view(cx);
        let (text, bad) = v.read_with(cx, |s, _| s.words()).unwrap();
        assert!(text.contains("Claude Code and Codex chats") && !bad, "{text}");
    }
}
