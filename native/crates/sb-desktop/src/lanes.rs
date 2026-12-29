//! The Lanes board: machines down the left, states across (Needs you, Working, Warm
//! now, Gone cold, Quiet). Above it, the status line (the server's note, from notes.py). Details float in a sheet over
//! the board. A chat that is not running sits where a quiet chat of its age does; nothing on the board says who
//! stopped what, or asks anyone to manage it (#645).

use gpui::{
    AnyElement, ClickEvent, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::board::{self, Column};
use sb_core::{Lamp, Session, fmt};

use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// The board's layout at a window width: the side padding and the machine column.
#[derive(Clone, Copy)]
pub struct Geo {
    pub pad: f32,
    pub label: f32,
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
    pub fn board(w: f32, solo: bool, panel: f32) -> Self {
        let docked = Self::at(w, solo, panel);
        if docked.scrolls(w) { Self::at(w, solo, 0.) } else { docked }
    }

    /// `sheet`: the reserved width, including while closed. Zero for an overlay.
    pub fn at(w: f32, solo: bool, sheet: f32) -> Geo {
        let wide = w >= 1280.;
        let pad = board_inset(w);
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
        Geo { pad, label, sheet, grid_min: label + 5. * COL_MIN + GAPS }
    }

    /// The width the board has to itself: the window less the sheet.
    pub fn board_w(&self, w: f32) -> f32 {
        (w - self.sheet).max(0.)
    }

    /// True when the five columns do not fit next to the sheet, so the grid scrolls sideways.
    pub fn scrolls(&self, w: f32) -> bool {
        self.board_w(w) - self.pad * 2. < self.grid_min
    }

    /// The grid's width in a window `w` wide: what the window leaves it, and never less than `grid_min`. The details
    /// panel is no part of this: it floats over the board, so open, shut or dragged wider it changes no column.
    pub fn grid_w(&self, w: f32) -> f32 {
        (self.board_w(w) - self.pad * 2.).max(self.grid_min)
    }

    /// The room added after the grid's last column while the details panel (`panel` wide, 0 when shut) floats over
    /// the board's right side: enough to scroll that column out from under the panel, with a gap between them.
    pub fn tail(&self, panel: f32) -> f32 {
        if panel > 0. && self.sheet == 0. { (panel + INS_GAP * 2. - self.pad).max(0.) } else { 0. }
    }

    /// Where state column `col` (0 to 4) starts and ends inside the grid, as view::grid_row shares the row out. The
    /// first one counts from the grid's left edge, so the computer's name is shown along with it.
    pub fn col_span(&self, w: f32, col: usize) -> (f32, f32) {
        let (lead, gaps) = if self.label > 0. { (self.label + COL_GAP, 5. * COL_GAP) } else { (0., 4. * COL_GAP) };
        let unit = (self.grid_w(w) - self.label - gaps) / (4. + QUIET_SHARE);
        let x0 = lead + col as f32 * (unit + COL_GAP);
        let x1 = x0 + if col == 4 { unit * QUIET_SHARE } else { unit };
        (if col == 0 { 0. } else { x0 }, x1)
    }
}

/// The gap between two of the grid's columns, and the share of a column's width that Quiet takes (view::grid_row).
pub const COL_GAP: f32 = 10.;
pub const QUIET_SHARE: f32 = 0.82;

/// The details panel: its narrowest and widest, the width of the drag handle on its left edge, and the gap it keeps
/// from the window's right edge.
pub const INS_MIN: f32 = 320.;
pub const INS_MAX: f32 = 640.;
pub const INS_HANDLE: f32 = 7.;
pub const INS_GAP: f32 = 12.;

/// How wide the details panel is in a window `win_w` wide: the width its handle was dragged to (`saved`), else a
/// default for the window, and never so wide that it leaves the window.
pub fn panel_w(win_w: f32, saved: Option<f32>) -> f32 {
    let default = if win_w >= 1280. { 452. } else { 400. };
    saved.unwrap_or(default).clamp(INS_MIN, INS_MAX).min(win_w - INS_GAP * 2.).max(240.)
}

/// The panel's width with its handle dragged to `x` in a window `win_w` wide (the handle sits on its left edge).
pub fn panel_w_dragged(win_w: f32, x: f32) -> f32 {
    (win_w - INS_GAP - x + INS_HANDLE / 2.).clamp(INS_MIN, INS_MAX)
}

/// How far along the board has to be scrolled (0 at its start) for `span` to show beside the details panel, moving
/// it as little as possible from `at`. `view` is the width the grid shows in, `grid` the grid's own width and `tail`
/// the room the panel covers (Geo::tail). A span wider than the room keeps its left edge in view.
pub fn reveal(span: (f32, f32), at: f32, view: f32, tail: f32, grid: f32) -> f32 {
    let room = (view - tail).max(0.);
    let mut to = at;
    if span.1 > to + room {
        to = span.1 - room;
    }
    if span.0 < to {
        to = span.0;
    }
    to.clamp(0., (grid + tail - view).max(0.))
}

/// The machine column's narrowest width that still fits a name beside its two buttons.
const NAME_ROOM: f32 = 160.;

/// The widest the chats under an offline computer's sentence get: they have the whole row, not a column.
const OFF_W: f32 = 420.;

/// Column names as the board heads say them.
pub fn col_name(c: Column) -> &'static str {
    match c {
        Column::Need => sb_core::chat_states::NEED,
        Column::Run => sb_core::chat_states::RUN,
        Column::Warm => sb_core::chat_states::WARM,
        Column::Cold => sb_core::chat_states::COLD,
        Column::Quiet => sb_core::chat_states::IDLE,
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

impl BoardView {
    /// `tail`: the room the floating details panel covers at the right (Geo::tail; 0 when it is shut). The grid
    /// keeps its width either way; with a tail it can be scrolled sideways to bring the covered columns out.
    /// `panel`: that panel, placed against the area the columns have. It starts under the status line,
    /// however tall that is, so it never covers its buttons.
    pub fn board_area(&self, c: &Ctx, g: Geo, w: f32, tail: f32, panel: Option<AnyElement>) -> AnyElement {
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
                let add = ui::setup_btn(&t, "board-add-machine", "Add a computer")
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
                        "No computers yet",
                        "Add a computer to see its chats here. You can add this computer or another one you use.",
                        Some(add.into_any_element()),
                    )))
                    .into_any_element();
            }
            let (title, sub) = (
                "Connecting to your home computer".to_string(),
                "The board will open when your home computer responds.".to_string(),
            );
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(ui::mark(&t, 28.))
                .child(
                    div()
                        .mt(px(6.))
                        .text_size(ui::font(16.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink)
                        .child(title),
                )
                .child(div().max_w(px(440.)).text_size(ui::font(13.)).text_color(t.dim).text_center().child(sub))
                .into_any_element();
        }
        let hidden = app.hidden_set();
        let by_project = self.solo.is_none() && (app.settings.group_by_project || board::hide_computers(&app.snap));
        let (heads, rows): (Vec<AnyElement>, Vec<AnyElement>) = if by_project {
            let pb = board::build_by_project(&app.snap, c.now, &hidden);
            let b = pb.navigation(&app.snap, c.now);
            let heads =
                Column::ALL.iter().map(|col| self.lane_head(c, *col, pb.column_counts[col.index()] as usize)).collect();
            let rows =
                pb.lanes.iter().zip(&b.lanes).map(|(plane, lane)| self.project_row(c, &b, plane, lane, g)).collect();
            (heads, rows)
        } else {
            let b = board::build(&app.snap, c.now, &hidden, self.solo.as_deref());
            let heads =
                Column::ALL.iter().map(|col| self.lane_head(c, *col, b.column_counts[col.index()] as usize)).collect();
            let rows = b
                .lanes
                .iter()
                .map(|lane| {
                    let shut = self.solo.is_none() && app.is_shut(&lane.machine);
                    self.machine_row(c, &b, lane, g, shut)
                })
                .collect();
            (heads, rows)
        };
        let head = crate::view::grid_row((g.label > 0.).then(|| self.show_all_cell(c, g)), heads)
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
                        .text_size(ui::font(13.))
                        .text_color(t.dim)
                        .child("No chats yet. Press N to start your first chat."),
                )
            });
        let lanes =
            div().flex_1().min_h_0().relative().flex().flex_col().child(lanes).child(ui::scrollbar(&self.board_scroll));
        // The columns share the window's width whether or not the details panel is open. When that is too little
        // for five columns, or the panel covers some of them, the heads and rows scroll sideways together.
        let grid_w = g.grid_w(w);
        let grid = if g.scrolls(w) || tail > 0. {
            // A column cut by the window's edge fades out there, so it reads as "more this way" and never as
            // text that was simply chopped. The fade leaves an end once the board is scrolled all the way to it.
            let (left, right) = x_fades(grid_w + tail, g.board_w(w) - g.pad * 2., f32::from(self.lanes_x.offset().x));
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
                        // (the tail is padding: the columns keep `grid_w` between them)
                        div()
                            .w(px(grid_w + tail))
                            .pr(px(tail))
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
            .child(self.sub_bar(c, g, w))
            .children(self.failover_banners(c, g))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .pr(px(g.sheet))
                    .child(grid)
                    .children(panel),
            )
            .into_any_element()
    }

    /// The board's top-left corner, over the machine column and beside the column heads: "Show all chats". The
    /// cell is as wide as the machine column and as tall as a column head whatever is in it, and the box is the
    /// same size on and off, so checking it (or the chats it brings) moves nothing. Empty until the server says
    /// it has the setting.
    fn show_all_cell(&self, c: &Ctx, g: Geo) -> AnyElement {
        let t = c.t;
        let cell = div().flex_none().w(px(g.label)).h(crate::ui::font(38.)).flex().items_center().overflow_hidden();
        let Some(on) = c.app.show_all_chats() else {
            return cell.into_any_element();
        };
        // The box lines up with the machines' dots under it.
        let b = ui::check_line(&t, "show-all-chats", on, SHOW_ALL).ml(px(-2.));
        let b = match c.app.away_reason() {
            // The home computer keeps this setting: nothing to change while it is away.
            Some(why) => b.opacity(ui::OFF).tooltip(ui::tip_text(why)),
            None => b.tooltip(ui::tip(SHOW_ALL_HINT)).on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.app.update(cx, |s, cx| s.set_show_all_chats(!on, None, cx))
            })),
        };
        cell.child(b).into_any_element()
    }

    /// A chat Claude started gets its quiet "Claude" tag: only while all chats show (then the two kinds are mixed),
    /// and not on a sent task, whose own mark already says "Sent by Claude".
    fn marks_claude(&self, c: &Ctx, s: &Session) -> bool {
        s.by_claude && !s.is_sent() && c.app.show_all_chats() == Some(true)
    }

    /// The status line: the server's note (or a calm word), and a button when the note is about one chat.
    pub fn sub_bar(&self, c: &Ctx, g: Geo, w: f32) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        if let Some(away) = c.app.away() {
            return self.away_bar(c, g, w, away).into_any_element();
        }
        let w = w / ui::text_scale(c.app.settings.ui_text_scale);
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
        // A note about the plan has no button here: the Week meter in the title bar opens the details.
        let act: Option<(&str, String)> = match (&note, key) {
            (Some(n), Some(k)) if n.kind == "need" => Some(("Open", k)),
            (Some(_), Some(k)) => Some(("Reply now", k)),
            _ => None,
        };
        let left = div()
            .flex_1()
            .min_w(px(220.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().flex_none().size(px(8.)).rounded_full().bg(dot))
            .child(
                div()
                    .id("board-note")
                    .truncate()
                    .tooltip(ui::tip_text(text.clone()))
                    .child(text)
                    .flex_1()
                    .min_w_0()
                    .text_size(ui::font(14.))
                    .line_height(relative(1.4))
                    .text_color(if note.is_some() { t.ink2 } else { t.faint }),
            )
            .children(act.map(|(label, k)| {
                ui::line_btn(&t, "note-act", 30.)
                    .aria_label(label.to_owned())
                    .flex_none()
                    .px(px(12.))
                    .text_size(ui::font(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label.to_string())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_terminal(k.clone(), false, cx);
                    }))
                    .into_any_element()
            }));
        // On a separate line, align Quick chat with the status above it.
        let controls = div()
            .when(w >= 1200., |d| d.ml_auto())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                ui::line_btn(&t, "quick-chat", 30.)
                    .aria_label("Quick chat")
                    .tooltip(ui::tip(if cfg!(target_os = "macos") {
                        "Quick chat (Command+Shift+J). Drop files into the box or choose Attach files."
                    } else {
                        "Quick chat (Ctrl+Shift+J). Drop files into the box or choose Attach files."
                    }))
                    .child("Quick chat")
                    .on_click(cx.listener(|v, _: &ClickEvent, window, cx| v.open_quick(window, cx))),
            )
            .child(self.waiting.clone())
            .child(self.foryou.clone())
            .children(self.group_switch(c))
            .children(self.view_switch(c));
        div()
            .flex_none()
            .h(crate::ui::font(board_bar_height(w)))
            .px(px(g.pad))
            .py(px(8.))
            .flex()
            .when(w < 1200., |d| d.flex_col())
            .when(w >= 1200., |d| d.items_center())
            .gap(px(8.))
            .child(left)
            .child(
                div()
                    .id("board-controls")
                    .min_w_0()
                    .h(crate::ui::font(34.))
                    .overflow_x_scroll()
                    .flex()
                    .items_center()
                    .child(controls),
            )
            .into_any_element()
    }

    /// Projects | Computers toggle on the board bar (#228). Hidden on a single-computer setup.
    fn group_switch(&self, c: &Ctx) -> Option<AnyElement> {
        if self.solo.is_some() || board::hide_computers(&c.app.snap) || self.harbor_picked(c.app) {
            return None;
        }
        let on = c.app.settings.group_by_project;
        let btn = |id: &'static str, label: &'static str, is: bool| {
            ui::seg_btn(&c.t, id, is, false).role(gpui::Role::Button).aria_label(label).aria_selected(is).child(label)
        };
        Some(
            ui::seg_box(&c.t)
                .child(btn("group-projects", "Projects", on).on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.app.update(cx, |s, cx| s.set_group_by_project(true, cx))
                })))
                .child(btn("group-computers", "Computers", !on).on_click(c.cx.listener(
                    |this, _: &ClickEvent, _, cx| this.app.update(cx, |s, cx| s.set_group_by_project(false, cx)),
                )))
                .into_any_element(),
        )
    }

    /// One project lane across all computers (#228): project name and computer availability on the left, five state cells across.
    fn project_row(
        &self,
        c: &Ctx,
        b: &board::Board,
        plane: &board::ProjectLane,
        lane: &board::Lane,
        g: Geo,
    ) -> AnyElement {
        let t = c.t;
        let single_computer = board::hide_computers(&c.app.snap);
        let where_line = if single_computer {
            None
        } else if let Some(only) = &plane.only_on {
            Some(format!("Only on {only}"))
        } else if !plane.machine_labels.is_empty() {
            Some(plane.machine_labels.join(", "))
        } else {
            None
        };
        let (target_machine, target_folder) = plane.start_copy(&c.app.snap).unwrap_or_else(|| {
            let machine = plane.machines.first().cloned().unwrap_or_default();
            if plane.machines.len() == 1 { (machine, plane.folder.clone()) } else { ("auto".into(), String::new()) }
        });
        let prep_machine = target_machine.clone();
        let prep_folder = target_folder.clone();
        let prep_pid = plane.id.clone();
        let pid_id = plane.id.clone();
        let label = (g.label > 0.).then(|| {
            div()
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
                        .truncate()
                        .text_size(ui::font(14.5))
                        .line_height(relative(1.35))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink)
                        .child(plane.name.clone()),
                )
                .child(
                    div().text_size(ui::font(12.5)).text_color(t.faint).child(plural(plane.tally.n as usize, "chat")),
                )
                .when_some(where_line, |d, line| {
                    d.child(
                        ui::wrap(line)
                            .text_size(ui::font(12.))
                            .line_height(relative(1.35))
                            .text_color(if plane.only_on.is_some() { t.dim } else { t.faint }),
                    )
                })
                .when(!target_machine.is_empty(), |d| {
                    d.child(
                        ui::ghost(&t, SharedString::from(format!("new-proj-{pid_id}")), None, None)
                            .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                            .mt(px(4.))
                            .h(crate::ui::font(28.))
                            .text_size(ui::font(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("+ New chat")
                            .on_click(c.cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if this.app.read(cx).away().is_none() {
                                    this.open_new_in(target_machine.clone(), target_folder.clone(), window, cx);
                                }
                            })),
                    )
                })
                .when(!prep_machine.is_empty() && !prep_folder.is_empty(), |d| {
                    d.child(
                        ui::ghost(&t, SharedString::from(format!("prep-proj-{prep_pid}")), None, None)
                            .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                            .h(crate::ui::font(26.))
                            .text_size(ui::font(12.))
                            .child("Prepare...")
                            .on_click(c.cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if this.app.read(cx).away().is_none() {
                                    this.open_prep(
                                        prep_machine.clone(),
                                        prep_folder.clone(),
                                        Some(prep_pid.clone()),
                                        window,
                                        cx,
                                    );
                                }
                            })),
                    )
                })
                .into_any_element()
        });
        let cells: Vec<AnyElement> =
            plane.cells.iter().enumerate().map(|(i, keys)| self.cell(c, b, lane, Column::ALL[i], keys)).collect();
        div()
            .border_b_1()
            .border_color(t.line)
            .child(crate::view::grid_row(label, cells))
            .children(self.sent_group(c, lane, g))
            .into_any_element()
    }

    pub(crate) fn change_copy(
        &self,
        busy: String,
        cx: &mut gpui::Context<Self>,
        change: impl FnOnce(&sb_core::Core) -> Result<sb_core::failover::ForkSummary, sb_core::CoreError> + Send + 'static,
    ) {
        self.app.update(cx, |s, cx| {
            if !s.busy.insert(busy.clone()) {
                return;
            }
            cx.notify();
            let core = s.core.clone();
            cx.spawn(async move |app, cx| {
                let result = cx.background_executor().spawn(async move { change(&core) }).await;
                let _ = app.update(cx, |s, cx| {
                    if let Some(reason) = finish_copy(&mut s.busy, &busy, result) {
                        s.toast("Couldn't confirm the change to the chat copy.", Some(reason), true, cx);
                    }
                    s.refresh_in(std::time::Duration::from_millis(200), cx);
                    cx.notify();
                });
            })
            .detach();
        });
    }

    /// Banners shown when a sleeping computer wakes up and both copies were kept (#227).
    fn failover_banners(&self, c: &Ctx, g: Geo) -> Vec<AnyElement> {
        let t = c.t;
        c.app.snap.failover.forks.iter()
            .filter(|f| matches!(f.state.as_str(), "starting" | "active" | "diverged"))
            .map(|fork| {
                if fork.state != "diverged" {
                    return div().px(px(g.pad)).py(px(8.)).child(
                        ui::wrap(fork.warning.clone()).text_size(ui::font(12.5)).text_color(t.cold)
                    ).into_any_element();
                }
                let fid1 = fork.id.clone();
                let fid2 = fork.id.clone();
                let fid3 = fork.id.clone();
                let fid4 = fork.id.clone();
                let orig_label = fork.orig_label.clone();
                let dst_label = fork.dst_label.clone();
                let pending = c.app.busy.contains(&format!("resolve:{}", fork.id));
                let msg = format!(
                    "Both copies kept: {orig_label} woke up while a copy ran on {dst_label}. Choose a copy to ask both computers to unblock Git pushes. {}", fork.warning
                );
                div()
                    .id(SharedString::from(format!("fo-banner-{}", fork.id)))
                    .role(gpui::Role::Group)
                    .aria_label("Choose a copy")
                    .key_context("CopyChoice")
                    .child(ui::spoken(SharedString::from(format!("copy-status-{}", fork.id)),
                        if pending { "Saving choice".to_owned() } else { msg.clone() }))
                    .flex_none()
                    .px(px(g.pad))
                    .py(px(8.))
                    .bg(t.panel2)
                    .border_b_1()
                    .border_color(t.line)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(ui::wrap(msg).text_size(ui::font(12.5)).text_color(t.cold))
                    .when(pending, |d| d.child("Saving choice…"))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                ui::line_btn(&t, SharedString::from(format!("fo-moved-{fid1}")), 26.)
                                    .px(px(8.))
                                    .text_size(ui::font(12.))
                                    .aria_label(format!("Keep {dst_label}"))
                                    .child(format!("Keep {dst_label}"))
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let id = fid1.clone();
                                        this.change_copy(format!("resolve:{id}"), cx, move |core| {
                                            core.failover_resolve_primary(&id, "keep_moved", None)
                                        });
                                    })),
                            )
                            .child(
                                ui::line_btn(&t, SharedString::from(format!("fo-orig-{fid2}")), 26.)
                                    .px(px(8.))
                                    .text_size(ui::font(12.))
                                    .aria_label(format!("Keep {orig_label}"))
                                    .child(format!("Keep {orig_label}"))
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let id = fid2.clone();
                                        this.change_copy(format!("resolve:{id}"), cx, move |core| {
                                            core.failover_resolve_primary(&id, "keep_original", None)
                                        });
                                    })),
                            )
                            .child(
                                ui::ghost(&t, SharedString::from(format!("fo-both-moved-{fid3}")), None, None)
                                    .h(crate::ui::font(26.))
                                    .text_size(ui::font(12.))
                                    .aria_label(format!("Keep both ({dst_label} pushes)"))
                                    .child(format!("Keep both ({dst_label} pushes)"))
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let id = fid3.clone();
                                        this.change_copy(format!("resolve:{id}"), cx, move |core| {
                                            core.failover_resolve_primary(&id, "keep_both", Some("moved"))
                                        });
                                    })),
                            )
                            .child(
                                ui::ghost(&t, SharedString::from(format!("fo-both-orig-{fid4}")), None, None)
                                    .h(crate::ui::font(26.))
                                    .text_size(ui::font(12.))
                                    .aria_label(format!("Keep both ({orig_label} pushes)"))
                                    .child(format!("Keep both ({orig_label} pushes)"))
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let id = fid4.clone();
                                        this.change_copy(format!("resolve:{id}"), cx, move |core| {
                                            core.failover_resolve_primary(&id, "keep_both", Some("original"))
                                        });
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The status line while the home computer is away: the helper's own line ("Home is away. Showing chats
    /// from Laptop and Tower."), and under it, once, what is not available meanwhile. Calm: nothing is wrong
    /// with this computer, and nothing here can be clicked.
    fn away_bar(&self, c: &Ctx, g: Geo, w: f32, away: &sb_core::api::ApiAway) -> impl IntoElement {
        let t = c.t;
        let mut under = vec![away.reason().to_string()];
        under.extend(away.notes.iter().filter(|n| !n.trim().is_empty()).cloned());
        div()
            .id("away-bar")
            .flex_none()
            .h(crate::ui::font(board_bar_height(w)))
            .overflow_y_scroll()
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
                        ui::wrap(away_heading(away, c.now))
                            .text_size(ui::font(14.))
                            .line_height(relative(1.4))
                            .text_color(t.ink2),
                    )
                    .children(under.into_iter().map(|line| {
                        ui::wrap(line).text_size(ui::font(12.5)).line_height(relative(1.45)).text_color(t.faint)
                    })),
            )
            .children(self.view_switch(c))
    }

    fn lane_head(&self, c: &Ctx, col: Column, n: usize) -> AnyElement {
        let t = c.t;
        let ink = if col == Column::Need { t.need } else { t.faint };
        div()
            .h(crate::ui::font(38.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(ui::font(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ink)
            .child(ui::lamp(&t, col.lamp(), 7.))
            .child(div().whitespace_nowrap().child(col_name(col)))
            .child(ui::spacer())
            .child(div().text_color(if n > 0 { ink } else { t.faint }).child(n.to_string()))
            .into_any_element()
    }

    /// One machine: its column on the left (name, OS and chats, memory, New terminal), then its five cells.
    fn machine_row(&self, c: &Ctx, b: &board::Board, lane: &board::Lane, g: Geo, shut: bool) -> AnyElement {
        let t = c.t;
        let m = c.app.snap.machine(&lane.machine);
        let offline = m.is_some_and(|m| m.is_offline());
        let label = (g.label > 0.).then(|| self.machine_cell(c, &lane.machine, lane, g, shut));
        let cells: Vec<AnyElement> = if offline {
            let name = m.map(|m| m.label.clone()).unwrap_or_else(|| lane.machine.clone());
            let n = b.in_sentence(lane);
            vec![
                div()
                    .py(px(14.))
                    .px(px(6.))
                    .text_size(ui::font(13.))
                    .text_color(t.faint)
                    .child(if let Some(why) = c.app.away().and_then(|a| a.missing_of(&lane.machine)) {
                        // (the home computer is away: why this one's chats are not among those showing)
                        why.sentence()
                    } else if n > 0 {
                        format!("{name} is offline. Its {} will appear when it reconnects.", plural(n, "chat"))
                    } else {
                        format!("{name} is offline.")
                    })
                    .children(self.waiting_line(c, b, lane, shut))
                    .when(!shut && !lane.trees.is_empty(), |d| {
                        let rows = lane.trees.iter().filter_map(|k| c.app.snap.session(k));
                        let rows = rows.map(|s| self.lane_tree(c, b, s, self.quiet_row(c, s)));
                        d.child(
                            div().mt(px(8.)).ml(px(-6.)).max_w(px(OFF_W)).flex().flex_col().gap(px(2.)).children(rows),
                        )
                    })
                    .into_any_element(),
            ]
        } else if shut {
            lane.cells
                .iter()
                .enumerate()
                .map(|(i, keys)| {
                    let more = lane.more.iter().map(|x| x.1).sum::<u32>() + lane.rows_asking;
                    let more = if i == Column::Need.index() { more as usize } else { 0 };
                    let n = keys.len() + more;
                    div()
                        .h(crate::ui::font(44.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .when(n > 0, |d| {
                            d.child(ui::lamp(&t, Column::ALL[i].lamp(), 7.))
                                .child(div().text_size(ui::font(13.)).text_color(t.dim).child(n.to_string()))
                        })
                        .into_any_element()
                })
                .collect()
        } else {
            lane.cells.iter().enumerate().map(|(i, keys)| self.cell(c, b, lane, Column::ALL[i], keys)).collect()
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
        let head = ui::focusable_flat(div().id(SharedString::from(format!("sent-{m}"))), &t)
            .role(gpui::Role::Button)
            .aria_label(format!("Sent chats on {m}, {working} working, {n} total"))
            .aria_expanded(open)
            .h(crate::ui::font(30.))
            .px(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(7.))
            .text_size(ui::font(12.5))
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
                ui::wrap(
                    "Finished tasks move to History 10 minutes after you read their reports, or after a day if you \
                     don't.",
                )
                .px(px(6.))
                .pt(px(4.))
                .text_size(ui::font(12.))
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
            .min_h(crate::ui::font(32.))
            .px(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(ui::font(13.))
            .when(on, |d| d.bg(t.sel))
            .on_mouse_down(
                MouseButton::Right,
                c.cx.listener({
                    let k = s.key.clone();
                    move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_menu(k.clone(), ev.position, cx)
                }),
            )
            .child(ui::lamp(&t, lamp, 7.))
            .child(crate::acct_ui::said_mark(&t, c.app.runs(s), 20.))
            .child(
                ui::focusable_flat(div().id(SharedString::from(format!("sent-n-{}", s.key))), &t)
                    .role(gpui::Role::RadioButton)
                    .aria_label(s.topic.clone())
                    .aria_selected(on)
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
                            this.select_board(Some(key.clone()), false, cx);
                        }
                    })),
            )
            .child(
                ui::line(s.sent_line(now).unwrap_or_default())
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .text_size(ui::font(12.5))
                    .text_color(t.dim),
            )
            .child(
                div()
                    .id(SharedString::from(format!("sent-f-{}", s.key)))
                    .when(from_key.is_some(), |d| {
                        ui::focusable_flat(d, &t).role(gpui::Role::Button).aria_label(format!("Go to {from}"))
                    })
                    .flex_basis(px(0.))
                    .flex_grow(1.3)
                    .min_w_0()
                    .text_size(ui::font(12.5))
                    .text_color(t.faint)
                    .child(ui::line(from))
                    .when_some(from_key, |d, fk| {
                        d.cursor_pointer().hover(move |st| st.text_color(ink)).on_click(
                            c.cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(fk.clone()), cx)),
                        )
                    }),
            )
            .child(div().flex_none().w(px(96.)).flex().justify_end().child(if busy {
                div().text_size(ui::font(12.5)).text_color(t.faint).child("Stopping").into_any_element()
            } else if s.background() && s.alive {
                self.stop_btn(c, format!("sent-{}", s.key), "Stop", move |this, cx| {
                    let k = k2.clone();
                    this.app.update(cx, |a, cx| a.act(sb_core::ActionId::Stop, &k, cx));
                })
            } else if s.alive {
                div().into_any_element() // open in a terminal on its machine: not ours to stop or to hide
            } else {
                ui::ghost(&t, SharedString::from(format!("sent-c-{}", s.key)), Some("Clear"), None)
                    .h(crate::ui::font(26.))
                    .px(px(10.))
                    .text_size(ui::font(12.5))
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
        } else if m.is_some_and(|m| m.slow == Some(true)) {
            "Slow to answer".to_string()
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
                    .aria_label(format!("Pop out {label} in a new window"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.tear(m2.clone(), cx))),
            )
            .child(
                ui::icon_btn(
                    &t,
                    SharedString::from(format!("fold-{machine}")),
                    if shut { "chev" } else { "down" },
                    22.,
                )
                .aria_label(if shut { format!("Expand {label}") } else { format!("Collapse {label}") })
                .aria_expanded(!shut)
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
                    .child(ui::machine_icon(machine, 19., t.machine(ml)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui::font(14.5))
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
                    div()
                        .pl(px(16.))
                        .text_size(ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.faint)
                        .child(line1),
                )
                .when_some(mem.filter(|_| !offline), |d, mem| {
                    d.child(
                        div()
                            .pl(px(16.))
                            .text_size(ui::font(12.5))
                            .line_height(relative(1.45))
                            .text_color(t.faint)
                            .child(mem),
                    )
                })
                .when_some(can.filter(|_| !offline), |d, can| {
                    d.child(
                        ui::wrap(can)
                            .pl(px(16.))
                            .text_size(ui::font(12.))
                            .line_height(relative(1.4))
                            .text_color(t.faint),
                    )
                })
                .when(!offline, |d| {
                    d.child(
                        ui::ghost(&t, SharedString::from(format!("new-{machine}")), None, None)
                            .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                            .mt(px(6.))
                            .ml(px(10.))
                            .h(crate::ui::font(28.))
                            .text_size(ui::font(13.))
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

    /// "2 need you", under an offline computer's sentence: a click shows one of them, the next click the next. Folded, it
    /// has the ones that are only rows under its chats too.
    fn waiting_line(&self, c: &Ctx, b: &board::Board, lane: &board::Lane, shut: bool) -> Option<AnyElement> {
        let t = c.t;
        let mut keys = lane.waiting.clone();
        if shut {
            keys.extend(b.asking_rows(&c.app.snap, lane, c.now));
        }
        let text = match keys.len() {
            0 => return None,
            1 => "1 needs you".to_string(),
            n => format!("{n} need you"),
        };
        let ink = t.ink;
        Some(
            ui::focusable_flat(div().id(SharedString::from(format!("waiting-{}", lane.machine))), &t)
                .mt(px(4.))
                .h(crate::ui::font(26.))
                .rounded(px(ui::R_ITEM))
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(ui::font(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.need)
                .cursor_pointer()
                .hover(move |s| s.text_color(ink))
                .role(gpui::Role::Button)
                .aria_label(text.clone())
                .child(text)
                .child(ui::icon("chev", 11., t.need).flex_none())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let at = this.sel.as_ref().and_then(|k| keys.iter().position(|x| x == k));
                    this.select(Some(keys[at.map_or(0, |i| (i + 1) % keys.len())].clone()), cx);
                }))
                .into_any_element(),
        )
    }

    fn lane_tree(&self, c: &Ctx, b: &board::Board, s: &Session, row: AnyElement) -> AnyElement {
        let tree = self.with_subs(c, b, s, row);
        if self.solo.as_deref().is_some_and(|m| m != s.machine) {
            div()
                .flex()
                .flex_col()
                .child(div().text_size(ui::font(12.)).text_color(c.t.dim).child(format!("On {}", s.machine_label)))
                .child(tree)
                .into_any_element()
        } else {
            tree
        }
    }

    fn cell(&self, c: &Ctx, b: &board::Board, lane: &board::Lane, col: Column, keys: &[String]) -> AnyElement {
        let t = c.t;
        let machine = lane.machine.as_str();
        let mut cell = div()
            .py(px(10.))
            .px(px(if c.card_w < 160. { 4. } else { 6. }))
            .flex()
            .flex_col()
            .gap(px(if col.quiet() { 2. } else { 6. }))
            .min_w_0();
        if col.quiet() {
            // One line each: the ones the board keeps (board::QUIET_KEEP). The rest are in History.
            let rest = keys.len() - lane.quiet_shown;
            for s in keys[..lane.quiet_shown].iter().filter_map(|k| c.app.snap.session(k)) {
                cell = cell.child(self.lane_tree(c, b, s, self.quiet_row(c, s)));
            }
            if rest > 0 {
                let hover = t.ink;
                cell = cell.child(
                    ui::focusable_flat(div().id(SharedString::from(format!("q-hist-{machine}"))), &t)
                        .role(gpui::Role::Button)
                        .aria_label(format!("Show {rest} more in History"))
                        .mt(px(2.))
                        .px(px(6.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(ui::font(12.5))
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
            let fold = col == Column::Cold && keys.len() > board::QUIET_KEEP;
            let expanded = self.expanded_cold.contains(machine);
            let count = visible_rows(col, keys.len(), expanded);
            for k in &keys[..count] {
                if let Some(s) = c.app.snap.session(k) {
                    cell = cell.child(self.lane_tree(c, b, s, self.card(c, s, col)));
                }
            }
            if fold {
                let id = SharedString::from(format!("cold-more-{machine}"));
                let key = machine.to_owned();
                let label = if expanded { "Show fewer" } else { "Show all" };
                cell = cell.child(ui::ghost(&t, id, Some(label), None).on_click(c.cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        if !this.expanded_cold.remove(&key) {
                            this.expanded_cold.insert(key.clone());
                        }
                        cx.notify();
                    },
                )));
            }
            if col == Column::Need {
                cell = cell.children(lane.more.iter().filter_map(|(p, n)| self.asks_more(c, machine, p, *n)));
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
        let needs = col == Column::Need;
        // A waiting chat: its kind's tag on the state line, then Claude's summary (two lines) and one button.
        let ask = if col == Column::Need && job.is_none() { c.app.ask_of(s, now) } else { None };
        let request = if col == Column::Need && job.is_none() {
            self.request_quick(c, s, on && !self.sub_list_shows())
        } else {
            None
        };
        // The one live mapping (sb_core::live): the pill, the cost badge, and the words for warm, cold and quiet.
        let live = c.app.live_of(s, now, None);
        let stale = live.stale.is_some();
        let (state, state_c): (String, gpui::Hsla) = if let Some(j) = job {
            (j.state_word().to_string(), if j.waiting.is_some() { t.dim } else { t.run })
        } else if let Some(reason) = &s.turn_error {
            (reason.clone(), t.bad)
        } else {
            match col {
                Column::Need if s.held => ("Message on hold".into(), t.need),
                Column::Need => (format!("Waiting {}", fmt::mins((now - s.waits_since()).max(60.) as u64)), t.need),
                // Waiting more than a day: out of Needs you, and its line still says it waits (model.rs PARKED).
                Column::Cold | Column::Quiet if s.parked(now) => (s.phrase(now), t.dim),
                // The pill in the header already says "stalled" or "working": never repeat the state word below.
                Column::Run if s.stalled => (cap(&live.detail), t.dim),
                Column::Run => (String::new(), t.ink2),
                Column::Warm => (cap(&live.detail), if live.urgent { t.cold } else { t.ink2 }),
                // What each choice costs right now (the agent's model); the detail sheet says how it is estimated.
                Column::Cold => match &s.cost {
                    Some(c) => (cold_cost_line(c.resume.cold.round() as u64, c.fresh.total.round() as u64), t.cold),
                    None => (format!("Resuming reads {} again", s.ctx_label()), t.cold),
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
        // already gives the cost, so its cards skip it; a parked one says what it asked there instead, so it
        // keeps the badge).
        let costed = col == Column::Cold && !s.parked(now);
        let cost = live.expensive.clone().filter(|_| job.is_none() && !costed);
        // Started by Claude, while all chats show: a quiet tag on the state line, where the size was. The line is
        // 24 px with or without it, so the tag never makes a card taller: a state too long to sit beside it is
        // said shorter ("Good for 7:59", "Resume 287k"), and one with no shorter way is cut rather than wrapped.
        let by_claude = self.marks_claude(c, s);
        let tag_room = if by_claude { CLAUDE_TAG_W } else { 0. };
        let state_cut = by_claude && !claude_fits(c.card_w, &state, stale && job.is_none());
        let state = if state_cut { state_short(&state).unwrap_or(state) } else { state };
        // A sent task's own mark says more than its "for Studio" name tag.
        let tag = s.tag.as_ref().filter(|_| s.tag_kind.is_some_and(|k| k.on_card()) && !s.is_sent());
        let from = s.sent.as_ref().map(|x| cap(&x.from_line())).or_else(|| crate::subs::from_line(c.app, s));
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
        let quick = ask.as_ref().map(|a| self.card_quick(c, s, a, t.ink2));
        let state_len = state.to_string();
        let list = self.list_chip(c, s, false);
        // Where the badge has no room beside the state it is left out, except what an answer to a cold chat costs: that
        // gets a line of its own.
        let beside = |e: &String| list.is_none() && cost_fits(c.card_w - tag_room, &state_len, e, stale);
        let cost_below = cost.clone().filter(|e| needs && s.asked_cold(now) && !beside(e));
        let cost_beside = cost.clone().filter(beside);
        // The size shows where the whole line fits: it never breaks the state in two ("Cache good for" over "22:59").
        let size = Some(s.ctx_label()).filter(|l| {
            cost.is_none()
                && !costed
                && !by_claude
                && list.is_none()
                && s.ctx > 0
                && size_fits(c.card_w, &state_len, l, stale)
        });
        let a11y_state = card_a11y_state(&state, pill.map(|(w, _)| w), live.word);
        let machine = (!board::hide_computers(&c.app.snap)).then_some(s.machine_label.as_str());
        let card_a11y = card_label(&s.topic, machine, &a11y_state, needs);
        ui::focusable(div().id(SharedString::from(format!("card-{}", s.key))), &t)
            .role(gpui::Role::ListBoxOption)
            .aria_label(card_a11y)
            .aria_selected(on)
            .key_context("BoardCard")
            .on_action(c.cx.listener({
                let key = s.key.clone();
                move |this, _: &crate::view::CardMenu, window, cx| {
                    let size = window.viewport_size();
                    this.open_menu(key.clone(), gpui::point(size.width * 0.5, size.height * 0.25), cx);
                    window.focus(&this.menu_focus, cx);
                }
            }))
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
                    this.select_board(Some(key.clone()), false, cx);
                }
            }))
            .child(
                // The name wraps; a mode tag (UltraCode, for Studio) follows where it ends; the state pill sits top right.
                div()
                    .flex()
                    .items_start()
                    .gap_x(px(8.))
                    .child(crate::acct_ui::said_mark(&t, c.app.runs(s), 13.5 * 1.38))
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
                                    .text_size(ui::font(13.5))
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
            .child(
                // Row 2: one line of details (state, cost/size when there is room, Model and flags on the right).
                // Wraps cleanly between items instead of breaking inside a word or clipping controls.
                div()
                    .min_h(crate::ui::font(24.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(6.))
                    .gap_y(px(3.))
                    .text_size(ui::font(12.))
                    .text_color(t.faint)
                    .when(!state.is_empty(), |d| {
                        let cut = state_cut || list.is_some();
                        d.child(
                            div()
                                .max_w_full()
                                .when(!cut, |d| d.flex_none())
                                .when(cut, |d| d.min_w_0().flex_shrink(1.))
                                .flex()
                                .items_center()
                                .gap_x(px(6.))
                                .when(stale && job.is_none(), |d| d.child(ui::icon("clock", 11., t.faint).flex_none()))
                                .child(
                                    if cut { ui::line(state) } else { div().min_w_0().max_w_full().child(state) }
                                        .text_color(state_c)
                                        .when(needs && !stale, |d| d.font_weight(FontWeight::SEMIBOLD)),
                                ),
                        )
                    })
                    // The context size goes on narrow windows (the state line says what matters), as in the design.
                    // A big chat's badge takes its place: it names the cost the size stands for.
                    .when_some(cost_beside, |d, e| d.child(crate::chrome::cost_badge(&t, &e, stale)))
                    .when_some(size, |d, l| d.child(div().flex_none().whitespace_nowrap().child(l)))
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_x(px(6.))
                            .when(by_claude, |d| d.child(ui::tag(&t, CLAUDE_TAG)))
                            .children(list)
                            .child({
                                let key = s.key.clone();
                                ui::ghost(&t, SharedString::from(format!("model-{key}")), Some("Model"), None)
                                    .aria_label("Change model and effort")
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.open_terminal(key.clone(), false, cx);
                                        if let Some(i) = this.tab_for(&key, cx) {
                                            let sw = this.tabs[i].read(cx).switcher(cx);
                                            sw.update(cx, |panel, cx| {
                                                panel.set(Some(&key), None, false, cx);
                                                panel.show(window, cx);
                                            });
                                        }
                                    }))
                            })
                            .child(div().flex_none().child(self.flags_btn(c, s))),
                    ),
            )
            // Secondary notes below the details row so every card starts with title + state, then details.
            .when_some(from, |d, f| {
                let up = s.parent.clone().filter(|p| c.app.snap.session(p).is_some());
                let ink = t.ink2;
                d.child(
                    div()
                        .id(SharedString::from(format!("from-{}", s.key)))
                        .when(up.is_some(), |d| ui::focusable_flat(d, &t).role(gpui::Role::Button)
                            .aria_label(format!("Go to {f}")))
                        .min_w_0()
                        .text_size(ui::font(12.))
                        .text_color(t.faint)
                        .child(ui::line(f))
                        // A sub-chat's line goes to the chat it belongs to, not to this card.
                        .when_some(up, |d, p| {
                            d.cursor_pointer().hover(move |st| st.text_color(ink)).on_click(c.cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.select(Some(p.clone()), cx);
                                },
                            ))
                        }),
                )
            })
            // its daily look at a scheduled task found something for you: one quiet line, cut short, no badge
            .when_some(s.check_line().map(check_text), |d, line| {
                d.child(ui::line(line).text_size(ui::font(12.)).text_color(t.dim))
            })
            .when_some(s.status_note_line(), |d, note| {
                d.child(ui::line(note.to_string()).text_size(ui::font(12.)).text_color(t.dim))
            })
            .when_some(crate::waiting::on_row(c.app, s), |d, w| {
                d.child(div().flex().child(ui::state_pill(&t, w, t.dim)))
            })
            // When grouped by project across multiple computers, show which computer runs this chat (one click opens details).
            .when(c.app.settings.group_by_project && !board::hide_computers(&c.app.snap), |d| {
                let ml = c.app.snap.machine(&s.machine).map(|m| m.lamp()).unwrap_or(sb_core::MachineLamp::Warn);
                d.child(
                    div()
                        .pt(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_size(ui::font(11.5))
                        .text_color(t.faint)
                        .child(ui::machine_icon(&s.machine, 14., t.machine(ml)))
                        .child(ui::line(s.machine_label.clone()).flex_1())
                        .when(c.app.snap.machine(&s.machine).is_some_and(|m| m.is_offline()), |d| d.child("Offline")),
                )
            })
            .when_some(c.app.snap.master_jobs.iter().find(|j| j.master.matches(&s.key)), |d, j| {
                let id = j.id.clone();
                d.child(
                    ui::line_btn(&t, SharedString::from(format!("master-{id}")), 26.)
                        .child(ui::icon("list", 14., t.accent))
                        .child(format!("Open job, {}/{} done", j.workers_done, j.workers_total))
                        .on_click(c.cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_master(id.clone(), window, cx);
                        })),
                )
            })
            .when_some(
                {
                    let offline = c.app.snap.machine(&s.machine).is_some_and(|m| m.is_offline());
                    if c.app.snap.failover.can_carry_on(&s.machine, &s.sid, offline) {
                        c.app
                            .snap
                            .machines
                            .iter()
                            .find(|m| m.online == Some(true) && m.name != s.machine
                                && ["workspace_snap", "start_id"].iter().all(|f| m.features.iter().any(|v| v == *f)))
                            .map(|dst| (dst.name.clone(), dst.label.clone()))
                    } else {
                        None
                    }
                },
                |d, (dst_name, dst_label)| {
                    let orig_m = s.machine.clone();
                    let orig_sid = s.sid.clone();
                    let orig_label = s.machine_label.clone();
                    let busy = format!("carry:{}", s.key);
                    let pending = c.app.busy.contains(&busy);
                    d.child(
                        ui::line_btn(&t, SharedString::from(format!("carry-{orig_m}-{orig_sid}")), 26.)
                            .mt(px(2.))
                            .px(px(8.))
                            .text_size(ui::font(12.))
                            .tooltip(ui::tip_text(format!(
                                "Start a separate copy on {dst_label}. Direct pushes can go through until the guard is active. {orig_label} may have newer work."
                            )))
                            .child(if pending { "Starting copy…".to_string() } else { format!("Continue on {dst_label}") })
                            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let (m, sid, to) = (orig_m.clone(), orig_sid.clone(), dst_name.clone());
                                this.change_copy(busy.clone(), cx, move |core| {
                                    core.failover_carry_on(&m, &sid, Some(&to))
                                });
                            })),
                    )
                },
            )
            .when_some(cost_below, |d, e| d.child(div().flex().child(crate::chrome::cost_badge(&t, &e, stale))))
            .when(needs, |d| {
                // Keep room for the question while it loads and while details are open.
                let start = if on && !self.sub_list_shows() {
                    c.app.open_starts(s).first().map(|a| crate::startask::start_line(&t, a))
                } else {
                    crate::startask::start_card(&t, &self.app, c.app, s, crate::startask::At::Board)
                };
                // (a line without anything to press takes only the room it needs)
                let room = question_height(quick.is_some() || request.is_some() || start.is_some());
                let body = quick.or(request).or_else(|| {
                    (job.is_none() && !s.starts_only && !s.held)
                        .then(|| s.wait_line(now, Some(sb_core::model::NEEDS_CARD)))
                        .flatten()
                        .map(|line| {
                            ui::wrap(line)
                                .w_full()
                                .text_size(ui::font(12.5))
                                .line_height(relative(1.4))
                                .text_color(t.ink2)
                                .line_clamp(2)
                                .text_ellipsis()
                                .into_any_element()
                        })
                });
                d.child(
                    div()
                        .id(SharedString::from(format!("board-question-{}", s.key)))
                        .mt(px(2.))
                        .flex_none()
                        .h(px(room))
                        .overflow_y_scroll()
                        .child(div().flex().flex_col().gap(px(6.)).children(body).children(start)),
                )
            })
            .into_any_element()
    }

    /// The flag button on a card: how many launch flags it runs with; it opens the flags drawer.
    pub fn flags_btn(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let key = s.key.clone();
        let hover = t.hover;
        ui::focusable_flat(div().id(SharedString::from(format!("flags-{}", s.key))), &t)
            .role(gpui::Role::Button)
            .aria_label(format!("{} launch flags for {}", s.flags.count(), s.topic))
            .flex_none()
            .h(crate::ui::font(22.))
            .px(px(4.))
            .mr(px(-5.))
            .flex()
            .items_center()
            .gap(px(3.))
            .rounded(px(ui::R_CHIP))
            .text_size(ui::font(12.))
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
    /// was last active. The full time is in its tooltip. A chat that is not running reads the same as one that is.
    fn quiet_row(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let on = self.sel.as_deref() == Some(s.key.as_str());
        let key = s.key.clone();
        let hover = t.hover;
        let age = fmt::sago(s.active, c.now);
        let full = fmt::when(s.active, c.now);
        let check = s.check_line().map(check_text);
        let said = s
            .turn_error
            .clone()
            .or_else(|| s.parked(c.now).then(|| s.phrase(c.now)))
            .or_else(|| check.clone())
            .or_else(|| s.status_note_line().map(str::to_string));
        // (the row's tooltip names the provider: its icon can't have one of its own there)
        let runs = c.app.runs(s);
        let grouped = self.solo.is_none() && c.app.settings.group_by_project && !board::hide_computers(&c.app.snap);
        let mut tip = format!("{}. {}", runs.name(), quiet_tip(said, &full));
        if grouped {
            tip.push_str(&format!(". On {}", s.machine_label));
        }
        let live = c.app.live_of(s, c.now, None);
        let (pill, pill_c) = (live.pill, crate::chrome::pill_color(&t, &live));
        ui::focusable_flat(div().id(SharedString::from(format!("q-{}", s.key))), &t)
            .role(gpui::Role::RadioButton)
            .aria_label(format!("{}, {tip}", s.topic))
            .aria_selected(on)
            .h(crate::ui::font(26.))
            .px(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(ui::font(13.))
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
                    this.select_board(Some(key.clone()), false, cx);
                }
            }))
            .when(grouped, |d| d.child(ui::machine_icon(&s.machine, 13., t.dim)))
            .child(crate::acct_ui::said_mark(&t, c.app.runs(s), 26.))
            .child(ui::line(s.topic.clone()).flex_1())
            // No cold pill here: nearly every quiet chat is cold, so a pill on each row said nothing and cut the
            // names short. A pill that says something else stays (`quiet_pill`), and a scheduled-task check with
            // something for you shows as one in the accent: the word here, its text in the tooltip.
            .when_some(quiet_pill(pill).filter(|_| check.is_none()), |d, p| {
                d.child(ui::state_pill(&t, p, pill_c).flex_none())
            })
            .when(check.is_some(), |d| d.child(ui::state_pill(&t, "check", t.accent).flex_none()))
            // Started by Claude, while all chats show: the same quiet tag as on a card. The row is one 26 px line.
            .when(self.marks_claude(c, s), |d| d.child(ui::tag(&t, CLAUDE_TAG)))
            .children(crate::waiting::row_mark(&t, c.app, s))
            .children(self.list_chip(c, s, false))
            .child(div().flex_none().text_size(ui::font(12.)).text_color(t.faint).child(age))
            .into_any_element()
    }

    /// How many things a chat's agent needs, on its row. A click opens them.
    pub fn list_chip(&self, c: &Ctx, s: &Session, small: bool) -> Option<AnyElement> {
        let n = crate::foryou::on_row(s, c.cx)?;
        let key = s.key.clone();
        Some(
            crate::foryou::chip(&c.t, format!("list-{}", s.key), &n, small)
                .tooltip(ui::tip("See what this chat needs"))
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_list(key.clone(), cx);
                }))
                .into_any_element(),
        )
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
        let full = w >= 1480.;
        // No computers to show (finding the server, joining, setting one up): the board's keys do nothing there.
        let board = !c.app.snap.machines.is_empty();
        let link = |id: &'static str, ic: &'static str, label: String| {
            ui::ghost(&t, id, None, None)
                .aria_label(label.clone())
                .h(crate::ui::font(24.))
                .px(px(8.))
                .text_size(ui::font(12.5))
                .text_color(t.dim)
                .child(ui::icon(ic, 13., t.faint))
                .child(div().min_w_0().truncate().child(label))
        };
        let compact = statusbar_compact(w);
        let [jobs_w, replaced_w, notices_w] = footer_slots(w);
        let slot = |el: Option<AnyElement>, width: f32| div().flex_none().w(px(width)).children(el);
        let jobs =
            (!c.app.snap.master_jobs.is_empty() || c.app.snap.features.iter().any(|f| f == "master_jobs")).then(|| {
                link("sb-master", "list", "Jobs".into())
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.open_master(String::new(), window, cx)),
                    )
                    .into_any_element()
            });
        let replaced = (rep > 0).then(|| {
            link("sb-rep", "swap", format!("Replaced {rep}"))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_archive(crate::archive::ArcTab::Replaced, None, window, cx)
                }))
                .into_any_element()
        });
        let notices = self.notices_link(c);
        div()
            .id("board-footer")
            .overflow_x_scroll()
            .flex_none()
            .h(px(ui::FOOTER))
            .flex()
            .items_center()
            .gap(px(if compact { 10. } else { 16. }))
            .pl(px(ui::lead()))
            .pr(px(board_inset(w)))
            .bg(t.bg2)
            .border_t_1()
            .border_color(t.rule)
            .text_size(ui::font(12.5))
            .text_color(t.faint)
            .when(w >= 720., |d| d.child(hint(&[&ui::mod_cap("K")], "commands")))
            .when(w >= 1040., |d| d.child(hint(&[&ui::mod_cap("T")], "terminal")))
            .when(w >= 1160. && board, |d| d.child(hint(&["N"], "new")))
            .when(w >= 1600. && board, |d| d.child(hint(&[&ui::mod_cap("Shift J")], "quick chat")))
            .when(full && board && self.pier.view.is_none(), |d| {
                d.child(hint(&["J", "K"], "chats")).child(hint(&["H", "L"], "columns")).child(hint(&["F"], "fresh"))
            })
            .child(ui::spacer())
            .child(slot(jobs, jobs_w))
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
            .child(slot(replaced, replaced_w))
            .child(div().flex_none().w(px(notices_w)).flex().justify_end().children(notices))
    }
}

