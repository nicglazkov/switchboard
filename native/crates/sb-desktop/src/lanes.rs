//! The Lanes board: machines down the left, states across (Needs you, Working, Warm
//! now, Gone cold, Quiet). Above it, the status line (the server's note, from notes.py) with "Stopped today" on its
//! right, and, only while it matters, a slim strip for chats that are open but not in use. Details float in a sheet
//! over the board.

use gpui::{
    AnimationExt, AnyElement, ClickEvent, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::api::ApiCleanItem;
use sb_core::board::{self, Column};
use sb_core::{Lamp, Session, fmt, names};

use crate::state::clean_key;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// The board's layout at a window width: the side padding and the machine column.
#[derive(Clone, Copy)]
pub struct Geo {
    pub pad: f32,
    pub label: f32,
    pub wide: bool,
    /// Room kept free on the right for the detail sheet, so no column sits hidden under it.
    pub sheet: f32,
    /// The grid's narrowest width (machine column and five state columns); the board scrolls sideways below it.
    pub grid_min: f32,
}

/// The narrowest a state column gets before the board scrolls sideways instead (a card's name needs this much
/// beside its pills to read as words). The five share the row a little unevenly (view::grid_row: Quiet, one line a
/// chat, takes less), so at this floor a card column is 212 px. Low enough that a 1280 px window, the size of
/// many laptop screens, shows all five without scrolling.
const COL_MIN: f32 = 204.;
/// The machine column: roomy where the window has the width to spare, else just wide enough.
const LABEL_WIDE: f32 = 196.;
const LABEL: f32 = 150.;
/// The gaps between the grid's six columns (view::grid_row).
const GAPS: f32 = 50.;

impl Geo {
    /// `sheet`: the detail sheet's width when it is open, else 0.
    pub fn at(w: f32, solo: bool, sheet: f32) -> Geo {
        let wide = w >= 1280.;
        let pad = if wide { ui::EDGE } else { 14. };
        let sheet = if sheet > 0. { sheet + 24. } else { 0. };
        // The machine column gives way first: next to the sheet, and in a window where the roomy one would push
        // the last state column off the edge (1280 to about 1300 wide).
        let label = if solo {
            0.
        } else if sheet > 0. {
            132.
        } else if wide && w - pad * 2. >= LABEL_WIDE + 5. * COL_MIN + GAPS {
            LABEL_WIDE
        } else {
            LABEL
        };
        Geo { pad, label, wide, sheet, grid_min: label + 5. * COL_MIN + GAPS }
    }

    /// The width the board has to itself: the window less the sheet.
    pub fn board_w(&self, w: f32) -> f32 {
        (w - self.sheet).max(0.)
    }

    /// True when the five columns do not fit next to the sheet, so the grid scrolls sideways.
    pub fn scrolls(&self, w: f32) -> bool {
        self.board_w(w) - self.pad * 2. < self.grid_min
    }
}

/// The machine column's narrowest width that still fits a name beside its two buttons.
const NAME_ROOM: f32 = 160.;

/// Column names as the board heads say them.
pub fn col_name(c: Column) -> &'static str {
    match c {
        Column::Need => "Needs you",
        Column::Run => "Working",
        Column::Warm => "Warm now",
        Column::Cold => "Gone cold",
        Column::Quiet => "Quiet",
    }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn os_name(os: Option<&str>) -> String {
    match os.unwrap_or("") {
        "mac" | "macos" | "darwin" => "macOS".into(),
        "windows" => "Windows".into(),
        "linux" => "Linux".into(),
        o => o.to_string(),
    }
}

/// Quiet rows shown per machine (the column grows to fit them, it never scrolls): the newest QUIET_KEEP idle chats,
/// however old. Past that they are in History.
pub const QUIET_CAP: usize = sb_core::board::QUIET_KEEP;

/// A Quiet cell's rows, newest first: the ones it shows, and how many are left to History (past QUIET_CAP). A lane in
/// its own window shows them all.
pub fn quiet_rows<'a>(
    snap: &'a sb_core::model::Snapshot,
    _now: f64,
    keys: &[String],
    all: bool,
) -> (Vec<&'a Session>, usize) {
    let mut rows: Vec<&Session> = keys.iter().filter_map(|k| snap.session(k)).collect();
    rows.sort_by(|a, b| b.active.total_cmp(&a.active));
    let rest = if all { 0 } else { rows.len().saturating_sub(QUIET_CAP) };
    if !all {
        rows.truncate(QUIET_CAP);
    }
    (rows, rest)
}

