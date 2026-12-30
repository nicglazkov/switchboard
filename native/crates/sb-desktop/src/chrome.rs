//! The Lanes header: the window controls, the Board tab and one tab per open terminal, a clear "+" to start or
//! attach, then the plan meter (it opens the usage panel) and the Settings gear. Everything sits on one 40 px row,
//! centered on the traffic lights, with the same left edge as the footer below. Terminal tabs drag to reorder;
//! dropped below the row, one opens in its own window.

use gpui::{
    AnyElement, ClickEvent, Decorations, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use sb_core::fmt;

use crate::theme::{BRAND, Mode, Theme};
use crate::ui::{self, MAC};
use crate::view::{BoardView, Ctx};

/// Where the header's content starts: the same inset as every footer (ui::lead).
pub fn lead() -> f32 {
    ui::lead()
}

fn compact_header(width: f32, scale: f32) -> bool {
    width < 760. * scale
}

fn usage_room(width: f32, scale: f32) -> f32 {
    if compact_header(width, scale) {
        32.
    } else if width < 900. {
        186.
    } else {
        (width - 720.).clamp(220., 800.)
    }
}

impl BoardView {
    pub fn titlebar(&self, c: &Ctx, decorations: Decorations, active: bool, maxed: bool) -> impl IntoElement {
        let t = c.t;
        let app = c.app;
        let cx = c.cx;
        let csd = matches!(decorations, Decorations::Client { .. });
        // While the home server here is down, its start button gets the room (its updates can't run then anyway).
        let start = app.error.is_some() && app.local_control().is_some();
        let update = if start && app.update.is_none() { None } else { self.update_chip(c) };
        let (usage, usage_width) = self.week_chip(c);
        let compact = compact_header(self.win_w, ui::text_scale(app.settings.ui_text_scale));
        let ink = if active || !MAC { t.ink2 } else { t.faint };
        let updated: (String, gpui::Hsla) = if app.synced <= 0.0 {
            (
                if app.error.is_some() { "Not connected".into() } else { "Connecting".into() },
                if app.error.is_some() { t.cold } else { t.faint },
            )
        } else if start {
            ("Offline".into(), t.cold)
        } else if app.error.is_some() {
            (format!("Offline. Showing the board from {}.", fmt::ago(app.synced, c.now)), t.cold)
        } else if !app.live {
            (format!("Saved {}", fmt::ago(app.synced, c.now)), t.faint)
        } else {
            let s = (c.now - app.synced).max(0.0).round() as i64;
            (
                if s < 15 {
                    "Updated just now".into()
                } else if s < 90 {
                    format!("Updated {s}s ago")
                } else {
                    format!("Updated {}", fmt::ago(app.synced, c.now))
                },
                t.faint,
            )
        };
        div()
            .flex_none()
            .h(px(ui::header()))
            .flex()
            .items_center()
            .bg(t.bg2)
            .border_b_1()
            .border_color(t.rule)
            .pl(px(lead()))
            .pr(px(if ui::win() {
                0.
            } else if csd {
                6.
            } else {
                ui::EDGE - 4.
            }))
            .child(
                div()
                    .id("drag")
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(ui::win(), |d| d.window_control_area(gpui::WindowControlArea::Drag))
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            if MAC { window.titlebar_double_click() } else { window.zoom_window() }
                        } else {
                            window.start_window_move();
                        }
                    })
                    // The logo and name: a button to Settings, as the gear is. Both sit on the tabs' 30 px line, the
                    // name on a line as tall as the mark so their centers meet.
                    .child({
                        let (hover, press) = (t.hover, t.press);
                        ui::focusable(div().id("hdr-logo"), &t)
                            .role(gpui::Role::Button)
                            .aria_label("Settings")
                            .flex_none()
                            .h(px(30.))
                            .ml(px(-6.))
                            .pl(px(6.))
                            .pr(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .rounded(px(ui::R_CTRL))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .active(move |s| s.bg(press))
                            .tooltip(ui::tip("Settings"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.plan_open = false;
                                this.add_open = false;
                                cx.notify();
                                crate::settings::open(cx);
                            }))
                            .child(ui::mark(&t, 16.))
                            .when(!compact, |d| {
                                d.child(
                                    div()
                                        .h(crate::ui::font(16.))
                                        .line_height(crate::ui::font(16.))
                                        .flex()
                                        .items_center()
                                        .font_family(BRAND)
                                        .font_weight(FontWeight::BOLD)
                                        .text_size(ui::font(13.5))
                                        // Manrope sits high in its line: nudged down so its baseline meets Board's and its caps center on the mark.
                                        .relative()
                                        .top(px(1.))
                                        .text_color(ink)
                                        .child("Switchboard"),
                                )
                            })
                    })
                    .child(div().flex_none().w(px(1.)).h(px(18.)).bg(t.line))
                    .child(self.tab_strip(c, update.is_some(), csd, usage_width)),
            )
            .when(start, |d| {
                d.child(
                    ui::line_btn(&t, "home-start", 30.)
                        .tooltip(ui::tip("Start Switchboard on this computer"))
                        .child(match app.home_start {
                            Some(true) => "Starting Switchboard…",
                            Some(false) => "Could not start. Try again",
                            None => "Start Switchboard",
                        })
                        .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                            v.app.update(cx, |s, cx| s.start_home(cx));
                            cx.defer(|cx| crate::settings::open_at(crate::settings::Section::Server, cx));
                        })),
                )
            })
            // Hidden while the tab row is crowded, unless it says the connection is down.
            .when(!self.tabs_crowded.get() || app.error.is_some(), |d| {
                d.child(
                    div()
                        .when(app.error.is_some(), |d| d.min_w_0().truncate())
                        .when(app.error.is_none(), |d| d.flex_none().whitespace_nowrap())
                        .mx(px(12.))
                        .text_size(ui::font(12.))
                        .text_color(updated.1)
                        .child(updated.0),
                )
            })
            .when(self.tabs_crowded.get() && app.error.is_none(), |d| d.child(div().w(px(12.))))
            .when(
                self.tab == 0
                    && !start
                    && self.main == crate::view::Main::Board
                    && self.float.is_none()
                    && self.pier.view.is_none()
                    && self.setup.is_none()
                    && !self.voice.read(cx).open,
                |d| {
                    d.child(
                        ui::line_btn(&t, "board-voice", 30.)
                            .max_h(px(38.))
                            .role(gpui::Role::Button)
                            .aria_label("Talk from the board")
                            .px(px(10.))
                            .mr(px(8.))
                            .child("Talk")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.voice.update(cx, |voice, cx| voice.board(cx));
                            })),
                    )
                },
            )
            .when((self.tab > 0 || self.float.is_some()) && self.setup.is_none() && !self.voice.read(cx).open, |d| {
                d.child(
                    ui::line_btn(&t, "chat-voice", 30.)
                        .max_h(px(38.))
                        .role(gpui::Role::Button)
                        .aria_label("Talk to this chat")
                        .px(px(10.))
                        .mr(px(8.))
                        .child("Talk")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.voice.update(cx, |voice, cx| voice.toggle(cx))
                        })),
                )
            })
            .children(update)
            .child(usage)
            .child(div().w(px(8.)))
            .child(settings_btn(c))
            .children(self.app_menu_btn(c))
            .when(csd, |d| d.child(div().w(px(10.))).child(crate::frame::buttons(&t, maxed)))
            .when(ui::win(), |d| {
                use gpui::WindowControlArea as A;
                d.child(div().w(px(10.)))
                    .child(ui::caption_btn(&t, "w-min", "min", A::Min, false))
                    .child(ui::caption_btn(&t, "w-max", if maxed { "restore" } else { "max" }, A::Max, false))
                    .child(ui::caption_btn(&t, "w-close", "close", A::Close, true))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.add_open {
                        this.add_open = false;
                        cx.notify();
                    }
                }),
            )
    }

    /// Windows and Linux: the menu button at the end of the header, where the Mac has its menu bar.
    fn app_menu_btn(&self, c: &Ctx) -> Option<AnyElement> {
        if cfg!(target_os = "macos") {
            return None;
        }
        let t = c.t;
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(div().w(px(8.)))
                .child(
                    ui::icon_btn(&t, "app-menu-btn", "dots", 28.)
                        .aria_label("Open app menu")
                        .aria_expanded(self.app_menu_open)
                        .when(self.app_menu_open, |d| d.bg(t.press))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.app_menu_open = !this.app_menu_open;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// The menu under that button: what the Mac's menu bar holds (New chat, the palette, Settings, History, light and
    /// dark, the terminal's text size and Redraw, Quit), each with the keys that work everywhere, a terminal included.
    pub fn app_menu(&self, c: &Ctx, decorations: Decorations) -> Option<AnyElement> {
        if cfg!(target_os = "macos") || !self.app_menu_open {
            return None;
        }
        let t = c.t;
        let cx = c.cx;
        let rule = || div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule);
        let item = |id: &'static str,
                    ic: &'static str,
                    title: &'static str,
                    keys: String,
                    act: fn() -> Box<dyn gpui::Action>| {
            let hover = t.hover;
            ui::focusable(div().id(id), &t)
                .role(gpui::Role::Button)
                .aria_label(title)
                .h(ui::font(30.))
                .max_h(px(38.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(6.))
                .text_size(ui::font(13.))
                .text_color(t.ink)
                .cursor_pointer()
                .hover(move |st| st.bg(hover))
                .child(ui::icon(ic, 15., t.faint).flex_none())
                .child(ui::line(title).flex_1())
                .when(!keys.is_empty(), |d| d.child(ui::kbd(&t, &keys)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.app_menu_open = false;
                    cx.notify();
                    window.dispatch_action(act(), cx);
                }))
        };
        // The rows that act on the terminal in front: dimmed while none shows (they would do nothing).
        let no_term = self.tab == 0 && self.float.is_none();
        let term_row = |d: gpui::Stateful<gpui::Div>| d.when(no_term, |d| d.opacity(0.45).cursor_default());
        let menu = div()
            .id("app-menu")
            .absolute()
            .top(px(ui::header() + 4.))
            .right(px(app_menu_right(decorations)))
            .w(px(APP_MENU_W))
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .child(item("am-quick", "plus", "Quick chat", ui::mod_cap("Shift J"), || Box::new(crate::view::QuickChat)))
            .child(item("am-new", "plus", "New chat", ui::term_cap("N"), || Box::new(crate::view::NewSession)))
            .child(item("am-term", "term", "New terminal", ui::term_cap("T"), || Box::new(crate::view::NewTerminal)))
            .child(item("am-chat", "search", "Open a chat", ui::term_cap("O"), || Box::new(crate::view::ChatPalette)))
            .child(item("am-palette", "cmd", "Command palette", ui::term_cap("K"), || {
                Box::new(crate::view::TogglePalette)
            }))
            .child(rule())
            .child(item("am-settings", "gear", "Settings", ui::mod_cap(","), || Box::new(crate::view::Settings)))
            .child(item("am-history", "history", "History", ui::term_cap("B"), || Box::new(crate::view::Browse)))
            .child(item("am-harbor", "ship", "Switch between Board and Harbor", ui::mod_cap("Shift H"), || {
                Box::new(crate::view::ToggleHarbor)
            }))
            .child(item("am-theme", "contrast", "Switch appearance", ui::mod_cap("Shift L"), || {
                Box::new(crate::view::ToggleTheme)
            }))
            .child(rule())
            .child(term_row(item("am-find", "search", "Find in chat or terminal", ui::term_cap("F"), || {
                Box::new(crate::find::FindInChat)
            })))
            .child(term_row(item("am-bigger", "zoomin", "Increase text size", ui::mod_cap("+"), || {
                Box::new(crate::term::TermBigger)
            })))
            .child(term_row(item("am-smaller", "zoomout", "Decrease text size", ui::mod_cap("-"), || {
                Box::new(crate::term::TermSmaller)
            })))
            .child(term_row(item("am-actual", "fit", "Reset text size", ui::mod_cap("0"), || {
                Box::new(crate::term::TermSizeReset)
            })))
            .child(term_row(item("am-redraw", "fresh", "Redraw terminal", ui::mod_cap("Shift R"), || {
                Box::new(crate::term::TermRedraw)
            })))
            .child(rule())
            .child(item("am-about", "info", "About Switchboard", String::new(), || Box::new(crate::view::About)))
            .child(item("am-quit", "out", "Quit Switchboard", ui::term_cap("Q"), || Box::new(crate::view::Quit)));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app_menu_open = false;
                        cx.notify();
                    }),
                )
                .child(menu)
                .into_any_element(),
        )
    }

    /// Board, then a tab per terminal, then "+". A terminal tab says its chat's name and machine, with its state lamp,
    /// a dot when its bell rang out of sight, and a close button (which detaches; the chat keeps running).
    fn tab_strip(&self, c: &Ctx, update: bool, csd: bool, usage_width: f32) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let board_on = self.tab == 0 && self.main == crate::view::Main::Board;
        let hist_on = self.tab == 0 && self.main == crate::view::Main::History;
        // Parked chats (waiting more than a day) do not count; a lane's own window counts that lane's chats, the
        // ones its board shows.
        let needs = c.app.snap.needs_count(c.now, self.solo.as_deref(), |k| c.app.is_hidden(k));
        let view = match &self.solo {
            Some(m) => format!("{} lane", c.app.snap.label_of(m).unwrap_or_else(|| m.clone())),
            None if self.harbor_picked(c.app) => "Harbor".into(),
            None => "Board".into(),
        };
        let scale = ui::text_scale(c.app.settings.ui_text_scale);
        let compact = compact_header(self.win_w, scale);
        let extra = if self.tabs.len() >= 2 { 52. } else { 0. };
        let strip_min = if compact {
            138.
        } else if self.solo.is_some() {
            180.
        } else {
            248.
        };
        let mut strip = div().flex().items_center().gap(px(2.)).min_w(px(strip_min + extra)).overflow_hidden().child(
            tab(&t, "tab-board", board_on)
                .role(gpui::Role::Tab)
                .aria_label(if needs > 0 { format!("{view}, Needs you ({needs})") } else { view.clone() })
                .aria_selected(board_on)
                .flex_none()
                .pr(px(10.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.set_tab(0, cx);
                    this.view_board(cx);
                }))
                .child(ui::icon("grid", 14., if board_on { t.ink2 } else { t.faint }))
                .tooltip(ui::tip_text(view.clone()))
                .when(!compact, |d| d.child(ui::line(view).max_w(px(125.))))
                .when(needs > 0 && !compact, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .min_w(px(18.))
                            .h(crate::ui::font(18.))
                            .px(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(t.need)
                            .text_size(ui::font(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(gpui::white())
                            .child(needs.to_string()),
                    )
                }),
        );
        if self.solo.is_none() {
            strip = strip.child(
                tab(&t, "tab-history", hist_on)
                    .role(gpui::Role::Tab)
                    .aria_label("History")
                    .aria_selected(hist_on)
                    .flex_none()
                    .pr(px(10.))
                    .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.view_history(cx)))
                    .child(ui::icon("history", 14., if hist_on { t.ink2 } else { t.faint }))
                    .tooltip(ui::tip("History"))
                    .when(!compact, |d| d.child("History")),
            );
        }
        // Tab groups: each tab's star, thread and group, and the row with a chip before each group (tabgroups.rs).
        let (infos, groups) = self.tab_infos(cx);
        let folded = self.folded(cx);
        let slots = crate::tabgroups::slots(&infos, &groups, &folded);
        // A tab being dragged along the row: which one, the gap it would drop into, and the group it would join.
        // The gap is marked unless the drop would change nothing (the same place, the same group).
        let dragging = self.tab_drop.map(|d| d.0);
        let target_group = self.drop_group.as_ref().and_then(|id| groups.iter().position(|g| g.id == *id));
        let drop_at = self
            .tab_drop
            .filter(|(from, to)| {
                let same_group = infos.get(*from).is_none_or(|x| x.star || x.group == target_group);
                !same_group || (*to != *from && *to != *from + 1)
            })
            .map(|d| d.1);
        let n_tabs = self.tabs.len();
        // Where the marker goes: left of the tab at the gap when that tab is where the drop lands, else right of the
        // tab before it (the end of a group, or of the row).
        let mark: Option<(usize, bool)> = drop_at.and_then(|to| {
            let from = dragging?;
            let zone = |i: usize| infos.get(i).map(|x| if x.star { (0u8, None) } else { (1, x.group) });
            let target =
                if infos.get(from).is_some_and(|x| x.star) { Some((0, None)) } else { Some((1, target_group)) };
            if to < n_tabs && to != from && zone(to) == target {
                Some((to, true))
            } else {
                (0..to).rev().find(|j| *j != from).map(|j| (j, false))
            }
        });
        // A dragged chip: the group it would go before (left of its chip), or after the last group.
        let chip_mark: Option<(usize, bool)> = self.group_drop.as_ref().and_then(|(id, at)| {
            let cur = groups.iter().position(|g| g.id == *id)?;
            if *at == cur {
                return None;
            }
            let others: Vec<usize> = (0..groups.len()).filter(|g| *g != cur).collect();
            match others.get(*at) {
                Some(g) => Some((*g, true)),
                None => others.last().map(|g| (*g, false)),
            }
        });
        let accent = t.accent;
        // In the middle of the gap between two tabs (2 px, the 1 px divider, 2 px).
        let marker = move |left: bool| {
            div()
                .absolute()
                .top(px(4.))
                .bottom(px(4.))
                .when(left, |d| d.left(px(-3.5)))
                .when(!left, |d| d.right(px(-3.5)))
                .w(px(2.))
                .rounded(px(1.))
                .bg(accent)
        };
        // Chrome's separators: a thin line between neighbours, hidden beside the tab that shows and the one under the
        // pointer (and where a dragged tab would drop, which has its own marker). Gap `g` is the one before tab `g`.
        let hover = self.tab_hover;
        let shown = self.tab.checked_sub(1);
        let line2 = t.line2;
        let divider = move |g: usize| {
            let hide = [g.checked_sub(1), Some(g)].into_iter().flatten().any(|i| shown == Some(i) || hover == Some(i))
                || drop_at == Some(g);
            div().flex_none().w(px(1.)).h(px(16.)).rounded(px(0.5)).when(!hide, |d| d.bg(line2))
        };
        // About the room the terminal tabs get (the window less the brand, Board, History, "+", the group chips and the
        // chips on the right). Every terminal tab is the same width whatever its title, so nothing moves under the
        // pointer: TAB_W while they fit, narrower together (down to TAB_MIN_W) as the row fills. Once they are at their
        // narrowest "Updated ..." in the header goes, then group names shrink to about 6 letters, and past that the
        // row scrolls sideways, with the tab that shows kept in sight.
        // Budget for the controls actually present. An empty Usage slot takes no room.
        let fixed = lead()
            + strip_min
            + extra
            + usage_width
            + if compact { 56. } else { 148. }
            + if compact { 0. } else { (scale - 1.) * 240. }
            + if self.setup.is_none() && !self.voice.read(cx).open { 66. * scale } else { 0. }
            + 54.
            + 126. * scale
            + if MAC { 0. } else { 36. }
            + if csd || ui::win() { 150. } else { 0. }
            + if !update {
                0.
            } else if compact {
                42.
            } else {
                160. * scale
            };
        let n_vis = slots.iter().filter(|s| matches!(s, crate::tabgroups::Slot::Tab(_))).count();
        let chip_room = |max: f32| -> f32 {
            slots
                .iter()
                .filter_map(|s| match s {
                    crate::tabgroups::Slot::Chip(g) => Some(
                        crate::tabgroups::chip_width(
                            &groups[*g],
                            folded.contains(&groups[*g].id),
                            max,
                            self.group_edit.as_deref() == Some(groups[*g].id.as_str()),
                        ) + 5.,
                    ),
                    _ => None,
                })
                .sum()
        };
        // The tabs' width in that room, and whether they fit at it: when not, the row would have to scroll.
        let fit = |fixed: f32, max: f32| tab_fit(self.win_w - fixed - chip_room(max), n_vis);
        let is_crowded = !fit(fixed, 120.).1;
        self.tabs_crowded.set(is_crowded);
        let fixed = if is_crowded { fixed - 114. * scale } else { fixed };
        let chip_max = if fit(fixed, 120.).1 { 120. } else { 60. };
        let tab_w = fit(fixed, chip_max).0;
        self.tab_w.set(tab_w);
        // A narrow tab gives its room to the title: the machine label shrinks, then goes.
        let label_w = (tab_w - 150.).clamp(0., 72.);
        // Room above and below for the shown tab's ring, which the clip would cut.
        let mut terms = div()
            .id("tab-row")
            .flex()
            .items_center()
            .gap(px(2.))
            .py(px(2.))
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);
        // Children of the row so far, to find the shown tab's place for keeping it in sight.
        let mut n_child = 0usize;
        let mut shown_child = None;
        strip = strip
            .on_drag_move::<TabDrag>(cx.listener(|this, ev: &gpui::DragMoveEvent<TabDrag>, _, cx| {
                // Off the row (down toward the window drop, or above it): no gap is marked.
                let (b, p) = (ev.bounds, ev.event.position);
                if p.y > b.bottom() + px(6.) || p.y < b.top() - px(6.) {
                    this.set_tab_drop(None, cx);
                    this.drop_group = None;
                }
            }))
            .on_drop::<TabDrag>(cx.listener(|this, d: &TabDrag, _, cx| {
                if let Some(from) = this.tab_index(d.0) {
                    this.drop_tab(from, cx)
                }
            }))
            .on_drop::<crate::tabgroups::GroupDrag>(
                cx.listener(|this, d: &crate::tabgroups::GroupDrag, _, cx| this.drop_group_chip(&d.id, cx)),
            );
        let mut prev_tab = false;
        for (si, slot) in slots.iter().enumerate() {
            let i = match *slot {
                crate::tabgroups::Slot::Chip(g) => {
                    let gr = &groups[g];
                    let count = infos.iter().filter(|x| x.group == Some(g)).count();
                    let is_folded = folded.contains(&gr.id);
                    let ring = is_folded && target_group == Some(g) && dragging.is_some();
                    // A little room between the tab before and the chip, which needs no divider.
                    if prev_tab {
                        terms = terms.child(div().flex_none().w(px(3.)));
                        n_child += 1;
                    }
                    let cm =
                        chip_mark.filter(|(x, left)| *x == g && (*left || !next_tab_in(&slots, si, &infos, Some(g))));
                    n_child += 1;
                    terms = terms.child(
                        div()
                            .relative()
                            .flex_none()
                            .child(self.group_chip(c, g, gr, count, is_folded, chip_max, ring))
                            .when_some(cm, |d, (_, left)| d.child(marker(left))),
                    );
                    prev_tab = false;
                    continue;
                }
                crate::tabgroups::Slot::Tab(i) => i,
            };
            let starred = infos[i].star;
            let grp = infos[i].group.map(|g| groups[g].color);
            let first_in_group = infos[i].group.is_some() && !prev_tab_in(&slots, si, &infos, infos[i].group);
            let hovered = self.tab_hover == Some(i);
            let tab_id = self.tabs[i].entity_id();
            let tb = self.tabs[i].read(cx);
            let show_label =
                !tb.label.is_empty() && (tb.local.is_some() || !sb_core::board::hide_computers(&c.app.snap));
            let on = self.tab == i + 1;
            let can_star = tb.key.is_some();
            let press = t.press;
            let topic = sb_core::names::split(&tb.title).0;
            let topic_chars = topic.chars().count();
            let editing = self.renaming_tab(i);
            if prev_tab {
                terms = terms.child(divider(i));
                n_child += 1;
            }
            if on {
                shown_child = Some(n_child);
            }
            n_child += 1;
            // The end of the groups for a dragged chip: right of the last group's last tab.
            let end_mark = chip_mark.is_some_and(|(g, left)| {
                !left && infos[i].group == Some(g) && !next_tab_in(&slots, si, &infos, Some(g))
            });
            terms = terms.child(
                // A tab being renamed is full width, for the name field.
                term_tab(&t, SharedString::from(format!("tab-{tab_id:?}")), on, if editing { TAB_W } else { tab_w })
                    .role(gpui::Role::Tab)
                    .aria_label(tb.title.clone())
                    .aria_selected(on)
                    .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                        let next = if *h {
                            Some(i)
                        } else if this.tab_hover == Some(i) {
                            None
                        } else {
                            this.tab_hover
                        };
                        if next != this.tab_hover {
                            this.tab_hover = next;
                            cx.notify();
                        }
                    }))
                    // A double-click on a tab names its chat, as on a Chrome tab group.
                    // The press shows the tab, as a browser's does: a click whose pointer moved a couple of pixels is a
                    // drag to GPUI and never comes as a click, so a tab that waited for the click sometimes ignored one.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                            if this.tab != i + 1 {
                                this.set_tab(i + 1, cx);
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        let Some(i) = this.tab_index(tab_id) else { return };
                        this.set_tab(i + 1, cx);
                        if ev.click_count() >= 2 {
                            this.rename_tab(i, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_tab_menu(i, ev.position, cx);
                        }),
                    )
                    .on_drag(TabDrag(self.tabs[i].entity_id()), |d, _, _, cx| cx.new(|_| d.clone()))
                    // Over a tab, the drop goes before it (its left half) or after it (its right half); over a
                    // group's tabs it joins that group, over the tabs in no group it leaves its group.
                    .on_drag_move::<TabDrag>(cx.listener(move |this, ev: &gpui::DragMoveEvent<TabDrag>, _, cx| {
                        let (b, p) = (ev.bounds, ev.event.position);
                        if p.x >= b.left()
                            && p.x < b.right()
                            && p.y >= b.top() - px(6.)
                            && p.y <= b.bottom() + px(6.)
                            && let Some(from) = this.tab_index(ev.drag(cx).0)
                        {
                            this.tab_drag_over(from, i, p.x >= b.left() + b.size.width / 2., cx);
                        }
                    }))
                    .on_drag_move::<crate::tabgroups::GroupDrag>(cx.listener(
                        move |this, ev: &gpui::DragMoveEvent<crate::tabgroups::GroupDrag>, _, cx| {
                            let (b, p) = (ev.bounds, ev.event.position);
                            if p.x >= b.left()
                                && p.x < b.right()
                                && p.y >= b.top() - px(6.)
                                && p.y <= b.bottom() + px(6.)
                            {
                                let id = ev.drag(cx).id.clone();
                                this.group_drag_over(&id, crate::tabgroups::Slot::Tab(i), true, cx);
                            }
                        },
                    ))
                    .when(dragging == Some(i), |d| d.opacity(0.45))
                    .when_some(mark.filter(|(j, _)| *j == i), |d, (_, left)| d.child(marker(left)))
                    .when(end_mark, |d| d.child(marker(false)))
                    // The group's line under its tabs, joined across the gaps between them.
                    .when_some(grp, |d, gc| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(if first_in_group { 0. } else { -3. }))
                                .right(px(-3.))
                                .bottom(px(-2.))
                                .h(px(2.))
                                .rounded(px(1.))
                                .bg(crate::tabgroups::group_color(&t, gc)),
                        )
                    })
                    // The live state's dot (tab_dot), then the star.
                    .child(tab_dot(&t, tb, on, ("tab-live", i), cx))
                    // A starred tab shows its star once, here; clicking it unstars (no second star on hover).
                    .when(starred, |d| {
                        d.child(
                            div()
                                .id(("tab-star-on", i))
                                .role(gpui::Role::Button)
                                .aria_label(format!("Unstar {}", tb.title))
                                .flex_none()
                                .ml(px(-2.))
                                .when(can_star, |d| {
                                    d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(
                                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.star_tab(i, cx);
                                        }),
                                    )
                                })
                                .child(ui::icon("star-on", 11., t.cold)),
                        )
                    })
                    // The title takes the room and is what gives way (an ellipsis); the machine label (up to 72 px, less
                    // on a narrow tab), the dot, star and close button never shrink.
                    // Being renamed: the name field in its place (rename.rs), and the machine label steps aside for it.
                    .child(if editing {
                        self.chat_name_field(c, "tab-rename", 22., 13.)
                            .font_weight(FontWeight::NORMAL)
                            .flex_grow(1.)
                            .flex_shrink(1.)
                            .min_w(px(150.))
                            .into_any_element()
                    } else {
                        ui::line(topic).flex_grow(1.).flex_shrink(1.).min_w(px(12.)).into_any_element()
                    })
                    .when(!editing && show_label && label_w >= 24., |d| {
                        // A short title leaves room: the label takes it rather than being cut to "Thi…".
                        let label_w = tab_label_w(tab_w, label_w, topic_chars, tb.label.chars().count());
                        d.child(
                            ui::line(tb.label.clone())
                                .flex_none()
                                .max_w(px(label_w))
                                .text_color(t.faint)
                                .text_size(ui::font(12.5)),
                        )
                    })
                    .when(tb.bell && !on, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(t.need)))
                    // Under the pointer: a star button just before the close button (both fixed, so neither covers
                    // the other; the title gives way).
                    .when(hovered && can_star && !starred, |d| {
                        d.child(
                            div()
                                .id(("tab-star", i))
                                .role(gpui::Role::Button)
                                .aria_label(format!("Star {}", tb.title))
                                .flex_none()
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(ui::R_CHIP))
                                .hover(move |s| s.bg(press))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.star_tab(i, cx);
                                }))
                                .child(ui::icon("star", 12., t.faint)),
                        )
                    })
                    .child(
                        ui::focusable_flat(div().id(SharedString::from(format!("tab-x-{tab_id:?}"))), &t)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Close tab {}", tb.title))
                            .flex_none()
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(ui::R_CHIP))
                            .hover(move |s| s.bg(press))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let Some(i) = this.tab_index(tab_id) else { return };
                                this.close_tab(i, cx);
                            }))
                            .child(ui::icon("x", 11., if on { t.dim } else { t.faint })),
                    ),
            );
            prev_tab = true;
        }
        if prev_tab {
            terms = terms.child(divider(n_tabs));
        }
        // The terminal tabs take what room there is; "+" stays after them and is never pushed off.
        // The tab that shows is brought into sight when it changes (or the row or window does). gpui can only scroll
        // to it once the row has been laid out as a scroller, so it asks again each frame until the tab is in sight.
        if let Some(ix) = shown_child {
            // The row's own width, not the window's: the arrows coming or going narrow it too. It is last frame's,
            // so a change is seen one frame late and the tab is brought into sight again then.
            let key = (self.tab, n_tabs, f32::from(self.tab_scroll.bounds().size.width).round() as i32);
            if self.tab_scrolled.get() != key {
                self.tab_scrolled.set(key);
                self.tab_scroll_pending.set(true);
            }
            if self.tab_scroll_pending.get() {
                let seen = self.tab_scroll.bounds_for_item(ix).is_some_and(|b| {
                    let view = self.tab_scroll.bounds();
                    let x = self.tab_scroll.offset().x;
                    view.size.width > px(0.)
                        && b.left() + x >= view.left() - px(1.)
                        && b.right() + x <= view.right() + px(1.)
                });
                if seen {
                    self.tab_scroll_pending.set(false);
                } else {
                    self.tab_scroll.scroll_to_item(ix);
                }
            }
        }
        let off = f32::from(self.tab_scroll.offset().x);
        let max = f32::from(self.tab_scroll.max_offset().x);
        let scrolls = max > 1.;
        let bg = t.bg2;
        let fade = |left: bool| {
            let (from, to) = if left { (bg, bg.opacity(0.)) } else { (bg.opacity(0.), bg) };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(28.))
                .when(left, |d| d.left_0())
                .when(!left, |d| d.right_0())
                .bg(gpui::linear_gradient(90., gpui::linear_color_stop(from, 0.), gpui::linear_color_stop(to, 1.)))
        };
        let row = div()
            .relative()
            .flex()
            .min_w_0()
            .child(terms)
            .when(off < -1., |d| d.child(fade(true)))
            .when(scrolls && off > -max + 1., |d| d.child(fade(false)));
        // Too many tabs for the window: an arrow at each end moves the row a tab at a time (held, it keeps going),
        // dimmed at that end (or a few pixels from it: the last divider is not worth a click). The wheel and the
        // trackpad still scroll it.
        let row = div()
            .flex()
            .items_center()
            .min_w_0()
            .when(scrolls, |d| d.child(self.tab_arrow(c, -1, off < -12.)))
            .child(row)
            .when(scrolls, |d| d.child(self.tab_arrow(c, 1, off > -max + 12.)));
        // Two or more tabs: a button before "+" that lists them all, for a row too long to look along.
        strip.child(row).when(n_tabs >= 2, |d| d.child(self.all_tabs_btn(c, n_tabs))).child(self.add_btn(c))
    }

    /// The tab list's button: a list glyph and how many tabs are open, pressed while its menu shows.
    fn all_tabs_btn(&self, c: &Ctx, n: usize) -> impl IntoElement {
        let t = c.t;
        let (hover, press) = (t.hover, t.press);
        ui::focusable(div().id("tab-all"), &t)
            .role(gpui::Role::Button)
            .aria_label(format!("All tabs ({n})"))
            .aria_expanded(self.tabs_open)
            .flex_none()
            .ml(px(4.))
            .h(crate::ui::font(28.))
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(ui::R_ITEM))
            .shadow(vec![Theme::ring(t.line2)])
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .when(self.tabs_open, |d| d.bg(press))
            .tooltip(ui::tip("All tabs"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                this.tabs_open = !this.tabs_open;
                this.add_open = false;
                this.plan_open = false;
                this.tab_menu = None;
                cx.notify();
            }))
            .child(ui::icon("list", 13., t.dim))
            .child(
                div().text_size(ui::font(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.dim).child(n.to_string()),
            )
    }

    /// The tab list under its button: every open tab in the row's order (starred, each group under its name, the
    /// rest), the one that shows marked. A click shows that tab (opening its group if folded); the cross closes it.
    pub fn all_tabs_menu(&self, c: &Ctx, win_w: f32, win_h: f32) -> Option<AnyElement> {
        if !self.tabs_open || self.tabs.len() < 2 {
            return None;
        }
        let t = c.t;
        let cx = c.cx;
        let (infos, groups) = self.tab_infos(cx);
        let folded = self.folded(cx);
        // The heading each tab falls under; headings show only when there is more than one kind.
        #[derive(Clone, Copy, PartialEq)]
        enum Part {
            Star,
            Group(usize),
            Rest,
        }
        let part = |i: usize| match infos.get(i) {
            Some(x) if x.star => Part::Star,
            Some(x) if x.group.is_some() => Part::Group(x.group.unwrap_or(0)),
            _ => Part::Rest,
        };
        let n = self.tabs.len();
        let headed = (0..n).any(|i| part(i) != Part::Rest);
        let head = |text: String, color: Option<gpui::Hsla>, note: Option<&'static str>, first: bool| {
            div()
                .px(px(10.))
                .pt(px(if first { 4. } else { 10. }))
                .pb(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(ui::font(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.faint)
                .when_some(color, |d, c| d.child(div().flex_none().size(px(8.)).rounded_full().bg(c)))
                .child(ui::line(text))
                .when_some(note, |d, n| d.child(div().font_weight(FontWeight::NORMAL).child(n)))
        };
        let mut list = div().flex().flex_col();
        let mut last: Option<Part> = None;
        for i in 0..n {
            let p = part(i);
            if headed && last != Some(p) {
                list = list.child(match p {
                    Part::Star => head("Starred".into(), None, None, last.is_none()),
                    Part::Group(g) => {
                        let gr = &groups[g];
                        let name = if gr.name.trim().is_empty() {
                            format!("{} group", cap(gr.color.name()))
                        } else {
                            gr.name.clone()
                        };
                        let note = folded.contains(&gr.id).then_some("· folded");
                        head(name, Some(crate::tabgroups::group_color(&t, gr.color)), note, last.is_none())
                    }
                    Part::Rest => head("Other tabs".into(), None, None, last.is_none()),
                });
            }
            last = Some(p);
            let tab_id = self.tabs[i].entity_id();
            let tb = self.tabs[i].read(cx);
            let show_label =
                !tb.label.is_empty() && (tb.local.is_some() || !sb_core::board::hide_computers(&c.app.snap));
            let on = self.tab == i + 1;
            let topic = sb_core::names::split(&tb.title).0;
            let (hover, press) = (t.hover, t.press);
            let gid = match p {
                Part::Group(g) if folded.contains(&groups[g].id) => Some(groups[g].id.clone()),
                _ => None,
            };
            list = list.child(
                ui::focusable(div().id(SharedString::from(format!("all-tab-{tab_id:?}"))), &t)
                    .role(gpui::Role::Tab)
                    .aria_label(tb.title.clone())
                    .aria_selected(on)
                    .relative()
                    .flex_none()
                    .h(crate::ui::font(34.))
                    .pl(px(10.))
                    .pr(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .text_size(ui::font(13.))
                    .text_color(if on { t.ink } else { t.ink2 })
                    .hover(move |s| s.bg(hover))
                    .when(on, |d| {
                        d.bg(press).font_weight(FontWeight::SEMIBOLD).child(
                            div()
                                .absolute()
                                .left(px(2.))
                                .top(px(9.))
                                .bottom(px(9.))
                                .w(px(2.))
                                .rounded(px(1.))
                                .bg(t.accent),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let Some(i) = this.tab_index(tab_id) else { return };
                        this.tabs_open = false;
                        if let Some(g) = &gid {
                            this.toggle_fold(g, cx);
                        }
                        this.set_tab(i + 1, cx);
                    }))
                    .child(div().flex_none().w(px(12.)).flex().justify_center().child(tab_dot(
                        &t,
                        tb,
                        on,
                        ("all-live", i),
                        cx,
                    )))
                    .child(ui::line(topic).flex_1())
                    .when(show_label, |d| {
                        d.child(
                            ui::line(tb.label.clone())
                                .flex_none()
                                .max_w(px(110.))
                                .text_color(t.faint)
                                .text_size(ui::font(12.)),
                        )
                    })
                    .when(tb.bell && !on, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(t.need)))
                    .child(
                        ui::focusable_flat(div().id(SharedString::from(format!("all-tab-x-{tab_id:?}"))), &t)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Close tab {}", tb.title))
                            .flex_none()
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(ui::R_CHIP))
                            .hover(move |s| s.bg(press))
                            .active(|d| d.opacity(0.8))
                            .tooltip(ui::tip("Close tab"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                let Some(i) = this.tab_index(tab_id) else { return };
                                this.close_tab(i, cx);
                                if this.tabs.len() < 2 {
                                    this.tabs_open = false;
                                }
                            }))
                            .child(ui::icon("x", 11., t.dim)),
                    ),
            );
        }
        // Under its button (just before "+"), kept inside the window.
        let w = 380.;
        let x = (lead() + self.tab_strip_width() - 20. - w).min(win_w - w - 8.).max(8.);
        let max_h = (win_h - ui::header() - 40.).max(160.);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tabs_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("all-tabs")
                        .absolute()
                        .top(px(ui::header() + 4.))
                        .left(px(x))
                        .w(px(w))
                        .max_h(px(max_h))
                        .overflow_y_scroll()
                        .p(px(6.))
                        .rounded(px(ui::R_POP))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.panel2)
                        .shadow(t.drop())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px(px(10.))
                                .pt(px(4.))
                                .pb(px(6.))
                                .flex()
                                .items_center()
                                .text_size(ui::font(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink)
                                .child(div().flex_1().child("Open tabs"))
                                .child(
                                    div()
                                        .text_size(ui::font(12.))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(t.faint)
                                        .child(format!("{n}")),
                                ),
                        )
                        .child(list),
                )
                .into_any_element(),
        )
    }

    /// "+" (a new chat, as always) joined to a chevron with the rest: a shell on this computer, by profile.
    fn add_btn(&self, c: &Ctx) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let (hover, press) = (t.hover, t.press);
        let half = |id: &'static str, ic: &'static str, w: f32, size: f32, open: bool| {
            div()
                .id(id)
                .flex_none()
                .w(px(w))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .when(open, |d| d.bg(press))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(ui::icon(ic, size, t.dim))
        };
        div()
            .flex_none()
            .ml(px(2.))
            .h(px(28.))
            .flex()
            .items_center()
            .rounded(px(ui::R_ITEM))
            .overflow_hidden()
            .shadow(vec![Theme::ring(t.line2)])
            .child(
                half("tab-add", "plus", 28., 14., self.add_open && !self.add_terms)
                    .role(gpui::Role::Button)
                    .aria_label("Chat actions")
                    .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        // (the chevron beside it still opens a terminal on this computer)
                        if this.app.update(cx, |s, cx| s.needs_home(cx)) {
                            return;
                        }
                        this.add_open = !(this.add_open && !this.add_terms);
                        this.add_terms = false;
                        this.plan_open = false;
                        cx.notify();
                    })),
            )
            .child(div().flex_none().w(px(1.)).h(px(16.)).bg(t.line2))
            .child(
                half("tab-add-more", "down", 20., 11., self.add_open && self.add_terms)
                    .role(gpui::Role::Button)
                    .aria_label("Choose a terminal on this computer")
                    .tooltip(ui::tip("New terminal on this computer"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.add_open = !(this.add_open && this.add_terms);
                        this.add_terms = true;
                        if this.add_open {
                            crate::state::find_shells(cx);
                        }
                        this.plan_open = false;
                        cx.notify();
                    })),
            )
    }

    /// One end of the tab row: `dir` -1 moves toward the first tab, 1 toward the last. `live`: there is more that way.
    fn tab_arrow(&self, c: &Ctx, dir: i32, live: bool) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let (hover, press) = (t.hover, t.press);
        div()
            .id(if dir < 0 { "tab-left" } else { "tab-right" })
            .role(gpui::Role::Button)
            .aria_label(if dir < 0 { "Scroll tabs left" } else { "Scroll tabs right" })
            .flex_none()
            .size(px(24.))
            .when(dir < 0, |d| d.mr(px(2.)))
            .when(dir > 0, |d| d.ml(px(2.)))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(ui::R_ITEM))
            .child(ui::icon(
                if dir < 0 { "back" } else { "chev" },
                13.,
                if live { t.dim } else { t.faint.opacity(0.5) },
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(live, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(press))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| this.tab_hold(dir, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseUpEvent, _, _| this.tab_release()),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _: &gpui::MouseUpEvent, _, _| this.tab_release()),
                    )
            })
    }

    /// An arrow pressed: one tab's width now, then again and again while it is held.
    fn tab_hold(&mut self, dir: i32, cx: &mut gpui::Context<Self>) {
        self.tab_step(dir, cx);
        self.tab_held += 1;
        let g = self.tab_held;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            loop {
                let more = this
                    .update(cx, |this, cx| {
                        let max = f32::from(this.tab_scroll.max_offset().x);
                        let at = this.tab_glide_to.unwrap_or(f32::from(this.tab_scroll.offset().x));
                        let room = if dir < 0 { at < -1. } else { at > -max + 1. };
                        if this.tab_held != g || !room {
                            return false;
                        }
                        this.tab_step(dir, cx);
                        true
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(170)).await;
            }
        })
        .detach();
    }

    fn tab_release(&mut self) {
        self.tab_held += 1;
    }

    /// Moves the tab row one tab's width, easing over a few frames. A press while it moves goes on from where that
    /// move was headed, so quick clicks add up.
    fn tab_step(&mut self, dir: i32, cx: &mut gpui::Context<Self>) {
        let max = f32::from(self.tab_scroll.max_offset().x);
        let from = f32::from(self.tab_scroll.offset().x);
        let to = (self.tab_glide_to.unwrap_or(from) - dir as f32 * (self.tab_w.get() + 5.)).clamp(-max, 0.);
        if max <= 1. || (to - from).abs() < 0.5 {
            return;
        }
        // The tab that shows may leave sight now; it is not pulled back until it changes.
        self.tab_scroll_pending.set(false);
        self.tab_glide_to = Some(to);
        self.tab_glide += 1;
        let g = self.tab_glide;
        const FRAMES: u32 = 9;
        cx.spawn(async move |this, cx| {
            for k in 1..=FRAMES {
                cx.background_executor().timer(std::time::Duration::from_millis(14)).await;
                let gone = this
                    .update(cx, |this, cx| {
                        if this.tab_glide != g {
                            return true;
                        }
                        let p = k as f32 / FRAMES as f32;
                        let e = 1. - (1. - p).powi(3);
                        this.tab_scroll.set_offset(gpui::point(px(from + (to - from) * e), px(0.)));
                        if k == FRAMES {
                            this.tab_glide_to = None;
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if gone {
                    break;
                }
            }
        })
        .detach();
    }

    /// The account the focused chat runs on: the shown terminal's chat, else the selected one. None on the board
    /// with nothing selected (the default account stands in).
    pub fn focus_account(&self, c: &Ctx, groups: &[sb_core::accounts::UsageGroup]) -> Option<String> {
        let key = self
            .tab
            .checked_sub(1)
            .and_then(|i| self.tabs.get(i))
            .and_then(|tb| tb.read(c.cx).key.clone())
            .or_else(|| self.sel.clone())?;
        let s = c.app.snap.session(&key)?;
        // (somebody's own account may be called opencode, and this chat isn't on it)
        Some(match s.acp() {
            Some(agent) => format!("{}{}:{}", sb_core::accounts::ACP_FOCUS, agent.key(), s.machine),
            None if s.agent.as_deref() == Some("codex") && s.account.is_some() => {
                format!("{}:{}", sb_core::accounts::account_of(s), s.machine)
            }
            None => {
                let member = groups.iter().flat_map(|g| &g.members).find(|a| {
                    a.id == sb_core::accounts::account_of(s) && a.machines.iter().any(|m| m.machine == s.machine)
                })?;
                sb_core::accounts::usage_key(member)
            }
        })
    }

    /// The usage chip: who the focused chat runs on (mark, name, plan), that account's windows as labeled meters,
    /// then the other accounts with usage, warnings first. It opens the usage panel.
    fn week_chip(&self, c: &Ctx) -> (AnyElement, f32) {
        use crate::acct_ui as au;
        use sb_core::accounts::{self as ac, ChipBody, WinKind};
        let t = c.t;
        let groups = c.usage_groups();
        let focus = self.focus_account(c, groups);
        let accts = ac::usage_list(groups, focus.as_deref());
        let multiple = |agent| accts.iter().filter(|a| a.agent == agent).count() > 1;
        let Some(chip) = ac::chip(&accts, focus.as_deref(), c.now) else { return (div().into_any_element(), 0.) };
        let w = self.win_w;
        let show_others = w >= 1180.;
        let show_five = w >= 900.;
        // The daily budget stopping chats is an alarm too; any account at 80%+ warns in amber.
        let st = c.app.snap.budget.as_ref().map(|b| b.status()).unwrap_or_default();
        let alarm = chip.alarm() || st.blocking();
        let warn = !alarm && chip.warn();
        let old = (c.app.snap.plan.limits_old(c.now) && chip.who.default) || chip.who.usage_age(c.now).is_some();
        let who = &chip.who;
        let mut row = div().flex().items_center().gap(px(8.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(au::usage_mark(&t, who.runs(), who.color, 16., multiple(who.agent)))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .child(
                            ui::line(who.name.clone())
                                .max_w(px(if w < 900. { 88. } else { 144. }))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink),
                        )
                        // (an account not in the list has no plan to name)
                        .when(w >= 1000. && !who.agent.is_acp() && chip.body != ChipBody::Unlisted, |d| {
                            d.child(div().text_color(t.dim).child(who.plan_short()))
                        }),
                ),
        );
        match &chip.body {
            ChipBody::Windows => {
                if let Some(b) =
                    who.balance.clone().filter(|_| show_five || who.usage_windows().all(|w| w.pct.is_none()))
                {
                    row = row.child(au::value(&t, b.trim_end_matches(" credits").to_owned(), sb_core::Tone::Ok, 12.));
                }
                let grouped = who.windows.iter().any(|w| w.group.is_some());
                let chip_wins: Vec<(String, &ac::Win)> = if grouped {
                    // Multi-group accounts (Antigravity): show one compact meter per group, using its highest live window.
                    let mut groups: Vec<&str> = Vec::new();
                    for w in &who.windows {
                        if let Some(g) = w.group.as_deref()
                            && !groups.contains(&g)
                        {
                            groups.push(g);
                        }
                    }
                    groups
                        .into_iter()
                        .filter_map(|g| {
                            let best = who
                                .windows
                                .iter()
                                .filter(|w| w.group.as_deref() == Some(g) && !w.absent && w.pct.is_some())
                                .max_by(|a, b| a.pct.unwrap_or(0.0).total_cmp(&b.pct.unwrap_or(0.0)))?;
                            let short = match g {
                                "Gemini Models" => "Gemini",
                                "Claude and GPT models" => "Claude/GPT",
                                other => other,
                            };
                            Some((short.to_string(), best))
                        })
                        .collect()
                } else {
                    who.usage_windows()
                        .filter(|win| {
                            !(win.kind == WinKind::Five && (!show_five || win.absent))
                                && !(who.metered && win.pct.is_none())
                        })
                        .map(|win| (win.label().to_string(), win))
                        .collect()
                };
                let chip_wins = if !show_five {
                    who.hottest(c.now)
                        .filter(|w| !w.absent && w.pct.is_some())
                        .map(|win| (String::new(), win))
                        .into_iter()
                        .collect()
                } else {
                    chip_wins
                };
                for (i, (label, win)) in chip_wins.into_iter().enumerate() {
                    row = row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(old, |d| d.opacity(0.7))
                            .when(show_five, |d| d.child(div().text_size(ui::font(12.)).text_color(t.dim).child(label)))
                            .child(div().w(px(if show_five { 40. } else { 24. })).child(au::win_meter(
                                &t,
                                format!("chip-{}-{i}", who.id),
                                0,
                                0,
                                win,
                                5.,
                            )))
                            .child(au::value(&t, win.value(), win.tone(), 12.)),
                    );
                }
            }
            ChipBody::Limit(words) => {
                let text = if show_five { words.clone() } else { "Limit".into() };
                row = row.child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.bad).child(text))
            }
            ChipBody::SignedOut => {
                row = row.child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.dim).child("Signed out"))
            }
            ChipBody::Alarm(words) => {
                row = row.child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.bad).child(words.clone()))
            }
            ChipBody::Checking => row = row.child(div().text_color(t.dim).child("Waiting for usage")),
            ChipBody::Unlisted if who.agent.is_acp() => {}
            ChipBody::Unlisted => row = row.child(div().text_color(t.dim).child("Not in Accounts")),
        }
        if show_others && !chip.others.is_empty() {
            row = row.child(div().flex_none().w(px(1.)).h(px(16.)).bg(t.line2));
            let slots = (((w - 1180.) / 108.) as usize + 1).min(5);
            for o in chip.others.iter().take(slots) {
                let dots = accts.iter().find(|a| a.id == o.id).is_some_and(|a| multiple(a.agent));
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(au::usage_mark(&t, o.runs.clone(), o.color, 16., dots))
                        .child(if o.limit {
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(ui::font(12.))
                                .text_color(t.bad)
                                .child(o.value.clone())
                        } else {
                            au::value(&t, o.value.clone(), o.tone, 12.)
                        }),
                );
            }
            if chip.others.len() > slots {
                row = row.child(div().text_color(t.dim).child(format!("+{}", chip.others.len() - slots)));
            }
        }
        let open = self.plan_open;
        let bad = t.bad;
        let cold = t.cold;
        // A keyboard stop like the buttons beside it: Tab reaches it, Enter or Space opens Usage.
        let spoken =
            who.usage_windows().filter(|w| w.pct.is_some()).map(|w| w.spoken(c.now)).collect::<Vec<_>>().join(". ");
        let width = usage_room(w, ui::text_scale(c.app.settings.ui_text_scale));
        let button = ui::focusable(div().id("week"), &t)
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .aria_label(format!("Usage. {}. {spoken}", chip.label()))
            .flex_none()
            .h(ui::font(30.))
            .max_h(px(38.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .text_size(ui::font(13.))
            .whitespace_nowrap()
            .bg(if alarm {
                bad.alpha(0.07)
            } else if warn {
                cold.alpha(0.07)
            } else {
                t.panel
            })
            .shadow(vec![if open {
                gpui::BoxShadow { spread_radius: px(2.), ..Theme::ring(t.accent) }
            } else if alarm {
                Theme::ring(bad.alpha(0.65))
            } else if warn {
                Theme::ring(cold.alpha(0.65))
            } else {
                Theme::ring(t.line2)
            }])
            .cursor_pointer()
            .hover(move |s| {
                s.bg(if alarm {
                    bad.alpha(0.11)
                } else if warn {
                    cold.alpha(0.11)
                } else {
                    t.hover
                })
            })
            .when_some(c.app.away_reason(), |d, why| d.opacity(ui::OFF).tooltip(ui::tip_text(why)))
            .when(c.app.away_reason().is_none(), |d| d.tooltip(ui::tip_text(chip.label())))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                if this.plan_open {
                    this.plan_open = false;
                    cx.notify();
                } else {
                    this.open_plan(cx);
                }
            }))
            .max_w(px(width))
            .overflow_hidden()
            .when(width > 32., |d| d.child(row))
            .when(width <= 32., |d| d.child(au::usage_mark(&t, who.runs(), who.color, 16., multiple(who.agent))))
            .into_any_element();
        (button, width)
    }

    /// The "+" menu under the header: a new session (a terminal on any machine and folder), or attach to a chat.
    /// From the chevron beside it, the same under "Claude", after the shells on this computer under "Terminal".
    pub fn add_menu(&self, c: &Ctx, win_w: f32, win_h: f32) -> Option<AnyElement> {
        if !self.add_open {
            return None;
        }
        let t = c.t;
        let cx = c.cx;
        let row = |id: gpui::ElementId, ic: &'static str, title: String, sub: String, keys: Option<String>| {
            let hover = t.hover;
            ui::focusable(div().id(id), &t)
                .role(gpui::Role::Button)
                .aria_label(format!("{title}, {sub}"))
                .flex_none()
                .px(px(10.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(ui::R_CTRL))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(ui::icon(ic, 16., t.dim).flex_none())
                // The text gives way, never the key cap: a line too long for the row ends in an ellipsis, so
                // nothing is ever drawn past the menu's edge (a Windows shell's path, "Ctrl Shift N").
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            ui::line(title)
                                .text_size(ui::font(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink),
                        )
                        .child(ui::line(sub).text_size(ui::font(12.)).text_color(t.dim)),
                )
                .when_some(keys, |d, k| d.child(ui::kbd(&t, &k)))
        };
        let head = |text: &'static str, first: bool| {
            div()
                .px(px(10.))
                .pt(px(if first { 4. } else { 10. }))
                .pb(px(4.))
                .text_size(ui::font(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.faint)
                .child(text)
        };
        let terms: Vec<AnyElement> = if self.add_terms {
            let profiles = crate::state::profiles();
            let def = sb_core::term::shells::pick_default(&profiles, c.app.settings.term_profile.as_deref())
                .map(|p| p.id.clone());
            let mut list: Vec<_> = profiles.iter().collect();
            list.sort_by_key(|p| def.as_deref() != Some(p.id.as_str()));
            list.into_iter()
                .enumerate()
                .map(|(n, p)| {
                    let first = def.as_deref() == Some(p.id.as_str());
                    let sub = shell_sub(&p.program, first);
                    let id = p.id.clone();
                    row(("add-term", n).into(), "term", p.name.clone(), sub, first.then(|| ui::term_cap("T")))
                        .when(first, |d| d.bg(t.sel))
                        .tooltip(ui::tip_text(p.program.clone()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_local(Some(&id), cx)))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };
        let grouped = self.add_terms;
        // Kept inside the window when many tabs push "+" toward the right edge.
        let w = add_menu_width(win_w);
        let x = (lead() + self.tab_strip_width() - 16.).min(win_w - w - 8.).max(8.);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.add_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("add-menu")
                        .max_h(px((win_h - ui::header() - 12.).max(1.)))
                        .overflow_y_scroll()
                        .absolute()
                        .top(px(ui::header() + 4.))
                        .left(px(x))
                        .w(px(w))
                        .p(px(6.))
                        .rounded(px(ui::R_POP))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.panel2)
                        .shadow(t.drop())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .when(grouped, |d| {
                            d.child(head("New terminal on this computer", true))
                                .children(terms)
                                .child(head("Chats", false))
                        })
                        .child(
                            row(
                                "add-new".into(),
                                "plus",
                                "New chat".into(),
                                if sb_core::board::hide_computers(&c.app.snap) {
                                    "Choose a folder and agent".into()
                                } else {
                                    "Choose a computer, folder and agent".into()
                                },
                                Some(ui::term_cap("N")),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.add_open = false;
                                this.open_new(None, window, cx);
                            })),
                        )
                        .child(
                            row(
                                "add-attach".into(),
                                "term",
                                "Open a chat".into(),
                                "Find a running or sleeping chat".into(),
                                Some(ui::term_cap("O")),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.add_open = false;
                                this.open_chat_palette(window, cx);
                            })),
                        )
                        .child(
                            row(
                                "add-history".into(),
                                "history",
                                "Find an older chat".into(),
                                "Search chat names and messages".into(),
                                Some(ui::term_cap("B")),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.add_open = false;
                                this.view_history(cx);
                            })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// About where "+" sits, for its menu and the tab list's: from where the tab row ended on the last frame drawn
    /// (folded groups, narrowed tabs and a scrolling row all move it), else from the brand and the Board tab.
    fn tab_strip_width(&self) -> f32 {
        let list = if self.tabs.len() >= 2 { 52. } else { 0. };
        let row = self.tab_scroll.bounds();
        if !self.tabs.is_empty() && row.size.width > px(0.) {
            // The arrow at the row's right end, while it scrolls.
            let arrow = if f32::from(self.tab_scroll.max_offset().x) > 1. { 24. } else { 0. };
            return plus_offset(f32::from(row.right()), arrow, list, lead());
        }
        let brand = 16. + 7. + 92. + 10. + 1. + 10.;
        let board = 110. + if self.solo.is_some() { 60. } else { 100. };
        brand + board + list
    }
}