fn finish_copy<T, E: std::fmt::Display>(
    pending: &mut std::collections::HashSet<String>,
    key: &str,
    result: Result<T, E>,
) -> Option<String> {
    pending.remove(key);
    result.err().map(|e| format!("{e} Check the board before trying again."))
}

#[test]
fn a_lost_copy_reply_does_not_say_the_copy_failed() {
    let mut pending = std::collections::HashSet::from(["carry:a".to_string(), "resolve:b".to_string()]);
    assert_eq!(finish_copy(&mut pending, "carry:a", Ok::<_, &str>(())), None);
    assert!(!pending.contains("carry:a") && pending.contains("resolve:b"));
    assert_eq!(
        finish_copy(&mut pending, "resolve:b", Err::<(), _>("Connection lost.")),
        Some("Connection lost. Check the board before trying again.".into())
    );
    assert!(pending.is_empty());
}

/// Keep the note and actions on separate lines at narrow widths, even with a short note.
fn board_bar_height(w: f32) -> f32 {
    if w < 1200. { 88. } else { 52. }
}

fn board_inset(w: f32) -> f32 {
    if w >= 1280. { ui::EDGE } else { 14. }
}

fn footer_slots(w: f32) -> [f32; 3] {
    if statusbar_compact(w) { [68., 128., 136.] } else { [82., 150., 136.] }
}