impl BoardView {
    pub fn board_area(&self, c: &Ctx, g: Geo, w: f32) -> AnyElement {
        let t = c.t;
        let app = c.app;
        if app.snap.machines.is_empty() {
            // No server to show (firstrun.rs): the first run searches the local network; a saved address that does
            // not answer takes a typed one or a search; a server that was just picked is being connected to.
            if self.find_shot || app.core.needs_server() {
                return self.server_screen(c, true, "");
            }
            // Just paired with a code, and the home computer has not answered yet: "Paired. Opening the board."
            if !app.live && self.join_wanted(c, false) {
                return self.join_screen(c, false);
            }
            if let Some(e) = &app.error {
                return self.server_screen(c, false, e);
            }
            if !app.live
                && let Some(f) = &self.joining
            {
                return self.joining_screen(c, f);
            }
            if app.live {
                // Connected, and the server has no machines yet (a server just set up here).
                let add = ui::setup_btn(&t, "board-add-machine", "Add a machine")
                    .on_click(|_: &ClickEvent, _, cx| crate::files::open_pair(cx));
                return div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(16.))
                    .px(px(16.))
                    .child(ui::mark(&t, 28.))
                    .child(div().w_full().max_w(px(540.)).child(ui::setup_card(
                        &t,
                        "plus",
                        "No machines yet",
                        "Switchboard is running. Add the computers where Claude Code runs, this one too, and their \
                         chats show up here.",
                        Some(add.into_any_element()),
                    )))
                    .into_any_element();
            }
            let (title, sub) = (
                "Connecting to Switchboard".to_string(),
                "The board shows up as soon as the computer that runs Switchboard answers.".to_string(),
            );
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(ui::mark(&t, 28.))
                .child(div().mt(px(6.)).text_size(px(16.)).font_weight(FontWeight::BOLD).text_color(t.ink).child(title))
                .child(div().max_w(px(440.)).text_size(px(13.)).text_color(t.dim).text_center().child(sub))
                .into_any_element();
        }
        let hidden = app.hidden_set();
        let b = board::build(&app.snap, c.now, &hidden, self.solo.as_deref());
        let heads: Vec<AnyElement> =
            Column::ALL.iter().map(|col| self.lane_head(c, *col, b.column_counts[col.index()] as usize)).collect();
        let rows: Vec<AnyElement> = b
            .lanes
            .iter()
            .map(|lane| {
                let shut = self.solo.is_none() && app.is_shut(&lane.machine);
                self.machine_row(c, lane, g, shut)
            })
            .collect();
        let head = crate::view::grid_row((g.label > 0.).then(|| div().w(px(g.label)).into_any_element()), heads)
            .border_b_1()
            .border_color(t.line);
        let lanes = div()
            .id("lanes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.board_scroll)
            .pb(px(40.))
            .children(rows)
            // Computers but not one chat on any of them: say what starts one, instead of five empty columns.
            .when(self.solo.is_none() && app.snap.sessions().is_empty(), |d| {
                d.child(
                    div()
                        .pt(px(28.))
                        .flex()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(t.dim)
                        .child("No chats yet. Press N to start one on any of these computers."),
                )
            });
        let lanes =
            div().flex_1().min_h_0().relative().flex().flex_col().child(lanes).child(ui::scrollbar(&self.board_scroll));
        // Next to the detail sheet the columns share what is left; when that is too little for five columns,
        // the heads and rows scroll sideways together rather than slide under the sheet.
        let grid = if g.scrolls(w) {
            // A column cut by the window's edge fades out there, so it reads as "more this way" and never as
            // text that was simply chopped. The fade leaves an end once the board is scrolled all the way to it.
            let (left, right) = x_fades(g.grid_min, g.board_w(w) - g.pad * 2., f32::from(self.lanes_x.offset().x));
            let bg = t.bg;
            let fade = |at_left: bool| {
                let (from, to) = if at_left { (bg, bg.opacity(0.)) } else { (bg.opacity(0.), bg) };
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(X_FADE))
                    .when(at_left, |d| d.left(px(g.pad)))
                    .when(!at_left, |d| d.right(px(g.pad)))
                    .bg(gpui::linear_gradient(90., gpui::linear_color_stop(from, 0.), gpui::linear_color_stop(to, 1.)))
            };
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .px(px(g.pad))
                .child(
                    div().id("lanes-x").size_full().overflow_x_scroll().track_scroll(&self.lanes_x).child(
                        div()
                            .w(px(g.grid_min))
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(div().flex_none().child(head))
                            .child(lanes),
                    ),
                )
                .when(left, |d| d.child(fade(true)))
                .when(right, |d| d.child(fade(false)))
        } else {
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .px(px(g.pad))
                .child(div().flex_none().child(head))
                .child(lanes)
        };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            // The status line sits above the sheet's top edge, so only what is beside the sheet makes room for it.
            .child(self.sub_bar(c, g))
            .children(self.spare_strip(c, g).map(|s| div().pr(px(g.sheet)).child(s)))
            .child(div().flex_1().min_h_0().min_w_0().flex().flex_col().pr(px(g.sheet)).child(grid))
            .into_any_element()
    }

    /// The status line: the server's note (or a calm word), its one action, and "Stopped today" on the right.
    fn sub_bar(&self, c: &Ctx, g: Geo) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        if let Some(away) = c.app.away() {
            return self.away_bar(c, g, away).into_any_element();
        }
        let note = c.app.snap.plan.note.clone();
        let (dot, text) = match &note {
            Some(n) => (
                match n.tone.as_str() {
                    "need" => t.need,
                    "warm" => t.warm,
                    "warn" => t.cold,
                    "bad" => t.bad,
                    _ => t.faint,
                },
                n.text.clone(),
            ),
            None => (t.idle, "Nothing needs you right now.".to_string()),
        };
        let key = note.as_ref().and_then(|n| n.key()).filter(|k| c.app.snap.session(k).is_some());
        let act: Option<(&str, String)> = match (&note, key) {
            (Some(n), Some(k)) if n.kind == "need" => Some(("Open", k)),
            (Some(_), Some(k)) => Some(("Reply now", k)),
            (Some(n), None) if matches!(n.kind.as_str(), "week" | "five" | "burn" | "pace") => {
                Some(("Plan details", String::new()))
            }
            _ => None,
        };
        div()
            .flex_none()
            .min_h(px(52.))
            .px(px(g.pad))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(14.))
            .child(div().flex_none().size(px(8.)).rounded_full().bg(dot))
            .child(
                ui::wrap(text)
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .line_height(relative(1.4))
                    .text_color(if note.is_some() { t.ink2 } else { t.faint }),
            )
            .children(act.map(|(label, k)| {
                ui::line_btn(&t, "note-act", 30.)
                    .px(px(12.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label.to_string())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if k.is_empty() {
                            this.open_plan(cx);
                        } else {
                            this.open_terminal(k.clone(), false, cx);
                        }
                    }))
                    .into_any_element()
            }))
            .child(self.stopped_pill(c))
            .into_any_element()
    }

    /// The status line while the home computer is away: the helper's own line ("Home is away. Showing chats
    /// from Laptop and Tower."), and under it, once, what is not available meanwhile. Calm: nothing is wrong
    /// with this computer, and nothing here can be clicked.
    fn away_bar(&self, c: &Ctx, g: Geo, away: &sb_core::api::ApiAway) -> impl IntoElement {
        let t = c.t;
        let mut under = vec![away.reason().to_string()];
        under.extend(away.notes.iter().filter(|n| !n.trim().is_empty()).cloned());
        div()
            .id("away-bar")
            .flex_none()
            .min_h(px(52.))
            .px(px(g.pad))
            .py(px(10.))
            .flex()
            .items_start()
            .gap(px(14.))
            // (on the first line's centre: 14 px text on a 1.4 line)
            .child(div().flex_none().mt(px(6.)).size(px(8.)).rounded_full().bg(t.cold))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        ui::wrap(away.line().to_string())
                            .text_size(px(14.))
                            .line_height(relative(1.4))
                            .text_color(t.ink2),
                    )
                    .children(under.into_iter().map(|line| {
                        ui::wrap(line).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.faint)
                    })),
            )
    }

    /// "Stopped today 3, freed 1.2 GB": where stopped chats land. The freed memory ticks up as one arrives.
    fn stopped_pill(&self, c: &Ctx) -> AnyElement {
        let t = c.t;
        let cl = c.app.snap.cleanup.as_ref();
        let mine = |m: &str| self.solo.as_deref().is_none_or(|s| s == m);
        let stopped: Vec<_> = cl.map(|cl| cl.stopped.iter().filter(|d| mine(&d.machine)).collect()).unwrap_or_default();
        let freed: f64 = stopped.iter().filter_map(|d| d.mb).sum();
        let prev = self.freed_seen.get();
        self.freed_seen.set(freed);
        // Ticks up when a stop lands (not on the first frame, which only learns the total).
        if freed > prev + 0.5 && self.stopped_seen.get().is_some() {
            self.freed_from.set((prev, c.now));
        }
        let (from, since) = self.freed_from.get();
        let n = stopped.len();
        let seen = self.stopped_seen.get();
        if seen.is_some_and(|s| n > s) {
            self.stopped_flash.set(c.now);
        }
        self.stopped_seen.set(Some(n));
        let flash = self.stopped_flash.get();
        let accent = t.accent;
        let pill = div()
            .id("stopped-pill")
            .flex_none()
            .h(px(32.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .bg(t.panel)
            .shadow(vec![Theme::ring(t.line2)])
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.ink2)
            .cursor_pointer()
            // It is a button: it answers the pointer like the others (a little ink over its own fill).
            .when(!self.stopped_open, |d| {
                let (over, down) = (crate::theme::mix(t.panel, t.ink, 0.05), crate::theme::mix(t.panel, t.ink, 0.09));
                d.hover(move |s| s.bg(over)).active(move |s| s.bg(down))
            })
            .when(self.stopped_open, |d| d.bg(t.press))
            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                this.stopped_open = !this.stopped_open;
                cx.notify();
            }))
            .child(ui::icon("stop", 14., t.faint))
            .child("Stopped today")
            .child(div().font_weight(FontWeight::BOLD).text_color(t.ink).child(n.to_string()))
            .when(freed > 0., |d| {
                let ticking = c.now - since < 1.2;
                d.child(if ticking {
                    div()
                        .text_color(t.warm)
                        .with_animation(
                            SharedString::from(format!("freed-{since}")),
                            gpui::Animation::new(std::time::Duration::from_millis(900)),
                            move |d, k| {
                                let e = 1. - (1. - k as f64).powi(3);
                                d.child(format!("freed {}", fmt::mem(from + (freed - from) * e)))
                            },
                        )
                        .into_any_element()
                } else {
                    div().text_color(t.warm).child(format!("freed {}", fmt::mem(freed))).into_any_element()
                })
            });
        if flash > 0. && c.now - flash < 3. {
            pill.with_animation(
                SharedString::from(format!("landed-{flash}")),
                gpui::Animation::new(std::time::Duration::from_millis(1600)),
                move |d, k| {
                    let a = if k < 0.2 { k / 0.2 } else { 1. - (k - 0.2) / 0.8 };
                    d.bg(accent.alpha(0.22 * a))
                },
            )
            .into_any_element()
        } else {
            pill.into_any_element()
        }
    }

    /// Where "Stopped today" sits, for the stop flight to land on.
    pub fn stopped_target(&self, w: f32, g: Geo) -> (f32, f32) {
        (w - g.pad - 90., ui::header() + 26.)
    }

    /// "N chats are open but not in use": only when there are some (and they were not put off with "Not now"). Review
    /// lists them with a Stop each.
    fn spare_strip(&self, c: &Ctx, g: Geo) -> Option<AnyElement> {
        let t = c.t;
        let cx = c.cx;
        let cl = c.app.snap.cleanup.as_ref()?;
        let mine = |m: &str| self.solo.as_deref().is_none_or(|s| s == m);
        let items: Vec<ApiCleanItem> = cl.items.iter().filter(|d| mine(&d.machine)).cloned().collect();
        if items.is_empty() {
            return None;
        }
        let keys: Vec<String> = items.iter().map(clean_key).collect();
        if keys.iter().all(|k| c.app.clean_later.contains(k)) {
            return None;
        }
        let n = items.len();
        let mb: f64 = items.iter().filter_map(|d| d.mb).sum();
        let open = self.spare_open;
        let head = if n == 1 {
            "1 chat is open but not in use.".to_string()
        } else {
            format!("{n} chats are open but not in use.")
        };
        let rest = format!(
            "{}Stopping one frees its memory, and you can resume it later.",
            if mb > 0. {
                format!("{} {}. ", if n == 1 { "It holds" } else { "Together they hold" }, fmt::mem(mb))
            } else {
                String::new()
            }
        );
        let mut strip = div()
            .flex_none()
            .mx(px(g.pad))
            .mb(px(10.))
            .rounded(px(ui::R_POP))
            .bg(t.panel)
            .border_1()
            .border_color(t.line)
            .flex()
            .flex_col()
            .child(
                div()
                    .min_h(px(44.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ui::icon("mem", 16., t.faint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(relative(1.4))
                            .text_color(t.ink2)
                            .child(ui::runs_text(
                                &[
                                    sb_core::TextRun { text: head, bold: true },
                                    sb_core::TextRun { text: format!(" {rest}"), bold: false },
                                ],
                                t.ink,
                            )),
                    )
                    .when(open && n > 1, |d| {
                        let all = items.clone();
                        d.child(self.stop_btn(
                            c,
                            "spare-all".into(),
                            &format!("Stop all {n}"),
                            format!("{n} chats"),
                            Some(mb),
                            move |this, cx| {
                                let all = all.clone();
                                this.app.update(cx, |s, cx| s.clean_stop(all, cx));
                            },
                        ))
                    })
                    .when(open, |d| {
                        let later = keys.clone();
                        d.child(
                            ui::ghost(&t, "spare-later", Some("Not now"), None)
                                .h(px(28.))
                                .px(px(10.))
                                .text_size(px(13.))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let k = later.clone();
                                    this.spare_open = false;
                                    this.app.update(cx, |s, cx| s.clean_fold(k, true, cx));
                                })),
                        )
                    })
                    .child(
                        ui::line_btn(&t, "spare-toggle", 30.)
                            .px(px(12.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ui::icon(if open { "down" } else { "chev" }, 13., t.dim))
                            .child(if open { "Hide" } else { "Review" })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.spare_open = !this.spare_open;
                                cx.notify();
                            })),
                    ),
            );
        if open {
            // Two columns when there is room, each row with what it holds and its own Stop.
            let cols = if g.wide { 2 } else { 1 };
            let mut grid =
                div().px(px(14.)).pb(px(6.)).border_t_1().border_color(t.line).flex().flex_wrap().gap_x(px(18.));
            for d in items {
                grid = grid.child(
                    div()
                        .w(relative(1. / cols as f32))
                        .max_w(if cols == 2 { relative(0.485) } else { relative(1.) })
                        .child(self.spare_row(c, d)),
                );
            }
            strip = strip.child(grid);
        }
        Some(strip.into_any_element())
    }

    fn spare_row(&self, c: &Ctx, d: ApiCleanItem) -> AnyElement {
        let t = c.t;
        let k = clean_key(&d);
        let busy = c.app.clean_busy.contains(&k);
        let title = match (&d.sid, &d.title) {
            // a leftover process the server labelled: started outside Switchboard, or a helper Claude left behind
            (None, _) if d.by.is_some() => d.row_title(),
            (None, t) => t.clone().unwrap_or_else(|| "Leftover Claude process".into()),
            (Some(_), Some(t)) => names::split(t).0.to_string(),
            (Some(_), None) => "Untitled".into(),
        };
        let board_key =
            d.sid.as_ref().map(|s| format!("{}:{s}", d.machine)).filter(|k| c.app.snap.session(k).is_some());
        let mut meta = d.label.clone().unwrap_or_else(|| d.machine.clone());
        if let Some(w) = Some(d.row_why()).filter(|w| !w.is_empty()) {
            meta.push_str(&format!(", {w}"));
        }
        let cmd = d.row_cmd();
        if let Some(mb) = d.mb.filter(|m| *m > 0.) {
            meta.push_str(&format!(", {}", fmt::mem(mb)));
        }
        let hover = t.hover;
        let keep = d.clone();
        let stop = d.clone();
        div()
            .id(SharedString::from(format!("sp-{k}")))
            .min_h(px(48.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.line)
            .when(busy, |e| e.opacity(0.6))
            .child(ui::lamp(&t, Lamp::Idle, 7.))
            .child(
                div()
                    .id(SharedString::from(format!("sp-n-{k}")))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .rounded(px(ui::R_ITEM))
                    .when_some(board_key, |e, bk| {
                        e.cursor_pointer().hover(move |s| s.bg(hover)).on_click(
                            c.cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(bk.clone()), cx)),
                        )
                    })
                    .child(
                        ui::wrap(title.clone()).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink),
                    )
                    .children(
                        cmd.map(|c| ui::wrap(c).font_family(crate::theme::NUM).text_size(px(11.5)).text_color(t.dim)),
                    )
                    .child(ui::wrap(meta).text_size(px(12.)).text_color(t.faint)),
            )
            .child(
                ui::ghost(&t, SharedString::from(format!("sp-k-{k}")), Some("Keep"), None)
                    .h(px(28.))
                    .px(px(10.))
                    .text_size(px(12.5))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let d = keep.clone();
                        this.app.update(cx, |s, cx| s.clean_keep(d, cx));
                    })),
            )
            .child(if busy {
                div().text_size(px(12.5)).text_color(t.faint).child("Stopping").into_any_element()
            } else {
                self.stop_btn(c, format!("sp-{k}"), "Stop", title, d.mb, move |this, cx| {
                    let d = stop.clone();
                    this.app.update(cx, |s, cx| s.clean_stop(vec![d], cx));
                })
            })
            .into_any_element()
    }

    fn lane_head(&self, c: &Ctx, col: Column, n: usize) -> AnyElement {
        let t = c.t;
        let ink = if col == Column::Need { t.need } else { t.faint };
        div()
            .h(px(38.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(ui::lamp(&t, col.lamp(), 7.))
            .child(div().whitespace_nowrap().child(col_name(col)))
            .child(ui::spacer())
            .child(div().text_color(if n > 0 { ink } else { t.faint }).child(n.to_string()))
            .into_any_element()
    }

    /// One machine: its column on the left (name, OS and chats, memory, New terminal), then its five cells.
    fn machine_row(&self, c: &Ctx, lane: &board::Lane, g: Geo, shut: bool) -> AnyElement {
        let t = c.t;
        let m = c.app.snap.machine(&lane.machine);
        let offline = m.is_some_and(|m| m.is_offline());
        let label = (g.label > 0.).then(|| self.machine_cell(c, &lane.machine, lane, g, shut));
        let cells: Vec<AnyElement> = if offline {
            let name = m.map(|m| m.label.clone()).unwrap_or_else(|| lane.machine.clone());
            let n: usize = lane.cells.iter().map(|c| c.len()).sum();
            vec![
                div()
                    .py(px(14.))
                    .px(px(6.))
                    .text_size(px(13.))
                    .text_color(t.faint)
                    .child(if let Some(why) = c.app.away().and_then(|a| a.missing_of(&lane.machine)) {
                        // (the home computer is away: why this one's chats are not among those showing)
                        why.sentence()
                    } else if n > 0 {
                        format!("{name} is offline. Its {} will show here when it is back.", plural(n, "chat"))
                    } else {
                        format!("{name} is offline.")
                    })
                    .into_any_element(),
            ]
        } else if shut {
            lane.cells
                .iter()
                .enumerate()
                .map(|(i, keys)| {
                    div()
                        .h(px(44.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .when(!keys.is_empty(), |d| {
                            d.child(ui::lamp(&t, Column::ALL[i].lamp(), 7.))
                                .child(div().text_size(px(13.)).text_color(t.dim).child(keys.len().to_string()))
                        })
                        .into_any_element()
                })
                .collect()
        } else {
            lane.cells.iter().enumerate().map(|(i, keys)| self.cell(c, &lane.machine, Column::ALL[i], keys)).collect()
        };
        let row = if offline {
            let mut r = div().flex().flex_row().items_start().gap(px(10.));
            if let Some(l) = label {
                r = r.child(l);
            }
            r.child(div().flex_1().min_w_0().children(cells))
        } else {
            crate::view::grid_row(label, cells)
        };
        let sent = if offline || shut { None } else { self.sent_group(c, lane, g) };
        div().border_b_1().border_color(t.line).child(row).children(sent).into_any_element()
    }

    /// Under a machine's columns: the tasks chats sent here (run_on). They are not the person's chats, so they get
    /// one quiet line, "Sent by Claude 7"; open, a row each with where it stands, who sent it, and Stop or Clear.
    fn sent_group(&self, c: &Ctx, lane: &board::Lane, g: Geo) -> Option<AnyElement> {
        let t = c.t;
        let rows: Vec<&Session> = lane.sent.iter().filter_map(|k| c.app.snap.session(k)).collect();
        if rows.is_empty() {
            return None;
        }
        let n = rows.len();
        let working = (lane.sent_working as usize).min(n);
        let mut parts = Vec::new();
        if working > 0 {
            parts.push(format!("{working} working"));
        }
        if n > working {
            parts.push(format!("{} finished", n - working));
        }
        let open = self.sent_open.contains(&lane.machine);
        let m = lane.machine.clone();
        let hover = t.hover;
        let head = div()
            .id(SharedString::from(format!("sent-{m}")))
            .h(px(30.))
            .px(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(7.))
            .text_size(px(12.5))
            .text_color(t.faint)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(ui::icon(if open { "down" } else { "chev" }, 11., t.faint))
            .child(ui::icon("for", 12., t.dim))
            .child(
                div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(t.ink2).child(sb_core::model::SENT_BY),
            )
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(n.to_string()))
            .child(ui::line(parts.join(", ")).flex_1().ml(px(6.)))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.sent_open.remove(&m) {
                    this.sent_open.insert(m.clone());
                }
                cx.notify();
            }));
        let mut out = div()
            // under the columns, not under the machine's name: its edge is the cards' edge
            .pl(px(if g.label > 0. { g.label + 10. } else { 0. } + 6.))
            .pr(px(6.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .child(head);
        if open {
            for s in rows {
                out = out.child(self.sent_row(c, s));
            }
            out = out.child(
                ui::wrap("A finished task moves to History 10 minutes after its report is read, or after a day.")
                    .px(px(6.))
                    .pt(px(4.))
                    .text_size(px(12.))
                    .text_color(t.faint),
            );
        }
        Some(out.into_any_element())
    }

    /// One sent task: its lamp and name (click for the details, twice for its terminal), where it stands, who sent
    /// it (click to go to that chat), and Stop while it runs or Clear once it has stopped.
    fn sent_row(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let now = c.now;
        let on = self.sel.as_deref() == Some(s.key.as_str());
        let ink = t.ink;
        let state = s.sent_state(now);
        let lamp = match state {
            Some(sb_core::model::SentState::Working) => Lamp::Run,
            Some(sb_core::model::SentState::Stalled) => Lamp::Stall,
            _ => Lamp::Idle,
        };
        let from = s.sent.as_ref().map(|x| x.from_line()).unwrap_or_default();
        let from_key = s.sent.as_ref().and_then(|x| x.from_key()).filter(|k| c.app.snap.session(k).is_some());
        let busy = c.app.busy.contains(&format!("{}:stop", s.key));
        let (key, k2, k3) = (s.key.clone(), s.key.clone(), s.key.clone());
        div()
            .id(SharedString::from(format!("sent-row-{}", s.key)))
            .min_h(px(32.))
            .px(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(px(13.))
            .when(on, |d| d.bg(t.sel))
            .on_mouse_down(
                MouseButton::Right,
                c.cx.listener({
                    let k = s.key.clone();
                    move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_menu(k.clone(), ev.position, cx)
                }),
            )
            .child(ui::lamp(&t, lamp, 7.))
            .child(
                div()
                    .id(SharedString::from(format!("sent-n-{}", s.key)))
                    .flex_basis(px(0.))
                    .flex_grow(1.3)
                    .min_w_0()
                    .text_color(if on { t.ink } else { t.ink2 })
                    .cursor_pointer()
                    .hover(move |st| st.text_color(ink))
                    .child(ui::line(s.topic.clone()))
                    .on_click(c.cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            this.enter(key.clone(), cx);
                        } else {
                            this.select(Some(key.clone()), cx);
                        }
                    })),
            )
            .child(
                ui::line(s.sent_line(now).unwrap_or_default())
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .text_size(px(12.5))
                    .text_color(t.dim),
            )
            .child(
                div()
                    .id(SharedString::from(format!("sent-f-{}", s.key)))
                    .flex_basis(px(0.))
                    .flex_grow(1.3)
                    .min_w_0()
                    .text_size(px(12.5))
                    .text_color(t.faint)
                    .child(ui::line(from))
                    .when_some(from_key, |d, fk| {
                        d.cursor_pointer().hover(move |st| st.text_color(ink)).on_click(
                            c.cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(fk.clone()), cx)),
                        )
                    }),
            )
            .child(div().flex_none().w(px(96.)).flex().justify_end().child(if busy {
                div().text_size(px(12.5)).text_color(t.faint).child("Stopping").into_any_element()
            } else if s.background() && s.alive {
                self.stop_btn(c, format!("sent-{}", s.key), "Stop", s.topic.clone(), None, move |this, cx| {
                    let k = k2.clone();
                    this.app.update(cx, |a, cx| a.act(sb_core::ActionId::Stop, &k, cx));
                })
            } else if s.alive {
                div().into_any_element() // open in a terminal on its machine: not ours to stop or to hide
            } else {
                ui::ghost(&t, SharedString::from(format!("sent-c-{}", s.key)), Some("Clear"), None)
                    .h(px(26.))
                    .px(px(10.))
                    .text_size(px(12.5))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let k = k3.clone();
                        if this.sel.as_deref() == Some(k.as_str()) {
                            this.sel = None;
                        }
                        this.app.update(cx, |a, cx| a.act(sb_core::ActionId::Dismiss, &k, cx));
                    }))
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn machine_cell(&self, c: &Ctx, machine: &str, lane: &board::Lane, g: Geo, shut: bool) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let m = c.app.snap.machine(machine);
        let label = m.map(|m| m.label.clone()).unwrap_or_else(|| machine.to_string());
        let offline = m.is_some_and(|m| m.is_offline());
        let ml = m.map(|m| m.lamp()).unwrap_or(sb_core::MachineLamp::Warn);
        let n = lane.tally.n as usize;
        let os = os_name(m.and_then(|m| m.os.as_deref()));
        let line1 = if let Some(why) = c.app.away().and_then(|a| a.missing_of(machine)).filter(|_| offline) {
            why.word().to_string()
        } else if offline {
            "Offline".to_string()
        } else if os.is_empty() {
            plural(n, "chat")
        } else {
            format!("{os}, {}", plural(n, "chat"))
        };
        let mem = m
            .and_then(|m| m.mem.as_ref())
            .filter(|x| x.claude_mb > 0.)
            .map(|x| format!("Claude {}", fmt::mem(x.claude_mb)));
        let can = m.and_then(|m| m.can.clone()).filter(|x| !x.is_empty());
        let (m1, m2, m3) = (machine.to_string(), machine.to_string(), machine.to_string());
        // A narrow column (beside the details, or a small window) leaves the name about 40 px next to its two
        // buttons: there the name gets the whole line, and the buttons show over its end under the pointer.
        let roomy = g.label >= NAME_ROOM;
        let cell: SharedString = format!("machine-{machine}").into();
        let buttons = div()
            .flex_none()
            .flex()
            .items_center()
            .child(
                ui::icon_btn(&t, SharedString::from(format!("tear-{machine}")), "popout", 22.)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.tear(m2.clone(), cx))),
            )
            .child(
                ui::icon_btn(
                    &t,
                    SharedString::from(format!("fold-{machine}")),
                    if shut { "chev" } else { "down" },
                    22.,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let s = this.app.read(cx).is_shut(&m3);
                    let m = m3.clone();
                    this.app.update(cx, |a, cx| a.set_shut(&m, !s, cx));
                })),
            );
        div()
            .group(cell.clone())
            .relative()
            .w(px(g.label))
            .flex_none()
            .pt(px(14.))
            .pb(px(14.))
            .pr(px(12.))
            .pl(px(4.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().flex_none().mt(px(6.)).size(px(8.)).rounded_full().bg(t.machine(ml)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.5))
                            .line_height(relative(1.35))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink)
                            .child(label),
                    ) // one line, never broken mid-word
                    .map(|d| {
                        if roomy {
                            d.child(buttons)
                        } else {
                            d.child(
                                buttons
                                    .absolute()
                                    .top(px(12.))
                                    .right(px(8.))
                                    .rounded(px(ui::R_ITEM))
                                    .bg(t.bg)
                                    .opacity(0.)
                                    .group_hover(cell, |s| s.opacity(1.)),
                            )
                        }
                    }),
            )
            .when(!shut, |d| {
                d.child(
                    div().pl(px(16.)).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.faint).child(line1),
                )
                .when_some(mem.filter(|_| !offline), |d, mem| {
                    d.child(
                        div()
                            .pl(px(16.))
                            .text_size(px(12.5))
                            .line_height(relative(1.45))
                            .text_color(t.faint)
                            .child(mem),
                    )
                })
                .when_some(can.filter(|_| !offline), |d, can| {
                    d.child(ui::wrap(can).pl(px(16.)).text_size(px(12.)).line_height(relative(1.4)).text_color(t.faint))
                })
                .when(!offline, |d| {
                    d.child(
                        ui::ghost(&t, SharedString::from(format!("new-{machine}")), None, None)
                            .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                            .mt(px(6.))
                            .ml(px(10.))
                            .h(px(28.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink2)
                            .child(ui::icon("plus", 14., t.ink2))
                            .child("New terminal")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.open_new(Some(m1.clone()), window, cx)
                            })),
                    )
                })
            })
            .into_any_element()
    }

    fn cell(&self, c: &Ctx, machine: &str, col: Column, keys: &[String]) -> AnyElement {
        let t = c.t;
        let mut cell = div()
            .py(px(10.))
            .px(px(if c.card_w < 160. { 4. } else { 6. }))
            .flex()
            .flex_col()
            .gap(px(if col.quiet() { 2. } else { 6. }))
            .min_w_0();
        if col.quiet() {
            // Quiet keeps a computer's newest idle chats (QUIET_CAP), however old, one line each; the rest are in History.
            let (rows, rest) = quiet_rows(&c.app.snap, c.now, keys, self.solo.is_some());
            for s in rows {
                cell = cell.child(self.quiet_row(c, s));
            }
            if rest > 0 && self.solo.is_none() {
                let hover = t.ink;
                cell = cell.child(
                    div()
                        .id(SharedString::from(format!("q-hist-{machine}")))
                        .mt(px(2.))
                        .px(px(6.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.faint)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(hover))
                        .child(ui::icon("history", 12., t.faint))
                        .child(format!("{rest} more in History"))
                        .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.view_history(cx))),
                );
            }
        } else {
            for k in keys {
                if let Some(s) = c.app.snap.session(k) {
                    cell = cell.child(self.card(c, s, col));
                }
            }
        }
        cell.into_any_element()
    }

    /// A chat card: its name and live state pill, one line of state, the context size and the flags button; when it
    /// waits, the kind of ask, Claude's summary (two lines at most) and one button (askcard.rs). How the chat was born ("part 2", "copy") is not on the card: the details sheet's History has it.
    fn card(&self, c: &Ctx, s: &Session, col: Column) -> AnyElement {
        let t = c.t;
        let now = c.now;
        let on = self.sel.as_deref() == Some(s.key.as_str());
        let job = c.app.job_for(&s.key);
        let key = s.key.clone();
        // Waiting more than a day: still in Needs you, but muted and not counted (model.rs PARKED).
        let parked = col == Column::Need && s.parked(now);
        let needs = col == Column::Need && !parked;
        // A waiting chat: its kind's tag on the state line, then Claude's summary (two lines) and one button.
        let ask = if col == Column::Need && job.is_none() { s.ask_now(now) } else { None };
        // The one live mapping (sb_core::live): the pill, the cost badge, and the words for warm, cold and quiet.
        let live = c.app.live_of(s, now, None);
        let stale = live.stale.is_some();
        let (state, state_c): (String, gpui::Hsla) = if let Some(j) = job {
            (j.state_word().to_string(), if j.waiting.is_some() { t.dim } else { t.run })
        } else {
            match col {
                Column::Need if s.held => ("Message on hold".into(), t.need),
                Column::Need if ask.is_some() && parked => {
                    let d = s.wait_days(now);
                    (format!("Waiting {d} {}", if d == 1 { "day" } else { "days" }), t.dim)
                }
                Column::Need if ask.is_some() => {
                    (format!("Waiting {}", fmt::mins((now - s.active).max(60.) as u64)), t.need)
                }
                Column::Need if parked => {
                    (s.wait_line(now, Some(sb_core::model::NEEDS_CARD)).unwrap_or_else(|| "Waiting".into()), t.dim)
                }
                Column::Need => match s.wait_line(now, Some(sb_core::model::NEEDS_CARD)) {
                    Some(line) => (line, t.need),
                    None => (format!("Waiting {}", fmt::mins((now - s.active).max(60.) as u64)), t.need),
                },
                // It asked something and went cold since: out of Needs you, and its line still says it asked.
                Column::Cold | Column::Quiet if s.asked_cold(now) => (s.phrase(now), t.dim),
                Column::Run if s.stalled => (live.text(), t.dim),
                Column::Run => ("Working".into(), t.ink2),
                Column::Warm => (cap(&live.detail), if live.urgent { t.cold } else { t.ink2 }),
                // What each choice costs right now (the agent's model); the detail sheet says how it is estimated.
                Column::Cold => match &s.cost {
                    Some(c) => (
                        format!(
                            "Resume {}, fresh {}",
                            fmt::k(c.resume.cold.round() as u64),
                            fmt::k(c.fresh.total.round() as u64)
                        ),
                        t.cold,
                    ),
                    None => (format!("Re-reads {}", s.ctx_label()), t.cold),
                },
                Column::Quiet if live.kind == sb_core::live::LiveKind::Cold => (cap(&live.detail), t.dim),
                Column::Quiet => (s.phrase(now), t.dim),
            }
        };
        // Old data: the line says how old instead (the pill keeps the last word, in grey).
        let (state, state_c) = match &live.stale {
            Some(a) if job.is_none() => (cap(a), t.faint),
            _ => (state, state_c),
        };
        // The pill says whether going back is cheap, whatever column the chat is in: a chat waiting 41 hours is cold.
        let pill: Option<(&str, gpui::Hsla)> =
            if job.is_some() { None } else { live.pill.map(|w| (w, crate::chrome::pill_color(&t, &live))) };
        // A big chat says so: "expensive", or what the next message re-reads once it is cold (the Cold column's line
        // already gives the cost, so its cards skip it; one that asked and went cold says what it asked there
        // instead, so it keeps the badge).
        let costed = col == Column::Cold && !s.asked_cold(now);
        let cost = live.expensive.clone().filter(|_| job.is_none() && !costed);
        // A sent task's own mark says more than its "for Studio" name tag.
        let tag = s.tag.as_ref().filter(|_| s.tag_kind.is_some_and(|k| k.on_card()) && !s.is_sent());
        let from = s.sent.as_ref().map(|x| cap(&x.from_line()));
        let line2 = t.line2;
        let accent = t.accent;
        let need = t.need;
        let mut ring = vec![Theme::ring(if on { accent } else { t.line })];
        if on {
            ring.push(gpui::BoxShadow {
                color: accent,
                offset: gpui::point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: true,
            });
        }
        if needs {
            // An inset edge rather than a clipped bar: it follows the card's rounded corners, and sits over the
            // selection ring so a selected card still shows it needs you.
            ring.push(gpui::BoxShadow {
                color: need,
                offset: gpui::point(px(3.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: true,
            });
        }
        let quick = ask.as_ref().map(|a| self.card_quick(c, s, a, if parked { t.dim } else { t.ink2 }));
        let state_len = state.to_string();
        div()
            .id(SharedString::from(format!("card-{}", s.key)))
            .relative()
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .pt(px(9.))
            .pb(px(8.))
            .pl(px(12.))
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .overflow_hidden()
            .shadow(ring)
            .when(!on, |d| {
                d.hover(move |st| {
                    let mut h = vec![Theme::ring(line2)];
                    if needs {
                        h.push(gpui::BoxShadow {
                            color: need,
                            offset: gpui::point(px(3.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(0.),
                            inset: true,
                        });
                    }
                    st.shadow(h)
                })
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Right,
                c.cx.listener({
                    let k = s.key.clone();
                    move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_menu(k.clone(), ev.position, cx)
                }),
            )
            .on_click(c.cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    this.enter(key.clone(), cx);
                } else {
                    this.select(Some(key.clone()), cx);
                }
            }))
            .child(
                // The name wraps; a mode tag (UltraCode, for Studio) follows where it ends; the state pill sits top right.
                div()
                    .flex()
                    .items_start()
                    .gap_x(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(6.))
                            .gap_y(px(3.))
                            .child(
                                div()
                                    .max_w_full()
                                    .text_size(px(13.5))
                                    .line_height(relative(1.38))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink)
                                    .child(s.topic.clone()),
                            )
                            .when_some(tag, |d, tg| d.child(ui::name_tag(&t, tg, s.tag_kind)))
                            .when(s.is_sent(), |d| d.child(ui::sent_mark(&t))),
                    )
                    // In a tab group: a small dot in its color, apart from the star and the pill.
                    .when_some(c.app.snap.group_of(s).map(|g| g.color), |d, gc| {
                        d.child(crate::tabgroups::group_dot(&t, gc, 7.).mt(px(7.)).mr(px(1.)))
                    })
                    // Starred: a small filled star beside the pill (the name keeps the whole left side).
                    .when(s.star, |d| d.child(div().flex_none().mt(px(5.)).child(ui::icon("star-on", 12., t.cold))))
                    .when_some(pill, |d, (w, pc)| d.child(ui::state_pill(&t, w, pc).mt(px(1.)))),
            )
            // who sent it, right under its name and mark, so the state and the ask below stay together
            .when_some(from, |d, f| d.child(ui::line(f).text_size(px(12.)).text_color(t.faint)))
            // its daily look at a scheduled task found something for you: one quiet line, cut short, no badge
            .when_some(s.check_line().map(check_text), |d, line| {
                d.child(ui::line(line).text_size(px(12.)).text_color(t.dim))
            })
            .child(
                // One line: the state, the size when there is room, and the flags button at the right edge.
                div()
                    .min_h(px(24.))
                    .flex()
                    .items_center()
                    .gap_x(px(6.))
                    .text_size(px(12.))
                    .text_color(t.faint)
                    // The state wraps rather than push the flags button out of a narrow card.
                    .when(stale && job.is_none(), |d| d.child(ui::icon("clock", 11., t.faint).flex_none()))
                    .child(
                        ui::wrap(state)
                            .flex_shrink(1.)
                            .min_w_0()
                            .text_color(state_c)
                            .when(needs && !stale, |d| d.font_weight(FontWeight::SEMIBOLD)),
                    )
                    // The context size goes on narrow windows (the state line says what matters), as in the design.
                    // A big chat's badge takes its place: it names the cost the size stands for.
                    .when_some(cost.clone().filter(|e| cost_fits(c.card_w, &state_len, e, stale)), |d, e| {
                        d.child(crate::chrome::cost_badge(&t, &e, stale))
                    })
                    .when(cost.is_none() && !costed && s.ctx > 0 && c.card_w >= 190., |d| {
                        d.child(div().whitespace_nowrap().child(s.ctx_label()))
                    })
                    .child(ui::spacer())
                    .child(div().flex_none().child(self.flags_btn(c, s))),
            )
            .when_some(quick, |d, q| d.child(div().mt(px(2.)).child(q)))
            .into_any_element()
    }

    /// The flag button on a card: how many launch flags it runs with; it opens the flags drawer.
    pub fn flags_btn(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let key = s.key.clone();
        let hover = t.hover;
        div()
            .id(SharedString::from(format!("flags-{}", s.key)))
            .flex_none()
            .h(px(22.))
            .px(px(4.))
            .mr(px(-5.))
            .flex()
            .items_center()
            .gap(px(3.))
            .rounded(px(ui::R_CHIP))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .cursor_pointer()
            .hover(move |st| st.bg(hover))
            .child(ui::icon("flag", 12., t.dim))
            .child(s.flags.count().to_string())
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.open_flags(key.clone(), cx);
            }))
            .into_any_element()
    }

    /// One line: the name (cut short with an ellipsis), a cold pill for a small chat gone cold, and how long ago it
    /// was last active ("Stopped" first when the reaper stopped it). The full time is in its tooltip.
    fn quiet_row(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let on = self.sel.as_deref() == Some(s.key.as_str());
        let key = s.key.clone();
        let hover = t.hover;
        let age = fmt::sago(s.active, c.now);
        let full = fmt::when(s.active, c.now);
        let check = s.check_line().map(check_text);
        let said = s.asked_cold(c.now).then(|| s.phrase(c.now)).or_else(|| check.clone());
        let tip = quiet_tip(said, s.reaped_note(), &full);
        let live = c.app.live_of(s, c.now, None);
        let (pill, pill_c) = (live.pill, crate::chrome::pill_color(&t, &live));
        div()
            .id(SharedString::from(format!("q-{}", s.key)))
            .h(px(26.))
            .px(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(if on { t.ink } else { t.ink2 })
            .cursor_pointer()
            .when(on, |d| d.bg(t.sel))
            .when(!on, |d| d.hover(move |st| st.bg(hover)))
            .tooltip(ui::tip_text(tip))
            .on_mouse_down(
                MouseButton::Right,
                c.cx.listener({
                    let k = s.key.clone();
                    move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_menu(k.clone(), ev.position, cx)
                }),
            )
            .on_click(c.cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    this.enter(key.clone(), cx);
                } else {
                    this.select(Some(key.clone()), cx);
                }
            }))
            .child(ui::line(s.topic.clone()).flex_1())
            // A small chat gone cold stays here, and says so with the same pill a card would show.
            .when(pill == Some("cold"), |d| d.child(ui::state_pill(&t, "cold", pill_c).flex_none()))
            // a scheduled-task check with something for you: the word here, its text in the tooltip
            .when(check.is_some(), |d| d.child(div().flex_none().text_size(px(12.)).text_color(t.dim).child("Check")))
            .child(div().flex_none().text_size(px(12.)).text_color(t.faint).child(if s.reaped_note() {
                format!("Stopped {age}")
            } else {
                age
            }))
            .into_any_element()
    }

    /// The footer under the board: key hints, then Files, History and Replaced, on the same grid as the header.
    pub fn statusbar(&self, c: &Ctx, w: f32) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let rep = c.app.replaced().len();
        let hint = |keys: &[&str], text: &str| {
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .children(keys.iter().map(|k| ui::kbd(&t, k)))
                .child(div().ml(px(4.)).child(text.to_string()))
        };
        let full = w >= 1280.;
        // No computers to show (finding the server, joining, setting one up): the board's keys do nothing there.
        let board = !c.app.snap.machines.is_empty();
        let link = |id: &'static str, ic: &'static str, label: String| {
            ui::ghost(&t, id, None, None)
                .h(px(24.))
                .px(px(8.))
                .text_size(px(12.5))
                .text_color(t.dim)
                .child(ui::icon(ic, 13., t.faint))
                .child(label)
        };
        div()
            .flex_none()
            .h(px(ui::FOOTER))
            .flex()
            .items_center()
            .gap(px(16.))
            .pl(px(ui::lead()))
            .pr(px(10.))
            .bg(t.bg2)
            .border_t_1()
            .border_color(t.rule)
            .text_size(px(12.5))
            .text_color(t.faint)
            .child(hint(&[&ui::mod_cap("K")], "commands"))
            .child(hint(&[&ui::mod_cap("T")], "terminal"))
            .when(board, |d| d.child(hint(&["N"], "new")))
            .when(full && board, |d| {
                d.child(hint(&["J", "K"], "chats")).child(hint(&["H", "L"], "columns")).child(hint(&["F"], "fresh"))
            })
            .child(ui::spacer())
            .child(
                link("sb-files", "folder", "Files".into())
                    .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| crate::files::open_files(cx))),
            )
            .child(
                link("sb-history", "history", "History".into())
                    .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.view_history(cx))),
            )
            .when(rep > 0, |d| {
                d.child(link("sb-rep", "swap", format!("Replaced {rep}")).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        this.open_archive(crate::archive::ArcTab::Replaced, None, window, cx)
                    },
                )))
            })
            .children(self.notices_link(c))
    }
}