/// Keep the state color stable. The timer and cost text carry the extra detail.
/// Old data uses a muted ring.
pub fn live_color(t: &Theme, l: &sb_core::live::Live) -> gpui::Hsla {
    use sb_core::live::LiveKind as K;
    if l.stale.is_some() {
        return t.faint;
    }
    match l.kind {
        _ if l.failed => t.bad,
        _ if l.hint => t.run,
        K::Run => t.run,
        K::Warm => t.warm,
        K::Cold => t.cold,
        K::Wait | K::Held => t.need,
        K::Stall => t.stall,
        K::Parked | K::Idle => t.idle,
    }
}

/// The pill's color: what going back costs, or what it is doing.
pub fn pill_color(t: &Theme, l: &sb_core::live::Live) -> gpui::Hsla {
    use sb_core::live::LiveKind as K;
    if l.stale.is_some() {
        return t.faint;
    }
    match l.pill_kind {
        _ if l.failed => t.bad,
        K::Run => t.run,
        K::Stall => t.stall,
        K::Parked | K::Idle => t.idle,
        K::Warm => t.warm,
        K::Cold => t.cold,
        K::Wait | K::Held => t.need,
    }
}

/// A live state's dot; working breathes. Old data draws a hollow ring: it says what was, not what is.
pub fn live_dot(t: &Theme, l: &sb_core::live::Live, id: impl Into<gpui::ElementId>, size: f32) -> AnyElement {
    let c = live_color(t, l);
    if l.stale.is_some() {
        return div().flex_none().size(px(size)).rounded_full().border_1().border_color(c).into_any_element();
    }
    let dot = div().flex_none().size(px(size)).rounded_full().bg(c);
    if l.working() && !crate::acct_ui::reduce_motion() {
        gpui::AnimationExt::with_animation(
            dot,
            id,
            gpui::Animation::new(std::time::Duration::from_millis(1600))
                .repeat()
                .with_max_fps(crate::ui::PULSE_FPS)
                .with_easing(gpui::pulsating_between(0.35, 1.0)),
            |d, k| d.opacity(k),
        )
        .into_any_element()
    } else {
        dot.into_any_element()
    }
}

