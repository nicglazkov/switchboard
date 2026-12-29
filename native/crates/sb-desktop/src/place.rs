//! Where a chat's terminal lives: a tab in the header (the default), a window of its own, or a floating sheet over the
//! board. Each choice is visible where you would look for it: the inspector's header, the right-click menu, a
//! terminal tab's own menu (right-click), the floating sheet's header, and dragging a tab down out of the tab row
//! makes it a window. The shortcuts are shown next to each.

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FontWeight, Global, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    TitlebarOptions, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions,
    div, prelude::*, px, relative, size,
};

use crate::term::{Start, TermEvent, TermTab};
use crate::theme::Theme;
use crate::ui::{self, MAC};
use crate::view::{BoardView, CloseTab, Ctx};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Tab,
    Window,
    Float,
}

impl Place {
    pub fn title(self) -> &'static str {
        match self {
            Place::Tab => "Open terminal in a tab",
            Place::Window => "Open terminal in a new window",
            Place::Float => "Open terminal as a floating sheet",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Place::Tab => "tab",
            Place::Window => "popout",
            Place::Float => "window",
        }
    }
    /// The shortcut shown next to it (Enter on the board opens a tab).
    pub fn keys(self) -> String {
        match self {
            Place::Tab => "↵".into(),
            Place::Window => {
                if MAC {
                    "⇧↵".into()
                } else {
                    "Shift ↵".into()
                }
            }
            Place::Float => {
                if MAC {
                    "⌥↵".into()
                } else {
                    "Alt ↵".into()
                }
            }
        }
    }
}

/// The terminals in windows of their own, so closing a chat's tab elsewhere does not stop a chat still shown in one.
/// A window's terminal goes from here when the window closes.
#[derive(Default)]
struct WindowTabs(Vec<WeakEntity<TermTab>>);

impl Global for WindowTabs {}

/// A terminal window shows the chat at `key` (background id `bg`; a window's key is not moved on after /clear).
pub fn window_shows(key: &str, bg: Option<&str>, cx: &App) -> bool {
    cx.try_global::<WindowTabs>()
        .is_some_and(|w| w.0.iter().filter_map(|t| t.upgrade()).any(|t| t.read(cx).shows(key, bg)))
}

/// The programs running in local terminals that have a window of their own: quitting asks about them first.
pub fn windows_busy(cx: &App) -> Vec<String> {
    cx.try_global::<WindowTabs>()
        .map(|w| w.0.iter().filter_map(|t| t.upgrade()).filter_map(|t| t.read(cx).busy()).collect())
        .unwrap_or_default()
}

/// The terminals that have a window of their own.
pub fn window_tabs(cx: &App) -> Vec<Entity<TermTab>> {
    cx.try_global::<WindowTabs>().map(|w| w.0.iter().filter_map(|t| t.upgrade()).collect()).unwrap_or_default()
}

/// Closes the window `tab` has to itself, without asking.
pub fn close_window_of(tab: &Entity<TermTab>, cx: &mut App) {
    for w in cx.windows().into_iter().filter_map(|w| w.downcast::<TermWindow>()) {
        let _ = w.update(cx, |v, window, _| {
            if v.tab == *tab {
                window.remove_window();
            }
        });
    }
}

/// A terminal in a window of its own. Closing the window detaches; the chat keeps running.
pub struct TermWindow {
    voice: Entity<crate::voice::Voice>,
    tab: Entity<TermTab>,
    /// The window's title, for the title bar a Linux window draws when the system draws none.
    title: String,
    scale: f32,
    _subs: Vec<Subscription>,
}

/// "<chat>, <computer>".
fn window_title(tab: &Entity<TermTab>, cx: &App) -> String {
    let t = tab.read(cx);
    format!(
        "{}, {}",
        sb_core::names::split(&t.title).0,
        if t.label.is_empty() { t.machine.clone() } else { t.label.clone() }
    )
}

impl TermWindow {
    /// Closing this window would end a program: the board window asks first, and this says true.
    pub fn ask_before_close(&self, cx: &mut App) -> bool {
        crate::view::ask_close_window(&self.tab, cx)
    }