/// A Quiet row's tooltip: when it was last active, "Stopped" first when the reaper stopped it. A chat that asked
/// something and went cold has only its name and a cold pill on the row, so what it asked leads here.
fn quiet_tip(asked: Option<String>, stopped: bool, full: &str) -> String {
    let last = if stopped { format!("Stopped, last active {full}") } else { format!("Last active {full}") };
    match asked {
        Some(a) => format!("{}. {last}", a.trim_end_matches('.')),
        None => last,
    }
}

/// "Cache good for 4:12": a shared detail as the start of a line.
fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// A chat's scheduled-task check on its row: "Check: " and what it found, cut short (the inspector has all of it).
fn check_text(text: &str) -> String {
    const MAX: usize = 90;
    let text = text.trim();
    if text.chars().count() <= MAX {
        format!("Check: {text}")
    } else {
        let cut: String = text.chars().take(MAX - 1).collect();
        format!("Check: {}\u{2026}", cut.trim_end())
    }
}

/// How wide the fade is at an edge the board scrolls past.
const X_FADE: f32 = 36.;

/// Which edges of a sideways-scrolling board fade out: (left, right). `grid` is the grid's width, `view` the width
/// that shows, `offset` how far it is scrolled (zero at the start, negative further along).
fn x_fades(grid: f32, view: f32, offset: f32) -> (bool, bool) {
    let max = (grid - view).max(0.);
    (offset < -1., max > 1. && offset > -max + 1.)
}