/// A terminal tab's lamp: its live state's dot (the connection's color until the chat is known). A local shell has
/// no chat: a terminal glyph, in the phase's color once it has ended.
fn tab_dot(
    t: &Theme,
    tb: &crate::term::TermTab,
    on: bool,
    id: impl Into<gpui::ElementId>,
    cx: &gpui::App,
) -> AnyElement {
    match tb.live_state(cx) {
        _ if tb.local.is_some() => ui::icon(
            "term",
            12.,
            if tb.ended() {
                tb.phase.color(t)
            } else if on {
                t.dim
            } else {
                t.faint
            },
        )
        .ml(px(-2.))
        .mr(px(-3.))
        .into_any_element(),
        Some(l) => live_dot(t, &l, id, 7.),
        None => div().flex_none().size(px(7.)).rounded_full().bg(tb.phase.color(t)).into_any_element(),
    }
}

/// "blue" as "Blue".
fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A big chat's cost badge, "expensive" or "re-reads 312k": a hairline pill in amber with the gauge, the same height
/// and radius as the state pill beside it, so the two read as a pair. Grey with the rest when the data is old.
pub fn cost_badge(t: &Theme, text: &str, stale: bool) -> gpui::Div {
    let c = if stale { t.faint } else { t.cold };
    div()
        .flex_none()
        .h(crate::ui::font(18.))
        .pl(px(5.))
        .pr(px(7.))
        .gap(px(4.))
        .flex()
        .items_center()
        .rounded(px(9.))
        .border_1()
        .border_color(c.alpha(if t.dark { 0.45 } else { 0.4 }))
        .text_size(ui::font(11.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .font_features(ui::tnum())
        .text_color(c)
        .child(ui::icon("gauge", 10., c))
        .child(text.to_string())
}

/// The cache's own chip: "Warm 4:12", "Cold, re-reads 312k", "Cache ?". It sits in one fixed place on the terminal's
/// strip whatever the chat is doing, so needing you never hides whether a reply is cheap. Filled while warm, a hairline
/// when cold or not known; grey with the rest when the data is old.
pub fn cache_chip(t: &Theme, tag: &sb_core::live::CacheTag, _big: bool, stale: bool) -> gpui::Div {
    use sb_core::live::LiveKind as K;
    let c = if stale {
        t.faint
    } else {
        match tag.kind {
            K::Warm => t.warm,
            K::Cold => t.cold,
            _ => t.faint,
        }
    };
    let warm = tag.kind == K::Warm && !stale;
    div()
        .flex_none()
        .h(crate::ui::font(22.))
        .px(px(9.))
        .gap(px(6.))
        .flex()
        .items_center()
        .rounded(px(11.))
        .border_1()
        .border_color(c.alpha(if t.dark { 0.5 } else { 0.45 }))
        .when(warm, |d| d.bg(c.alpha(if t.dark { 0.16 } else { 0.12 })))
        .text_size(ui::font(12.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .font_features(ui::tnum())
        .text_color(c)
        .whitespace_nowrap()
        .child(
            div()
                .flex_none()
                .size(px(7.))
                .rounded_full()
                .map(|d| if warm { d.bg(c) } else { d.border_1().border_color(c) }),
        )
        .child(tag.text())
}

/// What a terminal tab carries while it is dragged: along the tab row it reorders, dropped below it becomes a window.
/// It carries the tab's id, not its place: a tab closing during the drag moves the others.
#[derive(Clone)]
pub struct TabDrag(pub gpui::EntityId);

impl gpui::Render for TabDrag {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(ui::R_CTRL))
            .bg(t.panel2)
            .shadow(t.drop())
            .text_size(ui::font(12.5))
            .text_color(t.ink)
            .flex()
            .items_center()
            .gap(px(6.))
            .child(ui::icon("tab", 13., t.dim))
            .child("Drop in the tabs to reorder, below them for a window")
    }
}

impl BoardView {
    /// Where a dragged tab would land: (the tab dragged, the gap before tab `to`; `to` = the count for the end).
    pub fn set_tab_drop(&mut self, d: Option<(usize, usize)>, cx: &mut gpui::Context<Self>) {
        if self.tab_drop != d {
            self.tab_drop = d;
            cx.notify();
        }
    }

    /// Is terminal tab `i` (of `tabs`) starred?
    pub fn tab_starred(&self, i: usize, cx: &gpui::App) -> bool {
        let app = self.app.read(cx);
        self.tabs
            .get(i)
            .and_then(|t| t.read(cx).key.clone())
            .is_some_and(|k| app.snap.session(&k).is_some_and(|s| s.star))
    }

    /// Star or unstar terminal tab `i`'s chat (its tab moves to or out of the starred group at once).
    pub fn star_tab(&mut self, i: usize, cx: &mut gpui::Context<Self>) {
        self.tab_menu = None;
        let Some(key) = self.tabs.get(i).and_then(|t| t.read(cx).key.clone()) else { return };
        let on = !self.tab_starred(i, cx);
        self.app.update(cx, |s, cx| s.star(&key, on, cx));
        cx.notify();
    }

    /// Moves terminal tab `from` (of `tabs`) into the gap before `to`, keeping the tab that shows. The new order is
    /// saved (it is the order tabs reopen in), and Cmd+2 to 8 follow it.
    pub fn reorder_tab(&mut self, from: usize, to: usize, cx: &mut gpui::Context<Self>) {
        let n = self.tabs.len();
        if from >= n {
            return;
        }
        let to = if to > from { to - 1 } else { to }.min(n - 1);
        if to == from {
            return;
        }
        let shown = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).cloned();
        let moved = self.tabs.remove(from);
        self.tabs.insert(to, moved);
        if let Some(s) = shown
            && let Some(i) = self.tabs.iter().position(|x| *x == s)
        {
            self.tab = i + 1;
        }
        self.tab_menu = None;
        self.remember_tabs(cx);
        cx.notify();
    }
}

/// A header tab: text on the bar, the open one underlined in the accent. Pressing it never starts a window drag.
fn tab(t: &Theme, id: impl Into<gpui::ElementId>, on: bool) -> gpui::Stateful<gpui::Div> {
    let hover = t.hover;
    let accent = t.accent;
    ui::focusable_flat(div().id(id.into()), t)
        .relative()
        .h(ui::font(30.))
        .max_h(px(38.))
        .pl(px(10.))
        .pr(px(4.))
        .gap(px(7.))
        .flex()
        .items_center()
        .rounded(px(ui::R_CTRL))
        .text_size(ui::font(13.5))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .hover(move |s| s.bg(hover))
        .when(on, |d| {
            d.text_color(t.ink).font_weight(FontWeight::SEMIBOLD).child(
                div().absolute().left(px(10.)).right(px(10.)).bottom(px(-5.)).h(px(2.)).rounded(px(1.)).bg(accent),
            )
        })
        .when(!on, |d| d.text_color(t.dim))
}

/// A terminal tab's width while the row has room. It never changes with the title or the hover buttons: a tab that
/// grew under the pointer could push itself out from under it and flicker. It fits a two-word title, the machine
/// label (up to 72 px), the dot and the star and close buttons.
pub const TAB_W: f32 = 240.;

/// The narrowest the tabs get on a full row, all together, before the row scrolls: the dot, a few letters of the
/// title and the close button.
pub const TAB_MIN_W: f32 = 120.;

/// How wide each of `n` terminal tabs is in `room` (each with its 5 px gap): TAB_W while they fit, narrower down to
/// TAB_MIN_W as the row fills. And whether they fit at that width (false: the row scrolls).
pub fn tab_fit(room: f32, n: usize) -> (f32, bool) {
    if n == 0 {
        return (TAB_W, room >= 0.);
    }
    let w = (room / n as f32 - 5.).clamp(TAB_MIN_W, TAB_W);
    (w, n as f32 * (w + 5.) <= room)
}

/// The most a tab's machine label may take. `narrow` is its share on a tab this wide when the title is long (the
/// title wins the room). When the title and the label both fit whole, by a rough count of their letters, the label
/// gets its full 72 px, so a shell's "zsh" tab says "This Mac" and not "Thi…"; a longer label that still fits
/// ("This computer" beside "bash") gets the room its letters need.
pub fn tab_label_w(tab_w: f32, narrow: f32, title_chars: usize, label_chars: usize) -> f32 {
    // Everything in a tab that is not text: its padding, the dot, the gaps, the star and the close button.
    const FIXED: f32 = 96.;
    let words = title_chars as f32 * 7.5 + label_chars as f32 * 7.;
    if words <= tab_w - FIXED { (label_chars as f32 * 7.5).max(72.) } else { narrow }
}

/// How far "+" is from where the header's content starts (`lead`): the tab row ended at `row_right` in the window,
/// then the row's right arrow and the tab list's button, when they show, and the gaps between.
fn plus_offset(row_right: f32, arrow: f32, list: f32, lead: f32) -> f32 {
    (row_right + arrow + list + 6. - lead).max(0.)
}

/// A terminal tab, Chrome style: its own padding, `w` wide (tab_fit), a raised fill when it shows and a soft one
/// under the pointer. Board and History keep `tab` (fixed tabs with an underline).
fn term_tab(t: &Theme, id: impl Into<gpui::ElementId>, on: bool, w: f32) -> gpui::Stateful<gpui::Div> {
    let hover = t.hover;
    ui::focusable_flat(div().id(id.into()), t)
        .relative()
        .flex_none()
        .w(px(w))
        .overflow_hidden()
        .h(ui::font(30.))
        .max_h(px(38.))
        .pl(px(12.))
        .pr(px(7.))
        .gap(px(7.))
        .flex()
        .items_center()
        .rounded(px(ui::R_CTRL))
        .text_size(ui::font(13.))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(on, |d| {
            d.bg(t.panel).shadow(vec![Theme::ring(t.line)]).text_color(t.ink).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!on, |d| d.text_color(t.dim).hover(move |s| s.bg(hover)))
}

/// How far the window buttons push the app menu button in from the right edge (its menu lines up with it).
fn app_menu_right(decorations: Decorations) -> f32 {
    if ui::win() {
        10. + 3. * 46.
    } else if matches!(decorations, Decorations::Client { .. }) {
        6. + 10. + 3. * 28. + 2. * 2.
    } else {
        ui::EDGE - 4.
    }
}

/// The room the app menu button takes in the header on Windows and Linux, so popovers under the chips to its left
/// still line up with them. None on a Mac.
pub fn app_menu_room() -> f32 {
    if cfg!(target_os = "macos") { 0. } else { 8. + 28. }
}

/// How wide the "+" menu is: as it always was on a Mac, wider elsewhere, where a key cap reads "Ctrl Shift N" and
/// a shell is a long path. Never wider than the window leaves room for.
fn add_menu_width(win_w: f32) -> f32 {
    let w: f32 = if ui::MAC { 340. } else { 400. };
    w.min(win_w - 16.).max(240.)
}

/// The app menu's width (Windows and Linux only): its longest row, "Open a chat" with
/// "Ctrl Shift O", fits with room to spare.
const APP_MENU_W: f32 = 324.;

/// The line under a shell's name in the "+" menu: where the program is, cut in the middle when the row cannot hold
/// it ("C:\WINDOWS\System32\…\powershell.exe"), and which one Ctrl+T opens. The default's row also holds a key cap,
/// so its path gets less room.
fn shell_sub(program: &str, default: bool) -> String {
    if default {
        format!("{}, the default", fmt::mid_path(program, 22))
    } else {
        fmt::mid_path(program, if ui::MAC { 40 } else { 46 })
    }
}

/// The gear at the end of the header: Settings. Light and dark live in Settings > Appearance, the View menu and
/// Shift Cmd L.
fn settings_btn(c: &Ctx) -> impl IntoElement {
    let t = c.t;
    ui::icon_btn(&t, "hdr-settings", "gear", 28.)
        .aria_label("Settings")
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
            this.plan_open = false;
            this.add_open = false;
            cx.notify();
            crate::settings::open(cx);
        }))
}