    /// The window's title follows its terminal's.
    fn retitle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = window_title(&self.tab, cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
            cx.notify();
        }
    }

    pub fn open(tab: Entity<TermTab>, cx: &mut App) {
        let title = window_title(&tab, cx);
        let list = &mut cx.default_global::<WindowTabs>().0;
        list.retain(|t| t.upgrade().is_some());
        list.push(tab.downgrade());
        let bounds = gpui::Bounds::centered(None, size(px(980.), px(640.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(title.clone().into()),
                appears_transparent: cfg!(target_os = "windows"),
                traffic_light_position: None,
            }),
            window_min_size: Some(size(px(480.), px(320.))),
            app_id: Some("switchboard".into()),
            window_background: WindowBackgroundAppearance::Opaque,
            window_decorations: Some(WindowDecorations::Server),
            ..Default::default()
        };
        let res = cx.open_window(opts, move |window, cx| {
            cx.new(|cx| {
                let sub = cx.subscribe_in(&tab, window, |this: &mut TermWindow, _, ev: &TermEvent, window, cx| {
                    match ev {
                        TermEvent::Close => window.remove_window(),
                        // A terminal in its own window opens the flags drawer in the board window.
                        TermEvent::Flags(k) => crate::state::open_flags_in_board(k.clone(), cx),
                        TermEvent::Changed => this.retitle(window, cx),
                    }
                });
                let rel = cx.on_release(|this: &mut TermWindow, cx| this.tab.update(cx, |t, cx| t.closed(cx)));
                // A chat renamed anywhere, or moved to a new id by /clear: as the board does for its tabs.
                let app = crate::state::app(cx);
                let scale = ui::text_scale(app.read(cx).settings.ui_text_scale);
                let follow = cx.observe_in(&app, window, |this: &mut TermWindow, app, window, cx| {
                    let scale = ui::text_scale(app.read(cx).settings.ui_text_scale);
                    if this.scale != scale {
                        this.scale = scale;
                        cx.notify();
                    }
                    this.tab.update(cx, |t, cx| {
                        let key = t.sync_key(cx);
                        if t.sync_title(cx) || key {
                            cx.notify();
                        }
                    });
                    let key = this.tab.read(cx).key.clone();
                    if *this.voice.read(cx).target.borrow() != key {
                        this.voice.update(cx, |voice, cx| {
                            voice.close(cx);
                            *voice.target.borrow_mut() = key;
                        });
                    }
                    this.retitle(window, cx);
                });
                let me = cx.entity().downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    !me.update(cx, |this, cx| this.ask_before_close(cx)).unwrap_or(false)
                });
                let f = tab.read(cx).focus.clone();
                window.focus(&f, cx);
                let voice = cx.new(|_| crate::voice::Voice::new(app.clone()));
                let redraw = cx.observe(&voice, |_, _, cx| cx.notify());
                let active = cx.observe_window_activation(window, |this: &mut TermWindow, window, cx| {
                    if !window.is_window_active() {
                        this.voice.update(cx, |voice, cx| voice.close(cx));
                    }
                });
                TermWindow { tab, title, voice, scale, _subs: vec![sub, rel, follow, redraw, active] }
            })
        });
        if let Err(e) = res {
            log::error!("could not open a terminal window: {e:#}");
        }
    }
}