/// Whether a card's cost badge ("expensive") fits on the state line beside the state without breaking it in two
/// ("Waiting" over "10m"). Widths are estimates for 12 px text, which is close enough: the badge is either clearly
/// in or out. `card_w` is the board's estimate of a card's width, 14 px more than what the line has.
fn cost_fits(card_w: f32, state: &str, badge: &str, stale: bool) -> bool {
    let text = |s: &str, per: f32| s.chars().count() as f32 * per;
    let clock = if stale { 17. } else { 0. };
    // the badge's own padding and icon, the gaps either side of it, and the flags button at the right edge
    card_w >= 170. && clock + text(state, 6.6) + text(badge, 6.2) + 26. + 12. + 24. <= card_w - 14.
}

#[cfg(test)]
mod tests {
    use super::{Geo, check_text, cost_fits, quiet_tip, x_fades};

    #[test]
    fn a_check_on_a_row_is_one_short_line() {
        assert_eq!(check_text(" The nightly report failed twice. "), "Check: The nightly report failed twice.");
        let long = "word ".repeat(60);
        let line = check_text(&long);
        assert!(line.starts_with("Check: word word") && line.ends_with('\u{2026}'));
        assert!(line.chars().count() <= "Check: ".len() + 90);
    }

    #[test]
    fn a_quiet_row_that_asked_says_what_it_asked_in_its_tooltip() {
        assert_eq!(quiet_tip(None, false, "today at 14:02"), "Last active today at 14:02");
        assert_eq!(quiet_tip(None, true, "today at 14:02"), "Stopped, last active today at 14:02");
        assert_eq!(
            quiet_tip(Some("Asked: which branch to merge.".into()), false, "today at 14:02"),
            "Asked: which branch to merge. Last active today at 14:02"
        );
    }