pub(crate) fn statusbar_compact(w: f32) -> bool {
    w < 1160.
}

/// A Quiet row's tooltip: when it was last active. A chat that asked something and went cold has only its name and
/// a cold pill on the row, so what it asked leads here. Whether it is running is not said: it comes back when used.
fn quiet_tip(asked: Option<String>, full: &str) -> String {
    let last = format!("Last active {full}");
    match asked {
        Some(a) => format!("{}. {last}", a.trim_end_matches('.')),
        None => last,
    }
}

/// The pill a Quiet row shows for its state: none for cold (the column already says so), the state's own
/// otherwise.
fn quiet_pill(pill: Option<&'static str>) -> Option<&'static str> {
    pill.filter(|p| *p != "cold")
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

fn question_height(actions: bool) -> f32 {
    if actions { 96. } else { 36. }
}

#[test]
fn long_questions_scroll_inside_the_same_slot() {
    assert_eq!(question_height(false), 36.);
    assert_eq!(question_height(true), 96.);
}

pub(crate) fn visible_rows(col: Column, total: usize, expanded: bool) -> usize {
    if col == Column::Cold && !expanded { total.min(board::QUIET_KEEP) } else { total }
}

#[test]
fn only_cold_cards_fold_and_can_expand_again() {
    let all = board::QUIET_KEEP + 2;
    assert_eq!(visible_rows(Column::Cold, all, false), board::QUIET_KEEP);
    assert_eq!(visible_rows(Column::Cold, all, true), all);
    assert_eq!(visible_rows(Column::Need, all, false), all);
}

/// Which edges of a sideways-scrolling board fade out: (left, right). `grid` is the grid's width, `view` the width
/// that shows, `offset` how far it is scrolled (zero at the start, negative further along).
fn x_fades(grid: f32, view: f32, offset: f32) -> (bool, bool) {
    let max = (grid - view).max(0.);
    (offset < -1., max > 1. && offset > -max + 1.)
}

/// Horizontal padding on a board card (`pl(12.) + pr(10.)`).
const CARD_PAD_X: f32 = 22.;
/// Right-side controls on the details line: the Model button (~48 px), its gap (6 px) and the flags button (~32 px).
const CONTROLS_W: f32 = 86.;

/// What the Cold column's card says for its two choices, using words instead of a dot separator.
fn cold_cost_line(resume: u64, fresh: u64) -> String {
    format!("Resume {} or start fresh {}", fmt::k(resume), fmt::k(fresh))
}

fn card_label(topic: &str, machine: Option<&str>, state: &str, needs: bool) -> String {
    let location = machine.map(|name| format!(", on {name}")).unwrap_or_default();
    format!("{topic}{location}, {state}{}", if needs { ", needs you" } else { "" })
}

/// Accessible state text for a card: when the details line omits the state because the header pill already says it
/// (e.g. "working"), fall back to the pill or live word so screen readers still announce it once.
fn card_a11y_state<'a>(state: &'a str, pill: Option<&'a str>, live_word: &'a str) -> String {
    if !state.is_empty() { state.to_string() } else { pill.map(cap).unwrap_or_else(|| live_word.to_string()) }
}

/// Whether a card's cost badge ("expensive") fits on the details line beside the state and right-side controls
/// without forcing a word break or clipping the Model/flags buttons.
fn cost_fits(card_w: f32, state: &str, badge: &str, stale: bool) -> bool {
    let text = |s: &str, per: f32| s.chars().count() as f32 * per;
    let clock = if stale { 17. } else { 0. };
    let state_w = if state.is_empty() { 0. } else { text(state, 6.8) + 6. };
    // the badge's own padding and icon, gap before controls, and Model + flags at the right edge
    card_w >= 170. && clock + state_w + text(badge, 6.5) + 26. + 6. + CONTROLS_W <= card_w - CARD_PAD_X
}

/// The board's check box that also lists the chats Claude started, and what its tooltip says.
const SHOW_ALL: &str = "Show all chats";
const SHOW_ALL_HINT: &str = "Include chats started by agents";

/// The tag on a chat Claude started, and the width it takes on a card's state line with the gap before it.
const CLAUDE_TAG: &str = "Sub-chat";
const CLAUDE_TAG_W: f32 = 58.;

/// Whether the "Sub-chat" tag fits on a card's details line beside the whole state and Model/flags controls. Where it
/// does not, the state is said shorter (`state_short`) or cut to one line instead of wrapping under it.
fn claude_fits(card_w: f32, state: &str, stale: bool) -> bool {
    let clock = if stale { 17. } else { 0. };
    let state_w = if state.is_empty() { 0. } else { state.chars().count() as f32 * 6.8 + 6. };
    // the state, the tag and its gap, and Model + flags at the right edge
    clock + state_w + CLAUDE_TAG_W + CONTROLS_W <= card_w - CARD_PAD_X
}

/// A card's state in fewer words, for a line the "Sub-chat" tag leaves too little of: a warm chat keeps its
/// countdown ("Good for 7:59") and a cold one what resuming costs ("Resume 287k"), whole, where an ellipsis would
/// take exactly that ("Cache good fo..."). The details panel has the rest. None for a state with no shorter way.
fn state_short(state: &str) -> Option<String> {
    if let Some(left) = state.strip_prefix("Cache good for ") {
        return Some(format!("Good for {left}"));
    }
    let (resume, fresh) = state.split_once(" or start fresh ")?;
    (resume.starts_with("Resume ") && !fresh.is_empty()).then(|| resume.to_string())
}

/// Whether a card's context size ("120k") fits on the details line after the state and beside Model/flags. Where it
/// does not it is left out, so it never breaks the state or pushes controls out of a narrow card.
fn size_fits(card_w: f32, state: &str, size: &str, stale: bool) -> bool {
    let text = |s: &str| s.chars().count() as f32 * 6.8;
    let clock = if stale { 17. } else { 0. };
    let state_w = if state.is_empty() { 0. } else { text(state) + 6. };
    // the gap before controls and Model + flags at the right edge
    card_w >= 190. && clock + state_w + text(size) + 6. + CONTROLS_W <= card_w - CARD_PAD_X
}

fn away_heading(away: &sb_core::api::ApiAway, now: f64) -> String {
    format!("{} {}", away.line(), away.home_status(now))
}

#[cfg(test)]
mod tests {
    #[test]
    fn away_heading_dates_the_last_contact_without_guessing() {
        let away = sb_core::api::ApiAway {
            home: Some(sb_core::api::ApiAwayHome { last_seen: Some(100.), ..Default::default() }),
            ..Default::default()
        };
        let base = "Home is away. Home may be asleep, off or out of reach.";
        assert_eq!(super::away_heading(&away, 99.), base);
        assert_eq!(super::away_heading(&away, 159.), format!("{base} Last seen less than a minute ago."));
        assert_eq!(super::away_heading(&away, 160.), format!("{base} Last seen 1m ago."));
        assert_eq!(super::away_heading(&away, 3820.), format!("{base} Last seen 1h 2m ago."));
        assert_eq!(super::away_heading(&Default::default(), 3820.), base);
    }

    use super::{
        Geo, INS_GAP, INS_MAX, INS_MIN, check_text, claude_fits, cost_fits, panel_w, panel_w_dragged, quiet_pill,
        quiet_tip, reveal, x_fades,
    };

    #[test]
    fn the_claude_tag_never_wraps_a_cards_state_line() {
        // Working cards omit "Working" on the details line (the pill already says it), so the tag fits easily.
        assert!(claude_fits(194., "", false));
        // With Model + flags on the right, a 194 px card has room for short states only on wider windows.
        assert!(!claude_fits(194., "Waiting 10m", false));
        assert!(claude_fits(260., "Waiting 10m", false));
        assert!(!claude_fits(194., "Resume 120k or start fresh 30k", false));
        assert!(!claude_fits(260., "As of 35s ago", true), "the clock takes room too");
        // A wide window has room for the whole line.
        assert!(claude_fits(380., "Resume 120k or start fresh 30k", false));
        // With the tag there, the cost badge shows only where all fit beside Model and flags.
        assert!(!cost_fits(212. - super::CLAUDE_TAG_W, "", "expensive", false));
        assert!(cost_fits(300. - super::CLAUDE_TAG_W, "", "expensive", false));
    }

    #[test]
    fn a_state_the_claude_tag_crowds_is_said_shorter_and_whole() {
        use super::{cold_cost_line, state_short};
        let cold = cold_cost_line(521_000, 149_000);
        assert_eq!(cold, "Resume 521k or start fresh 149k");
        assert!(!cold.contains('·'), "no dot separator between Resume and Start fresh");
        // What matters stays: a warm chat's countdown, a cold one's cost to resume.
        assert_eq!(state_short("Cache good for 40:59").as_deref(), Some("Good for 40:59"));
        assert_eq!(state_short("Resume 287k or start fresh 149k").as_deref(), Some("Resume 287k"));
        // ...and both then fit beside the tag and Model/flags on a 270 px card where the full text did not.
        assert!(!claude_fits(270., "Cache good for 40:59", false));
        assert!(!claude_fits(270., "Resume 287k or start fresh 149k", false));
        assert!(claude_fits(270., "Good for 40:59", false));
        assert!(claude_fits(270., "Resume 287k", false));
        // Nothing shorter to say: the line is cut as before.
        for s in
            ["Working", "Waiting 10m", "Re-reads 120k", "As of 35s ago", "Resume 120k", "Resume 1k or start fresh "]
        {
            assert_eq!(state_short(s), None, "{s}");
        }
    }

    #[test]
    fn a_cards_size_shows_only_where_it_leaves_the_state_on_one_line() {
        use super::size_fits;
        // A 1280 window's card (212 px): a long countdown drops the size so Model/flags never clip;
        // a working card (empty state line) and a short wait keep it.
        assert!(!size_fits(212., "Cache good for 22:59", "120k", false));
        assert!(size_fits(212., "", "19k", false));
        assert!(size_fits(212., "Waiting 9m", "87k", false));
        // A wide card takes a long countdown and size together; a clock pushes it over on a tight card.
        assert!(size_fits(290., "Cache good for 22:59", "120k", false));
        assert!(!size_fits(290., "Cache good for 22:59", "120k", true), "the clock takes room too");
        assert!(!size_fits(180., "", "9k", false));
    }

    #[test]
    fn a_quiet_row_has_no_cold_pill() {
        assert_eq!(quiet_pill(Some("cold")), None);
        assert_eq!(quiet_pill(Some("warm")), Some("warm"));
        assert_eq!(quiet_pill(None), None);
    }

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
        assert_eq!(quiet_tip(None, "today at 14:02"), "Last active today at 14:02");
        assert_eq!(
            quiet_tip(Some("Asked: which branch to merge.".into()), "today at 14:02"),
            "Asked: which branch to merge. Last active today at 14:02"
        );
    }

    #[test]
    fn the_cost_badge_shows_only_where_the_state_keeps_to_one_line() {
        // A 1280 window's card (212 px): a working card (pill says "working", details state is empty) fits the
        // expensive badge beside Model + flags without breaking any word; a non-empty state does not get squeezed.
        assert!(cost_fits(212., "", "expensive", false));
        assert!(!cost_fits(212., "Working", "expensive", false), "would break inside Working beside Model + flags");
        assert!(!cost_fits(212., "Waiting 10m", "expensive", false), "it broke into Waiting / 10m");
        assert!(!cost_fits(212., "As of 35s ago", "expensive", true), "it broke into As of / 35s ago");
        // A wide window has room for both.
        assert!(cost_fits(300., "Waiting 10m", "expensive", false));
        assert!(cost_fits(320., "As of 35s ago", "expensive", true));
        // Too narrow for a badge at all, as before.
        assert!(!cost_fits(160., "", "expensive", false));
    }

    #[test]
    fn card_location_is_optional_without_losing_the_question() {
        assert_eq!(super::card_label("Notes", None, "Waiting", true), "Notes, Waiting, needs you");
        assert_eq!(super::card_label("Notes", Some("Desk"), "Working", false), "Notes, on Desk, Working");
    }

    #[test]
    fn working_card_announces_state_once_for_accessibility() {
        use super::card_a11y_state;
        assert_eq!(card_a11y_state("", Some("working"), "Working"), "Working");
        assert_eq!(card_a11y_state("Nothing for 12m", Some("stalled"), "Stalled"), "Nothing for 12m");
        assert_eq!(card_a11y_state("Waiting 9m", Some("warm"), "Needs you"), "Waiting 9m");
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
    fn reserve_details_only_when_all_five_columns_fit() {
        for w in [900., 1000., 1280., 1440., 1920.] {
            let panel = panel_w(w, None);
            let g = Geo::board(w, false, panel);
            assert_eq!(g.sheet > 0., w == 1920.);
            if g.sheet > 0. {
                assert!(!g.scrolls(w));
                assert_eq!(g.tail(panel), 0.);
                assert_eq!(reveal(g.col_span(w, 4), 0., g.board_w(w) - g.pad * 2., g.tail(panel), g.grid_w(w)), 0.);
            } else {
                assert_eq!(g.grid_w(w), Geo::at(w, false, 0.).grid_w(w));
                assert!(
                    reveal(g.col_span(w, 4), 0., g.board_w(w) - g.pad * 2., g.tail(panel), g.grid_w(w)) > 0.,
                    "{w}"
                );
            }
        }
    }

    #[test]
    fn the_details_panel_never_changes_the_boards_columns() {
        // The grid's width and every column's place come from the window alone: no panel width goes into them.
        for w in [900., 1280., 1440., 1920.] {
            let g = Geo::at(w, false, 0.);
            assert_eq!(g.sheet, 0.);
            assert_eq!(g.board_w(w), w, "{w}");
            assert_eq!(g.grid_w(w), (w - g.pad * 2.).max(g.grid_min), "{w}");
            // Five columns and their gaps fill the grid exactly, Quiet a little narrower than the rest.
            let spans: Vec<(f32, f32)> = (0..5).map(|i| g.col_span(w, i)).collect();
            assert_eq!(spans[0].0, 0.);
            assert!((spans[4].1 - g.grid_w(w)).abs() < 0.01, "{w}: {spans:?}");
            for i in 1..5 {
                assert!((spans[i].0 - spans[i - 1].1 - 10.).abs() < 0.01, "{w}: {spans:?}");
            }
            let wide = spans[1].1 - spans[1].0;
            assert!((spans[4].1 - spans[4].0 - wide * 0.82).abs() < 0.01);
            // Shut, the panel adds no room; open, just enough to bring the last column out from under it.
            assert_eq!(g.tail(0.), 0.);
            assert_eq!(g.tail(452.), 452. + 2. * INS_GAP - g.pad);
        }
        // A lane in its own window has no computer column: the first state column starts at the edge.
        let solo = Geo::at(1280., true, 0.);
        assert_eq!(solo.col_span(1280., 0).0, 0.);
        assert!((solo.col_span(1280., 4).1 - solo.grid_w(1280.)).abs() < 0.01);
    }

    #[test]
    fn the_panel_keeps_to_its_limits_and_to_the_window() {
        assert_eq!(panel_w(1440., None), 452.);
        assert_eq!(panel_w(1100., None), 400.);
        assert_eq!(panel_w(1440., Some(100.)), INS_MIN);
        assert_eq!(panel_w(1440., Some(2000.)), INS_MAX);
        assert_eq!(panel_w(1440., Some(500.)), 500.);
        // A window narrower than the saved width: the panel stays inside it.
        assert_eq!(panel_w(500., Some(600.)), 500. - 2. * INS_GAP);
        // The handle is on the panel's left edge: dragging it left makes the panel wider, within the limits.
        assert_eq!(panel_w_dragged(1440., 1440. - INS_GAP - 500. + 3.5), 500.);
        assert_eq!(panel_w_dragged(1440., 1400.), INS_MIN);
        assert_eq!(panel_w_dragged(1440., 10.), INS_MAX);
    }

    #[test]
    fn keyboard_navigation_can_reveal_a_card_under_the_panel() {
        let w = 1440.;
        let g = Geo::at(w, false, 0.);
        let (view, grid, tail) = (w - g.pad * 2., g.grid_w(w), g.tail(452.));
        let room = view - tail;
        // A column already clear of the panel: the board stays where it is.
        assert_eq!(reveal(g.col_span(w, 0), 0., view, tail, grid), 0.);
        assert_eq!(reveal(g.col_span(w, 1), 0., view, tail, grid), 0.);
        // Quiet, the last column, sits under the panel: the board moves just far enough to show all of it.
        let quiet = g.col_span(w, 4);
        let to = reveal(quiet, 0., view, tail, grid);
        assert!(to > 0. && (quiet.1 - to - room).abs() < 0.01, "{to}");
        assert!((to - (grid + tail - view)).abs() < 0.01, "that is the end of the scroll range");
        // From there, a column still in view moves nothing; one cut off at the left comes back, name and all.
        assert_eq!(reveal(g.col_span(w, 3), to, view, tail, grid), to);
        assert_eq!(reveal(g.col_span(w, 0), to, view, tail, grid), 0.);
        // Never past either end.
        assert_eq!(reveal((0., 100.), -50., view, tail, grid), 0.);
        assert_eq!(reveal((5000., 5200.), 0., view, tail, grid), grid + tail - view);
        // With the panel shut and a grid that fits, there is nowhere to scroll.
        assert_eq!(reveal(quiet, 0., view, 0., grid), 0.);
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

    #[test]
    fn header_and_optional_links_reserve_space_even_when_empty() {
        for w in [760., 820., 1000., 1440., 1920.] {
            assert_eq!(super::Geo::at(w, false, 0.).pad, super::board_inset(w));
            let slots = super::footer_slots(w);
            assert!(slots.iter().sum::<f32>() + 390. <= w);
            assert_eq!(super::board_bar_height(w), if w < 1200. { 88. } else { 52. });
        }
    }

    #[test]
    fn narrow_widths_use_compact_statusbar() {
        assert!(super::statusbar_compact(760.));
        assert!(super::statusbar_compact(820.));
        assert!(super::statusbar_compact(900.));
        assert!(!super::statusbar_compact(1280.));
    }
}