impl Render for TermWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        window.set_rem_size(px(16. * self.scale));
        // Cmd+W here closes this window (the board's own Cmd+W never reaches it).
        let mut keys = gpui::KeyContext::new_with_defaults();
        keys.add("TermWindow");
        *self.voice.read(cx).target.borrow_mut() = self.tab.read(cx).key.clone().filter(|key| !key.is_empty());
        self.voice.update(cx, |v, cx| v.sync_focus(window, cx));
        keys.add(self.voice.read(cx).key(cx));
        let body = div()
            .key_context(keys)
            .on_action(|_: &crate::view::FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &crate::view::FocusPrev, window, cx| window.focus_prev(cx))
            .on_action(cx.listener(|this, _: &crate::view::ToggleVoice, _, cx| {
                this.voice.update(cx, |voice, cx| voice.press(cx));
            }))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, cx| {
                this.voice.update(cx, |voice, _| voice.release(&ev.keystroke.key));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if !this.ask_before_close(cx) {
                    window.remove_window();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::find::FindInChat, window, cx| {
                this.tab.update(cx, |t, cx| t.find_in(window, cx))
            }))
            .on_action(cx.listener(|this, _: &crate::view::WhatForMe, window, cx| {
                this.tab.read(cx).for_you(cx).update(cx, |l, cx| l.toggle(window, cx))
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .font_family(crate::theme::UI)
            .text_color(t.ink)
            .child(self.tab.clone())
            .child(self.voice.clone());
        crate::frame::framed(window, &t, &self.title, body)
    }
}

impl BoardView {
    /// Opens a chat's terminal where asked. An open tab for it moves there instead of opening a second one.
    pub fn open_terminal_in(&mut self, key: String, place: Place, cx: &mut Context<Self>) {
        match place {
            Place::Tab => self.open_terminal(key, false, cx),
            _ => {
                self.app.update(cx, |s, cx| s.call_off_stops(&key, cx));
                let alive = self.app.read(cx).snap.session(&key).map(|s| s.alive).unwrap_or(true);
                let found = self.tab_for(&key, cx);
                let tab = match found {
                    Some(i) => {
                        let tab = self.tabs.remove(i);
                        self.after_remove(i, cx);
                        tab
                    }
                    None => cx.new(|cx| {
                        TermTab::new(if alive { Start::Chat(key.clone()) } else { Start::Stopped(key.clone()) }, cx)
                    }),
                };
                self.place(tab, place, cx);
            }
        }
        self.menu = None;
        cx.notify();
    }

    pub(crate) fn place(&mut self, tab: Entity<TermTab>, place: Place, cx: &mut Context<Self>) {
        match place {
            Place::Window => {
                // Its window follows it from now on.
                self.unwatch_tab(&tab);
                TermWindow::open(tab, cx)
            }
            Place::Float => {
                self.voice.update(cx, |voice, cx| voice.close(cx));
                self.watch_tab(&tab, cx);
                if let Some(old) = self.float.replace(tab) {
                    if old.read(cx).busy().is_some() {
                        // a program runs in it: it goes on as a tab
                        old.update(cx, |t, cx| t.hide(cx));
                        self.tabs.push(old);
                        self.remember_tabs(cx);
                    } else {
                        self.unwatch_tab(&old);
                        old.update(cx, |t, cx| t.closed(cx));
                    }
                }
                self.focus_float = true;
            }
            Place::Tab => {}
        }
    }

    fn after_remove(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.tab > i {
            self.tab -= 1;
        }
        self.tab = self.tab.min(self.tabs.len());
        self.remember_tabs(cx);
    }

    /// Opens the find bar of the terminal in front. On the board there is nothing to find in, and with a question in
    /// front the keyboard stays with it.
    pub fn find_in_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.float.clone().or_else(|| self.tab.checked_sub(1).and_then(|i| self.tabs.get(i).cloned()));
        let asked = {
            let app = self.app.read(cx);
            app.trust_ask.is_some() || app.busy_ask.is_some()
        };
        let front = self.overlay.is_none() && self.confirm.is_none() && self.setup.is_none() && !asked;
        if let Some(tab) = tab.filter(|_| front) {
            tab.update(cx, |t, cx| t.find_in(window, cx));
        }
    }

    /// Moves terminal tab `i` (of `tabs`) to a window or the floating sheet, still attached.
    pub fn move_tab(&mut self, i: usize, place: Place, cx: &mut Context<Self>) {
        self.tab_menu = None;
        if i >= self.tabs.len() || place == Place::Tab {
            cx.notify();
            return;
        }
        let tab = self.tabs.remove(i);
        self.after_remove(i, cx);
        self.place(tab, place, cx);
        cx.notify();
    }

    /// The floating sheet back into the tab row.
    pub fn float_to_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.float.take() {
            self.voice.update(cx, |voice, cx| voice.close(cx));
            self.watch_tab(&tab, cx);
            self.tabs.push(tab);
            self.set_tab(self.tabs.len(), cx);
        }
    }

    pub fn float_to_window(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.float.take() {
            self.voice.update(cx, |voice, cx| voice.close(cx));
            self.unwatch_tab(&tab);
            TermWindow::open(tab, cx);
            cx.notify();
        }
    }

    /// Closes the floating sheet. While a program runs in its local terminal, it asks first.
    pub fn close_float(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.float.clone()
            && let Some(what) = tab.read(cx).busy()
        {
            return self.ask_close(tab, &what, "terminal", cx);
        }
        self.force_close_float(cx);
    }

    /// Closes the floating sheet without asking.
    pub fn force_close_float(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.float.take() {
            self.voice.update(cx, |voice, cx| voice.close(cx));
            self.unwatch_tab(&tab);
            tab.update(cx, |t, cx| t.closed(cx));
            cx.notify();
        }
    }

    pub fn open_tab_menu(&mut self, i: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.get(i).map(|t| t.entity_id()) else { return };
        self.tab_menu = Some((id, at));
        self.tab_menu_sub = false;
        self.group_menu = None;
        self.add_open = false;
        cx.notify();
    }

    /// A terminal tab's own menu: where else it can live, and close. Its rows find the tab again by its id when
    /// picked, so a tab closing meanwhile does not move them onto another.
    pub fn tab_menu_el(&self, c: &Ctx, i: usize, w: f32) -> Option<AnyElement> {
        let (id, at) = self.tab_menu?;
        let t = c.t;
        let cx = c.cx;
        let x = f32::from(at.x).min(w - 300.).max(8.);
        let starred = self.tab_starred(i, cx);
        let can_star = self.tabs.get(i).is_some_and(|tb| tb.read(cx).key.is_some());
        // Rename chat: once the tab knows its chat, and that chat's machine can keep a name.
        let can_rename = self
            .tabs
            .get(i)
            .and_then(|tb| tb.read(cx).chat_name(cx))
            .is_some_and(|(k, _)| c.app.snap.can_rename_key(&k));
        // Tab groups: a starred tab stays outside them; a tab that does not know its chat yet cannot join one.
        let (infos, groups) = self.tab_infos(cx);
        let info = infos.get(i).cloned().unwrap_or_default();
        let can_group = !starred && info.thread.is_some();
        let local = self.tabs.get(i).is_some_and(|t| t.read(cx).local.is_some());
        let stops = self.tabs.get(i).and_then(|t| t.read(cx).key.clone()).is_some_and(|k| self.close_stops(&k, id, cx));
        let own = info.group.map(|g| groups[g].id.clone());
        let others = groups.iter().filter(|g| Some(&g.id) != own.as_ref()).count();
        // Where "Add to group" sits, for its list beside the menu: the menu's top and padding, the star and rename
        // rows and their rule, then "Add to new group".
        let job = self
            .tabs
            .get(i)
            .and_then(|tab| tab.read(cx).key.as_ref())
            .and_then(|key| c.app.snap.master_jobs.iter().find(|j| j.master.matches(key)))
            .map(|j| j.id.clone());
        let top_rows = can_star as u8 + can_rename as u8 + job.is_some() as u8;
        let sub_top = ui::header() + 2. + 7. + if top_rows > 0 { 32. * top_rows as f32 + 9. } else { 0. } + 32. - 6.;
        let sub = if can_group && others > 0 { self.group_submenu(c, id, x, sub_top, w, own.as_deref()) } else { None };
        let row = |id: &'static str, ic: &'static str, title: &str, keys: String| {
            let hover = t.hover;
            div()
                .id(id)
                .h(crate::ui::font(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_ITEM))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .text_size(crate::ui::font(13.))
                .text_color(t.ink)
                .child(ui::icon(ic, 15., t.dim))
                .child(div().flex_1().child(title.to_string()))
                .when(!keys.is_empty(), |d| d.child(ui::kbd(&t, &keys)))
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tab_menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("tab-menu")
                        .absolute()
                        .left(px(x))
                        .top(px(ui::header() + 2.))
                        .w(px(292.))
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
                        .when_some(job, |d, job| {
                            d.child(row("tm-master", "list", "Open job", String::new()).on_click(cx.listener(
                                move |this, _: &ClickEvent, window, cx| {
                                    this.tab_menu = None;
                                    this.open_master(job.clone(), window, cx);
                                },
                            )))
                        })
                        .when(can_star, |d| {
                            d.child(
                                row(
                                    "tm-star",
                                    if starred { "star-on" } else { "star" },
                                    if starred { "Unstar tab" } else { "Star tab" },
                                    String::new(),
                                )
                                .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        if let Some(i) = this.tab_index(id) {
                                            this.star_tab(i, cx)
                                        }
                                    },
                                )),
                            )
                        })
                        .when(can_rename, |d| {
                            d.child(
                                row("tm-rename", "pencil", "Rename chat", String::new())
                                    .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        if let Some(i) = this.tab_index(id) {
                                            this.rename_tab(i, window, cx)
                                        }
                                    })),
                            )
                        })
                        .when(top_rows > 0, |d| d.child(div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule)))
                        .when(can_group, |d| {
                            d.child(
                                row("tm-newgroup", "group-add", "Add to new group", String::new())
                                    .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        if let Some(i) = this.tab_index(id) {
                                            this.new_group_from_tab(i, window, cx)
                                        }
                                    })),
                            )
                            .when(others > 0, |d| {
                                let on = self.tab_menu_sub;
                                d.child(
                                    row("tm-group", "group", "Add to group", String::new())
                                        .when(on, |d| d.bg(t.hover))
                                        .child(ui::icon("chev", 13., t.faint))
                                        .on_hover(cx.listener(|this, h: &bool, _, cx| {
                                            if *h && !this.tab_menu_sub {
                                                this.tab_menu_sub = true;
                                                cx.notify();
                                            }
                                        }))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.tab_menu_sub = !this.tab_menu_sub;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(own.is_some(), |d| {
                                d.child(
                                    row("tm-ungroup", "ungroup", "Remove from group", String::new())
                                        .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            if let Some(i) = this.tab_index(id) {
                                                this.remove_tab_from_group(i, cx)
                                            }
                                        })),
                                )
                            })
                            .child(div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule))
                        })
                        .child(
                            row("tm-win", "popout", "Move to a new window", String::new())
                                .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(i) = this.tab_index(id) {
                                        this.move_tab(i, Place::Window, cx)
                                    }
                                })),
                        )
                        .child(
                            row("tm-float", "window", "Show as a floating sheet", String::new())
                                .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(i) = this.tab_index(id) {
                                        this.move_tab(i, Place::Float, cx)
                                    }
                                })),
                        )
                        .child(div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule))
                        .child(
                            row(
                                "tm-close",
                                "x",
                                if local {
                                    "Close tab (ends the shell)"
                                } else if stops {
                                    "Close tab (stops the chat)"
                                } else {
                                    "Close tab (the chat keeps running)"
                                },
                                ui::term_cap("W"),
                            )
                            .on_hover(cx.listener(|this, h: &bool, _, cx| sub_off(this, *h, cx)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.tab_menu = None;
                                if let Some(i) = this.tab_index(id) {
                                    this.close_tab(i, cx);
                                }
                            })),
                        )
                        .child(
                            div()
                                .px(px(10.))
                                .pt(px(6.))
                                .pb(px(4.))
                                .text_size(crate::ui::font(12.))
                                .line_height(relative(1.4))
                                .text_color(t.faint)
                                .child("Tip: drag a tab down out of the tab row to open it in a window."),
                        ),
                )
                .children(sub)
                .into_any_element(),
        )
    }

    /// The floating sheet: a terminal over the board, with a header that says where else it can go.
    pub fn float_layer(&self, c: &Ctx, w: f32, h: f32) -> Option<AnyElement> {
        let tab = self.float.clone()?;
        let t = c.t;
        let cx = c.cx;
        let (title, label) = {
            let tb = tab.read(cx);
            (sb_core::names::split(&tb.title).0, tb.label.clone())
        };
        let fw = (w * 0.78).clamp(560., 1180.);
        let fh = (h * 0.74).clamp(360., 820.);
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(t.scrim)
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_float(cx)))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("float-term")
                        .w(px(fw))
                        .h(px(fh))
                        .rounded(px(ui::R_SHEET))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.panel)
                        .shadow(t.drop())
                        .overflow_hidden()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex_none()
                                .h(crate::ui::font(44.))
                                .pl(px(16.))
                                .pr(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .border_b_1()
                                .border_color(t.line)
                                .child(ui::icon("term", 15., t.dim))
                                .child(
                                    ui::wrap(title)
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(crate::ui::font(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink),
                                )
                                .child(div().text_size(crate::ui::font(13.)).text_color(t.faint).child(label))
                                .child(div().w(px(8.)))
                                .child(
                                    ui::ghost(&t, "fl-tab", Some("Make it a tab"), Some("tab"))
                                        .h(crate::ui::font(28.))
                                        .px(px(9.))
                                        .text_size(crate::ui::font(12.5))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.float_to_tab(cx))),
                                )
                                .child(
                                    ui::ghost(&t, "fl-win", Some("Open in a window"), Some("popout"))
                                        .h(crate::ui::font(28.))
                                        .px(px(9.))
                                        .text_size(crate::ui::font(12.5))
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.float_to_window(cx))),
                                )
                                .child(
                                    ui::icon_btn(&t, "fl-close", "x", 28.)
                                        .aria_label("Close floating terminal")
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_float(cx))),
                                ),
                        )
                        .child(div().flex_1().min_h_0().flex().flex_col().child(tab)),
                )
                .into_any_element(),
        )
    }

    /// The three places, as rows for a menu (the right-click menu and the inspector use them).
    pub fn place_rows(&self, c: &Ctx, key: &str, prefix: &str) -> Vec<AnyElement> {
        let t = c.t;
        [Place::Tab, Place::Window, Place::Float]
            .into_iter()
            .map(|p| {
                let k = key.to_string();
                let hover = t.hover;
                ui::focusable(div().id(SharedString::from(format!("{prefix}-{p:?}"))), &t)
                    .role(gpui::Role::Button)
                    .aria_label(p.title().to_string())
                    .h(crate::ui::font(30.))
                    .px(px(8.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_size(crate::ui::font(13.))
                    .text_color(t.ink)
                    .child(ui::icon(p.icon(), 15., t.dim))
                    .child(div().flex_1().child(p.title()))
                    .child(ui::kbd(&t, &p.keys()))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.open_terminal_in(k.clone(), p, cx)))
                    .into_any_element()
            })
            .collect()
    }
}