    #[test]
    fn the_cost_badge_shows_only_where_the_state_keeps_to_one_line() {
        // A 1280 window's card: "Working" and the badge fit; a longer state keeps the line to itself.
        assert!(cost_fits(194., "Working", "expensive", false));
        assert!(!cost_fits(194., "Waiting 10m", "expensive", false), "it broke into Waiting / 10m");
        assert!(!cost_fits(194., "As of 35s ago", "expensive", true), "it broke into As of / 35s ago");
        // A wide window has room for both.
        assert!(cost_fits(300., "Waiting 10m", "expensive", false));
        assert!(cost_fits(300., "As of 35s ago", "expensive", true));
        // Too narrow for a badge at all, as before.
        assert!(!cost_fits(160., "Working", "expensive", false));
    }

    #[test]
    fn five_columns_fit_a_1280_window_without_scrolling() {
        // The audit's window: 1280 wide, Quiet was cut by the edge. Now every column shows.
        for w in [1280., 1300., 1366., 1440., 1920.] {
            assert!(!Geo::at(w, false, 0.).scrolls(w), "{w}");
        }
        // The roomy machine column only where it costs no state column.
        assert_eq!(Geo::at(1280., false, 0.).label, 150.);
        assert_eq!(Geo::at(1440., false, 0.).label, 196.);
        // A window at its narrowest still has to scroll: five columns of cards do not fit in 900 px.
        assert!(Geo::at(900., false, 0.).scrolls(900.));
        assert!(Geo::at(1200., false, 0.).scrolls(1200.));
        // Just fitting or just not: never a grid wider than the room it reports having.
        for w in (900..1500).map(|w| w as f32) {
            let g = Geo::at(w, false, 0.);
            assert_eq!(g.scrolls(w), g.grid_min > w - g.pad * 2., "{w}");
        }
    }

    #[test]
    fn a_scrolling_board_fades_at_the_edges_it_runs_past() {
        // 1220 of grid in 872 of window: at the start only the right edge has more.
        assert_eq!(x_fades(1220., 872., 0.), (false, true));
        assert_eq!(x_fades(1220., 872., -100.), (true, true));
        // Scrolled to the end: only the left.
        assert_eq!(x_fades(1220., 872., -348.), (true, false));
        // A grid that fits has neither.
        assert_eq!(x_fades(1000., 1200., 0.), (false, false));
    }
}