impl BoardView {
    /// The theme from the header, Shift Cmd L or Settings: saved, synced to the server, and applied to every window.
    pub fn set_mode(&mut self, m: Mode, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        crate::theme::set_mode(m, window, cx);
        cx.notify();
    }
}

/// The slot before `si` is a tab in group `g`.
fn prev_tab_in(
    slots: &[crate::tabgroups::Slot],
    si: usize,
    infos: &[crate::tabgroups::TabInfo],
    g: Option<usize>,
) -> bool {
    si.checked_sub(1)
        .and_then(|k| slots.get(k))
        .is_some_and(|s| matches!(s, crate::tabgroups::Slot::Tab(j) if infos[*j].group == g))
}

/// The slot after `si` is a tab in group `g`.
fn next_tab_in(
    slots: &[crate::tabgroups::Slot],
    si: usize,
    infos: &[crate::tabgroups::TabInfo],
    g: Option<usize>,
) -> bool {
    slots.get(si + 1).is_some_and(|s| matches!(s, crate::tabgroups::Slot::Tab(j) if infos[*j].group == g))
}

#[cfg(test)]
mod tests {
    use super::{TAB_MIN_W, TAB_W, add_menu_width, plus_offset, shell_sub, tab_fit, tab_label_w, usage_room};

    #[test]
    fn a_shell_row_says_where_the_program_is_in_a_line_that_fits() {
        // Short paths (every Mac and Linux shell) are shown whole.
        assert_eq!(shell_sub("/bin/zsh", false), "/bin/zsh");
        assert_eq!(shell_sub("/bin/zsh", true), "/bin/zsh, the default");
        assert_eq!(shell_sub("C:\\WINDOWS\\System32\\cmd.exe", false), "C:\\WINDOWS\\System32\\cmd.exe");
        // A long one keeps its drive and its name. The default's row is shorter by its key cap.
        let ps = "C:\\WINDOWS\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
        let cut = shell_sub(ps, false);
        assert!(cut.starts_with("C:\\WINDOWS\\") && cut.ends_with("…\\powershell.exe"), "{cut}");
        assert!(cut.chars().count() <= 46, "{cut}");
        assert_eq!(shell_sub(ps, true), "C:\\…\\powershell.exe, the default");
        assert_eq!(shell_sub("C:\\Program Files\\PowerShell\\7\\pwsh.exe", true), "C:\\…\\pwsh.exe, the default");
    }