/// Another row of the tab menu under the pointer: the "Add to group" list closes.
fn sub_off(this: &mut BoardView, hovered: bool, cx: &mut Context<BoardView>) {
    if hovered && this.tab_menu_sub {
        this.tab_menu_sub = false;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};

    fn board(cx: &mut TestAppContext) -> WindowHandle<BoardView> {
        cx.update(crate::state::init_for_test);
        cx.add_window(|window, cx| BoardView::new(None, window, cx))
    }

    /// A tab for the chat `key`, or a terminal running `busy`.
    fn tab(key: &str, busy: Option<&str>, cx: &mut App) -> Entity<TermTab> {
        cx.new(|cx| {
            let start =
                Start::Job { id: "j".into(), machine: "studio".into(), label: "Studio".into(), title: "One".into() };
            let mut t = TermTab::new(start, cx);
            t.key = Some(key.into());
            t.test_busy = busy.map(str::to_string);
            t
        })
    }

    fn follows(tab: &Entity<TermTab>, job: &str, cx: &mut TestAppContext) -> bool {
        tab.read_with(cx, |t, _| t.follows_job(job))
    }

    #[gpui::test]
    fn the_sheet_asks_before_it_ends_a_program(cx: &mut TestAppContext) {
        let w = board(cx);
        w.update(cx, |v, _, cx| {
            let build = tab("", Some("cargo"), cx);
            v.place(build.clone(), Place::Float, cx);
            v.close_float(cx);
            assert!(v.confirm.is_some() && v.float.is_some());
            v.confirm_no(cx);
            assert!(v.confirm.is_none() && v.float.is_some(), "Cancel leaves it");

            // another terminal in the sheet: the build goes on as a tab
            let idle = tab("", None, cx);
            v.place(idle.clone(), Place::Float, cx);
            assert!(v.confirm.is_none());
            assert_eq!((v.float.as_ref(), v.tabs.clone()), (Some(&idle), vec![build.clone()]));

            // nothing runs in this one
            v.close_float(cx);
            assert!(v.confirm.is_none() && v.float.is_none());

            v.tabs.clear();
            v.place(build, Place::Float, cx);
            v.close_float(cx);
            v.confirm_ok(cx);
            assert!(v.confirm.is_none() && v.float.is_none(), "Close ends it");
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_terminals_own_window_asks_before_it_ends_a_program(cx: &mut TestAppContext) {
        let w = board(cx);
        let own =
            |cx: &TestAppContext| cx.windows().into_iter().filter(|w| w.downcast::<TermWindow>().is_some()).count();
        let build = cx.update(|cx| tab("", Some("cargo"), cx));
        cx.update(|cx| TermWindow::open(build.clone(), cx));
        let tw = cx.windows().into_iter().find(|w| w.downcast::<TermWindow>().is_some()).unwrap();
        assert!(!VisualTestContext::from_window(tw, cx).simulate_close(), "its close button asks");
        w.update(cx, |v, _, cx| {
            assert!(v.confirm.is_some());
            v.confirm_no(cx);
        })
        .unwrap();
        // the button drawn on Linux, and Cmd+W, go the same way
        cx.update(|cx| crate::view::request_close(tw, cx));
        assert_eq!(own(cx), 1);
        w.update(cx, |v, _, cx| v.confirm_ok(cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(own(cx), 0, "Close ends it");

        let idle = cx.update(|cx| tab("", None, cx));
        cx.update(|cx| TermWindow::open(idle, cx));
        let tw = cx.windows().into_iter().find(|w| w.downcast::<TermWindow>().is_some()).unwrap();
        assert!(VisualTestContext::from_window(tw, cx).simulate_close(), "nothing runs: no question");
    }

    #[gpui::test]
    fn start_fresh_and_relaunch_reach_the_sheet_and_a_window(cx: &mut TestAppContext) {
        let w = board(cx);
        let (sheet, own) = cx.update(|cx| (tab("studio:a", None, cx), tab("studio:b", None, cx)));
        w.update(cx, |v, _, cx| {
            v.place(sheet.clone(), Place::Float, cx);
            v.place(own.clone(), Place::Window, cx);
        })
        .unwrap();
        let app = cx.update(|cx| crate::state::app(cx));
        app.update(cx, |_, cx| {
            cx.emit(crate::state::AppEvent::FreshHere { key: "studio:a".into(), job: "fresh".into() });
            cx.emit(crate::state::AppEvent::RelaunchStarted { key: "studio:b".into(), job: "again".into() });
        });
        cx.run_until_parked();
        assert!(follows(&sheet, "fresh", cx));
        assert!(follows(&own, "again", cx));
    }

    #[gpui::test]
    fn a_window_follows_its_chat_after_clear(cx: &mut TestAppContext) {
        board(cx);
        let own = cx.update(|cx| tab("studio:old", None, cx));
        own.update(cx, |t, _| {
            t.bg = Some("bg1".into());
            t.phase = crate::term::Phase::Open;
        });
        cx.update(|cx| TermWindow::open(own.clone(), cx));
        let app = cx.update(|cx| crate::state::app(cx));
        app.update(cx, |s, cx| {
            let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
                "sessions": [{"sid": "new", "title": "Two", "bg_id": "bg1", "active": 1791782300}]}]});
            s.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            cx.notify();
        });
        cx.run_until_parked();
        own.read_with(cx, |t, _| assert_eq!((t.key.as_deref(), t.title.as_str()), (Some("studio:new"), "Two")));
        let tw = cx.windows().into_iter().find_map(|w| w.downcast::<TermWindow>()).unwrap();
        tw.update(cx, |v, _, cx| {
            assert_eq!(v.title, "Two, Studio");
            assert_eq!(v.voice.read(cx).target.borrow().as_deref(), Some("studio:new"));
        })
        .unwrap();
    }
}