    #[test]
    fn the_plus_menu_never_asks_for_more_than_the_window_has() {
        let full = add_menu_width(1280.);
        assert!((340. ..=400.).contains(&full));
        assert_eq!(add_menu_width(300.), 284., "8 px of margin each side on a narrow lane window");
        assert_eq!(add_menu_width(100.), 240.);
    }

    #[test]
    fn a_short_title_leaves_the_machine_label_whole() {
        // "zsh" and "This Mac" on a tab at 186 px: both fit, so the label is not cut to its narrow share (36).
        assert_eq!(tab_label_w(186., 36., 3, 8), 72.);
        // a long title keeps the room: the label stays at its narrow share
        assert_eq!(tab_label_w(186., 36., 28, 8), 36.);
        assert_eq!(tab_label_w(240., 72., 28, 8), 72.);
        // "bash" and "This computer" on Linux: the label is longer than 72 px and there is room for it whole.
        assert!(tab_label_w(240., 72., 4, 13) >= 95.);
        assert_eq!(tab_label_w(186., 36., 28, 13), 36.);
    }

    #[test]
    fn tabs_narrow_together_before_the_row_scrolls() {
        assert_eq!(usage_room(420., 1.), 32.);
        assert_eq!(usage_room(820., 1.5), 32.);
        assert!(usage_room(820., 1.) < 200.);
        assert_eq!(tab_fit(-10., 0), (TAB_W, false), "hide the timestamp even without terminal tabs");
        assert_eq!(tab_fit(0., 0), (TAB_W, true), "no tabs");
        assert_eq!(tab_fit(800., 3), (TAB_W, true), "room for all: full width");
        // three tabs in 600 px: 195 each with its gap
        assert_eq!(tab_fit(600., 3), (195., true));
        // at the narrowest they still fit exactly
        assert_eq!(tab_fit(3. * (TAB_MIN_W + 5.), 3), (TAB_MIN_W, true));
        // past that the row scrolls, with the tabs at their narrowest
        assert_eq!(tab_fit(300., 3), (TAB_MIN_W, false));
        assert_eq!(tab_fit(-40., 1), (TAB_MIN_W, false), "a window narrower than the header's fixed parts");
    }

    #[test]
    fn the_plus_menu_follows_the_end_of_the_tab_row() {
        // the row ended at 560 px (a folded group and one tab), with the list button after it
        assert_eq!(plus_offset(560., 0., 52., 16.), 602.);
        assert_eq!(plus_offset(900., 24., 52., 16.), 966.);
        assert_eq!(plus_offset(0., 0., 0., 16.), 0.);
    }
}
