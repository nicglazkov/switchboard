//! One window: the Swimlanes board (machines top to bottom, states left to right), the inspector, the title and
//! status bars, and the overlays (palette, sheets, popover, confirm, toasts and job progress).
//! A torn-off lane is the same view with `solo` set to one machine.

use crate::ui::ControlName;
use std::collections::{HashMap, HashSet};

use gpui::{
    AnimationExt, AnyElement, App, AppContext, ClickEvent, Context, Decorations, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, actions, div, point, prelude::*, px,
    relative, size,
};
use gpui_base::input::{InputEvent, InputState};
use sb_core::actions::{self as acts, ActionId, Confirm};
use sb_core::board::{self, Board, Column};
use sb_core::fmt;

use crate::archive::ArcTab;
use crate::harbor::Steer;
use crate::link::{LinkEvent, LinkSheet};
use crate::setupscene::{NEARER, STEER};
use crate::sheet::{NewSheet, SheetEvent};
use crate::state::{AppEvent, AppState};
use crate::term::{Start, TermEvent, TermTab};
use crate::theme::{Mode, NUM, Theme, UI};
use crate::ui::{self, MAC};

actions!(
    switchboard,
    [
        Next,
        Prev,
        Left,
        Right,
        Activate,
        CardMenu,
        Fresh,
        Resume,
        Continue,
        QuickChat,
        QuickPaste,
        NewSession,
        TogglePalette,
        Escape,
        StartNew,
        PalNext,
        PalPrev,
        Quit,
        CloseWindow,
        CloseTab,
        ChatPalette,
        NewTerminal,
        Browse,
        OpenWindow,
        OpenFloat,
        ToggleTheme,
        Settings,
        About,
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        Tab5,
        Tab6,
        Tab7,
        Tab8,
        Tab9,
        FocusNext,
        FocusPrev,
        ToggleHarbor,
        SwitchModel,
        WhatForMe,
        ToggleVoice,
        ToFirst,
        ToLast,
        TurnLeft,
        TurnRight,
        TurnUp,
        TurnDown,
        PanLeft,
        PanRight,
        PanUp,
        PanDown,
        ZoomIn,
        ZoomOut,
        ResetView
    ]
);

pub fn bind_keys(cx: &mut App) {
    let b = Some("Board");
    // Arrows and Tab only while the board has the keys: it adds "keys" to its context then (nav_keys_ok).
    let k = Some("Board && keys");
    // Single letters only while nothing in the window could be typing: "letters" (letter_keys_ok).
    let l = Some("Board && letters");
    // The harbor's keys: like the letters, only while nothing could be typing.
    let s = Some("Board && harbor");
    let hb = Some("HarborBox > Input");
    let sw = Some("ModelSwitch");
    let (fy, fl) = (Some("ForYou"), Some("ForYouLine"));
    cx.bind_keys([
        // Before the plain "n": the Mac's File menu shows an action's first binding beside it.
        KeyBinding::new("secondary-shift-j", QuickChat, b),
        KeyBinding::new("secondary-n", NewSession, b),
        KeyBinding::new("j", Next, l),
        KeyBinding::new("down", Next, k),
        KeyBinding::new("k", Prev, l),
        KeyBinding::new("up", Prev, k),
        KeyBinding::new("h", Left, l),
        KeyBinding::new("left", Left, k),
        KeyBinding::new("l", Right, l),
        KeyBinding::new("right", Right, k),
        KeyBinding::new("enter", Activate, b),
        KeyBinding::new("shift-f10", CardMenu, Some("BoardCard")),
        KeyBinding::new("ctrl-f6", FocusNext, Some("TermWindow")),
        KeyBinding::new("ctrl-shift-f6", FocusPrev, Some("TermWindow")),
        KeyBinding::new("ctrl-f6", FocusNext, b),
        KeyBinding::new("ctrl-shift-f6", FocusPrev, b),
        // Tab walks the buttons; the focus ring shows only once the keyboard is in use (ui::focusable).
        KeyBinding::new("tab", FocusNext, Some("Board && confirming")),
        KeyBinding::new("shift-tab", FocusPrev, Some("Board && confirming")),
        KeyBinding::new("tab", FocusNext, Some("Board && cardMenu")),
        KeyBinding::new("shift-tab", FocusPrev, Some("Board && cardMenu")),
        KeyBinding::new("tab", FocusNext, k),
        KeyBinding::new("shift-tab", FocusPrev, k),
        KeyBinding::new("escape", Escape, Some("DetachedDetails")),
        KeyBinding::new("secondary-w", CloseTab, Some("DetachedDetails")),
        KeyBinding::new("tab", FocusNext, Some("DetachedDetails")),
        KeyBinding::new("shift-tab", FocusPrev, Some("DetachedDetails")),
        KeyBinding::new("escape", Escape, Some("Settings")),
        KeyBinding::new("tab", FocusNext, Some("Settings")),
        KeyBinding::new("shift-tab", FocusPrev, Some("Settings")),
        KeyBinding::new("shift-enter", OpenWindow, k),
        KeyBinding::new("alt-enter", OpenFloat, k),
        KeyBinding::new("secondary-shift-l", ToggleTheme, None),
        KeyBinding::new("secondary-,", Settings, None),
        KeyBinding::new("f", Fresh, l),
        KeyBinding::new("r", Resume, l),
        KeyBinding::new("c", Continue, l),
        KeyBinding::new("n", NewSession, l),
        KeyBinding::new("secondary-k", TogglePalette, b),
        KeyBinding::new("escape", Escape, b),
        KeyBinding::new("secondary-enter", StartNew, b),
        KeyBinding::new("secondary-enter", StartNew, Some("NewSheet > Input")),
        // Include the sheet's controls in both directions. Keep Tab in a raw terminal.
        KeyBinding::new("escape", Escape, Some("NewSheet")),
        KeyBinding::new("tab", FocusNext, Some("NewSheet")),
        KeyBinding::new("shift-tab", FocusPrev, Some("NewSheet")),
        KeyBinding::new("tab", FocusNext, Some("ChatPage")),
        KeyBinding::new("shift-tab", FocusPrev, Some("ChatPage")),
        KeyBinding::new("tab", FocusNext, Some("NewSheet > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("NewSheet > Input")),
        KeyBinding::new("tab", FocusNext, Some("ChatPage > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("ChatPage > Input")),
        // The palette's arrows win over the text field's own up and down.
        KeyBinding::new("up", PalPrev, Some("LinkSheet > Input")),
        KeyBinding::new("down", PalNext, Some("LinkSheet > Input")),
        KeyBinding::new("tab", PalNext, Some("Palette > Input")),
        KeyBinding::new("shift-tab", PalPrev, Some("Palette > Input")),
        KeyBinding::new("up", PalPrev, Some("Palette > Input")),
        KeyBinding::new("down", PalNext, Some("Palette > Input")),
        // The same in the list of sub-chats: the arrows walk it while the search has the keyboard.
        KeyBinding::new("up", Prev, Some("SubList > Input")),
        KeyBinding::new("down", Next, Some("SubList > Input")),
        KeyBinding::new("tab", FocusNext, Some("SubList > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("SubList > Input")),
        KeyBinding::new("ctrl-p", PalPrev, Some("Palette > Input")),
        KeyBinding::new("ctrl-n", PalNext, Some("Palette > Input")),
        KeyBinding::new("secondary-q", Quit, None),
        // Tabs: Cmd/Ctrl+W closes the terminal tab (detaches), or the window on the board (pressed twice while
        // terminal tabs are open); Cmd+T opens a shell on this computer and Cmd+O finds a chat to open; Cmd/Ctrl+1
        // is the board, 2 to 8 the terminal tabs in sight in order, 9 the last one.
        KeyBinding::new("secondary-w", CloseTab, b),
        // A terminal in a window of its own: Cmd/Ctrl+W closes that window (place.rs).
        KeyBinding::new("secondary-w", CloseTab, Some("TermWindow")),
        KeyBinding::new("secondary-t", NewTerminal, b),
        KeyBinding::new("secondary-o", ChatPalette, b),
        KeyBinding::new("secondary-b", Browse, b),
        KeyBinding::new("secondary-shift-h", ToggleHarbor, b),
        KeyBinding::new("secondary-shift-m", SwitchModel, b),
        KeyBinding::new("left", TurnLeft, s),
        KeyBinding::new("right", TurnRight, s),
        KeyBinding::new("up", TurnUp, s),
        KeyBinding::new("down", TurnDown, s),
        KeyBinding::new("shift-left", PanLeft, s),
        KeyBinding::new("shift-right", PanRight, s),
        KeyBinding::new("shift-up", PanUp, s),
        KeyBinding::new("shift-down", PanDown, s),
        KeyBinding::new("=", ZoomIn, s),
        KeyBinding::new("+", ZoomIn, s),
        KeyBinding::new("-", ZoomOut, s),
        KeyBinding::new("0", ResetView, s),
        KeyBinding::new("n", NewSession, s),
        KeyBinding::new("tab", FocusNext, s),
        KeyBinding::new("shift-tab", FocusPrev, s),
        // The harbor's box: Enter starts, Shift+Enter is a new line.
        KeyBinding::new("secondary-v", QuickPaste, hb),
        KeyBinding::new("enter", StartNew, hb),
        KeyBinding::new("secondary-enter", StartNew, hb),
        KeyBinding::new("tab", FocusNext, Some("HarborBox")),
        KeyBinding::new("shift-tab", FocusPrev, Some("HarborBox")),
        KeyBinding::new("tab", FocusNext, Some("TalkPanel")),
        KeyBinding::new("shift-tab", FocusPrev, Some("TalkPanel")),
        KeyBinding::new("tab", FocusNext, Some("CopyChoice")),
        KeyBinding::new("shift-tab", FocusPrev, Some("CopyChoice")),
        KeyBinding::new("tab", FocusNext, hb),
        KeyBinding::new("shift-tab", FocusPrev, hb),
        // The panel at a chat's top right: arrows walk it, Enter presses, Escape goes one page back.
        KeyBinding::new("down", Next, sw),
        KeyBinding::new("up", Prev, sw),
        KeyBinding::new("tab", FocusNext, sw),
        KeyBinding::new("shift-tab", FocusPrev, sw),
        KeyBinding::new("enter", gpui::NoAction, sw),
        KeyBinding::new("tab", FocusNext, Some("ModelSwitch > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("ModelSwitch > Input")),
        KeyBinding::new("secondary-enter", StartNew, Some("ModelSwitch > Input")),
        KeyBinding::new("f6", ToggleVoice, Some("voice6")),
        KeyBinding::new("f7", ToggleVoice, Some("voice7")),
        KeyBinding::new("f8", ToggleVoice, Some("voice8")),
        // What the agents need from you: a chat's list, or every chat's on the board.
        KeyBinding::new("secondary-shift-y", WhatForMe, b),
        KeyBinding::new("secondary-shift-y", WhatForMe, Some("TermWindow")),
        KeyBinding::new("down", Next, fy),
        KeyBinding::new("up", Prev, fy),
        KeyBinding::new("home", ToFirst, fy),
        KeyBinding::new("end", ToLast, fy),
        KeyBinding::new("tab", FocusNext, fy),
        KeyBinding::new("shift-tab", FocusPrev, fy),
        KeyBinding::new("enter", gpui::NoAction, fy),
        KeyBinding::new("down", Next, Some("ForYou > Input")),
        KeyBinding::new("up", Prev, Some("ForYou > Input")),
        KeyBinding::new("tab", FocusNext, Some("ForYou > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("ForYou > Input")),
        KeyBinding::new("tab", FocusNext, Some("WaitList")),
        KeyBinding::new("shift-tab", FocusPrev, Some("WaitList")),
        KeyBinding::new("down", FocusNext, Some("WaitList")),
        KeyBinding::new("up", FocusPrev, Some("WaitList")),
        KeyBinding::new("enter", gpui::NoAction, Some("WaitList")),
        KeyBinding::new("tab", FocusNext, Some("WaitList > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("WaitList > Input")),
        KeyBinding::new("tab", FocusNext, fl),
        KeyBinding::new("shift-tab", FocusPrev, fl),
        KeyBinding::new("enter", gpui::NoAction, fl),
        KeyBinding::new("tab", FocusNext, Some("ForYouLine > Input")),
        KeyBinding::new("shift-tab", FocusPrev, Some("ForYouLine > Input")),
        KeyBinding::new("secondary-1", Tab1, b),
        KeyBinding::new("secondary-2", Tab2, b),
        KeyBinding::new("secondary-3", Tab3, b),
        KeyBinding::new("secondary-4", Tab4, b),
        KeyBinding::new("secondary-5", Tab5, b),
        KeyBinding::new("secondary-6", Tab6, b),
        KeyBinding::new("secondary-7", Tab7, b),
        KeyBinding::new("secondary-8", Tab8, b),
        KeyBinding::new("secondary-9", Tab9, b),
    ]);
    if !MAC {
        // In a terminal, Ctrl+W, T, O, B, K, N and Q belong to the program (a shell deletes a word with Ctrl+W): the
        // app takes them with Shift there, like the Windows and Linux terminals do.
        // The Shift forms work on the board too, so one habit covers both.
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-w", CloseTab, b),
            KeyBinding::new("ctrl-shift-w", CloseTab, Some("TermWindow")),
            KeyBinding::new("ctrl-shift-w", CloseTab, Some("DetachedDetails")),
            KeyBinding::new("ctrl-shift-t", NewTerminal, b),
            KeyBinding::new("ctrl-shift-o", ChatPalette, b),
            KeyBinding::new("ctrl-shift-b", Browse, b),
            KeyBinding::new("ctrl-shift-k", TogglePalette, b),
            KeyBinding::new("ctrl-shift-n", NewSession, b),
            KeyBinding::new("ctrl-shift-q", Quit, None),
        ]);
    }
    crate::files::bind_keys(cx);
    // Last, so the terminal's own keys win over the board's.
    crate::term::bind_keys(cx);
    crate::find::bind_keys(cx);
    crate::changes_view::bind_keys(cx);
    // Once the key or the menu row is done with its window: the board window may have a question first.
    cx.on_action(|_: &Quit, cx: &mut App| cx.defer(request_quit));
    cx.on_action(|_: &Settings, cx: &mut App| crate::settings::open(cx));
    cx.on_action(|_: &About, cx: &mut App| crate::about::open(cx));
}

/// Quit, from its keys or a menu: the board window asks first while a local terminal runs a program.
pub fn request_quit(cx: &mut App) {
    for w in cx.windows() {
        let Some(board) = w.downcast::<BoardView>() else { continue };
        if board.update(cx, |v, window, cx| v.solo.is_none() && v.ask_before_quit(window, cx)).unwrap_or(false) {
            return;
        }
    }
    cx.quit();
}

/// A window's own close button where the app draws it (Linux): as the system's button, the board window asks first
/// while a local terminal runs a program. Call it once the click is done with its window (deferred).
pub fn request_close(w: gpui::AnyWindowHandle, cx: &mut App) {
    if let Some(board) = w.downcast::<BoardView>()
        && board.update(cx, |v, window, cx| v.solo.is_none() && v.close_board(window, cx)).unwrap_or(false)
    {
        return;
    }
    if let Some(own) = w.downcast::<crate::place::TermWindow>()
        && own.update(cx, |v, _, cx| v.ask_before_close(cx)).unwrap_or(false)
    {
        return;
    }
    let _ = w.update(cx, |_, window, _| window.remove_window());
}

/// A terminal's own window is about to close: while a program runs in it, the board window comes forward and asks
/// first, and this says true.
pub fn ask_close_window(tab: &Entity<TermTab>, cx: &mut App) -> bool {
    let Some(what) = tab.read(cx).busy() else { return false };
    cx.windows().into_iter().filter_map(|w| w.downcast::<BoardView>()).any(|board| {
        board
            .update(cx, |v, window, cx| {
                if v.solo.is_some() {
                    return false;
                }
                v.ask_close(tab.clone(), &what, "window", cx);
                window.activate_window();
                true
            })
            .unwrap_or(false)
    })
}

/// Restart to update, once the new version is ready: the board window asks first while a local terminal runs a
/// program, as it does before quitting. Cancel leaves the version to install on quit.
pub fn request_restart(cx: &mut App) {
    for w in cx.windows() {
        let Some(board) = w.downcast::<BoardView>() else { continue };
        if board
            .update(cx, |v, window, cx| v.solo.is_none() && v.ask_before_leaving(Leave::Restart, window, cx))
            .unwrap_or(false)
        {
            return;
        }
    }
    crate::state::app(cx).update(cx, |s, cx| s.restart_now(cx));
}

/// Opens the board window, or a lane on its own (`solo`).
pub fn open_window(solo: Option<String>, cx: &mut App) -> Option<gpui::WindowId> {
    let main = solo.is_none();
    let (w, h) = match std::env::var("SB_SIZE")
        .ok()
        .and_then(|v| v.split_once('x').map(|(a, b)| (a.parse::<f32>(), b.parse::<f32>())))
    {
        Some((Ok(w), Ok(h))) if main => (w, h),
        _ if main => (1440., 900.),
        _ => (560., 760.),
    };
    let label = solo.as_ref().map(|m| crate::state::app(cx).read(cx).snap.label_of(m).unwrap_or_else(|| m.clone()));
    let title = match &label {
        Some(l) => format!("{l} lane, Switchboard"),
        None => "Switchboard".to_string(),
    };
    let centered = gpui::Bounds::centered(None, size(px(w), px(h)), cx);
    // The board reopens where it was left, at its last size, unless SB_SIZE asks for one (shots) or that spot is
    // no longer on any screen (a display was unplugged).
    let saved =
        (main && std::env::var("SB_SIZE").is_err()).then(|| crate::state::app(cx).read(cx).settings.window).flatten();
    let window_bounds = match saved {
        Some(s) if s.w >= 900. && s.h >= 600. => {
            let b = gpui::Bounds::new(point(px(s.x), px(s.y)), size(px(s.w), px(s.h)));
            if cx.displays().iter().any(|d| d.bounds().intersects(&b)) {
                if s.maximized { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) }
            } else {
                WindowBounds::Windowed(gpui::Bounds::centered(None, b.size, cx))
            }
        }
        _ => WindowBounds::Windowed(centered),
    };
    let opts = WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: MAC || cfg!(target_os = "windows"),
            traffic_light_position: MAC.then(|| point(px(16.), px(12.))),
        }),
        app_owns_titlebar_drag: MAC,
        window_min_size: Some(if main { size(px(900.), px(600.)) } else { size(px(420.), px(420.)) }),
        app_id: Some("switchboard".into()),
        window_background: WindowBackgroundAppearance::Opaque,
        window_decorations: Some(WindowDecorations::Server),
        ..Default::default()
    };
    match cx.open_window(opts, move |window, cx| cx.new(|cx| BoardView::new(solo, window, cx))) {
        Ok(h) => Some(h.window_id()),
        Err(e) => {
            log::error!("could not open a window: {e:#}");
            None
        }
    }
}

pub enum Overlay {
    None,
    Palette,
    New(Entity<NewSheet>),
    Archive {
        tab: ArcTab,
        key: Option<String>,
    },
    /// "This continues...": pick the older chat the selected one carries on from.
    Link(Entity<LinkSheet>),
    Master(Entity<crate::master::Page>),
    /// Prepare a computer for a project (#226).
    Prep(Entity<crate::prep::PrepModal>),
}

impl Overlay {
    pub fn is_none(&self) -> bool {
        matches!(self, Overlay::None)
    }
}

/// What the first tab shows: the board, or History (everything older).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Main {
    Board,
    History,
}

/// What a confirm about no one chat is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leave {
    Quit,
    /// Restart into the update that is ready.
    Restart,
    /// Close this tab group's tabs.
    Group(String),
    /// Close setup, with switches that weren't saved.
    Setup(Go),
    /// Quit, or restart into an update, while setup's installer runs. OK stays; the other button leaves once the
    /// installer has ended, or `now`, when that was already chosen.
    Install {
        restart: bool,
        now: bool,
    },
}

/// What shows once setup is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    Board,
    Tab(gpui::EntityId),
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Question {
    Confirm,
    Busy,
    Trust,
    Move,
}

pub struct BoardView {
    pub expanded_cold: std::collections::HashSet<String>,
    pub app: Entity<AppState>,
    pub main: Main,
    /// Machines whose "Sent by Claude" line is open. Shut on every start: the line is there to stay out of the way.
    pub sent_open: HashSet<String>,
    /// The list of one chat's sub-chats, beside the board (sublist.rs), its search and its scroll. `sub_fresh`: it
    /// just opened, so the search is emptied and gets the keyboard at the next frame.
    pub sub_list: Option<crate::sublist::SubList>,
    pub sub_find: Entity<InputState>,
    pub(crate) sub_from: Option<FocusHandle>,
    pub sub_scroll: gpui::UniformListScrollHandle,
    pub sub_fresh: bool,
    /// The two-step stop armed now.
    pub stop_armed: Option<crate::stop::Armed>,
    /// The header's "+" menu (from the chevron beside "+": with the local shells first), and the update popover.
    pub add_open: bool,
    pub add_terms: bool,
    /// The tab list under its button at the end of the tab row.
    pub tabs_open: bool,
    /// Windows and Linux: the app menu (the Mac's menu bar) is open.
    pub app_menu_open: bool,
    pub update_open: bool,
    /// A terminal tab's own menu: which tab (found again on each use, as tabs before it may close), and where.
    pub tab_menu: Option<(gpui::EntityId, gpui::Point<gpui::Pixels>)>,
    /// The flags drawer: the chat it is for, and its pending changes.
    pub flags: Option<crate::flagsui::Drawer>,
    /// History: its search box, filters and scroll.
    pub hist: crate::history::Hist,
    /// A terminal shown as a floating sheet over the board (focus it on the next frame).
    pub float: Option<Entity<TermTab>>,
    pub focus_float: bool,
    /// Since when a question has the keyboard that a terminal had (see `question_keys`).
    pub(crate) asked_over: Option<std::time::Instant>,
    /// What had it then: the terminal, or something in one of its panels.
    asked_from: Option<FocusHandle>,
    /// A question took the keyboard and has to give it back.
    asked: Option<Question>,
    question_options: std::cell::RefCell<Vec<FocusHandle>>,
    option_count: std::cell::Cell<usize>,
    sheet_from: Option<FocusHandle>,
    question_focus: FocusHandle,
    pub solo: Option<String>,
    pub focus: FocusHandle,
    confirm_buttons: [FocusHandle; 2],
    pub sel: Option<String>,
    /// When the selection was last changed by hand: a job that began before then leaves it alone when it finishes.
    pub sel_at: f64,
    /// A text field somewhere in this window has the keyboard, as of the last frame drawn (single letters type
    /// there), and what had the focus then.
    field_focus: bool,
    pub focus_seen: Option<gpui::WeakFocusHandle>,
    /// Setup was open when the window was drawn last.
    pub setup_seen: bool,
    /// This window has drawn a frame: only then is there a frame to ask about the keyboard's place in it.
    drawn_once: bool,
    /// The details popped out into their own window (detached.rs), which follows the selection; None = the sheet.
    pub detached: Option<gpui::AnyWindowHandle>,
    pub overlay: Overlay,
    /// The Week chip's usage panel is open; the bar under the pointer there (a day of this week, or a past week).
    pub plan_open: bool,
    /// Bumped each time the usage panel opens, so its meters fill in again.
    pub plan_epoch: u64,
    /// A terminal tab dragged along the tab row: (the tab, the gap it would drop into).
    pub tab_drop: Option<(usize, usize)>,
    /// The terminal tab under the pointer: the dividers on both sides of it hide, as in Chrome.
    pub tab_hover: Option<usize>,
    /// The tab row is crowded (tabs down to their dots): the header's "Updated ..." line gives its room to the tabs.
    pub tabs_crowded: std::cell::Cell<bool>,
    /// How wide each terminal tab drew last frame: they narrow on a crowded row before it scrolls (chrome.rs).
    pub tab_w: std::cell::Cell<f32>,
    /// The tab row's sideways scroll (many tabs on a narrow window), and the tab last scrolled into sight.
    pub tab_scroll: ScrollHandle,
    pub tab_scrolled: std::cell::Cell<(usize, usize, i32)>,
    pub tab_scroll_pending: std::cell::Cell<bool>,
    /// The tab row's width last frame; a change draws one more frame so the tab that shows is brought into sight.
    tab_row_w: f32,
    /// The tab row's arrows: where a move under way is headed, that move (a newer one cancels it), and the press
    /// being held (released or newer, it stops repeating).
    pub tab_glide_to: Option<f32>,
    pub tab_glide: u64,
    pub tab_held: u64,
    /// Tab groups (tabgroups.rs): a chip's menu (which group, where), the group whose name is being typed on its
    /// chip and that field, the tab menu's "Add to group" list, the group a dragged tab would join, and a dragged
    /// chip's group with the place among the groups it would move to.
    pub group_menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    pub group_edit: Option<String>,
    pub group_name: Entity<InputState>,
    /// A chat being renamed (rename.rs): which one and where its field shows, and that field. Picked from somewhere
    /// without a window (the right-click menu), it opens on the next frame.
    pub chat_edit: Option<crate::rename::ChatEdit>,
    pub chat_name: Entity<InputState>,
    /// The empty board's address field (firstrun.rs), and why the last address typed there was not taken.
    pub server_field: Entity<InputState>,
    pub server_err: Option<String>,
    /// Joining a home with a code (firstrun.rs `join_screen`): where it is, its field, whether it was asked for from
    /// "Can't reach Switchboard", and whether Advanced is open.
    pub join: sb_core::keys::Join,
    pub join_field: Entity<InputState>,
    /// The home computer's address, asked for when a link names no relay.
    pub join_addr: Entity<InputState>,
    pub join_view: bool,
    pub adv_open: bool,
    /// Screenshots: the join screen shows whatever the node says, and Join sends nothing.
    pub join_shot: bool,
    /// The join screen showed on the last frame, so its field takes the keyboard once, when it arrives.
    pub join_seen: bool,
    /// The empty board's search for a server (firstrun.rs): what it found, whether the unreachable screen shows it
    /// instead of the saved address, whether the address field is open under "Type an address", and the server being
    /// connected to.
    pub find: sb_core::firstrun::Search,
    /// What looks for servers, so tests can put their own in its place.
    pub(crate) finder: crate::firstrun::Finder,
    pub find_view: bool,
    pub type_open: bool,
    pub joining: Option<sb_core::firstrun::Found>,
    /// `shots`: the empty board shows a fixed search state and nothing is searched.
    pub find_shot: bool,
    pub quiet_search: bool,
    /// Setup, in the board's place while it's open (serversetup.rs).
    pub setup: Option<crate::serversetup::Setup>,
    /// The picture over setup and the first run's screens, while one of them shows (setupscene.rs).
    pub picture: Option<Entity<crate::setupscene::Picture>>,
    /// The harbor, the board's other look (harbor.rs).
    pub pier: crate::harbor::Pier,
    pub(crate) pending_rename: Option<String>,
    pub tab_menu_sub: bool,
    pub drop_group: Option<String>,
    pub group_drop: Option<(String, usize)>,
    /// The once-a-second redraw that moves the live state (a warm countdown) along while a terminal tab shows.
    live_ticking: bool,
    offscreen: bool,
    /// The window's width at the last frame: how much room the terminal tabs have.
    pub win_w: f32,
    pub win_h: f32,
    /// "How is this estimated?" under Resume or Start fresh is open.
    pub how_open: bool,
    /// The chat whose Continue choices are showing in the inspector.
    pub cont_open: Option<String>,
    /// The inspector's Attach tool picker: which chat, what is checked, and where it stands.
    pub tools_pick: Option<crate::inspector::ToolsPick>,
    pub menu_focus: FocusHandle,
    /// The chat and screen position for the context menu.
    pub menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    pub confirm: Option<(String, Confirm)>,
    /// The confirm is the fix "Restart with Chrome" (not Start fresh).
    pub confirm_chrome: bool,
    /// The confirm is Start fresh from a terminal's strip: OK starts it there, so the tab follows into the new chat.
    pub confirm_here: bool,
    /// The confirm is closing this local terminal, which still runs a program (not Start fresh).
    pub confirm_close: Option<Entity<TermTab>>,
    /// The confirm is about no chat (its key is empty): quitting while local terminals run programs, or closing a
    /// tab group whose chats would stop.
    pub confirm_leave: Option<Leave>,
    /// Cmd/Ctrl+W on the board with terminal tabs open: when "Press again to close Switchboard" came up.
    close_hint: Option<f64>,
    /// When Esc (or a click beside it) last said "Press Esc again" over a flags drawer with changes not applied.
    pub(crate) flags_hint: Option<f64>,
    /// The details sheet's "Needs you" card: its picks and text fields (askcard.rs), and whether one is typing.
    pub ask: Option<crate::askcard::AskForm>,
    /// The same for a request answered without the terminal (requests.rs).
    pub request: Option<crate::requests::RequestForm>,
    pub voice: Entity<crate::voice::Voice>,
    /// What every chat needs from the person (#652).
    pub foryou: Entity<crate::foryou::ForYou>,
    pub waiting: Entity<crate::waiting::Waiting>,
    pub limit_switch: Entity<crate::limit_switch::LimitSwitch>,
    pub ask_focus: bool,
    /// Chats whose reply from the card is on its way into their terminal: Send waits for it.
    pub ask_sending: std::collections::HashSet<String>,
    /// A chat being restarted with Chrome from its card, until the relaunch starts or asks for its terminal.
    pub chrome_pending: Option<String>,
    /// The note of the action under the pointer.
    pub hint: Option<SharedString>,
    pub pal: Entity<InputState>,
    pub pal_idx: usize,
    pub pal_scroll: gpui::UniformListScrollHandle,
    pub board_scroll: ScrollHandle,
    /// The board's sideways scroll, in a window too narrow for its five columns (lanes.rs).
    pub lanes_x: ScrollHandle,
    /// The details panel, the flags drawer and the notices tray: each wears the shared scrollbar.
    pub ins_scroll: ScrollHandle,
    /// Project notes from other computers for the selected chat (#223, read-only): (chat key, result).
    pub proj_notes_request: u64,
    pub proj_notes: Option<(String, Option<Result<sb_core::project_notes::ApiProjectNotes, String>>)>,
    /// Expanded note keys ("machine:agent:name") in the project notes card.
    pub proj_notes_open: HashSet<String>,
    pub flags_scroll: ScrollHandle,
    pub tray_scroll: ScrollHandle,
    pub usage_scroll: ScrollHandle,
    pub arc_scroll: gpui::UniformListScrollHandle,
    /// The open dropdown on the board (the flags drawer's effort or permissions), if any.
    pub drop: ui::Drop,
    /// Terminal tabs, after the board. `tab` 0 is the board, n is `tabs[n - 1]`.
    pub tabs: Vec<Entity<TermTab>>,
    /// Set while the last launch's tabs reopen, so each one opening does not save a half-built list.
    restoring: bool,
    /// The last launch's tabs are still to reopen. They reopen at once from the saved snapshot when it knows any of
    /// them (a slow or absent server does not leave the window without its tabs), otherwise once live data is in, or
    /// after a few seconds without it.
    restore_due: bool,
    /// Saved tabs the snapshot did not know when they reopened without live data: they stay saved, and open once the
    /// server answers.
    restore_left: Vec<String>,
    /// Tabs reopened on the saved snapshot's word that their chat runs: looked at again once the server answers (a
    /// chat that stopped meanwhile loses its tab, as on a launch with live data).
    restore_check: Vec<String>,
    /// A frame is asked for since then and has not been drawn (None: nothing is waiting), and whether the window was
    /// the active one at its last frame. A window that takes clicks but draws nothing looks frozen; the log says so.
    frame_wanted: Option<std::time::Instant>,
    frame_active: bool,
    frame_late: bool,
    /// Moves and resizes of the window: its frame is saved once it has been still for a moment, or on the way out.
    bounds: Debounce,
    pub tab: usize,
    /// Focus the current tab on the next frame (actions without a window switch tabs).
    pub(crate) focus_tab: bool,
    /// The palette lists only chats, to open in a terminal (Cmd+O).
    pub pal_chats: bool,
    /// "This continues..." was picked where there is no window to build its sheet: the next frame opens it.
    pending_link: Option<String>,
    /// The Notices tray is open (notices.rs).
    pub notices_open: bool,
    /// The tray row whose Ignore asks for its confirm ("all" for Clear all).
    pub ignore_armed: Option<String>,
    shot: Option<String>,
    shot_offline: bool,
    /// Each terminal tab's events (tabs in the row and the floating sheet), dropped when it closes or leaves.
    tab_subs: HashMap<gpui::EntityId, Subscription>,
    /// The New or "This continues..." sheet's events, for the one open now.
    sheet_sub: Option<Subscription>,
    pub(crate) _subs: Vec<Subscription>,
}

impl BoardView {
    pub fn new(solo: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> BoardView {
        if !cfg!(test) {
            crate::acct_ui::ask_desktop(cx);
        }
        let app = crate::state::app(cx);
        let focus = cx.focus_handle();
        let pal = cx.new(|cx| InputState::new(window, cx).placeholder(crate::palette::HINT));
        let sub_find = cx.new(|cx| InputState::new(window, cx).placeholder("Find a sub-chat"));
        let group_name = cx.new(|cx| InputState::new(window, cx).placeholder("Name this group"));
        let chat_name = cx.new(|cx| InputState::new(window, cx).placeholder("Name this chat"));
        let server_field = cx.new(|cx| InputState::new(window, cx).placeholder("192.0.2.10:8130"));
        let join_field = cx.new(|cx| InputState::new(window, cx).placeholder("ABCD-EFGH, or the link"));
        let join_addr = cx.new(|cx| InputState::new(window, cx).placeholder("192.0.2.20:41641"));
        let mut subs = vec![
            cx.observe_in(&app, window, |this, app, window, cx| {
                if this.solo.is_some() {
                    return;
                }
                let a = app.read(cx);
                let now = AppState::now();
                let count = crate::status_item::waiting(a, now).count();
                let title =
                    if count > 0 { format!("({count}) Needs you · Switchboard") } else { "Switchboard".into() };
                crate::status_item::show(a.settings.background_alerts.then_some(count));
                window.set_window_title(&title);
            }),
            cx.observe(&app, |this, app, cx| {
                if this.shot_offline {
                    this.apply_offline_shot(cx);
                }
                if !this.offscreen {
                    this.watch_frames();
                }
                if this.restore_due && app.read(cx).live {
                    this.restore_due = false;
                    this.restore_tabs(cx);
                } else if !(this.restore_left.is_empty() && this.restore_check.is_empty()) && app.read(cx).live {
                    this.restore_late(cx);
                }
                // a chat renamed anywhere: its tab says the new name; after /clear, its key follows the chat
                let mut moved = false;
                for tab in this.tabs.iter().chain(this.float.iter()).cloned().collect::<Vec<_>>() {
                    tab.update(cx, |tb, cx| {
                        let key = tb.sync_key(cx);
                        if tb.sync_title(cx) || key {
                            cx.notify();
                        }
                        moved |= key;
                    });
                }
                if moved {
                    this.remember_tabs(cx);
                }
                this.sub_list_parent(cx);
                this.sub_list_keep(cx);
                // The selected chat left the board (dismissed or gone on its machine): nothing stays selected out
                // of sight, where the next Esc would close it and New would start on its machine.
                let gone = {
                    let s = app.read(cx);
                    this.sel.as_ref().is_some_and(|k| {
                        sel_gone(
                            s.live,
                            s.snap.session(k).is_some(),
                            s.snap.replaced_row(k).is_some(),
                            s.before.contains(k),
                        )
                    })
                };
                if gone && !this.sub_list_lost(cx) {
                    this.sel = None;
                    this.sub_list = None;
                    this.cont_open = None;
                }
                if !this.offscreen {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&app, window, |this, _, ev: &AppEvent, window, cx| match ev {
                AppEvent::Select(key) => {
                    if this.shows_machine_of(key) {
                        this.select(Some(key.clone()), cx);
                        window.activate_window();
                    }
                }
                AppEvent::Subs(key) => {
                    if this.solo.is_none() {
                        this.set_tab(0, cx);
                        this.view_board(cx);
                        this.open_subs(key, false, Default::default(), cx);
                        window.activate_window();
                    }
                }
                AppEvent::Harbor => this.show_harbor(true, window, cx),
                // A job's new chat: nothing comes forward and no typing is cut off. Only a window idle on the
                // board with details already open and untouched since launch follows the new chat.
                AppEvent::JobReady { key, started } => {
                    if this.shows_machine_of(key)
                        && job_selects(this.sel.is_some(), this.idle_on_board(cx), this.sel_at, *started)
                    {
                        let at = this.sel_at;
                        this.select(Some(key.clone()), cx);
                        this.sel_at = at;
                    }
                }
                // Terminal tabs follow their own jobs.
                AppEvent::JobDone { .. } | AppEvent::JobFailed { .. } | AppEvent::Typed(_) => {}
                // From the session browser: the board window opens the terminal tab.
                AppEvent::OpenTerm { key, resume } if this.solo.is_none() => {
                    this.open_terminal(key.clone(), *resume, cx);
                    window.activate_window();
                }
                AppEvent::OpenLimitSwitch { key } if this.solo.is_none() => {
                    let k = key.clone();
                    this.limit_switch.update(cx, |ls, cx| ls.show(k, window, cx));
                    window.activate_window();
                }
                AppEvent::OpenJobTerm { job, machine, label, title } if this.solo.is_none() => {
                    this.open_job_terminal(job.clone(), machine.clone(), label.clone(), title.clone(), cx);
                    window.activate_window();
                }
                AppEvent::NewIn { machine, folder } if this.solo.is_none() => {
                    this.open_new_in(machine.clone(), folder.clone(), window, cx);
                    window.activate_window();
                }
                AppEvent::OpenLogin { ticket, title, account, attempt, far: false } if this.solo.is_none() => {
                    let start = Start::Login {
                        ticket: ticket.clone(),
                        title: title.clone(),
                        account: account.clone(),
                        attempt: *attempt,
                        far: false,
                    };
                    let tab = cx.new(|cx| TermTab::new(start, cx));
                    if this.setup.is_some() {
                        // Beside setup, which goes on when the sign-in is done.
                        this.place(tab, crate::place::Place::Window, cx);
                        return;
                    }
                    this.add_tab(tab, cx);
                    window.activate_window();
                }
                AppEvent::OpenTalk { agent, machine, sid, label, title } if this.solo.is_none() => {
                    let key = format!("{machine}:{sid}");
                    if this.tab_for(&key, cx).is_some() {
                        this.open_terminal(key, false, cx);
                    } else {
                        let (agent, machine, sid) = (*agent, machine.clone(), sid.clone());
                        let start = Start::Talk { agent, machine, sid, label: label.clone(), title: title.clone() };
                        let tab = cx.new(|cx| TermTab::new(start, cx));
                        this.add_tab(tab, cx);
                    }
                    window.activate_window();
                }
                AppEvent::OpenAsleep(c) if this.solo.is_none() => {
                    let key = format!("{}:{}", c.machine, c.sid);
                    if this.tab_for(&key, cx).is_some() || this.app.read(cx).snap.session(&key).is_some() {
                        this.open_terminal(key, true, cx);
                    } else {
                        let tab = cx.new(|cx| TermTab::new(Start::Asleep(c.clone()), cx));
                        this.add_tab(tab, cx);
                    }
                    window.activate_window();
                }
                AppEvent::OpenTerm { .. }
                | AppEvent::OpenLimitSwitch { .. }
                | AppEvent::OpenAsleep(_)
                | AppEvent::OpenTalk { .. }
                | AppEvent::OpenJobTerm { .. }
                | AppEvent::NewIn { .. }
                | AppEvent::OpenLogin { .. } => {}
                AppEvent::Appearance => this.apply_theme(window, cx),
                AppEvent::Flags(k) if this.solo.is_none() => {
                    this.open_flags(k.clone(), cx);
                    window.activate_window();
                }
                AppEvent::Flags(_) => {}
                AppEvent::Setup if this.solo.is_none() => {
                    this.main = Main::Board;
                    if this.app.read(cx).settings.home_removed {
                        this.drop_setup();
                        this.tab = 0;
                        this.join.reset();
                        cx.notify();
                    } else {
                        this.open_setup_again(cx);
                    }
                    window.activate_window();
                }
                AppEvent::Setup => {}
                AppEvent::PasteInto { key, text } if this.solo.is_none() => {
                    this.open_terminal(key.clone(), false, cx);
                    if let Some(tab) =
                        this.tabs.iter().find(|t| t.read(cx).key.as_deref() == Some(key.as_str())).cloned()
                    {
                        let text = text.clone();
                        tab.update(cx, |t, cx| t.paste_when_open(text, cx));
                    }
                    window.activate_window();
                }
                AppEvent::PasteInto { .. } => {}
                // Only the board window asks (a torn-off lane would ask a second time), and it comes forward: the
                // terminal that asked may be in a window of its own.
                AppEvent::AskFresh { key } if this.solo.is_none() => {
                    if let Some(c) = this.app.read(cx).fresh_confirm(key) {
                        this.confirm = Some((key.clone(), c));
                        this.confirm_chrome = false;
                        this.confirm_here = true;
                        this.confirm_close = None;
                        this.confirm_leave = None;
                        // The keyboard leaves the terminal, so Enter and Esc answer the question.
                        this.focus_tab = true;
                        window.activate_window();
                        cx.notify();
                    }
                }
                AppEvent::AskFresh { .. } => {}
                AppEvent::Relaunching { key } => {
                    this.ask_relaunch_news(key, None, cx);
                    this.flags_relaunching(key, cx);
                }
                // Not while it waits for the chat's reply to end: the terminal stays live, and a Cancel leaves it so.
                AppEvent::RelaunchStarted { key, job } | AppEvent::FreshHere { key, job } => {
                    // wherever the chat shows: a tab, the floating sheet, or (once, from the board window) a window
                    let mut tabs: Vec<_> = this.tabs.iter().chain(this.float.iter()).cloned().collect();
                    if this.solo.is_none() {
                        tabs.extend(crate::place::window_tabs(cx));
                    }
                    for tab in tabs {
                        if tab.read(cx).key.as_deref() == Some(key.as_str()) {
                            let j = job.clone();
                            tab.update(cx, |t, cx| t.follow_job(j, cx));
                        }
                    }
                }
                AppEvent::ModelRefused { .. } => {} // handled by the model panel
                AppEvent::RelaunchCmd { key, command, error } => {
                    this.ask_relaunch_news(key, Some((command.clone(), error.clone())), cx);
                    this.flags_need_terminal(key, command.clone(), error.clone(), cx);
                    this.tools_need_terminal(key, command.clone(), error.clone(), cx);
                }
            }),
            cx.subscribe_in(&group_name, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_group_name(cx),
                _ => {}
            }),
            cx.subscribe_in(&server_field, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.connect_server(window, cx),
                InputEvent::Change if this.server_err.is_some() => {
                    this.server_err = None;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&join_field, window, |this, field, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.join_now(cx),
                InputEvent::Change => {
                    // A code takes its shape as it is typed or pasted (7JBE-42SU); a link is left alone. Only with
                    // the caret at the end, so a correction in the middle keeps its place.
                    let shaped = {
                        let f = field.read(cx);
                        let text = f.value();
                        (f.cursor() == text.len()).then(|| sb_core::keys::code_as_typed(&text)).flatten()
                    };
                    if let Some(code) = shaped {
                        field.update(cx, |f, cx| f.set_value(code, window, cx));
                    }
                    // What was said about the last try no longer applies to what is in the field now.
                    if !this.join_shot && this.join.edited() {
                        cx.notify();
                    }
                }
                _ => {}
            }),
            cx.subscribe_in(&join_addr, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.join_now(cx),
                InputEvent::Change if !this.join_shot && this.join.address_edited() => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&chat_name, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.commit_chat_name(true, cx),
                InputEvent::Blur => this.commit_chat_name(false, cx),
                _ => {}
            }),
            cx.subscribe_in(&pal, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    this.pal_idx = 0;
                    this.pal_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&sub_find, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    this.sub_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                    cx.notify();
                }
            }),
            // Back on screen (or in front again): make sure frames are flowing, no corner drag needed.
            crate::wake::watch(window),
            cx.observe_window_visibility(window, |this: &mut BoardView, _, window, cx| {
                this.follow_visibility(window, cx);
            }),
            // In front again: frames flowing. The terminals need no nudge: the hub keeps their screens (Redraw, Cmd+Shift+R,
            // sends one again by hand).
            cx.observe_window_activation(window, |this: &mut BoardView, window, cx| {
                this.follow_visibility(window, cx);
                if !window.is_window_active() {
                    this.voice.update(cx, |voice, cx| voice.close(cx));
                }
                if window.is_window_active() {
                    if !cfg!(test) {
                        crate::acct_ui::ask_desktop(cx);
                    }
                    crate::wake::soon(window, cx);
                    crate::provider_icons::look(cx);
                }
            }),
        ];
        if solo.is_none() {
            subs.push(cx.observe_window_appearance(window, |this, window, cx| {
                this.apply_theme(window, cx);
            }));
            // Moved or resized: remember it for the next launch. Full screen keeps the size it had before.
            subs.push(cx.observe_window_bounds(window, |this, window, cx| {
                if std::env::var("SB_SIZE").is_ok() {
                    return;
                }
                let (b, maximized) = match window.window_bounds() {
                    WindowBounds::Windowed(b) => (b, false),
                    WindowBounds::Maximized(b) => (b, true),
                    WindowBounds::Fullscreen(b) => (b, false),
                };
                let saved = crate::state::SavedWindow {
                    x: b.origin.x.into(),
                    y: b.origin.y.into(),
                    w: b.size.width.into(),
                    h: b.size.height.into(),
                    maximized,
                };
                if this.app.read(cx).settings.window == Some(saved) {
                    return;
                }
                this.app.update(cx, |s, _| s.settings.window = Some(saved));
                // A drag or a resize sends many of these: the file is written once the window has been still for
                // half a second.
                let n = this.bounds.bump();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.bounds.settled(n) {
                            this.app.read(cx).save_settings();
                        }
                    });
                })
                .detach();
            }));
            // The window's own close button: it asks first while a local terminal runs a program.
            let me = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                me.update(cx, |this, cx| !this.close_board(window, cx)).unwrap_or(true)
            });
            // Quit or closed within that half second: the new frame is still written.
            subs.push(cx.on_app_quit(|this, cx| {
                if this.bounds.flush() {
                    this.app.read(cx).save_settings();
                }
                // What every terminal was doing as the app goes: a quit because it "froze" leaves its reason here.
                let late = this.frame_wanted.map_or(0.0, |t| t.elapsed().as_secs_f32());
                log::info!("quit: tab {} of {} showing, frame waiting {late:.1}s", this.tab, this.tabs.len());
                log::info!("quit: {}", crate::wake::quit_report());
                for t in this.tabs.iter().chain(this.float.iter()) {
                    log::info!("quit: {}", t.read(cx).state_line(cx));
                }
                async {}
            }));
            subs.push(cx.on_release(|this, cx| {
                if this.bounds.flush() {
                    this.app.read(cx).save_settings();
                }
            }));
        }
        // The details window follows just this board, including a torn-off lane.
        subs.push(cx.on_release(|this, cx| {
            if let Some(h) = this.detached.take() {
                cx.defer(move |cx| {
                    let _ = h.update(cx, |_, window, _| window.remove_window());
                });
            }
        }));
        window.focus(&focus, cx);
        let shot = std::env::var("SB_SHOT").ok().filter(|s| !s.is_empty() && solo.is_none());
        let hist = crate::history::Hist::new(window, cx);
        let voice = cx.new(|_| crate::voice::Voice::new(app.clone()));
        subs.push(cx.observe(&voice, |_, _, cx| cx.notify()));
        let foryou = cx.new(|cx| crate::foryou::ForYou::new(app.clone(), cx));
        foryou.update(cx, |f, _| f.set(Some(crate::foryou::Scope::All), None));
        // (while its list is open, the board's letters are off)
        subs.push(cx.observe(&foryou, |_, _, cx| cx.notify()));
        let waiting = cx.new(|cx| crate::waiting::Waiting::new(app.clone(), cx));
        subs.push(cx.observe(&waiting, |_, _, cx| cx.notify()));
        let limit_switch = cx.new(|cx| crate::limit_switch::LimitSwitch::new(app.clone(), cx));
        subs.push(cx.observe(&limit_switch, |_, _, cx| cx.notify()));
        let kept_harbor = app.read(cx).settings.harbor;
        let mut v = BoardView {
            expanded_cold: Default::default(),
            app,
            main: Main::Board,
            pier: crate::harbor::Pier { on: kept_harbor, ..Default::default() },
            sent_open: HashSet::new(),
            sub_list: None,
            sub_from: None,
            sub_find,
            sub_scroll: gpui::UniformListScrollHandle::new(),
            sub_fresh: false,
            stop_armed: None,
            add_open: false,
            tabs_open: false,
            add_terms: false,
            app_menu_open: false,
            update_open: false,
            tab_menu: None,
            flags: None,
            hist,
            float: None,
            focus_float: false,
            asked_over: None,
            asked_from: None,
            asked: None,
            question_options: Default::default(),
            option_count: Default::default(),
            sheet_from: None,
            question_focus: cx.focus_handle(),
            solo,
            focus,
            confirm_buttons: [cx.focus_handle(), cx.focus_handle()],
            sel: None,
            sel_at: 0.,
            field_focus: false,
            drawn_once: false,
            focus_seen: None,
            setup_seen: false,
            detached: None,
            overlay: Overlay::None,
            plan_open: false,
            plan_epoch: 0,
            tab_drop: None,
            tab_hover: None,
            tabs_crowded: std::cell::Cell::new(false),
            tab_w: std::cell::Cell::new(crate::chrome::TAB_W),
            tab_scroll: ScrollHandle::new(),
            tab_scrolled: std::cell::Cell::new((usize::MAX, 0, 0)),
            tab_scroll_pending: std::cell::Cell::new(false),
            tab_row_w: 0.,
            tab_glide_to: None,
            tab_glide: 0,
            tab_held: 0,
            group_menu: None,
            group_edit: None,
            group_name,
            chat_edit: None,
            chat_name,
            server_field,
            server_err: None,
            join: Default::default(),
            join_field,
            join_addr,
            join_view: false,
            adv_open: false,
            join_shot: false,
            join_seen: false,
            find: sb_core::firstrun::Search::default(),
            finder: crate::firstrun::finder(),
            find_view: false,
            type_open: false,
            joining: None,
            find_shot: false,
            quiet_search: false,
            setup: None,
            picture: None,
            pending_rename: None,
            tab_menu_sub: false,
            drop_group: None,
            group_drop: None,
            live_ticking: false,
            offscreen: !crate::wake::drawing(window),
            win_w: 1440.,
            win_h: 900.,
            how_open: false,
            cont_open: None,
            tools_pick: None,
            menu_focus: cx.focus_handle(),
            menu: None,
            confirm: None,
            confirm_chrome: false,
            confirm_here: false,
            confirm_close: None,
            confirm_leave: None,
            close_hint: None,
            flags_hint: None,
            ask: None,
            request: None,
            ask_focus: false,
            voice,
            foryou,
            waiting,
            limit_switch,
            ask_sending: Default::default(),
            chrome_pending: None,
            hint: None,
            pal,
            pal_idx: 0,
            pal_scroll: gpui::UniformListScrollHandle::new(),
            board_scroll: ScrollHandle::new(),
            lanes_x: ScrollHandle::new(),
            ins_scroll: ScrollHandle::new(),
            proj_notes_request: 0,
            proj_notes: None,
            proj_notes_open: HashSet::new(),
            flags_scroll: ScrollHandle::new(),
            tray_scroll: ScrollHandle::new(),
            usage_scroll: ScrollHandle::new(),
            arc_scroll: gpui::UniformListScrollHandle::new(),
            drop: ui::Drop::default(),
            tabs: Vec::new(),
            tab: 0,
            restoring: false,
            restore_due: false,
            restore_left: Vec::new(),
            restore_check: Vec::new(),
            frame_wanted: None,
            frame_active: false,
            frame_late: false,
            bounds: Debounce::default(),
            focus_tab: false,
            pal_chats: false,
            pending_link: None,
            notices_open: false,
            ignore_armed: None,
            shot,
            shot_offline: false,
            tab_subs: HashMap::new(),
            sheet_sub: None,
            _subs: subs,
        };
        if v.solo.is_none() {
            v.apply_theme(window, cx);
            // SB_TIMING=1 prints when the first frame was on screen (the callback runs once it has been drawn).
            if std::env::var_os("SB_TIMING").is_some() {
                let chats = v.app.read(cx).snap.sessions().len();
                window.on_next_frame(move |_, _| {
                    let ms = crate::STARTED.get().map(|t| t.elapsed().as_secs_f64() * 1000.0).unwrap_or(-1.0);
                    let epoch = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);
                    eprintln!("sb-timing first-frame main_ms={ms:.1} epoch={epoch:.3} chats_from_cache={chats}");
                });
            }
            #[cfg(feature = "shots")]
            if let Some(out) = std::env::var_os("SB_SHOT_OUT") {
                capture_when_ready(out.into(), window, cx);
            }
            if v.shot.is_none() && std::env::var("SB_SIZE").is_err() {
                if !cfg!(test) && v.app.read(cx).settings.setup_progress.is_some() {
                    v.resume_setup(cx);
                }
                v.restore_due = v.setup.is_none();
                cx.spawn(async move |this, cx| {
                    // Right away when the saved snapshot knows the tabs' chats: the server may take a while to answer
                    // (or be away), and the tabs must not wait for it.
                    let _ = this.update(cx, |this, cx| {
                        let known = {
                            let s = this.app.read(cx);
                            s.settings.tabs.iter().any(|k| s.snap.session(&s.snap.latest_key(k)).is_some())
                        };
                        if this.restore_due && known {
                            this.restore_due = false;
                            this.restore_tabs(cx);
                        }
                    });
                    cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.restore_due {
                            this.restore_due = false;
                            this.restore_tabs(cx);
                        }
                    });
                })
                .detach();
            }
        }
        v
    }

    /// Follows the system unless a theme was picked.
    pub fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = Mode::parse(self.app.read(cx).settings.theme.as_deref());
        crate::theme::sync_native(mode, cx);
        let dark = match mode {
            Mode::Dark => true,
            Mode::Light => false,
            Mode::System => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
        };
        let season = crate::theme::active_season(&self.app.read(cx).settings, AppState::now());
        let t = Theme::for_look(dark, season);
        if cx.try_global::<Theme>().map(|x| (x.dark, x.season)) != Some((dark, season)) {
            t.install(cx);
            cx.refresh_windows();
        }
    }

    // ---------- selection and keys ----------

    fn board(&self, cx: &App) -> Board {
        let app = self.app.read(cx);
        let now = AppState::now();
        if self.solo.is_none() && (app.settings.group_by_project || board::hide_computers(&app.snap)) {
            return board::build_by_project(&app.snap, now, &app.hidden_set()).navigation(&app.snap, now);
        }
        board::build(&app.snap, now, &app.hidden_set(), self.solo.as_deref())
    }

    fn order(&self, cx: &App) -> Vec<String> {
        let b = self.board(cx);
        let app = self.app.read(cx);
        let grouped = app.settings.group_by_project || board::hide_computers(&app.snap);
        let shut = |machine: &str| self.solo.is_none() && !grouped && app.is_shut(machine);
        // Board::order, with the Quiet rows that show.
        let mut keys = Vec::new();
        for lane in b.lanes.iter().filter(|l| !shut(&l.machine)) {
            for (ci, cell) in lane.cells.iter().enumerate() {
                let col = Column::ALL[ci];
                if col.quiet() {
                    keys.extend(cell[..lane.quiet_shown].iter().cloned());
                } else {
                    let n = crate::lanes::visible_rows(col, cell.len(), self.expanded_cold.contains(&lane.machine));
                    keys.extend(cell[..n].iter().cloned());
                }
            }
        }
        // The sub-chat rows under each, as they show. One that has a card too is only stepped on once.
        let mut out: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for k in keys {
            let subs = self.subs_showing(app, &b, &k).rows;
            for x in std::iter::once(&k).chain(&subs) {
                if seen.insert(x.clone()) {
                    out.push(x.clone());
                }
            }
        }
        out
    }

    /// This window shows the machine of the chat at `key` (a torn-off lane shows one).
    fn shows_machine_of(&self, key: &str) -> bool {
        match &self.solo {
            Some(m) => key.starts_with(&format!("{m}:")),
            None => true,
        }
    }

    /// On the board with nothing over it and nothing being typed: a finished job may move the selection.
    fn idle_on_board(&self, cx: &App) -> bool {
        self.overlay.is_none() && self.menu.is_none() && self.sub_list.is_none() && letter_keys_ok(&self.key_state(cx))
    }

    pub fn select(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.select_board(key, true, cx);
    }

    pub fn select_board(&mut self, key: Option<String>, reveal: bool, cx: &mut Context<Self>) {
        if key != self.sel {
            self.ins_scroll.set_offset(gpui::point(px(0.), px(0.)));
            self.sel_at = AppState::now();
        }
        self.cont_open = None;
        self.hint = None;
        if let Some(k) = &key {
            let b = self.board(cx);
            if let Some((li, col, row)) = b.locate(k) {
                let machine = b.lanes[li].machine.clone();
                if self.solo.is_none() && self.app.read(cx).is_shut(&machine) {
                    self.app.update(cx, |s, cx| s.set_shut(&machine, false, cx));
                }
                if col == Column::Cold && row >= board::QUIET_KEEP {
                    self.expanded_cold.insert(machine);
                }
                self.show_sub(k, &b, cx);
                if reveal {
                    self.board_scroll.scroll_to_item(li);
                    self.reveal_col(col.index(), cx);
                }
            }
        }
        self.harbor_pick(key.as_ref());
        self.sub_list_follow(key.as_deref(), cx);
        if let Some(k) = &key {
            let need =
                self.proj_notes.as_ref().is_none_or(|(pk, _)| self.app.read(cx).notes_key(k).as_ref() != Some(pk));
            if need
                && let Some(s) = self.app.read(cx).snap.session(k).cloned()
                && (!s.project.is_empty() || !s.folder.is_empty())
            {
                self.load_project_notes(k.clone(), s.machine, s.sid, cx);
            }
        }
        if self.tab == 0 && self.sel != key && self.voice.read(cx).open {
            self.voice.update(cx, |v, cx| v.close(cx));
        }
        self.sel = key;
        cx.notify();
    }

    fn step(&mut self, d: i32, cx: &mut Context<Self>) {
        if self.setup.is_some() {
            return;
        }
        if let Overlay::Archive { tab, key } = &self.overlay {
            let (tab, key) = (*tab, key.clone());
            let list = crate::archive::rows(self.app.read(cx), tab);
            if list.is_empty() {
                return;
            }
            let i = key.and_then(|k| list.iter().position(|x| *x == k));
            let n = match i {
                None => 0,
                Some(i) => (i as i32 + d).clamp(0, list.len() as i32 - 1) as usize,
            };
            self.overlay = Overlay::Archive { tab, key: Some(list[n].clone()) };
            self.arc_scroll.scroll_to_item(n, gpui::ScrollStrategy::Nearest);
            self.cont_open = None;
            cx.notify();
            return;
        }
        if !self.overlay.is_none() || self.confirm.is_some() {
            return;
        }
        if self.sub_list_shows() {
            return self.sub_list_step(d, cx);
        }
        let order = self.order(cx);
        if order.is_empty() {
            return;
        }
        let i = self.sel.as_ref().and_then(|k| order.iter().position(|x| x == k));
        let n = match i {
            None => {
                if d > 0 {
                    0
                } else {
                    order.len() - 1
                }
            }
            Some(i) => (i as i32 + d).clamp(0, order.len() as i32 - 1) as usize,
        };
        self.select(Some(order[n].clone()), cx);
    }

    fn on_next(&mut self, _: &Next, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, cx);
    }
    fn on_prev(&mut self, _: &Prev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }
    fn across(&mut self, dir: i32, cx: &mut Context<Self>) {
        if self.setup.is_some() || !self.overlay.is_none() || self.confirm.is_some() {
            return;
        }
        if let Some(k) = self.board(cx).across(self.sel.as_deref(), dir) {
            self.select(Some(k), cx);
        }
    }
    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.across(-1, cx);
    }
    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.across(1, cx);
    }

    /// The chat the keys act on: the archive's selection while the archive is open.
    pub fn target(&self) -> Option<String> {
        match &self.overlay {
            Overlay::Archive { key, .. } => key.clone(),
            // The selected chat is out of sight behind setup.
            Overlay::None if self.setup.is_none() && self.pier.view.is_none() => self.sel.clone(),
            _ => None,
        }
    }

    fn on_activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // Only the dialog itself has a default. A focused control gets its
        // own Enter, and a submit from a field cannot also choose a default.
        if let Some(question) = self.front_question(cx) {
            if !self.question_focus.is_focused(window) {
                if self.question_focus.contains_focused(window, cx)
                    || self.confirm_buttons.iter().any(|f| f.is_focused(window))
                    || self.typing_message(window, cx)
                {
                    cx.propagate();
                }
                return;
            }
            if self.asked_over.is_some_and(|at| at.elapsed() < ASKED_JUST_NOW) {
                return;
            }
            match question {
                Question::Move => self.app.update(cx, |s, cx| s.confirm_move(cx)),
                Question::Trust => self.app.update(cx, |s, cx| s.answer_trust(true, cx)),
                Question::Busy => self.app.update(cx, |s, cx| s.answer_busy(Some("idle"), cx)),
                Question::Confirm => self.confirm_ok(cx),
            }
            return;
        }
        if self.menu.is_some() {
            cx.propagate();
            return;
        }
        // A button reached with Tab has the focus: Enter presses that button, not the selected card.
        // Setup's picture has nothing to press: there it's the page's main button too.
        let picture = self.picture.as_ref().is_some_and(|p| p.read(cx).focus.is_focused(window));
        let button = window.focused(cx).is_some_and(|f| f != self.focus && Some(&f) != self.setup_handle());
        let finding = gpui::Focusable::focus_handle(self.sub_find.read(cx), cx).is_focused(window);
        if self.sub_list_shows() && nav_keys_ok(&self.key_state(cx)) && (finding || !button) {
            return self.sub_list_enter(window, cx);
        }
        if button && !picture && nav_keys_ok(&self.key_state(cx)) {
            cx.propagate();
            return;
        }
        match &self.overlay {
            Overlay::Palette => return self.pal_run(self.pal_idx, window, cx),
            Overlay::New(_) => return cx.propagate(),
            Overlay::Link(_) | Overlay::Master(_) | Overlay::Prep(_) => return,
            _ => {}
        }
        // Setup shows: Enter is for its page, never for the board behind it.
        if self.setup.is_some() && self.overlay.is_none() {
            if button && !picture {
                cx.propagate()
            } else {
                self.setup_enter(cx)
            }
            return;
        }
        // History or a terminal tab is what shows: Enter is not for the board's selection, out of sight behind it.
        if self.overlay.is_none() && (self.tab != 0 || self.main == Main::History || self.pier.view.is_some()) {
            cx.propagate();
            return;
        }
        let Some(key) = self.target() else {
            return self.step(1, cx);
        };
        let newer = self.app.read(cx).snap.replaced_row(&key).map(|r| r.newer_key());
        match newer {
            Some(Some(n)) => {
                self.close_overlay(window, cx);
                self.select(Some(n), cx);
            }
            Some(None) => {}
            None => self.enter(key, cx),
        }
    }

    /// Enter or a double-click on a chat: a running background chat opens in a terminal tab, anything else in Claude.
    /// Double click or Enter on a card: a running background chat opens in a tab; a stopped one resumes into a tab
    /// (on whichever machine it lives). Only a chat open in a terminal on its machine, which Switchboard cannot attach
    /// to, or one that cannot be resumed (it ran outside the Claude folder) falls back to its Claude link.
    pub fn enter(&mut self, key: String, cx: &mut Context<Self>) {
        // Some(false): attach; Some(true): resume first; None: the Claude link.
        let tab = {
            let app = self.app.read(cx);
            match app.snap.session(&key) {
                Some(s) if s.is_acp() => Some(false),
                Some(s) if s.alive && s.background() => Some(false),
                Some(s) if !s.alive && can_resume(s, &app.snap) => Some(true),
                _ => None,
            }
        };
        match tab {
            Some(resume) => self.open_terminal(key, resume, cx),
            None => self.app.update(cx, |s, cx| s.open(&key, cx)),
        }
    }

    fn on_fresh(&mut self, _: &Fresh, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::Palette | Overlay::New(_)) {
            return;
        }
        if let Some(k) = self.target() {
            self.run_action(ActionId::Fresh, k, cx);
        }
    }

    fn on_resume(&mut self, _: &Resume, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::Palette | Overlay::New(_)) {
            return;
        }
        let Some(k) = self.target() else { return };
        let app = self.app.read(cx);
        let now = AppState::now();
        let ok = match app.snap.session(&k) {
            Some(s) => acts::for_session(s, &app.snap, now).iter().any(|a| a.id == ActionId::Resume && !a.disabled),
            None => false,
        };
        if ok {
            self.app.update(cx, |s, cx| s.act(ActionId::Resume, &k, cx));
        }
    }

    fn on_continue(&mut self, _: &Continue, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::Palette | Overlay::New(_)) {
            return;
        }
        if let Some(k) = self.target()
            && self.app.read(cx).snap.session(&k).is_some()
        {
            self.cont_open = Some(k);
            cx.notify();
        }
    }

    fn on_new(&mut self, _: &NewSession, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::New(_)) {
            return;
        }
        self.open_new(None, window, cx);
    }

    fn on_palette(&mut self, _: &TogglePalette, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::Palette) {
            self.close_overlay(window, cx);
        } else if matches!(self.overlay, Overlay::New(_)) {
        } else {
            self.open_palette(window, cx);
        }
    }

    fn on_start_new(&mut self, _: &StartNew, window: &mut Window, cx: &mut Context<Self>) {
        if self.front_question(cx).is_some() {
            return;
        }
        if let Overlay::New(sheet) = &self.overlay {
            let sheet = sheet.clone();
            sheet.update(cx, |s, cx| {
                if s.trust_open() {
                    s.answer_trust(true, cx);
                } else if !s.finding_computer(window, cx) {
                    s.start(window, cx);
                }
            });
        }
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(question) = self.front_question(cx) {
            match question {
                Question::Move => self.app.update(cx, |s, cx| s.cancel_move(cx)),
                Question::Trust => self.app.update(cx, |s, cx| s.answer_trust(false, cx)),
                Question::Busy => self.app.update(cx, |s, cx| s.answer_busy(None, cx)),
                Question::Confirm => self.drop_confirm(),
            }
        } else if self.disarm_stop() {
        } else if self.ignore_armed.is_some() {
            self.ignore_armed = None;
        } else if self.notices_open {
            self.notices_open = false;
        } else if self.group_edit.is_some() {
            self.cancel_group_name(cx);
        } else if self.chat_edit.is_some() {
            self.cancel_chat_name(cx);
        } else if self.tabs_open {
            self.tabs_open = false;
        } else if self.group_menu.is_some() || self.tab_menu.is_some() {
            self.group_menu = None;
            self.tab_menu = None;
            self.tab_menu_sub = false;
        } else if let Overlay::New(sheet) = &self.overlay
            && sheet.read(cx).trust_open()
        {
            let sheet = sheet.clone();
            sheet.update(cx, |s, cx| s.answer_trust(false, cx));
        } else if self.menu.is_some() {
            self.close_card_menu(window, cx);
        } else if self.app_menu_open {
            self.app_menu_open = false;
        } else if self.add_open {
            self.add_open = false;
        } else if self.update_open {
            self.update_open = false;
        } else if self.plan_open {
            self.plan_open = false;
        } else if self.tools_pick.is_some() {
            self.tools_pick = None;
        } else if self.cont_open.is_some() {
            self.cont_open = None;
        } else if !self.overlay.is_none() {
            self.close_overlay(window, cx);
        } else if self.name_undo(window, cx) {
        } else if self.setup.is_some() {
            self.close_setup(cx);
        } else if self.flags.is_some() {
            // "Relaunch with these flags?" steps back to the flags, as its Cancel does; otherwise the drawer closes
            // (with changes not applied, on a second press).
            match &mut self.flags {
                Some(d) if d.stage == crate::flagsui::Stage::Confirm => d.stage = crate::flagsui::Stage::Edit,
                _ => self.flags_dismiss(cx),
            }
        } else if self.pier.view.is_some() {
            self.harbor_escape(window, cx);
        } else if self.tab == 0 && self.main == Main::Board && self.sub_list_escape(window, cx) {
        } else if self.sel.is_some() && self.tab == 0 && self.main == Main::Board {
            // Only where the selection shows: behind History or a terminal there is nothing to see close.
            self.sel = None;
            self.sel_at = AppState::now();
        }
        cx.notify();
    }

    // Keep the board and all its subscriptions alive. Explicit Quit still asks about running shells.
    fn close_board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.solo.is_none() && self.app.read(cx).settings.background_alerts {
            window.minimize_window();
            return true;
        }
        self.ask_before_quit(window, cx)
    }

    fn on_close_window(&mut self, _: &CloseWindow, window: &mut Window, cx: &mut Context<Self>) {
        if self.solo.is_some() || !self.close_board(window, cx) {
            window.remove_window();
        }
    }

    /// Cmd+W closes what is on top: an open sheet or the palette, then the floating sheet, then the terminal tab
    /// showing, and on the board the window. With terminal tabs open, the board window closes (and Switchboard
    /// quits) only on a second press: one Cmd+W too many after closing tabs must not take the rest with it.
    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlay.is_none() {
            self.close_overlay(window, cx);
        } else if self.float.is_some() {
            self.close_float(cx);
            self.focus_tab = true;
        } else if self.tab != 0 {
            self.close_tab(self.tab - 1, cx);
        } else if self.solo.is_some() {
            window.remove_window();
        } else if self.confirm.is_some() {
            // A question is up: it is answered first.
        } else if self.setup_unsaved() {
            self.close_setup(cx);
        } else if close_asks_again(self.tabs.len(), self.close_hint, AppState::now()) {
            self.hint_close(cx);
        } else {
            self.close_hint = None;
            if !self.close_board(window, cx) {
                window.remove_window();
            }
        }
    }

    /// Shows "Press again to close Switchboard" for as long as the second press counts.
    fn hint_close(&mut self, cx: &mut Context<Self>) {
        let at = AppState::now();
        self.close_hint = Some(at);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs_f64(CLOSE_AGAIN_SECS)).await;
            let _ = this.update(cx, |v, cx| {
                if v.close_hint == Some(at) {
                    v.close_hint = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The programs running in local terminals: this window's tabs and floating sheet, and terminal windows.
    fn busy_locals(&self, cx: &App) -> Vec<String> {
        let mut busy: Vec<String> =
            self.tabs.iter().chain(self.float.iter()).filter_map(|t| t.read(cx).busy()).collect();
        busy.extend(crate::place::windows_busy(cx));
        busy
    }

    /// Quitting, or closing the board window (which quits): while a local terminal runs a program, this asks first
    /// and says true. OK on that confirm quits.
    pub fn ask_before_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.ask_before_leaving(Leave::Quit, window, cx)
    }

    /// The same question before quitting (`Leave::Quit`) or restarting into an update (`Leave::Restart`).
    fn ask_before_leaving(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let busy = self.busy_locals(cx);
        let restart = leave == Leave::Restart;
        let (leave, installing) = match self.setup_installing() {
            Some(is) => {
                let now = is == crate::serversetup::Installing::Leaving;
                (Leave::Install { restart, now }, Some(is))
            }
            None => (leave, None),
        };
        let asked = if leave == Leave::Restart { restart_confirm(&busy) } else { quit_confirm(&busy) };
        let asked = if let Some(is) = installing {
            Some(crate::serversetup::installing_confirm(is, restart, asked.map(|c| c.body)))
        } else if self.setup_unsaved() {
            Some(with_unsaved(asked, &leave, self.setup_saving()))
        } else {
            asked
        };
        let Some(c) = asked else { return false };
        self.confirm = Some((String::new(), c));
        self.confirm_chrome = false;
        self.confirm_here = false;
        self.confirm_close = None;
        self.confirm_leave = Some(leave);
        // The keyboard leaves the terminal, so Enter and Esc answer the question instead of reaching the shell.
        self.focus_tab = true;
        window.activate_window();
        cx.notify();
        true
    }

    /// Asks before setup closes with switches that weren't saved. A question that is up already stays.
    pub fn ask_leave_setup(&mut self, to: Go, cx: &mut Context<Self>) {
        if self.confirm.is_some() && !matches!(self.leave_asked(), Some(Leave::Setup(_))) {
            return;
        }
        let saving = self.setup_saving();
        let c = Confirm {
            title: "Close setup?".into(),
            body: unsaved(saving).into(),
            ok: if saving { "Close while saving" } else { "Close without saving" }.into(),
            cancel: "Return to setup".into(),
        };
        self.confirm = Some((String::new(), c));
        self.confirm_chrome = false;
        self.confirm_here = false;
        self.confirm_close = None;
        self.confirm_leave = Some(Leave::Setup(to));
        // The keyboard leaves setup's page, so Enter and Esc answer the question.
        self.focus_tab = true;
        cx.notify();
    }

    fn on_new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlay.is_none() {
            self.close_overlay(window, cx);
        }
        self.open_local(None, cx);
    }

    fn on_chat_palette(&mut self, _: &ChatPalette, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Overlay::Palette) && self.pal_chats {
            self.close_overlay(window, cx);
        } else if !matches!(self.overlay, Overlay::New(_)) {
            self.open_chat_palette(window, cx);
        }
    }

    // ---------- terminal tabs ----------

    /// Opens a chat's terminal in a tab, or goes to the tab it already has (reconnecting one that ended).
    /// `resume`: the caller knows the chat is asleep. Whatever the caller says, a chat the list has as stopped opens
    /// as one when it can start (`resume_first`): its conversation, with the question whether to start it.
    pub fn open_terminal(&mut self, key: String, resume: bool, cx: &mut Context<Self>) {
        self.menu = None;
        self.overlay = Overlay::None;
        self.cont_open = None;
        self.app.update(cx, |s, cx| s.call_off_stops(&key, cx));
        let resume = resume || {
            let app = self.app.read(cx);
            app.snap.session(&key).is_some_and(|s| {
                let offline = app.snap.machine(&s.machine).is_some_and(|m| m.is_offline());
                resume_first(s.alive, can_resume(s, &app.snap), offline)
            })
        };
        if let Some(i) = self.tab_for(&key, cx) {
            let tab = self.tabs[i].clone();
            tab.update(cx, |t, cx| {
                if resume && t.ended() {
                    t.ask_asleep(cx);
                } else if t.parked() {
                    // it let go of its connection while off screen: back at once, the screen kept
                    t.unpark(cx);
                } else if t.ended() {
                    t.connect(cx);
                }
            });
            self.set_tab(i + 1, cx);
            return;
        }
        let tab = cx.new(|cx| TermTab::new(if resume { Start::Stopped(key) } else { Start::Chat(key) }, cx));
        self.add_tab(tab, cx);
    }

    /// A click on a chat's count: the chat opens with its list. One that isn't running isn't started for that; its
    /// items are in the list of all chats.
    pub fn open_list(&mut self, key: String, cx: &mut Context<Self>) {
        let runs = self.app.read(cx).snap.session(&key).is_some_and(|s| s.is_acp() || s.alive && s.background());
        if !runs {
            return self.foryou.update(cx, |l, cx| l.open_soon(cx));
        }
        self.open_terminal(key, false, cx);
        if let Some(tb) = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)) {
            tb.read(cx).for_you(cx).update(cx, |l, cx| l.open_soon(cx));
        }
    }

    /// A shell on this computer in a new tab: the profile with this id, or the default one (Settings > Terminal).
    pub fn open_local(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        self.menu = None;
        self.add_open = false;
        self.cont_open = None;
        use sb_core::term::shells;
        let saved = id.or(self.app.read(cx).settings.term_profile.as_deref());
        if shells::cached_profiles().is_none() {
            // The first PATH search can block on a disconnected drive.
            let saved = saved.map(str::to_owned);
            cx.spawn(async move |this, cx| {
                let profile = cx.background_executor().spawn(async move { shells::to_open(saved.as_deref()) }).await;
                let _ = this.update(cx, |view, cx| {
                    cx.refresh_windows();
                    if let Some(p) = profile {
                        let tab = cx.new(|cx| TermTab::new(Start::Local(p), cx));
                        view.add_tab(tab, cx);
                    }
                });
            })
            .detach();
            return;
        }
        let Some(p) = shells::to_open(saved) else { return };
        let tab = cx.new(|cx| TermTab::new(Start::Local(p), cx));
        self.add_tab(tab, cx);
    }

    /// New session with "Open its terminal": a tab that waits for the job, then attaches.
    pub fn open_job_terminal(
        &mut self,
        job: String,
        machine: String,
        label: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        // asked for again while it is on its way: the tab it has, not a second one
        if let Some(i) = self.tabs.iter().position(|t| t.read(cx).follows_job(&job)) {
            return self.set_tab(i + 1, cx);
        }
        let tab = cx.new(|cx| TermTab::new(Start::Job { id: job, machine, label, title }, cx));
        self.add_tab(tab, cx);
    }

    pub(crate) fn add_tab(&mut self, tab: Entity<TermTab>, cx: &mut Context<Self>) {
        self.watch_tab(&tab, cx);
        self.tabs.push(tab);
        self.set_tab(self.tabs.len(), cx);
    }

    /// Follows a terminal in this window, in the tab row or as the floating sheet: its Close closes whichever it is.
    pub(crate) fn watch_tab(&mut self, tab: &Entity<TermTab>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(tab, |this, tab, ev: &TermEvent, cx| match ev {
            TermEvent::Changed => {
                this.remember_tabs(cx); // a job's tab learns its chat once the job is done
                if !this.offscreen {
                    cx.notify();
                }
            }
            TermEvent::Flags(k) => this.open_flags(k.clone(), cx),
            TermEvent::Close if this.float.as_ref() == Some(&tab) => this.force_close_float(cx),
            TermEvent::Close => {
                if let Some(i) = this.tabs.iter().position(|t| *t == tab) {
                    this.close_tab(i, cx);
                }
            }
        });
        self.tab_subs.insert(tab.entity_id(), sub);
    }

    /// A terminal leaves this window (closed, or off to a window of its own, which follows it there).
    pub(crate) fn unwatch_tab(&mut self, tab: &Entity<TermTab>) {
        self.tab_subs.remove(&tab.entity_id());
        if self.tab_menu.is_some_and(|(id, _)| id == tab.entity_id()) {
            self.tab_menu = None;
        }
    }

    /// Terminal tab `i`'s place in `tabs` now, from its id (a menu or a drag keeps the id: tabs may close meanwhile).
    pub fn tab_index(&self, id: gpui::EntityId) -> Option<usize> {
        self.tabs.iter().position(|t| t.entity_id() == id)
    }

    /// The chat's background id, which a terminal still holds after /clear moved the chat to a new key.
    fn bg_of(&self, key: &str, cx: &App) -> Option<String> {
        self.app.read(cx).snap.session(key).and_then(|s| s.bg_id.clone())
    }

    /// The tab (of `tabs`) holding the chat at `key`, by its key or its background id.
    pub fn tab_for(&self, key: &str, cx: &App) -> Option<usize> {
        let bg = self.bg_of(key, cx);
        self.tabs.iter().position(|t| t.read(cx).shows(key, bg.as_deref()))
    }

    /// The chat is still on screen somewhere other than tab `except` (the floating sheet, a terminal window, another
    /// tab), so closing that one does not stop it.
    fn shown_elsewhere(&self, key: &str, except: gpui::EntityId, cx: &App) -> bool {
        let bg = self.bg_of(key, cx);
        let holds = |t: &Entity<TermTab>| t.entity_id() != except && t.read(cx).shows(key, bg.as_deref());
        self.tabs.iter().any(holds)
            || self.float.as_ref().is_some_and(holds)
            || crate::place::window_shows(key, bg.as_deref(), cx)
    }

    /// Closing tab `tab`, which holds this chat, stops it: only when the person turned that on in Settings, and then
    /// a background chat that runs, unless Keep running is on or it still shows somewhere else (force_close_tab).
    /// Otherwise a closed tab only detaches and the chat keeps running.
    pub fn close_stops(&self, key: &str, tab: gpui::EntityId, cx: &App) -> bool {
        let app = self.app.read(cx);
        app.close_stops_on()
            && app.snap.session(key).is_some_and(|s| s.background() && s.alive && !s.keep && !s.is_acp())
            && !self.shown_elsewhere(key, tab, cx)
    }

    /// Only the tab showing gets frames: the others stop counting as focused, so a bell there marks their tab.
    fn hide_others(&self, cx: &mut Context<Self>) {
        let shown = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i));
        for t in self.tabs.iter().filter(|t| Some(*t) != shown) {
            t.update(cx, |t, cx| t.hide(cx));
        }
    }

    /// Closes tab `i` (of `tabs`): detaches, the chat keeps running. A local terminal's shell ends with it; while a
    /// program other than the shell runs there, it asks first.
    pub fn close_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i).cloned() else { return };
        if let Some(what) = tab.read(cx).busy() {
            return self.ask_close(tab, &what, "tab", cx);
        }
        self.force_close_tab(i, cx);
    }

    /// Asks before closing the local terminal `tab`, where `what` still runs. `place`: what closes, in the question.
    pub fn ask_close(&mut self, tab: Entity<TermTab>, what: &str, place: &str, cx: &mut Context<Self>) {
        self.confirm = Some((
            String::new(),
            Confirm {
                title: "Close this terminal?".into(),
                body: format!("{what} is still running in it. Closing the {place} ends it."),
                ok: "Close".into(),
                cancel: "Cancel".into(),
            },
        ));
        self.confirm_chrome = false;
        self.confirm_here = false;
        self.confirm_leave = None;
        self.confirm_close = Some(tab);
        // The keyboard leaves the terminal, so Enter and Esc answer the question instead of reaching the shell.
        self.focus_tab = true;
        cx.notify();
    }

    /// Closes tab `i` without asking.
    fn force_close_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tab == i + 1 && self.float.is_none() {
            self.voice.update(cx, |voice, cx| voice.close(cx));
        }
        let tab = self.tabs.remove(i);
        let key = tab.read(cx).key.clone();
        tab.update(cx, |t, cx| t.closed(cx));
        self.unwatch_tab(&tab);
        // The chat keeps running, unless Settings says a closed tab stops its chat (Resume brings it back). Then one
        // that is working stops once its reply is done; Keep running, a chat open on its machine and one still
        // showing here (the floating sheet, a window) stay.
        if let Some(key) = key.filter(|k| self.close_stops(k, tab.entity_id(), cx)) {
            let now = crate::state::AppState::now();
            let stop = self
                .app
                .read(cx)
                .snap
                .session(&key)
                .filter(|s| s.background() && s.alive && !s.keep)
                .map(|s| s.working(now) || s.lamp(now) == sb_core::Lamp::Stall);
            if let Some(working) = stop {
                self.app.update(cx, |s, cx| s.stop_on_close(&key, working, cx));
            }
        }
        // Closing the current tab shows the one to its left (the board after the first terminal).
        if self.tab > i {
            self.tab -= 1;
        }
        self.tab = self.tab.min(self.tabs.len());
        self.focus_tab = true;
        self.hide_others(cx);
        self.remember_tabs(cx);
        cx.notify();
    }

    /// Opens the Week chip's usage panel and reads the latest numbers for it.
    pub fn open_plan(&mut self, cx: &mut Context<Self>) {
        if self.app.update(cx, |s, cx| s.needs_home(cx)) {
            return;
        }
        self.plan_open = true;
        self.add_open = false;
        self.plan_epoch += 1;
        self.usage_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.app.update(cx, |s, cx| {
            s.load_usage(cx);
            s.load_accounts(cx);
        });
        cx.notify();
    }

    /// "Reply: <suggested reply>": opens the chat's terminal tab and types the reply there, then Enter. A chat that
    /// is not running is brought back first (open_terminal, and reply_when_open for one the list still had as
    /// running). The card says Sent only once it went in, and says so when it did not.
    pub fn reply_with(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        self.open_terminal(key.clone(), false, cx);
        let me = cx.entity().downgrade();
        let (k, t2) = (key.clone(), text.clone());
        let done = move |ok: bool, cx: &mut App| {
            let _ = me.update(cx, |v, cx| v.ask_sent(&k, &t2, ok, cx));
        };
        match self.tab_for(&key, cx).and_then(|i| self.tabs.get(i)).cloned() {
            Some(tab) => tab.update(cx, |t, cx| t.reply_when_open(text, done, cx)),
            None => cx.defer(move |cx| done(false, cx)),
        }
    }

    pub fn set_tab(&mut self, n: usize, cx: &mut Context<Self>) {
        if crate::wake::input_log() {
            log::info!("input: set_tab {n}");
        }
        let n = n.min(self.tabs.len());
        // A terminal shows where setup was. Not while the installer runs, or before the person has said that picked
        // switches may go: then the terminal waits in the tab row.
        let stays = match n.checked_sub(1).map(|i| self.tabs[i].entity_id()) {
            Some(tab) => !self.leave_setup(Go::Tab(tab), cx),
            None => false,
        };
        if self.tab != n && self.voice.read(cx).open {
            self.voice.update(cx, |v, cx| v.close(cx));
        }
        self.tab = if stays { 0 } else { n };
        // A tab in a folded group: its group opens, so the tab row shows where you are.
        self.unfold_shown(cx);
        // Brought into sight even when it already showed (the arrows may have moved it out).
        self.tab_scrolled.set((usize::MAX, 0, 0));
        self.menu = None;
        self.plan_open = false;
        self.focus_tab = true;
        self.hide_others(cx);
        self.remember_tabs(cx);
        cx.notify();
    }

    /// Saves the board window's terminal tabs (their chats, in order) and which one shows, for the next launch. Only
    /// tabs that know their chat count: one still waiting on a job is saved once the job names it.
    pub fn remember_tabs(&mut self, cx: &mut Context<Self>) {
        if self.solo.is_some()
            || self.shot.is_some()
            || std::env::var("SB_SIZE").is_ok()
            || self.restoring
            || self.restore_due
        {
            return;
        }
        let keys: Vec<Option<String>> = self.tabs.iter().map(|t| t.read(cx).key.clone()).collect();
        // The tab showing, counted among the saved ones (0 is the board; an unsaved tab showing counts as the board).
        let at = match self.tab.checked_sub(1).and_then(|i| keys.get(i)) {
            Some(Some(_)) => keys[..self.tab].iter().filter(|k| k.is_some()).count(),
            _ => 0,
        };
        let keys = saved_keys(keys, &self.restore_left);
        self.app.update(cx, |s, _| {
            if s.settings.tabs != keys || s.settings.tab != at {
                s.settings.tabs = keys;
                s.settings.tab = at;
                s.save_settings();
            }
        });
    }

    fn follow_visibility(&mut self, window: &Window, cx: &mut Context<Self>) {
        let offscreen = !crate::wake::drawing(window);
        if self.offscreen == offscreen {
            return;
        }
        self.offscreen = offscreen;
        self.frame_wanted = None;
        self.frame_active = false;
        let shown = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i));
        for tab in shown.into_iter().chain(self.float.iter()) {
            tab.update(cx, |t, cx| t.window_visibility(!offscreen, cx));
        }
        if !offscreen {
            cx.notify();
        }
    }

    /// The board changed and a frame is due: notes it, and says in the log when the window has not drawn one for a
    /// while although it is the active window (and when it draws again).
    fn watch_frames(&mut self) {
        let now = std::time::Instant::now();
        if self.frame_wanted.is_none() {
            // for the frame watchdog's report: since when a change has been waiting
            crate::wake::board_wants();
        }
        let since = *self.frame_wanted.get_or_insert(now);
        let late = now.saturating_duration_since(since);
        if self.frame_active && !self.frame_late && late >= FRAME_LATE {
            self.frame_late = true;
            log::warn!("window: no frame drawn for {:.0}s while it is the active window", late.as_secs_f32());
            // the frame watchdog draws it by hand and says what macOS thinks of the window
            crate::wake::view_late();
        }
    }

    /// A frame is being drawn.
    fn frame_drawn(&mut self, active: bool) {
        if std::mem::take(&mut self.frame_late) {
            let late = self.frame_wanted.map_or(0.0, |t| t.elapsed().as_secs_f32());
            log::warn!("window: drawing again after {late:.0}s");
        }
        self.frame_wanted = None;
        self.frame_active = active;
        crate::wake::board_drew();
    }

    /// Reopens the tabs that were open when Switchboard last closed. A chat that has since stopped or left the board
    /// is skipped (its tab would bring it back, and a chat nobody asked for should stay stopped), except a starred
    /// one: its tab comes back, and brings the chat back by itself once it is the tab in front.
    fn restore_tabs(&mut self, cx: &mut Context<Self>) {
        let (keys, at) = {
            let s = self.app.read(cx);
            (s.settings.tabs.clone(), s.settings.tab)
        };
        if keys.is_empty() {
            // Saving was deferred even if there was nothing to restore.
            self.remember_tabs(cx);
            return;
        }
        // Without live data yet (the server slow or away), a chat the saved snapshot does not know may still be
        // there: it stays in the saved list and opens once the server answers.
        let live = self.app.read(cx).live;
        self.restoring = true;
        // The server may have taken seconds to answer. Keep the tab or sheet opened in the meantime.
        let untouched = self.tabs.is_empty()
            && self.overlay.is_none()
            && self.setup.is_none()
            && self.main == Main::Board
            && self.float.is_none()
            && self.sel.is_none()
            && self.menu.is_none()
            && self.confirm.is_none()
            && self.group_edit.is_none()
            && self.chat_edit.is_none()
            && !self.plan_open
            && !self.add_open
            && !self.voice.read(cx).open
            && !self.field_focus;
        let mut show = 0;
        let mut seen = std::collections::HashSet::new();
        for (i, key) in keys.iter().enumerate() {
            // a chat cleared or started fresh since: its tab reopens on the newer part, once
            let key = &self.app.read(cx).snap.latest_key(key);
            if !seen.insert(key.clone()) || self.tab_for(key, cx).is_some() {
                continue;
            }
            let known = self.app.read(cx).snap.session(key).map(|s| (s.alive, tab_stays(s)));
            match reopen(known, live) {
                Reopen::Wait => {
                    self.restore_left.push(key.clone());
                    continue;
                }
                Reopen::Skip => continue,
                Reopen::Open => {
                    let tab = cx.new(|cx| TermTab::new(Start::Chat(key.clone()), cx));
                    if !live {
                        // the server has not said so yet: it keeps trying while the server is away, and is looked at
                        // again once the server answers
                        self.restore_check.push(key.clone());
                        tab.update(cx, |t, _| t.keep_trying());
                    }
                    self.watch_tab(&tab, cx);
                    self.tabs.push(tab);
                }
                Reopen::Stopped => {
                    let tab = cx.new(|cx| TermTab::new(Start::Stopped(key.clone()), cx));
                    if !live {
                        // On the saved list's word: the chat may have been started fresh, archived, unstarred or
                        // resumed elsewhere since. The tab asks nothing until the server's list has it as still
                        // there and stopped (restore_late).
                        tab.update(cx, |t, _| t.await_check());
                        self.restore_check.push(key.clone());
                    }
                    self.watch_tab(&tab, cx);
                    self.tabs.push(tab);
                }
            }
            if i + 1 == at {
                show = self.tabs.len();
            }
        }
        self.restoring = false;
        log::info!(
            "tabs: {} reopened {}, {} wait for the server",
            self.tabs.len(),
            if live { "with the server's list" } else { "from the saved snapshot" },
            self.restore_left.len()
        );
        if untouched {
            self.set_tab(show, cx);
        } else {
            self.hide_others(cx);
            self.remember_tabs(cx);
            cx.notify();
        }
    }

    /// The saved tabs that waited for the server open now, after the others, as on a launch with live data (a chat
    /// that stopped meanwhile stays closed unless starred). The tab showing stays.
    fn restore_late(&mut self, cx: &mut Context<Self>) {
        // Tabs reopened on the saved snapshot's word: a chat that has stopped since (and is not starred) or left the
        // board loses its tab, unless its terminal is attached after all.
        for key in std::mem::take(&mut self.restore_check) {
            let key = self.app.read(cx).snap.latest_key(&key);
            let known = self.app.read(cx).snap.session(&key).map(|s| (s.alive, tab_stays(s)));
            let Some(i) = self.tabs.iter().position(|t| t.read(cx).key.as_deref() == Some(key.as_str())) else {
                continue;
            };
            // attached, or on its way back from a resume the person started meanwhile
            let attached = self.tabs[i].read(cx).live() || self.tabs[i].read(cx).coming_back();
            if keeps_tab(known, attached) {
                let alive = matches!(known, Some((true, _)));
                if !attached && matches!(known, Some((false, _))) {
                    // It stays (starred, or cut off when its machine restarted), but it is not running: the tab
                    // that was trying to attach becomes the sleeping one, in the same place.
                    let old = std::mem::replace(
                        &mut self.tabs[i],
                        cx.new(|cx| TermTab::new(Start::Stopped(key.clone()), cx)),
                    );
                    old.update(cx, |t, _| t.detach());
                    self.unwatch_tab(&old);
                    let new = self.tabs[i].clone();
                    self.watch_tab(&new, cx);
                } else {
                    self.tabs[i].update(cx, |t, cx| t.checked(alive, cx));
                }
                continue;
            }
            log::info!("tabs: the chat of a reopened tab has stopped since; its tab goes");
            let tab = self.tabs.remove(i);
            tab.update(cx, |t, _| t.detach());
            self.unwatch_tab(&tab);
            if self.tab == i + 1 {
                self.focus_tab = true;
            }
            if self.tab > i {
                self.tab -= 1;
            }
            self.tab = self.tab.min(self.tabs.len());
        }
        for key in std::mem::take(&mut self.restore_left) {
            let key = self.app.read(cx).snap.latest_key(&key);
            if self.tab_for(&key, cx).is_some() {
                continue;
            }
            let (alive, star) =
                self.app.read(cx).snap.session(&key).map(|s| (s.alive, tab_stays(s))).unwrap_or_default();
            let start = if alive {
                Start::Chat(key)
            } else if star {
                Start::Stopped(key)
            } else {
                continue;
            };
            let tab = cx.new(|cx| TermTab::new(start, cx));
            self.watch_tab(&tab, cx);
            self.tabs.push(tab);
        }
        self.hide_others(cx);
        self.remember_tabs(cx);
        cx.notify();
    }

    /// Cmd+1..9: 1 the board, 2 to 8 the terminal tabs in the order the row shows them (a folded group's tabs are
    /// not counted), 9 the last one.
    fn tab_key(&mut self, n: usize, cx: &mut Context<Self>) {
        if !self.overlay.is_none() && !matches!(self.overlay, Overlay::Archive { .. }) {
            return;
        }
        let (infos, groups) = self.tab_infos(cx);
        let folded = self.folded(cx);
        let Some(to) = crate::tabgroups::tab_for_key(&infos, &groups, &folded, n) else { return };
        self.overlay = Overlay::None;
        self.set_tab(to, cx);
        // Cmd+1 is the board, also when History was what the first tab showed last.
        if n == 1 {
            self.view_board(cx);
        }
    }

    fn typing_message(&self, window: &Window, cx: &App) -> bool {
        self.float
            .as_ref()
            .or_else(|| self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)))
            .is_some_and(|tab| tab.read(cx).typing_message(window, cx))
    }

    fn front_question(&self, cx: &App) -> Option<Question> {
        let app = self.app.read(cx);
        if app.move_ask.is_some() {
            Some(Question::Move)
        } else if app.trust_ask.is_some() {
            Some(Question::Trust)
        } else if app.busy_ask.is_some() {
            Some(Question::Busy)
        } else {
            self.confirm.as_ref().map(|_| Question::Confirm)
        }
    }

    // Busy choices and the available move options, in the order drawn.
    fn option_focus(&self, cx: &App) -> FocusHandle {
        let i = self.option_count.get();
        self.option_count.set(i + 1);
        let mut handles = self.question_options.borrow_mut();
        if handles.len() == i {
            handles.push(cx.focus_handle().tab_index(0).tab_stop(true));
        }
        handles[i].clone()
    }

    fn question_tab(&self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(question) = self.front_question(cx) else { return false };
        // Drop the RefCell borrow before focus callbacks can run.
        let mut stops = self.question_options.borrow()[..self.option_count.get()].to_vec();
        if question != Question::Busy {
            stops.push(self.confirm_buttons[0].clone());
            if self.app.read(cx).move_ask.as_ref().is_none_or(|a| a.can_send()) {
                stops.push(self.confirm_buttons[1].clone());
            }
        }
        let n = stops.len();
        if n != 0 {
            let at = stops.iter().position(|f| f.is_focused(window));
            let next = if back { (at.unwrap_or(0) + n - 1) % n } else { at.map_or(0, |i| (i + 1) % n) };
            window.focus(&stops[next], cx);
            cx.notify();
        }
        true
    }

    /// A question in front of a terminal takes the keyboard from it, however it came up, and gives it back after.
    /// Otherwise the Enter meant for the question would answer whatever the program asks.
    fn question_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(question) = self.front_question(cx) {
            if self.asked != Some(question) {
                self.asked_over = None;
            }
            if self.typing_message(window, cx) {
                // Keep typing in the chat. Remember the box in case the person
                // moves to a question button before dismissing the question.
                self.asked_from = window.focused(cx);
                self.asked = Some(question);
                return;
            }
            let has = |t: &Entity<TermTab>| t.read(cx).focus.contains_focused(window, cx);
            let list = self.foryou.read(cx).focus().contains_focused(window, cx);
            let typing = list || self.tabs.iter().chain(&self.float).any(has);
            if self.asked != Some(question) || typing || !self.question_focus.contains_focused(window, cx) {
                if self.asked.is_none() {
                    self.asked_from = window.focused(cx);
                }
                // Only an Enter meant for a program or a list is let go. A question someone asked for answers at once.
                if typing {
                    self.asked_over = Some(std::time::Instant::now());
                }
                self.asked = Some(question);
                window.focus(&self.question_focus, cx);
            }
        } else if self.asked.take().is_some() {
            self.asked_over = None;
            let from = self.asked_from.take();
            // (Tab may have moved it on. A field that opened since keeps it.)
            let named = self.group_edit.is_some() || self.chat_edit.is_some();
            let finding = gpui::Focusable::focus_handle(self.sub_find.read(cx), cx).is_focused(window);
            if self.typing_message(window, cx) || self.field_focus || named || finding {
                return;
            }
            if !self.overlay.is_none() {
                if let Some(f) = from.filter(|f| self.focus.contains(f, window)) {
                    window.focus(&f, cx);
                }
                return;
            }
            let shown = self.float.as_ref().or_else(|| self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)));
            // (or the board's own list)
            let own = shown.map_or_else(|| self.foryou.read(cx).focus().clone(), |t| t.read(cx).focus.clone());
            let inside =
                |f: &&FocusHandle| **f != self.focus && self.focus.contains(f, window) && !own.contains(f, window);
            if let Some(f) = from.as_ref().filter(inside) {
                window.focus(f, cx);
                return;
            }
            if let Some(f) = from.filter(|f| own.contains(f, window)) {
                match shown.cloned() {
                    Some(t) => t.update(cx, |t, cx| t.pause_keys(cx)),
                    None => self.foryou.update(cx, |l, _| l.pause()),
                }
                return window.focus(&f, cx);
            }
            match &self.float {
                Some(f) => {
                    let h = f.read(cx).focus.clone();
                    window.focus(&h, cx)
                }
                None => self.focus_current(window, cx),
            }
        }
    }

    /// Focus where typing should go: the current terminal, or the board (also while a confirm asks something).
    fn focus_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).filter(|_| self.confirm.is_none()) {
            Some(t) => {
                let f = t.read(cx).focus.clone();
                window.focus(&f, cx);
            }
            None => {
                let page = self.setup_handle().filter(|_| self.confirm.is_none());
                window.focus(page.unwrap_or(&self.focus), cx)
            }
        }
    }

    // ---------- overlays ----------

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.sheet_from.take().filter(|_| matches!(self.overlay, Overlay::New(_) | Overlay::Palette));
        self.overlay = Overlay::None;
        self.cont_open = None;
        self.pal_chats = false;
        if let Some(f) = from.filter(|f| self.focus.contains(f, window)) {
            window.focus(&f, cx);
        } else if let Some(tab) = &self.float {
            let focus = tab.read(cx).focus.clone();
            window.focus(&focus, cx);
        } else {
            self.focus_current(window, cx);
        }
        cx.notify();
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plan_open = false;
        if self.overlay.is_none() {
            self.sheet_from = window.focused(cx);
        }
        self.overlay = Overlay::Palette;
        self.pal_chats = false;
        crate::state::find_shells(cx);
        self.pal_idx = 0;
        self.pal.update(cx, |p, cx| {
            p.set_placeholder(crate::palette::HINT, window, cx);
            p.set_value("", window, cx);
            p.focus(window, cx);
        });
        cx.notify();
    }

    /// The palette with chats only: Enter opens the chat in a terminal tab (Cmd+O).
    pub fn open_chat_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plan_open = false;
        self.menu = None;
        if self.overlay.is_none() {
            self.sheet_from = window.focused(cx);
        }
        self.overlay = Overlay::Palette;
        self.pal_chats = true;
        self.pal_idx = 0;
        self.pal_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.pal.update(cx, |p, cx| {
            p.set_placeholder(crate::palette::HINT_CHATS, window, cx);
            p.set_value("", window, cx);
            p.focus(window, cx);
        });
        cx.notify();
    }

    pub fn open_new(&mut self, machine: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.update(cx, |s, cx| s.needs_home(cx)) {
            self.add_open = false;
            cx.notify();
            return;
        }
        self.plan_open = false;
        let machine = machine.or_else(|| self.solo.clone()).or_else(|| {
            self.sel
                .as_ref()
                .filter(|_| self.pier.view.is_none())
                .and_then(|k| k.split_once(':').map(|(m, _)| m.to_string()))
        });
        if self.quick_yields(machine.is_none(), window, cx) {
            return;
        }
        let app = self.app.clone();
        let sheet = cx.new(|cx| NewSheet::new(app, machine, window, cx));
        self.show_sheet(sheet, window, cx);
    }

    pub fn show_sheet(&mut self, sheet: Entity<NewSheet>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(&sheet, window, |this, _, ev: &SheetEvent, window, cx| match ev {
            SheetEvent::Close => this.close_overlay(window, cx),
            SheetEvent::Started { job, machine, label, title } => {
                this.open_job_terminal(job.clone(), machine.clone(), label.clone(), title.clone(), cx)
            }
            // (the harbor's box only)
            SheetEvent::More | SheetEvent::Failed(_) => {}
        });
        self.sheet_sub = Some(sub);
        self.sheet_from = window.focused(cx);
        sheet.update(cx, |s, cx| s.focus_message(window, cx));
        self.overlay = Overlay::New(sheet);
        cx.notify();
    }

    /// From Files: New with that machine and folder picked.
    pub fn open_new_in(&mut self, machine: String, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new(Some(machine.clone()), window, cx);
        if let Overlay::New(s) = &self.overlay {
            s.update(cx, |s, cx| {
                s.set_machine(machine, cx);
                s.preset_folder(folder, cx);
            });
        }
    }

    pub fn open_master(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.plan_open = false;
        self.cont_open = None;
        window.focus(&self.focus, cx);
        let app = self.app.clone();
        let page = cx.new(|cx| crate::master::Page::new(app, id, window, cx));
        self.sheet_sub = Some(cx.subscribe_in(&page, window, |this, _, event: &crate::master::Event, window, cx| {
            this.close_overlay(window, cx);
            if let crate::master::Event::Chat(key, title) = event {
                if this.app.read(cx).snap.session(key).is_some() || this.tab_for(key, cx).is_some() {
                    this.open_terminal(key.clone(), false, cx);
                } else if let Some((m, sid)) = key.split_once(':') {
                    let label = this.app.read(cx).snap.machine(m).map_or_else(|| m.to_string(), |m| m.label.clone());
                    let start = Start::Worker { machine: m.into(), sid: sid.into(), label, title: title.clone() };
                    let tab = cx.new(|cx| TermTab::new(start, cx));
                    this.add_tab(tab, cx);
                }
            }
        }));
        self.overlay = Overlay::Master(page);
        cx.notify();
    }

    /// Prepare a computer for a project (#226): read-only inspection first, explicit approval before running.
    pub fn open_prep(
        &mut self,
        machine: String,
        folder: String,
        project: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plan_open = false;
        self.menu = None;
        self.cont_open = None;
        let app = self.app.clone();
        let modal = cx.new(|cx| crate::prep::PrepModal::new(app, machine, folder, project, cx));
        let sub = cx.subscribe_in(&modal, window, |this, _, ev: &crate::prep::PrepEvent, window, cx| match ev {
            crate::prep::PrepEvent::Close => this.close_overlay(window, cx),
        });
        self.sheet_sub = Some(sub);
        self.overlay = Overlay::Prep(modal);
        cx.notify();
    }

    /// "This continues..." for the chat at `key`.
    pub fn open_link(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.read(cx).snap.session(&key).is_none() {
            return;
        }
        self.plan_open = false;
        self.menu = None;
        self.cont_open = None;
        let app = self.app.clone();
        let sheet = cx.new(|cx| LinkSheet::new(app, key, window, cx));
        let sub = cx.subscribe_in(&sheet, window, |this, _, ev: &LinkEvent, window, cx| match ev {
            LinkEvent::Close => this.close_overlay(window, cx),
        });
        self.sheet_sub = Some(sub);
        sheet.update(cx, |s, cx| s.focus(window, cx));
        self.overlay = Overlay::Link(sheet);
        cx.notify();
    }

    pub fn open_archive(&mut self, tab: ArcTab, key: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.plan_open = false;
        let key = key.or_else(|| crate::archive::rows(self.app.read(cx), tab).into_iter().next());
        self.overlay = Overlay::Archive { tab, key };
        self.cont_open = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn tear(&mut self, machine: String, cx: &mut Context<Self>) {
        let label = self.app.read(cx).snap.label_of(&machine).unwrap_or_else(|| machine.clone());
        open_window(Some(machine), cx);
        self.app.update(cx, |s, cx| s.toast(format!("Opened the {label} lane in its own window"), None, false, cx));
    }

    /// What an inspector button does.
    pub fn run_action(&mut self, id: ActionId, key: String, cx: &mut Context<Self>) {
        // (a key or a menu can ask for what the inspector shows greyed out)
        if !acts::works_away(id) && self.app.update(cx, |s, cx| s.needs_home(cx)) {
            return;
        }
        let app = self.app.read(cx);
        match id {
            ActionId::Fresh => {
                if let Some(c) = app.fresh_confirm(&key) {
                    self.confirm = Some((key, c));
                    self.confirm_chrome = false;
                    self.confirm_here = false;
                    self.confirm_close = None;
                    self.confirm_leave = None;
                }
            }
            ActionId::Continue => {
                self.cont_open = if self.cont_open.as_deref() == Some(key.as_str()) { None } else { Some(key) };
            }
            ActionId::Newer => {
                if let Some(n) = app.snap.replaced_row(&key).and_then(|r| r.newer_key()) {
                    self.overlay = Overlay::None;
                    self.select(Some(n), cx);
                }
            }
            ActionId::Terminal => return self.open_terminal(key, false, cx),
            ActionId::ResumeOpen => return self.open_terminal(key, true, cx),
            ActionId::Link => {
                self.menu = None;
                self.pending_link = Some(key);
            }
            ActionId::Rename => {
                self.menu = None;
                self.pending_rename = Some(key);
            }
            ActionId::Dismiss => {
                self.app.update(cx, |s, cx| s.act(ActionId::Dismiss, &key, cx));
                if self.sel.as_deref() == Some(key.as_str()) {
                    self.sel = None;
                }
                if let Overlay::Archive { tab, key: k } = &mut self.overlay {
                    if k.as_deref() == Some(key.as_str()) {
                        *k = None;
                    }
                    let _ = tab;
                }
            }
            _ => self.app.update(cx, |s, cx| s.act(id, &key, cx)),
        }
        cx.notify();
    }

    /// Screenshot states for visual checks (SB_SHOT=inspector,palette,new,model[=more],archive,plan,confirm).
    /// What the board's plain keys depend on, as it stands now.
    fn key_state(&self, cx: &App) -> KeyState {
        let app = self.app.read(cx);
        KeyState {
            board: self.tab == 0 && self.main == Main::Board && self.pier.view.is_none(),
            harbor: self.pier.view.is_some(),
            sheet: !matches!(self.overlay, Overlay::None | Overlay::Archive { .. }),
            confirm: self.front_question(cx).is_some(),
            naming: self.ask_focus || self.group_edit.is_some() || self.chat_edit.is_some(),
            field_focus: self.field_focus,
            // The flags drawer and the empty board's address field (firstrun.rs).
            drawer: self.flags.is_some()
                || self.type_open
                || self.foryou.read(cx).is_open()
                || self.waiting.read(cx).is_open()
                || self.limit_switch.read(cx).is_open(),
            asking: self.setup.is_some() || app.trust_ask.is_some() || app.busy_ask.is_some() || app.move_ask.is_some(),
            float: self.float.is_some(),
            machines: !app.snap.machines.is_empty(),
        }
    }

    /// "Board", plus "keys" while the arrows and Tab are the board's (nav_keys_ok), plus "letters" while its
    /// single-letter shortcuts are safe: nothing in the window that takes typing (letter_keys_ok).
    fn key_context(&self, cx: &App) -> gpui::KeyContext {
        let mut kc = gpui::KeyContext::new_with_defaults();
        kc.add("Board");
        kc.add(self.voice.read(cx).key(cx));
        let s = self.key_state(cx);
        if s.confirm {
            kc.add("confirming");
        }
        if self.menu.is_some() {
            kc.add("cardMenu");
            return kc;
        }
        if nav_keys_ok(&s) {
            kc.add("keys");
        }
        if letter_keys_ok(&s) {
            kc.add("letters");
        }
        if letter_keys_ok(&KeyState { board: s.harbor, ..s }) {
            kc.add("harbor");
        }
        kc
    }

    fn apply_offline_shot(&self, cx: &mut Context<Self>) {
        let needs = {
            let snap = &self.app.read(cx).snap;
            snap.machines
                .iter()
                .any(|m| (m.name == "tower" && m.online != Some(false)) || (m.name == "laptop" && m.slow != Some(true)))
        };
        if !needs {
            return;
        }
        self.app.update(cx, |s, _| {
            for m in &mut s.snap.machines {
                if m.name == "tower" {
                    m.online = Some(false);
                    m.error = Some("Tower can't be reached right now.".into());
                } else if m.name == "laptop" {
                    m.slow = Some(true);
                }
            }
        });
    }

    fn ensure_new_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<NewSheet>> {
        if !matches!(&self.overlay, Overlay::New(_)) {
            self.open_new(None, window, cx);
        }
        match &self.overlay {
            Overlay::New(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn apply_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shot) = self.shot.clone() else { return };
        if self.app.read(cx).snap.machines.is_empty() {
            return;
        }
        self.shot = None;
        for part in shot.split(',') {
            let (what, arg) = part.split_once('=').unwrap_or((part, ""));
            match what {
                "inspector" => {
                    let key = if arg.is_empty() {
                        self.order(cx).into_iter().nth(2)
                    } else {
                        Some(arg.replacen('/', ":", 1))
                    };
                    self.select(key, cx);
                }
                "palette" => {
                    self.open_palette(window, cx);
                    if !arg.is_empty() {
                        self.pal.update(cx, |p, cx| p.set_value(arg, window, cx));
                    }
                }
                "new" => self.open_new(None, window, cx),
                "quick" => {
                    self.open_quick(window, cx);
                    if arg != "empty"
                        && let Some((q, _)) = &self.pier.quick
                    {
                        let text =
                            if arg.is_empty() { "Check the photo export tests and list what still fails" } else { arg };
                        q.update(cx, |q, cx| q.set_message(text, window, cx));
                    }
                }
                // The page of a chat over ACP ("chat=<machine>/<sid>" or "chatpage"), with messages and tool activity.
                "chat" | "chatpage" => {
                    let key = if arg.is_empty() {
                        let app = self.app.read(cx);
                        app.snap
                            .sessions()
                            .into_iter()
                            .find(|s| s.is_acp())
                            .map(|s| s.key.clone())
                            .or_else(|| self.order(cx).into_iter().next())
                    } else {
                        Some(arg.replacen('/', ":", 1))
                    };
                    if let Some(k) = key {
                        self.open_terminal(k, false, cx);
                    }
                }
                "job" => {
                    let id = if arg.is_empty() {
                        self.app.read(cx).snap.master_jobs.first().map(|j| j.id.clone()).unwrap_or_default()
                    } else {
                        arg.to_string()
                    };
                    self.open_master(id, window, cx);
                }
                "prep" => {
                    let (machine, folder, project) = {
                        let snap = &self.app.read(cx).snap;
                        snap.projects
                            .first()
                            .and_then(|p| {
                                p.copies.first().map(|c| (c.machine.clone(), c.folder.clone(), Some(p.id.clone())))
                            })
                            .unwrap_or_else(|| ("studio".into(), "switchboard".into(), Some("proj-switchboard".into())))
                    };
                    self.open_prep(machine, folder, project, window, cx);
                }
                "activity" => {
                    self.notices_open = true;
                }
                "shared" => {
                    cx.defer(|cx| crate::settings::open_at(crate::settings::Section::SharedFiles, cx));
                }
                "schedules" | "waiting" => self.waiting.update(cx, |w, cx| w.show(window, cx)),
                "limit-switch" => {
                    let key = if arg.is_empty() {
                        let app = self.app.read(cx);
                        app.snap
                            .sessions()
                            .into_iter()
                            .find(|s| s.at_limit.is_some())
                            .map(|s| s.key.clone())
                            .or_else(|| self.order(cx).into_iter().next())
                    } else {
                        Some(arg.replacen('/', ":", 1))
                    };
                    if let Some(k) = key {
                        self.limit_switch.update(cx, |ls, cx| {
                            #[cfg(feature = "shots")]
                            ls.shot_show(k, window, cx);
                            #[cfg(not(feature = "shots"))]
                            ls.show(k, window, cx);
                        });
                    }
                }
                "projects" | "by-project" => {
                    self.app.update(cx, |s, _| s.settings.group_by_project = true);
                }
                "offline" => {
                    self.shot_offline = true;
                    self.apply_offline_shot(cx);
                }
                "antigravity" | "opencode" | "copilot" => {
                    let agent = sb_core::accounts::Agent::parse(Some(what));
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| {
                            s.pick_agent(agent, cx);
                            let mut arg = arg.split('/');
                            if let Some(m) = arg.next().filter(|m| !m.is_empty()) {
                                s.set_machine(m.to_string(), cx);
                            }
                            if let Some(model) = arg.next() {
                                s.shot_agy(model, arg.next().unwrap_or_default(), cx);
                            }
                        });
                    }
                }
                "ultra" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.set_mode("ultracode", cx));
                    }
                }
                "switcher" => {
                    // The New sheet's account switcher open, "switcher=<folder>" on that folder.
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.shot_switcher(arg, cx));
                    }
                }
                // more: the New sheet's More options open with some set; more=codex/<account>, a Codex chat's options.
                "more" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        let acct = arg.strip_prefix("codex/").map(str::to_string);
                        s.update(cx, |s, cx| s.shot_more(acct, window, cx));
                    }
                }
                "model" => {
                    // The New sheet's model menu open, "model=more" with its older versions shown.
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.shot_model_menu(arg == "more", cx));
                    }
                }
                "archive" => {
                    self.open_archive(if arg == "rep" { ArcTab::Replaced } else { ArcTab::Older }, None, window, cx)
                }
                "plan" => self.open_plan(cx),
                "confirm" => {
                    let key = if !arg.is_empty() {
                        Some(arg.replacen('/', ":", 1))
                    } else {
                        self.sel.clone().or_else(|| {
                            let order = self.order(cx);
                            let app = self.app.read(cx);
                            order
                                .iter()
                                .find(|k| app.fresh_confirm(k).is_some())
                                .cloned()
                                .or_else(|| order.into_iter().next())
                        })
                    };
                    if let Some(k) = key {
                        self.select(Some(k.clone()), cx);
                        self.run_action(ActionId::Fresh, k, cx);
                    }
                }
                "busy" => {
                    // What the server answers when a stop would cut off a chat's work (the fake fleet has no busy verb).
                    let key = self.sel.clone().unwrap_or_default();
                    let info = sb_core::BusyInfo {
                        subagents: vec!["Research PPF shops".into(), "Audit the hub logs".into()],
                        commands: vec!["background command".into()],
                        summary: "2 subagents and 1 background command are still running.".into(),
                        ..Default::default()
                    };
                    self.app.update(cx, |s, cx| {
                        s.busy_ask = Some(crate::state::BusyAsk {
                            what: "Stop it",
                            message: "2 subagents and 1 background command are still running. Stop it when they finish, or now, which cuts them off.".into(),
                            busy: vec![info],
                            retry: crate::state::BusyRetry::Act { id: ActionId::Stop, key },
                        });
                        cx.notify();
                    });
                }
                "continue" => {
                    let key = if !arg.is_empty() {
                        Some(arg.replacen('/', ":", 1))
                    } else {
                        self.sel.clone().or_else(|| self.order(cx).into_iter().next())
                    };
                    if let Some(k) = key {
                        self.select(Some(k.clone()), cx);
                        self.cont_open = Some(k);
                    }
                }
                // term=<machine:sid>: open that chat's terminal; term without a key, the selected chat's.
                #[cfg(feature = "shots")]
                "formatted" | "grid" => {
                    // Use the same fixture and the normal provider gate for both views.
                    let key = arg.replacen('/', ":", 1);
                    self.app.update(cx, |s, _| {
                        if what == "formatted" {
                            s.settings.chat_views.insert(key.clone());
                        } else {
                            s.settings.chat_views.remove(&key);
                        }
                    });
                    self.open_terminal(key, false, cx);
                }
                "term" => {
                    // (machine/sid also works: the shots script splits its arguments on ':')
                    if let Some(k) = if arg.is_empty() {
                        self.sel.clone().or_else(|| self.order(cx).into_iter().next())
                    } else {
                        Some(arg.replacen('/', ":", 1))
                    } {
                        self.open_terminal(k, false, cx);
                    }
                }
                // Tab groups: fold=<group id> folds one; groupmenu=<group id> opens its chip's menu; tabmenu=<i>
                // opens tab i's menu, tabmenu=<i>/sub with its "Add to group" list.
                // live=<run|warm|warmend|cold|wait|parked>: the shown terminal's strip in that state.
                "live" => {
                    if let Some(tb) = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).cloned() {
                        tb.update(cx, |tb, cx| tb.shot_live(arg, cx));
                    }
                }
                // models: the shown chat's model panel; models=codex with that provider's handover, models=sub.
                "models" => {
                    if let Some(tb) = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).cloned() {
                        let (sw, step) = (tb.read(cx).switcher(cx), arg.to_string());
                        // once the bar was drawn: that is when it knows its chat
                        cx.spawn_in(window, async move |_, cx| {
                            cx.background_executor().timer(std::time::Duration::from_millis(900)).await;
                            let _ = cx.update(|window, cx| sw.update(cx, |s, cx| s.shot("", window, cx)));
                            cx.background_executor().timer(std::time::Duration::from_millis(700)).await;
                            let _ = cx.update(|window, cx| sw.update(cx, |s, cx| s.shot(&step, window, cx)));
                        })
                        .detach();
                    }
                }
                // foryou: what the shown chat (on the board, every chat) needs from the person.
                "foryou" => {
                    let tb = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i));
                    let list = tb.map_or_else(|| self.foryou.clone(), |tb| tb.read(cx).for_you(cx));
                    list.update(cx, |l, cx| l.show(window, cx));
                }
                // changes: the shown chat's code changes (opens a chat tab first if on the board).
                "changes" => {
                    if self.tab == 0 || !arg.is_empty() {
                        let key = if !arg.is_empty() {
                            Some(arg.replacen('/', ":", 1))
                        } else {
                            self.sel.clone().or_else(|| self.order(cx).into_iter().next())
                        };
                        if let Some(k) = key {
                            self.open_terminal(k, false, cx);
                        }
                    }
                    if let Some(tb) = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).cloned() {
                        tb.update(cx, |tb, cx| tb.view_changes(cx));
                    }
                }
                "fold" => self.toggle_fold(arg, cx),
                "groupmenu" => self.group_menu = Some((arg.to_string(), gpui::point(px(360.), px(ui::header() - 6.)))),
                // rename=<i>: tab i with its name field open; rename=<machine/sid>: that chat's, where it would open.
                "rename" => match arg.parse::<usize>() {
                    Ok(i) => self.rename_tab(i, window, cx),
                    Err(_) => self.rename_chat(arg.replacen('/', ":", 1), window, cx),
                },
                // groupname=<group id>: its chip with the name field open.
                "groupname" => self.edit_group_name(arg.to_string(), window, cx),
                "tabmenu" => {
                    let (i, sub) = arg.split_once('/').unwrap_or((arg, ""));
                    if let Ok(i) = i.parse::<usize>() {
                        self.open_tab_menu(i, gpui::point(px(420.), px(ui::header() - 8.)), cx);
                        self.tab_menu_sub = sub == "sub";
                    }
                }
                // termstop=<machine/sid>: the tab a starred chat that stopped comes back as on launch.
                "termstop" => {
                    let key = arg.replacen('/', ":", 1);
                    let tab = cx.new(|cx| TermTab::new(Start::Stopped(key), cx));
                    self.add_tab(tab, cx);
                }
                "chats" => self.open_chat_palette(window, cx),
                // Lanes and the parity pass: flags (the drawer for the selected chat), flagpick (a pending change),
                // history, add (the + menu), stoparm (an armed stop).
                "flags" => {
                    let k = self.sel.clone().or_else(|| self.order(cx).into_iter().nth(1));
                    if let Some(k) = k {
                        self.open_flags(k, cx);
                    }
                }
                // menu (the right-click menu on the first cold chat with costs), menu=<machine/sid>.
                "menu" => {
                    let now = AppState::now();
                    let k = if arg.is_empty() {
                        self.order(cx).into_iter().find(|k| {
                            self.app
                                .read(cx)
                                .snap
                                .session(k)
                                .is_some_and(|s| s.cost.is_some() && s.cache_left(now) == 0 && !s.alive)
                        })
                    } else {
                        Some(arg.replacen('/', ":", 1))
                    };
                    if let Some(k) = k {
                        self.open_menu(k, gpui::point(px(420.), px(200.)), cx);
                    }
                }
                "history" => self.view_history(cx),
                // said=<text>: History's Messages with that search.
                "said" => self.look_for(arg.to_string(), window, cx),
                // harbor: the harbor; harbor=<machine>/<chat> with its card; harbor=box with the box typed into.
                "harbor" => {
                    self.show_harbor(true, window, cx);
                    if arg == "box" {
                        self.open_quick(window, cx);
                        if let Some((q, _)) = &self.pier.quick {
                            q.update(cx, |q, cx| q.set_message("Fix the date test", window, cx));
                        }
                    } else if !arg.is_empty() {
                        self.harbor_pick(Some(&arg.replacen('/', ":", 1)));
                    }
                }
                // popout: the first chat's details in their own window, opened the way the sheet's button does it.
                "popout" => {
                    let k = self.order(cx).into_iter().next();
                    self.select(k, cx);
                    self.pop_out(cx);
                }
                // sent: every machine's "Sent by Claude" line open; sent=<machine>: that one's.
                "sent" => {
                    if arg.is_empty() {
                        self.sent_open = self.app.read(cx).snap.machines.iter().map(|m| m.name.clone()).collect();
                    } else {
                        self.sent_open.insert(arg.to_string());
                    }
                }
                // subs: every group open; subs=auto: as they are; subs=fold: every group folded; subs=list or
                // subs-list: the list of the chat that has the most.
                "subs" | "subs-list" => {
                    let b = self.board(cx);
                    let parents: Vec<String> = b.subs.keys().cloned().collect();
                    let list_mode = what == "subs-list" || arg == "list";
                    if list_mode {
                        let target = parents
                            .iter()
                            .max_by_key(|k| b.under(k).len())
                            .cloned()
                            .or_else(|| self.order(cx).into_iter().next());
                        if let Some(k) = target {
                            self.open_subs(&k, false, Default::default(), cx);
                        }
                    } else {
                        match arg {
                            "auto" => {}
                            "fold" => self.app.update(cx, |s, _| {
                                s.settings.open_subs.clear();
                                s.settings.folded_subs = parents;
                            }),
                            _ => self.app.update(cx, |s, _| {
                                s.settings.folded_subs.clear();
                                s.settings.open_subs = parents;
                            }),
                        }
                    }
                }
                "add" => self.add_open = true,
                // addterm: the chevron's menu, the shells first. local=<n>: n tabs with a shell on this computer.
                "addterm" => {
                    crate::state::find_shells(cx);
                    self.add_open = true;
                    self.add_terms = true;
                }
                "local" => {
                    for _ in 0..arg.parse::<usize>().unwrap_or(1).max(1) {
                        self.open_local(None, cx);
                    }
                }
                "appmenu" => self.app_menu_open = true,
                "files" => cx.defer(crate::files::open_files),
                // newin=<machine>/<folder>: New in that folder, as Files' New chat here does.
                "newin" => {
                    let (m, f) = arg.split_once('/').unwrap_or((arg, ""));
                    self.open_new_in(m.to_string(), f.to_string(), window, cx);
                }
                // newtrust: the New sheet's trust question for the folder it is in.
                "newtrust" => {
                    if let Overlay::New(sheet) = &self.overlay {
                        sheet.update(cx, |s, cx| s.start(window, cx));
                    }
                }
                // trust=<declined 0|1>: Continue's trust question over the board.
                "trust" => {
                    let key = self.sel.clone().unwrap_or_default();
                    self.app.update(cx, |s, cx| {
                        s.trust_ask = Some(crate::state::TrustAsk {
                            shown: "~/Documents/Papers".into(),
                            declined: arg == "1",
                            on: "Studio".into(),
                            retry: crate::state::TrustRetry::Continue {
                                key,
                                to: "studio".into(),
                                when: None,
                                mode: None,
                                carry_work: false,
                                allow_ignored: Vec::new(),
                                request_id: "req1".into(),
                            },
                        });
                        cx.notify();
                    });
                }
                "update" | "update-open" => {
                    self.app.update(cx, |s, _| {
                        s.update = Some(sb_core::update::Offer {
                            from: sb_core::version().into(),
                            version: "9.0.0".into(),
                            size: 1,
                            build: "20261013120000".into(),
                            built: Some(AppState::now() - 3600.),
                            url: String::new(),
                            sha256: String::new(),
                            file: "Switchboard-mac.zip".into(),
                            page: String::new(),
                        })
                    });
                    self.update_open = what == "update-open" || arg == "open";
                }
                // settings=machine/<name> opens a machine's page; settings=pick/<name>/<path> its folder picker there.
                "settings" if arg.starts_with("machine/") || arg.starts_with("pick/") => {
                    let mut it = arg.splitn(3, '/');
                    let (what, name, path) = (
                        it.next().unwrap_or_default().to_string(),
                        it.next().unwrap_or_default().to_string(),
                        it.next().unwrap_or_default().to_string(),
                    );
                    cx.defer(move |cx| crate::settings::open_machine_at(name, (what == "pick").then_some(path), cx));
                }
                // settings=answers/<name>: that page at the switch for answering Claude's questions.
                "settings" if arg.starts_with("answers/") => {
                    let name = arg["answers/".len()..].to_string();
                    cx.defer(move |cx| {
                        crate::settings::open_answers(name, sb_core::accounts::Agent::Claude, cx);
                    });
                }
                "settings" => {
                    let sec = match arg {
                        "new" => crate::settings::Section::NewSessions,
                        "projects" => crate::settings::Section::Projects,
                        "context" => crate::settings::Section::Context,
                        "terminal" => crate::settings::Section::Terminal,
                        "machines" => crate::settings::Section::Machines,
                        "connections" => crate::settings::Section::Connections,
                        "devices" => crate::settings::Section::Devices,
                        "notifications" => crate::settings::Section::Notifications,
                        "chrome" => crate::settings::Section::Chrome,
                        "library" => crate::settings::Section::Library,
                        "shared" => crate::settings::Section::SharedFiles,
                        "budget" => crate::settings::Section::Budget,
                        "updates" => crate::settings::Section::Updates,
                        "server" => crate::settings::Section::Server,
                        "privacy" => crate::settings::Section::Privacy,
                        _ => crate::settings::Section::Appearance,
                    };
                    cx.defer(move |cx| crate::settings::open_at(sec, cx));
                }
                // about: the About window.
                "about" => cx.defer(crate::about::open),
                // accounts: the Accounts window; accounts=<id> with its details, accounts=add/<step> (addcodex/<step>, addagy/1,
                // addsilk/<step>), accounts=key/<id> (Replace key), accounts=remove/<id>.
                "accounts" => {
                    let (focus, show) = match arg.split_once('/') {
                        Some(("add", n)) => (
                            None,
                            Some(crate::accounts::Show::Add(n.parse().unwrap_or(1), sb_core::accounts::Agent::Claude)),
                        ),
                        Some(("addcodex", n)) => (
                            None,
                            Some(crate::accounts::Show::Add(n.parse().unwrap_or(1), sb_core::accounts::Agent::Codex)),
                        ),
                        Some(("addagy", n)) => (
                            None,
                            Some(crate::accounts::Show::Add(
                                n.parse().unwrap_or(1),
                                sb_core::accounts::Agent::Antigravity,
                            )),
                        ),
                        Some(("addsilk", n)) => (
                            None,
                            Some(crate::accounts::Show::Add(n.parse().unwrap_or(1), sb_core::accounts::Agent::Silk)),
                        ),
                        Some(("key", id)) => (Some(id.to_string()), Some(crate::accounts::Show::Key(id.to_string()))),
                        Some(("remove", id)) => {
                            (Some(id.to_string()), Some(crate::accounts::Show::Remove(id.to_string())))
                        }
                        _ if arg.is_empty() => (None, None),
                        _ => (Some(arg.to_string()), None),
                    };
                    cx.defer(move |cx| crate::accounts::open_with(focus, show, cx));
                }
                // agents=<step>: Install & sign in, at that step with made-up
                // progress (pick, opencode, copilot, install, sign, code, refused, done).
                #[cfg(feature = "shots")]
                "agents" => {
                    let step = arg.to_string();
                    cx.defer(move |cx| crate::agents_win::shot(&step, cx));
                }
                // choose: the New sheet's folder chooser; choose=add, adding an extra folder.
                "choose" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.open_chooser(arg == "add", window, cx));
                    }
                }
                // pick: the New sheet's tools on Pick.
                "pick" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.shot_pick(cx));
                    }
                }
                "stoparm" => {
                    if let Some(k) = self.sel.clone() {
                        self.arm_stop(format!("ins-{k}"), cx);
                    }
                }
                // v2: link (the picker for the selected chat), link=<query>; auto (the New sheet on Auto).
                "link" => {
                    if let Some(k) = self.sel.clone() {
                        self.open_link(k, window, cx);
                        if let (Overlay::Link(l), false) = (&self.overlay, arg.is_empty()) {
                            l.clone().update(cx, |l, cx| l.set_query(arg, window, cx));
                        }
                    }
                }
                "auto" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.pick_auto(cx));
                    }
                }
                "msg" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.set_message(arg, window, cx));
                    }
                }
                // chrome: Claude in Chrome on; chrome=set also opens the list of machines to prefer for it.
                "chrome" => {
                    if let Some(s) = self.ensure_new_sheet(window, cx) {
                        s.update(cx, |s, cx| s.shot_chrome(arg == "set", cx));
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }
}

// ---------- rendering ----------

// One frame only. The chip and the open Usage panel read the same board.
#[derive(Default)]
pub(crate) struct FrameUsage(std::cell::OnceCell<Vec<sb_core::accounts::UsageGroup>>);

impl FrameUsage {
    fn groups(&self, build: impl FnOnce() -> Vec<sb_core::accounts::UsageGroup>) -> &[sb_core::accounts::UsageGroup] {
        self.0.get_or_init(build)
    }
}

impl Ctx<'_> {
    pub fn usage_groups(&self) -> &[sb_core::accounts::UsageGroup] {
        self.usage.groups(|| self.app.usage_groups())
    }
}

#[test]
fn usage_is_grouped_once_per_frame() {
    let mut calls = 0;
    for _ in 0..2 {
        let usage = FrameUsage::default();
        for _ in 0..2 {
            usage.groups(|| {
                calls += 1;
                Vec::new()
            });
        }
    }
    assert_eq!(calls, 2);
}

pub struct Ctx<'a> {
    pub(crate) usage: FrameUsage,
    pub t: Theme,
    pub app: &'a AppState,
    pub now: f64,
    pub cx: &'a Context<'a, BoardView>,
    /// Inner width of a board card, for dropping chips whole instead of clipping them.
    pub card_w: f32,
}

/// `shots` builds: once live data is in and the SB_SHOT state is open, lets the motion settle (SB_SHOT_DELAY ms,
/// default 1800), then either saves one frame to SB_SHOT_OUT and quits, or runs the SB_DRIVE script: steps separated
/// by ';' or newlines, each one of
///   wait <ms> | key <keystroke, e.g. cmd-k, escape, j> | type <text> | move <x> <y> | click <x> <y> [n]
///   | rclick <x> <y> | scroll <x> <y> <dy> | drag <x0> <y0> <x1> <y1> [mods] | drop <x> <y> <path>... | resize <w> <h>
///   | shot <file.png> | winshot <window> <file.png> | in <window> <key|move|down|drag|up|click|scroll> ...
///   | lane <machine> | quit
/// Coordinates are window points (a 2x frame divided by 2). Input goes through Window::dispatch_event, the same path
/// real mouse and keyboard events take, and frames are the GPU renderer's own output (on Linux, the X screen).
#[cfg(feature = "shots")]
fn x_screen_shot(path: &std::path::Path) -> bool {
    std::env::var_os("DISPLAY").is_some()
        && std::process::Command::new("import").arg("-window").arg("root").arg(path).status().is_ok_and(|s| s.success())
}

/// The window a drive step names: settings (the default), about, files, pair, history, or lane (the lane window
/// opened last).
#[cfg(feature = "shots")]
fn shot_window(which: &str, app: &Entity<AppState>, cx: &App) -> Option<gpui::AnyWindowHandle> {
    match which {
        "about" => app.read(cx).about_win,
        "accounts" => app.read(cx).accounts_win,
        "agents" => app.read(cx).agents_win,
        "files" => app.read(cx).files_win,
        "pair" => app.read(cx).pair_win,
        "history" => app.read(cx).browser_win,
        // (the board's own window is the one being driven, which cannot be read from here: it is not a lane)
        "lane" => cx.windows().into_iter().rev().find(|h| {
            h.downcast::<BoardView>().and_then(|w| w.read(cx).ok().map(|v| v.solo.is_some())).unwrap_or(false)
        }),
        _ => app.read(cx).settings_win,
    }
}

#[cfg(feature = "shots")]
fn capture_when_ready(out: std::path::PathBuf, window: &mut Window, cx: &mut Context<BoardView>) {
    use std::time::{Duration, Instant};
    let settle = std::env::var("SB_SHOT_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(1800u64);
    let script = std::env::var("SB_DRIVE").ok().filter(|s| !s.trim().is_empty());
    cx.spawn_in(window, async move |this, cx| {
        let start = Instant::now();
        loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            // A Mac window that is behind others or on a sleeping display draws no frames on its own, and the
            // SB_SHOT state is applied while drawing: draw, so the state does not wait out the whole 20 s.
            if cfg!(target_os = "macos") {
                let _ = cx.update(|window, cx| window.draw(cx).clear(cx));
            }
            let ready =
                this.update(cx, |v, cx| v.shot.is_none() && (v.find_shot || v.app.read(cx).live)).unwrap_or(true);
            if ready || start.elapsed() > Duration::from_secs(20) {
                break;
            }
        }
        cx.background_executor().timer(Duration::from_millis(settle)).await;
        let steps: Vec<String> = match &script {
            Some(s) => s.split([';', '\n']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
            None => vec![format!("shot {}", out.display()), "quit".into()],
        };
        for step in steps {
            let mut it = step.splitn(2, ' ');
            let verb = it.next().unwrap_or("");
            let rest = it.next().unwrap_or("").trim().to_string();
            let nums: Vec<f32> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
            let at = |i: usize| {
                gpui::point(px(nums.get(i).copied().unwrap_or(0.)), px(nums.get(i + 1).copied().unwrap_or(0.)))
            };
            match verb {
                "wait" => {
                    cx.background_executor()
                        .timer(Duration::from_millis(nums.first().copied().unwrap_or(300.) as u64))
                        .await
                }
                "browse" => {
                    let _ = cx.update(|_, cx| crate::browser::open(cx));
                }
                // lane <machine>: that computer's lane in a window of its own ("lane" names it for winshot and in).
                "lane" => {
                    let _ = this.update(cx, |v, cx| v.tear(rest.clone(), cx));
                }
                "files" => {
                    let _ = cx.update(|_, cx| crate::files::open_files(cx));
                }
                "pair" => {
                    let _ = cx.update(|_, cx| crate::files::open_pair(cx));
                }
                "quit" => {
                    let _ = cx.update(|_, cx| cx.quit());
                    return;
                }
                "shot" => {
                    let path = std::path::PathBuf::from(&rest);
                    let _ = cx.update(|window, cx| {
                        // A Mac whose display sleeps draws no frames on its own, so the frame would lag one step
                        // behind: draw the latest state first.
                        if cfg!(target_os = "macos") {
                            window.draw(cx).clear(cx);
                        }
                        match window.render_to_image() {
                            Ok(img) => match img.save(&path) {
                                Ok(()) => {
                                    eprintln!("sb-shot saved {} ({}x{})", path.display(), img.width(), img.height())
                                }
                                Err(e) => eprintln!("sb-shot could not save {}: {e}", path.display()),
                            },
                            // Linux has no offscreen frame: grab the X screen instead (tests run alone on Xvfb).
                            Err(_) if cfg!(target_os = "linux") && x_screen_shot(&path) => {
                                eprintln!("sb-shot saved {} (X screen)", path.display())
                            }
                            Err(e) => eprintln!("sb-shot could not render: {e:#}"),
                        }
                    });
                }
                // winshot <settings|about|files|pair|history|lane> <path>: a frame of that window instead of the board's.
                "winshot" => {
                    let (which, path) = rest.split_once(' ').unwrap_or((rest.as_str(), ""));
                    let path = std::path::PathBuf::from(path);
                    let which = which.to_string();
                    let _ = cx.update(|_, cx| {
                        let app = crate::state::app(cx);
                        let h = shot_window(&which, &app, cx);
                        let Some(h) = h else {
                            eprintln!("sb-shot no {which} window");
                            return;
                        };
                        let r = h.update(cx, |_, window, cx| {
                            if cfg!(target_os = "macos") {
                                window.draw(cx).clear(cx);
                            }
                            window.render_to_image()
                        });
                        match r {
                            Ok(Ok(img)) => match img.save(&path) {
                                Ok(()) => {
                                    eprintln!("sb-shot saved {} ({}x{})", path.display(), img.width(), img.height())
                                }
                                Err(e) => eprintln!("sb-shot could not save {}: {e}", path.display()),
                            },
                            // Linux: the X screen, where this window is in front.
                            Ok(Err(_)) if cfg!(target_os = "linux") && x_screen_shot(&path) => {
                                eprintln!("sb-shot saved {} (X screen)", path.display())
                            }
                            Ok(Err(e)) => eprintln!("sb-shot could not render: {e:#}"),
                            Err(e) => eprintln!("sb-shot no {which} window: {e:#}"),
                        }
                    });
                }
                // in <settings|about|files|pair|history|lane> <key k | move x y | down x y | drag x y | up x y | click x y
                // | scroll x y dy>: the same input, sent to that window instead of the board's. down, drag (a move
                // with the button held) and up are separate steps, so a frame can be taken in the middle of a drag.
                "in" => {
                    let mut w = rest.splitn(3, ' ');
                    let mut word = || w.next().unwrap_or("").to_string();
                    let (which, what, arg) = (word(), word(), word());
                    let n: Vec<f32> = arg.split_whitespace().filter_map(|n| n.parse().ok()).collect();
                    let p = gpui::point(px(n.first().copied().unwrap_or(0.)), px(n.get(1).copied().unwrap_or(0.)));
                    let _ = cx.update(|_, cx| {
                        let app = crate::state::app(cx);
                        let h = shot_window(&which, &app, cx);
                        let Some(h) = h else {
                            eprintln!("sb-drive no {which} window");
                            return;
                        };
                        let left = gpui::MouseButton::Left;
                        let mv = |held: bool| {
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: p,
                                pressed_button: held.then_some(left),
                                modifiers: Default::default(),
                            })
                        };
                        let down = gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            button: left,
                            position: p,
                            modifiers: Default::default(),
                            click_count: 1,
                            first_mouse: false,
                        });
                        let up = gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            button: left,
                            position: p,
                            modifiers: Default::default(),
                            click_count: 1,
                        });
                        let _ = h.update(cx, |_, window, cx| match what.as_str() {
                            "key" => match gpui::Keystroke::parse(&arg) {
                                Ok(k) => {
                                    window.dispatch_keystroke(k, cx);
                                }
                                Err(e) => eprintln!("sb-drive bad key {arg}: {e}"),
                            },
                            "move" => {
                                window.dispatch_event(mv(false), cx);
                            }
                            "down" => {
                                window.dispatch_event(mv(false), cx);
                                window.dispatch_event(down, cx);
                            }
                            "drag" => {
                                window.dispatch_event(mv(true), cx);
                            }
                            "up" => {
                                window.dispatch_event(up, cx);
                            }
                            "click" => {
                                window.dispatch_event(mv(false), cx);
                                window.dispatch_event(down, cx);
                                window.dispatch_event(up, cx);
                            }
                            "scroll" => {
                                let dy = n.get(2).copied().unwrap_or(0.);
                                window.dispatch_event(mv(false), cx);
                                window.dispatch_event(
                                    gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                                        position: p,
                                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
                                        modifiers: Default::default(),
                                        touch_phase: gpui::TouchPhase::Moved,
                                    }),
                                    cx,
                                );
                            }
                            _ => eprintln!("sb-drive unknown step in {which}: {what}"),
                        });
                    });
                }
                "key" => {
                    let _ = cx.update(|window, cx| match gpui::Keystroke::parse(&rest) {
                        Ok(k) => {
                            window.dispatch_keystroke(k.clone(), cx);
                            // a focused button is pressed when Enter or Space comes back up
                            window.dispatch_event(gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: k }), cx);
                        }
                        Err(e) => eprintln!("sb-drive bad key {rest}: {e}"),
                    });
                }
                "type" => {
                    for ch in rest.chars() {
                        let k = if ch == ' ' { "space".to_string() } else { ch.to_string() };
                        let _ = cx.update(|window, cx| {
                            if let Ok(k) = gpui::Keystroke::parse(&k) {
                                window.dispatch_keystroke(k, cx);
                            }
                        });
                        cx.background_executor().timer(Duration::from_millis(30)).await;
                    }
                }
                "move" => {
                    let p = at(0);
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: p,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    });
                }
                "click" | "rclick" => {
                    let p = at(0);
                    let button = if verb == "rclick" { gpui::MouseButton::Right } else { gpui::MouseButton::Left };
                    let count = nums.get(2).copied().unwrap_or(1.) as usize;
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: p,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    });
                    cx.background_executor().timer(Duration::from_millis(40)).await;
                    for n in 1..=count {
                        let _ = cx.update(|window, cx| {
                            window.dispatch_event(
                                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                    button,
                                    position: p,
                                    modifiers: Default::default(),
                                    click_count: n,
                                    first_mouse: false,
                                }),
                                cx,
                            );
                            window.dispatch_event(
                                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                                    button,
                                    position: p,
                                    modifiers: Default::default(),
                                    click_count: n,
                                }),
                                cx,
                            );
                        });
                    }
                }
                "scroll" => {
                    let p = at(0);
                    let dy = nums.get(2).copied().unwrap_or(0.);
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                                position: p,
                                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
                                modifiers: Default::default(),
                                touch_phase: gpui::TouchPhase::Moved,
                            }),
                            cx,
                        );
                    });
                }
                "drag" => {
                    // A left-button drag in eight steps; a trailing word ("shift", "alt") holds that modifier.
                    let (p0, p1) = (at(0), at(2));
                    let mods = gpui::Modifiers {
                        shift: rest.contains("shift"),
                        alt: rest.contains("alt"),
                        ..Default::default()
                    };
                    let button = gpui::MouseButton::Left;
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: p0,
                                pressed_button: None,
                                modifiers: mods,
                            }),
                            cx,
                        );
                        window.dispatch_event(
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                                button,
                                position: p0,
                                modifiers: mods,
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                    });
                    for i in 1..=8 {
                        cx.background_executor().timer(Duration::from_millis(16)).await;
                        let p = p0 + (p1 - p0) * (i as f32 / 8.);
                        let _ = cx.update(|window, cx| {
                            window.dispatch_event(
                                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                    position: p,
                                    pressed_button: Some(button),
                                    modifiers: mods,
                                }),
                                cx,
                            );
                        });
                    }
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                                button,
                                position: p1,
                                modifiers: mods,
                                click_count: 1,
                            }),
                            cx,
                        );
                    });
                }
                "drop" => {
                    // Files dragged in from the system and dropped at x y: the same events X11's XDND, Wayland's data
                    // device and Windows' IDropTarget deliver. The paths are the rest of the step, split on spaces.
                    let p = at(0);
                    let paths: Vec<std::path::PathBuf> =
                        rest.split_whitespace().skip(2).map(std::path::PathBuf::from).collect();
                    let _ = cx.update(|window, cx| {
                        use gpui::{FileDropEvent as F, PlatformInput as I};
                        window.dispatch_event(
                            I::FileDrop(F::Entered { position: p, paths: gpui::ExternalPaths(paths.into()) }),
                            cx,
                        );
                        window.dispatch_event(I::FileDrop(F::Pending { position: p }), cx);
                    });
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::FileDrop(gpui::FileDropEvent::Submit { position: p }),
                            cx,
                        );
                    });
                }
                "resize" => {
                    let s = gpui::size(
                        px(nums.first().copied().unwrap_or(1200.)),
                        px(nums.get(1).copied().unwrap_or(800.)),
                    );
                    let _ = cx.update(|window, _| window.resize(s));
                }
                other => eprintln!("sb-drive unknown step: {other}"),
            }
            eprintln!("sb-drive {step}");
            cx.background_executor().timer(Duration::from_millis(120)).await;
        }
    })
    .detach();
}

impl BoardView {
    fn voice_target(&self, term_tab: Option<&Entity<TermTab>>, cx: &App) -> Option<String> {
        if self.setup.is_some() {
            None
        } else if let Some(tab) = self.float.as_ref().or(term_tab) {
            tab.read(cx).key.clone().filter(|key| !key.is_empty())
        } else if self.tab == 0 && self.main == Main::Board && self.pier.view.is_none() {
            // An empty key starts board voice even when a row is selected.
            Some(String::new())
        } else {
            None
        }
    }
}

impl Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_visibility(window, cx);
        window.set_rem_size(px(16. * ui::text_scale(self.app.read(cx).settings.ui_text_scale)));
        let had = window.focused(cx);
        self.frame_drawn(window.is_window_active());
        ui::set_full_screen(window.is_fullscreen());
        if let Some(shot) = self.shot.clone()
            && let Some((what, arg)) = shot.split_once('=').filter(|(w, _)| *w == "find" || *w == "setup")
        {
            self.shot = None;
            if what == "find" {
                self.shot_find(arg, window, cx);
            } else {
                self.shot_setup(arg, cx);
            }
        }
        if self.menu.as_ref().is_some_and(|(key, _)| self.app.read(cx).snap.session(key).is_none()) {
            self.menu = None;
            window.focus(&self.focus, cx);
        }
        self.setup_focus(window, cx);
        self.setup_fields(window, cx);
        if self.shot.is_some() {
            self.apply_shot(window, cx);
        }
        if !self.find_shot {
            self.search_if_first(cx);
        }
        // The join screen has just come up: its code field takes the keyboard.
        let join_showing = self.join_showing(self.app.read(cx));
        if crate::firstrun::focus_join(join_showing, self.join_seen, self.join.step()) {
            self.join_field.update(cx, |f, cx| f.focus(window, cx));
        }
        self.join_seen = join_showing;
        if let Some(k) = self.pending_link.take() {
            self.open_link(k, window, cx);
        }
        // The search left the screen with the keyboard still in it: without this, Escape and the arrows go nowhere.
        let listed = self.sub_list_shows() && self.tab == 0 && self.main == Main::Board && self.pier.view.is_none();
        if !listed && gpui::Focusable::focus_handle(self.sub_find.read(cx), cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if std::mem::take(&mut self.sub_fresh) {
            if !gpui::Focusable::focus_handle(self.sub_find.read(cx), cx).is_focused(window) {
                self.sub_from = window.focused(cx);
            }
            self.sub_find.update(cx, |f, cx| {
                f.set_value("", window, cx);
                f.focus(window, cx);
            });
        }
        if let Some(k) = self.pending_rename.take() {
            self.rename_chat(k, window, cx);
        }
        self.win_w = f32::from(window.viewport_size().width);
        self.win_h = f32::from(window.viewport_size().height);
        // A text field anywhere in this window has the keyboard: single letters type there (key_context). This reads
        // the frame drawn last, so a field made and focused in one step is looked at again once it has been drawn.
        // Before the first frame there is none to read, and GPUI panics when asked (its key tree is empty).
        let drawn = std::mem::replace(&mut self.drawn_once, true);
        self.field_focus = drawn && window.context_stack().iter().any(|c| c.contains("Input"));
        // The sub-chat that was open is gone, and with it what had the keyboard: the list has it, so the arrows work.
        // It waits while anything else could be typed into: a terminal over the board, a name, a question.
        if listed && letter_keys_ok(&self.key_state(cx)) && self.sub_list_back_up() {
            self.sub_find.update(cx, |f, cx| f.focus(window, cx));
        }
        let focused = window.focused(cx).map(|f| f.downgrade());
        if focused != self.focus_seen {
            self.focus_seen = focused;
            let me = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = me.update(cx, |_, cx| cx.notify());
            });
        }
        let row_w = f32::from(self.tab_scroll.bounds().size.width).round();
        if row_w != self.tab_row_w {
            self.tab_row_w = row_w;
            window.request_animation_frame();
        }
        self.picture_step(window, cx);
        self.harbor_step(window, cx);
        if !self.pier.offered_empty
            && self.pier.quick.is_none()
            && self.pier.view.is_none()
            && self.tab == 0
            && self.main == Main::Board
            && self.solo.is_none()
            && self.setup.is_none()
            && self.overlay.is_none()
            && !join_showing
            && !self.field_focus
        {
            let app = self.app.read(cx);
            if app.away().is_none()
                && app.snap.machines.iter().any(|m| m.online == Some(true))
                && app.snap.machines.iter().all(|m| m.sessions.is_empty())
            {
                self.pier.offered_empty = true;
                self.open_quick(window, cx);
            }
        }
        // Starred tabs sit at the left; a star changed anywhere (here, the iPhone) moves its tab.
        self.order_tabs(cx);
        // The tab that shows is never hidden in a folded group (its chat joined one elsewhere, or the tab beside it
        // closed): the group opens.
        self.unfold_shown(cx);
        if !self.offscreen && self.tab > 0 && !self.live_ticking {
            self.live_ticking = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    // Local only: no server call. Redraws the tab row and the strip of the terminal that shows, and
                    // not its text: telling the tab itself would have `GridView` build every row again (#267).
                    let go = this
                        .update(cx, |v, cx| {
                            if v.offscreen || v.tab == 0 || v.tab > v.tabs.len() {
                                v.live_ticking = false;
                                return false;
                            }
                            // (while the board counts seconds itself, that redraws this too)
                            if !v.app.read(cx).counts_seconds(AppState::now()) {
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !go {
                        break;
                    }
                }
            })
            .detach();
        }
        // v2: the shown chat's History loads in the background (a minute old or its count changed: again).
        {
            let app = self.app.read(cx);
            let arc = match &self.overlay {
                Overlay::Archive { key, .. } => key.clone(),
                _ => None,
            };
            let want: Vec<String> =
                self.sel.iter().chain(arc.iter()).filter(|k| app.needs_thread(k)).cloned().collect();
            if !want.is_empty() {
                let app = self.app.clone();
                cx.defer(move |cx| {
                    app.update(cx, |s, cx| {
                        for k in &want {
                            s.want_thread(k, cx);
                        }
                    })
                });
            }
        }
        self.ensure_history(window, cx);
        self.flags_inputs(window, cx);
        // The "Needs you" card's fields, for the details this window shows (the archive's, or the sheet's unless the
        // details are popped out: then detached.rs makes them for that window).
        let ask_key = match &self.overlay {
            Overlay::Archive { key, .. } => key.clone(),
            _ if self.detached.is_none() => self.sel.clone(),
            _ => None,
        };
        self.request_inputs(ask_key.as_deref(), window, cx);
        self.ask_inputs(ask_key, window, cx);
        // A tab drag that ended anywhere (dropped, or let go outside the window) leaves no gap marked.
        if (self.tab_drop.is_some() || self.drop_group.is_some() || self.group_drop.is_some()) && !cx.has_active_drag()
        {
            self.tab_drop = None;
            self.drop_group = None;
            self.group_drop = None;
        }
        // A group named here before the server answered: the chip being named follows it to the server's id.
        if let Some(e) = self.group_edit.clone() {
            let real = self.app.read(cx).group_id(&e);
            if real != e {
                self.group_edit = Some(real);
            }
        }
        if self.focus_float {
            self.focus_float = false;
            if let Some(f) = &self.float {
                let h = f.read(cx).focus.clone();
                window.focus(&h, cx);
            }
        }
        if self.focus_tab {
            self.focus_tab = false;
            // A group being named keeps the keyboard: taking it away would leave the field open with no caret.
            // Question focus records the actual field before moving away from it.
            let preserve = self.confirm.is_some() && (self.setup.is_some() || self.typing_message(window, cx));
            if !preserve && self.overlay.is_none() && self.group_edit.is_none() && self.chat_edit.is_none() {
                self.focus_current(window, cx);
            }
        }
        self.question_keys(window, cx);
        // Talk must never save a disappearing dialog as its return target.
        if self.asked.is_none() {
            self.voice.update(cx, |v, cx| v.sync_focus(window, cx));
        }
        if window.focused(cx) != had {
            // The terminal's grid is drawn from its cache, and with it the place typed text goes to: draw it again.
            window.defer(cx, |window, _| window.refresh());
        }
        let term_tab = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).cloned();
        let vp = window.viewport_size();
        let (w, h) = (f32::from(vp.width), f32::from(vp.height));
        let decorations = match crate::frame::client(window) {
            Some(tiling) => Decorations::Client { tiling },
            None => window.window_decorations(),
        };
        let active = window.is_window_active();
        let maxed = (ui::win() || matches!(decorations, Decorations::Client { .. })) && window.is_maximized();
        let t = Theme::get(cx);
        let app_e = self.app.clone();
        let cx = &*cx;
        let app = app_e.read(cx);
        let now = AppState::now();
        let selected =
            self.sel.as_ref().filter(|k| app.snap.session(k).is_some() || app.snap.replaced_row(k).is_some()).cloned();
        let voice_target = self.voice_target(term_tab.as_ref(), cx);
        let voice = self.voice.read(cx);
        *voice.target.borrow_mut() = voice_target;
        let voice_tab = term_tab.is_some() && self.setup.is_none() && self.float.is_none();
        let voice_open = voice.open;
        // Reserve the details column even while closed. Narrow windows use an overlay.
        let sheet_w = crate::lanes::panel_w(w, app.settings.inspector_w);
        let sheet_open = self.setup.is_none()
            && term_tab.is_none()
            && self.main == Main::Board
            && self.pier.view.is_none()
            && (self.detached.is_none() || self.sub_list_shows())
            && selected.is_some();
        let g = crate::lanes::Geo::board(w, self.solo.is_some(), sheet_w);
        // Keep an existing scroll position on close without offering empty space on a fresh board.
        let tail = if sheet_open || self.lanes_x.offset().x != px(0.) { g.tail(sheet_w) } else { 0. };
        // Nothing to scroll sideways (the panel is shut and the columns fit): the board is back at its start.
        if tail == 0. && !g.scrolls(w) && self.lanes_x.offset().x != px(0.) {
            self.lanes_x.set_offset(gpui::point(px(0.), px(0.)));
        }
        // The board's geometry, worked out once: a Quiet row puts its time under the name when the column is narrow.
        let card_w = ((g.grid_w(w) - g.label - 50.) / 4.85 - 16.).max(80.);
        let c = Ctx { usage: Default::default(), t, app, now, cx, card_w };

        let mut root = div()
            .id("root")
            .key_context(self.key_context(cx))
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_activate))
            .on_action(cx.listener(|this, _: &SwitchModel, window, cx| {
                let Some(tb) = this.tab.checked_sub(1).and_then(|i| this.tabs.get(i)) else { return };
                let sw = tb.read(cx).switcher(cx);
                sw.update(cx, |s, cx| s.toggle(window, cx));
            }))
            .on_action(cx.listener(|this, _: &crate::find::FindInChat, window, cx| this.find_in_front(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleVoice, _, cx| {
                this.voice.update(cx, |voice, cx| voice.press(cx));
            }))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, cx| {
                this.voice.update(cx, |voice, _| voice.release(&ev.keystroke.key));
            }))
            .on_action(cx.listener(|this, _: &WhatForMe, window, cx| {
                let list = match this.tab.checked_sub(1).and_then(|i| this.tabs.get(i)) {
                    Some(tb) => tb.read(cx).for_you(cx),
                    None => this.foryou.clone(),
                };
                list.update(cx, |l, cx| l.toggle(window, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                if this.question_tab(false, window, cx) {
                    return;
                }
                if !this.harbor_tab(window, cx) {
                    window.focus_next(cx);
                }
                this.setup_follow(window);
            }))
            .on_action(cx.listener(|this, _: &FocusPrev, window, cx| {
                if this.question_tab(true, window, cx) {
                    return;
                }
                window.focus_prev(cx);
                this.setup_follow(window);
            }))
            .on_action(cx.listener(Self::on_fresh))
            .on_action(cx.listener(Self::on_resume))
            .on_action(cx.listener(Self::on_continue))
            .on_action(cx.listener(|v, _: &QuickChat, window, cx| {
                if v.setup.is_none() && v.overlay.is_none() {
                    v.set_tab(0, cx);
                    v.main = Main::Board;
                    v.open_quick(window, cx);
                }
            }))
            .on_action(cx.listener(Self::on_new))
            .on_action(cx.listener(Self::on_palette))
            .on_action(cx.listener(Self::on_start_new))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_close_window))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_chat_palette))
            .on_action(cx.listener(Self::on_new_terminal))
            .on_action(cx.listener(|this, _: &Browse, _, cx| this.view_history(cx)))
            .on_action(cx.listener(|this, _: &ToggleHarbor, window, cx| this.on_toggle_harbor(window, cx)))
            .on_action(cx.listener(|this, _: &TurnLeft, _, cx| this.on_steer(Steer::Turn(STEER[0], 0.), cx)))
            .on_action(cx.listener(|this, _: &TurnRight, _, cx| this.on_steer(Steer::Turn(-STEER[0], 0.), cx)))
            .on_action(cx.listener(|this, _: &TurnUp, _, cx| this.on_steer(Steer::Turn(0., STEER[1]), cx)))
            .on_action(cx.listener(|this, _: &TurnDown, _, cx| this.on_steer(Steer::Turn(0., -STEER[1]), cx)))
            .on_action(cx.listener(|this, _: &PanLeft, _, cx| this.on_steer(Steer::Pan(-36., 0.), cx)))
            .on_action(cx.listener(|this, _: &PanRight, _, cx| this.on_steer(Steer::Pan(36., 0.), cx)))
            .on_action(cx.listener(|this, _: &PanUp, _, cx| this.on_steer(Steer::Pan(0., -36.), cx)))
            .on_action(cx.listener(|this, _: &PanDown, _, cx| this.on_steer(Steer::Pan(0., 36.), cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.on_steer(Steer::Zoom(NEARER), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.on_steer(Steer::Zoom(1. / NEARER), cx)))
            .on_action(cx.listener(|this, _: &ResetView, _, cx| this.on_steer(Steer::Reset, cx)))
            .on_action(cx.listener(|this, _: &OpenWindow, _, cx| {
                if let Some(k) = this.target() {
                    this.open_terminal_in(k, crate::place::Place::Window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &OpenFloat, _, cx| {
                if let Some(k) = this.target() {
                    this.open_terminal_in(k, crate::place::Place::Float, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                let dark = cx.try_global::<Theme>().is_some_and(|t| t.dark);
                this.set_mode(if dark { Mode::Light } else { Mode::Dark }, window, cx)
            }))
            .capture_any_mouse_down(|ev, _, cx| {
                crate::wake::pointer(format!(
                    "down {:?} at {:.0},{:.0}{}",
                    ev.button,
                    f32::from(ev.position.x),
                    f32::from(ev.position.y),
                    if cx.has_active_drag() { " (a drag is on)" } else { "" }
                ));
            })
            .capture_any_mouse_up(|ev, _, cx| {
                crate::wake::pointer(format!(
                    "up {:?}{}",
                    ev.button,
                    if cx.has_active_drag() { " (a drag is on)" } else { "" }
                ));
            })
            .on_drop::<crate::chrome::TabDrag>(cx.listener(|this, d: &crate::chrome::TabDrag, window, cx| {
                // A tab dragged down out of the tab row opens in a window of its own.
                if f32::from(window.mouse_position().y) > ui::header() + 6.
                    && let Some(i) = this.tab_index(d.0)
                {
                    this.move_tab(i, crate::place::Place::Window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Tab1, _, cx| this.tab_key(1, cx)))
            .on_action(cx.listener(|this, _: &Tab2, _, cx| this.tab_key(2, cx)))
            .on_action(cx.listener(|this, _: &Tab3, _, cx| this.tab_key(3, cx)))
            .on_action(cx.listener(|this, _: &Tab4, _, cx| this.tab_key(4, cx)))
            .on_action(cx.listener(|this, _: &Tab5, _, cx| this.tab_key(5, cx)))
            .on_action(cx.listener(|this, _: &Tab6, _, cx| this.tab_key(6, cx)))
            .on_action(cx.listener(|this, _: &Tab7, _, cx| this.tab_key(7, cx)))
            .on_action(cx.listener(|this, _: &Tab8, _, cx| this.tab_key(8, cx)))
            .on_action(cx.listener(|this, _: &Tab9, _, cx| this.tab_key(9, cx)))
            .on_action(cx.listener(|this, _: &PalNext, _, cx| this.pal_move(1, cx)))
            .on_action(cx.listener(|this, _: &PalPrev, _, cx| this.pal_move(-1, cx)))
            // The details panel's drag handle: the panel follows the pointer, and the width is saved on release.
            .on_drag_move(cx.listener(|this, e: &gpui::DragMoveEvent<InsResize>, window, cx| {
                let w = f32::from(window.viewport_size().width);
                let nw = crate::lanes::panel_w_dragged(w, f32::from(e.event.position.x));
                this.app.update(cx, |s, cx| {
                    if s.settings.inspector_w != Some(nw) {
                        s.settings.inspector_w = Some(nw);
                        cx.notify();
                    }
                });
            }))
            .on_drop::<InsResize>(cx.listener(|this, _: &InsResize, _, cx| {
                this.app.update(cx, |s, _| s.save_settings());
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.ink)
            .font_family(UI)
            .text_size(ui::font(13.))
            .child(self.titlebar(&c, decorations, active, maxed));
        // The details float in a panel over the board, which stays usable underneath; popped out, they live in
        // their own window. The panel comes in once, when it opens: another card swaps what it shows in place.
        // The status line stays above the panel so every action remains available.
        let panel = selected.as_ref().filter(|_| sheet_open).map(|k| {
            let panel = div()
                .id("detail-sheet")
                .absolute()
                .top(px(4.))
                .right(px(crate::lanes::INS_GAP))
                .bottom(px(12.))
                .w(px(sheet_w))
                .rounded(px(ui::R_SHEET))
                .border_1()
                .border_color(if t.dark { t.dim } else { t.line2 })
                .bg(t.panel)
                .shadow(t.drop())
                .overflow_hidden()
                .occlude()
                .child(match self.sub_list_panel(&c).filter(|_| self.sub_list_shows()) {
                    Some(list) => list,
                    None => self.inspector_panel(&c, k),
                })
                .child(self.ins_handle(&c));
            if crate::acct_ui::reduce_motion() {
                return panel.into_any_element();
            }
            panel
                .with_animation(
                    "sheet-in",
                    gpui::Animation::new(ui::FADE).with_easing(gpui::ease_out_quint()),
                    |d, e| d.opacity(e).mr(px(-28. * (1. - e))),
                )
                .into_any_element()
        });
        root = match term_tab {
            _ if self.setup.is_some() => root.children(self.setup.as_ref().map(|s| self.setup_view(&c, s))),
            Some(tab) => {
                let mut row = div().flex_1().min_h_0().flex();
                if voice_open && voice_tab {
                    row =
                        row.child(div().relative().w(px(344_f32.min(w * 0.45))).flex_none().child(self.voice.clone()));
                }
                root.child(row.child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(tab)))
            }
            None if self.main == Main::History => root.child(self.history_view(&c, w)).child(self.statusbar(&c, w)),
            None if self.pier.view.is_some() => {
                root.child(self.harbor_screen(&c, self.sub_bar(&c, g, w))).child(self.statusbar(&c, w))
            }
            None if self.pier.quick.is_some()
                || (c.app.snap.sessions().is_empty()
                    && self.solo.is_none()
                    && !c.app.snap.machines.is_empty()
                    && panel.is_none()) =>
            {
                root.child(self.quick_page(&c))
            }
            None => root
                .child(div().flex_1().min_h_0().flex().flex_col().child(self.board_area(&c, g, w, tail, panel)))
                .child(self.statusbar(&c, w)),
        };
        if self.plan_open {
            // Under the Week chip and the gear, which move left when the header holds window buttons (Linux CSD 82,
            // Windows 138).
            let right = if ui::win() {
                154.
            } else if matches!(decorations, Decorations::Client { .. }) {
                98.
            } else {
                16.
            };
            let right = right + crate::chrome::app_menu_room();
            root = root.child(self.plan_popover(&c, right, h));
        }
        if self.menu.is_some() {
            root = root.child(self.ctx_menu(&c, w, h));
        }
        if let Some(i) = self.tab_menu.and_then(|(id, _)| self.tab_index(id)) {
            root = root.children(self.tab_menu_el(&c, i, w));
        }
        root = root.children(self.group_menu_el(&c, w));
        root = root.children(self.float_layer(&c, w, h));
        root = root.children(self.add_menu(&c, w, h));
        root = root.children(self.all_tabs_menu(&c, w, h));
        root = root.children(self.app_menu(&c, decorations));
        root = root.children(self.update_pop(&c, w));
        root = root.children(self.flags_layer(&c, w, h));
        match &self.overlay {
            Overlay::None => {}
            Overlay::Palette => root = root.child(self.palette(&c, w, h)),
            Overlay::New(sheet) => root = root.child(self.scrim(&c, sheet.clone().into_any_element(), 860.)),
            Overlay::Master(page) => root = root.child(self.scrim(&c, page.clone().into_any_element(), 880.)),
            Overlay::Prep(modal) => root = root.child(self.scrim(&c, modal.clone().into_any_element(), 620.)),
            Overlay::Link(sheet) => root = root.child(self.scrim(&c, sheet.clone().into_any_element(), 580.)),
            Overlay::Archive { tab, key } => {
                let body = self.archive(&c, *tab, key.clone(), h);
                root = root.child(self.scrim(&c, body, 880.));
            }
        }
        self.option_count.set(0);
        let front = self.front_question(cx);
        if front == Some(Question::Confirm)
            && let Some((_, conf)) = &self.confirm
        {
            let marked = self.question_focus.is_focused(window) || self.confirm_buttons[1].is_focused(window);
            root = root.child(self.confirm_box(&c, conf, marked));
        }
        if self.close_hint.is_some() {
            root = root.child(self.hint_el(&c, "Press again to close Switchboard"));
        } else if self.flags_hint.is_some() && self.flags.is_some() {
            root = root.child(self.hint_el(&c, "Press Esc again to discard your changes"));
        }
        root = root.children(self.rename_sheet(&c));
        if front == Some(Question::Busy)
            && let Some(ask) = &c.app.busy_ask
        {
            root = root.child(self.busy_box(&c, ask));
        }
        if front == Some(Question::Trust)
            && let Some(ask) = &c.app.trust_ask
        {
            root = root.child(self.trust_box(&c, ask));
        }
        if let Some(ask) = &c.app.move_ask {
            root = root.child(self.move_box(&c, ask));
        }
        // Jobs and toasts stay above every layer, so an error from the New sheet is readable while it stays open.
        // ...and beside whatever holds the right side (the flags drawer, the details panel), never on top of its
        // bottom, where they would hide each other. A window too narrow for both keeps them on screen.
        let beside = if self.flags.is_some() {
            crate::flagsui::FLAGS_W + 24.
        } else if sheet_open {
            sheet_w + 24.
        } else {
            12.
        };
        let corner_right = beside.min(w - CORNER_W - 12.).max(12.);
        root = root.child(self.corner(&c, corner_right));
        root = root.children(self.notices_popover(&c));
        root = root.child(self.limit_switch.clone());
        // Linux, when the window draws its own frame: the edges it is resized by, over everything.
        if let Decorations::Client { tiling } = decorations {
            root = root.children(crate::frame::edges(tiling));
        }
        root.children((!voice_tab && voice_open).then(|| self.voice.clone()))
    }
}

/// What the details panel's handle drags (the width follows the pointer; see the root's on_drag_move).
#[derive(Clone, Copy)]
pub struct InsResize;

impl BoardView {
    /// The details panel's left edge: drag it to make the panel wider or narrower. It lies over the panel's own
    /// padding, clear of the rounded corners, and shows a line only under the pointer. The board is not resized.
    fn ins_handle(&self, c: &Ctx) -> impl IntoElement {
        let accent = c.t.accent;
        div()
            .id("ins-handle")
            .absolute()
            .left_0()
            .top(px(ui::R_SHEET))
            .bottom(px(ui::R_SHEET))
            .w(px(crate::lanes::INS_HANDLE))
            .flex()
            .cursor_col_resize()
            .group("ins-handle")
            .child(div().w(px(3.)).h_full().group_hover("ins-handle", move |s| s.bg(accent.alpha(0.6))))
            .on_drag(InsResize, |_, _, _, cx| cx.new(|_| gpui::EmptyView))
    }

    /// The board is scrolled sideways, as little as it takes, so state column `col` shows beside the details panel
    /// instead of under it. The columns keep their widths: the whole grid moves as one piece.
    fn reveal_col(&mut self, col: usize, cx: &App) {
        if self.detached.is_some() || self.main != Main::Board {
            return;
        }
        let w = self.win_w;
        let sheet_w = crate::lanes::panel_w(w, self.app.read(cx).settings.inspector_w);
        let g = crate::lanes::Geo::board(w, self.solo.is_some(), sheet_w);
        let tail = g.tail(sheet_w);
        let at = -f32::from(self.lanes_x.offset().x);
        let to = crate::lanes::reveal(g.col_span(w, col), at, g.board_w(w) - g.pad * 2., tail, g.grid_w(w));
        if to != at {
            self.lanes_x.set_offset(gpui::point(px(-to), px(0.)));
        }
    }

    // ---------- popover, scrim, confirm, toasts ----------

    /// A dimmed backdrop with a sheet hung under the title bar. A click on the backdrop closes it.
    fn scrim(&self, c: &Ctx, body: AnyElement, w: f32) -> impl IntoElement {
        let t = c.t;
        div()
            .absolute()
            .inset_0()
            .bg(t.scrim)
            .occlude()
            .on_mouse_down(MouseButton::Left, c.cx.listener(|this, _, window, cx| this.close_overlay(window, cx)))
            .child(
                div().absolute().top(px(ui::header())).left_0().right_0().flex().justify_center().child(
                    div()
                        .id("sheet")
                        .w(px(w))
                        .max_w(relative(0.96))
                        .rounded_b(px(ui::R_SHEET))
                        .border_1()
                        .border_t_0()
                        .border_color(t.line2)
                        .bg(t.panel2)
                        .shadow(t.drop())
                        .overflow_hidden()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(body),
                ),
            )
    }

    /// Asked before a relaunch, stop, move or fresh start would cut off a chat's subagents, background commands or
    /// reply: what is running, then "when they finish" (the default, queued), "now" (with the cost said), or Cancel.
    fn busy_box(&self, c: &Ctx, ask: &crate::state::BusyAsk) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let reply = ask.only_reply();
        let mut rows: Vec<String> = Vec::new();
        for b in &ask.busy {
            match &b.title {
                Some(title) => rows.push(format!("{}: {}", sb_core::names::split(title).0, b.summary)),
                None => rows.extend(b.subagents.iter().chain(b.pending.iter()).cloned()),
            }
        }
        rows.truncate(6);
        let answer = |when: Option<&'static str>| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.app.update(cx, |s, cx| s.answer_busy(when, cx));
            })
        };
        let choice = |id: &'static str, title: String, note: &'static str, primary: bool| {
            let b = if primary { ui::primary_btn(&t, id, 52.) } else { ui::line_btn(&t, id, 52.) };
            let ink = if primary { t.on_accent } else { t.ink };
            let b = b.track_focus(&self.option_focus(cx));
            b.aria_label(format!("{title}. {note}")).w_full().px(px(14.)).justify_start().child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(crate::ui::font(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(crate::ui::font(12.))
                            .text_color(if primary { t.on_accent.alpha(0.85) } else { t.dim })
                            .child(note),
                    ),
            )
        };
        let finish = if reply { "when it finishes" } else { "when they finish" };
        div()
            .absolute()
            .inset_0()
            .bg(t.scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.app.update(cx, |s, cx| s.answer_busy(None, cx))),
            )
            .child(
                div()
                    .id("busy-ask")
                    .role(gpui::Role::Dialog)
                    .track_focus(&self.question_focus)
                    .aria_label("Work is still running")
                    .w(px(460.))
                    .p(px(22.))
                    .rounded(px(ui::R_SHEET))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.panel2)
                    .shadow(t.drop())
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(sb_core::chat_states::GAP))
                    // one chat: just what is running (the buttons say the rest); several: the server's sentence
                    .child(
                        ui::wrap(match ask.busy.as_slice() {
                            [one] if one.title.is_none() && !one.summary.is_empty() => one.summary.clone(),
                            _ => ask.message.clone(),
                        })
                        .text_size(crate::ui::font(15.))
                        .line_height(relative(1.4))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink),
                    )
                    .children((!rows.is_empty()).then(|| {
                        div().flex().flex_col().gap(px(3.)).children(rows.into_iter().map(|n| {
                            ui::wrap(format!("\u{2022}  {n}"))
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.4))
                                .text_color(t.dim)
                        }))
                    }))
                    .child(
                        div()
                            .mt(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(sb_core::chat_states::GAP))
                            .child(
                                choice(
                                    "busy-idle",
                                    format!("{} {finish}", ask.what),
                                    "Waits, then does it and tells you",
                                    true,
                                )
                                .on_click(answer(Some("idle"))),
                            )
                            .child(
                                choice(
                                    "busy-now",
                                    format!("{} now", ask.what),
                                    if reply {
                                        "Stops the reply where it is"
                                    } else {
                                        "Stops them. Their results may be lost."
                                    },
                                    false,
                                )
                                .on_click(answer(Some("now"))),
                            )
                            .child(
                                div().flex().justify_end().child(
                                    ui::ghost(&t, "busy-cancel", Some("Cancel"), None)
                                        .track_focus(&self.option_focus(cx))
                                        .on_click(answer(None)),
                                ),
                            ),
                    ),
            )
    }

    /// Choice dialog before moving a chat to another computer: "Send a summary" vs "Send the whole chat".
    fn move_box(&self, c: &Ctx, ask: &crate::state::MoveAsk) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let can_send = ask.can_send();
        let buttons = &self.confirm_buttons;
        let hover = t.hover;
        let body: AnyElement = match &ask.preview {
            None => div()
                .py(px(14.))
                .text_size(crate::ui::font(13.))
                .text_color(t.dim)
                .child(format!("Checking this chat on {}...", ask.src_label))
                .into_any_element(),
            Some(Err(why)) => div()
                .flex()
                .flex_col()
                .gap(px(sb_core::chat_states::GAP))
                .child(ui::wrap(why.clone()).text_size(crate::ui::font(12.5)).text_color(t.bad))
                .child(
                    ui::wrap("You can still try moving with a summary.")
                        .text_size(crate::ui::font(12.))
                        .text_color(t.dim),
                )
                .into_any_element(),
            Some(Ok(p)) => {
                let picked = ask.mode.as_str();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(sb_core::chat_states::GAP))
                    .children(p.choices.iter().enumerate().map(|(i, ch)| {
                        let on = ch.available && ch.mode == picked;
                        let mode_val = ch.mode.clone();
                        let card = div()
                            .id(SharedString::from(format!("mv-mode-{i}")))
                            .p(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .border_1()
                            .border_color(if on { t.accent } else { t.line2 })
                            .bg(if on { t.bg } else { t.panel2 })
                            .role(gpui::Role::RadioButton)
                            .aria_selected(on)
                            .aria_label(ch.label.clone())
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .flex_wrap()
                                    .child(
                                        ui::wrap(ch.label.clone())
                                            .text_size(crate::ui::font(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if ch.available { t.ink } else { t.dim }),
                                    )
                                    .when(p.recommended_mode() == Some(ch.mode.as_str()), |d| {
                                        d.child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(99.))
                                                .bg(t.accent.alpha(0.16))
                                                .text_size(crate::ui::font(11.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.accent)
                                                .child("Recommended"),
                                        )
                                    })
                                    .child(div().flex_1())
                                    .when(on, |d| d.child(ui::icon("check", 13., t.accent))),
                            )
                            .child(
                                ui::wrap(ch.line.clone())
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.35))
                                    .text_color(t.dim),
                            )
                            .children(ch.reason.as_ref().filter(|_| !ch.available).map(|why| {
                                ui::wrap(why.clone()).text_size(crate::ui::font(12.)).line_height(relative(1.35)).text_color(t.bad)
                            }));
                        if ch.available {
                            ui::focusable(card, &t).track_focus(&self.option_focus(cx))
                                .cursor_pointer()
                                .hover(move |d| d.bg(hover))
                                .active(|d| d.opacity(0.8))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.app.update(cx, |s, cx| s.pick_move_mode(mode_val.clone(), cx));
                                }))
                        } else {
                            card
                        }
                    }))
                    .children(p.work.as_ref().filter(|w| w.supported).map(|w| {
                        let on = ask.carry_work;
                        if w.can_carry {
                            let mut sub = format!(
                                "Copies your branch, uncommitted edits and new files into a new worktree on {}. Neither folder is overwritten. {}",
                                ask.dst_label,
                                w.counts_line()
                            );
                            if !w.included_ignored.is_empty() {
                                sub.push_str(&format!(" Ignored files included when copying: {:?}.", w.included_ignored));
                            }
                            if !w.excluded_secrets.is_empty() {
                                sub.push_str(&format!(
                                    " Kept on {} (secrets): {}.",
                                    ask.src_label,
                                    w.excluded_secrets.join(", ")
                                ));
                            }
                            ui::focusable(div().id("mv-carry-work"), &t).track_focus(&self.option_focus(cx))
                                .role(gpui::Role::CheckBox)
                                .aria_label("Bring uncommitted files along")
                                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                                .hover(move |d| d.bg(hover))
                                .active(|d| d.opacity(0.8))
                                .mt(px(2.))
                                .p(px(11.))
                                .rounded(px(ui::R_CTRL))
                                .border_1()
                                .border_color(if on { t.accent } else { t.line2 })
                                .bg(if on { t.accent.alpha(if t.dark { 0.14 } else { 0.08 }) } else { t.panel })
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.app.update(cx, |s, cx| s.toggle_move_work(cx));
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(sb_core::chat_states::GAP))
                                        .child(
                                            div()
                                                .text_size(crate::ui::font(13.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.ink)
                                                .child("Bring uncommitted files along"),
                                        )
                                        .child(div().flex_1())
                                        .when(on, |d| d.child(ui::icon("check", 13., t.accent))),
                                )
                                .child(
                                    ui::wrap(sub)
                                        .text_size(crate::ui::font(12.))
                                        .line_height(relative(1.35))
                                        .text_color(t.dim),
                                )
                                .into_any_element()
                        } else {
                            let why = w.reason.as_deref().unwrap_or("Uncommitted files stay on the first computer.");
                            ui::wrap(format!("Uncommitted files stay on {}: {why}", ask.src_label))
                                .pt(px(2.))
                                .text_size(crate::ui::font(12.))
                                .line_height(relative(1.35))
                                .text_color(t.dim)
                                .into_any_element()
                        }
                    }))
                    .children(p.work.as_ref().filter(|w| ask.carry_work && w.can_carry && !w.ignored_files.is_empty()).map(|w| {
                        div().id("move-ignored").max_h(px(150.)).overflow_y_scroll().flex().flex_col()
                            .when(w.ignored_files.len() + w.included_ignored.len() > 100, |d| d.child("Up to 100 ignored files, including automatic copies."))
                            .children(w.ignored_files.iter().filter(|p| !p.ends_with('/')).enumerate().map(|(i, path)| {
                                let file = path.clone();
                                let checked = ask.allow_ignored.contains(path);
                                let label = format!("Include ignored file {path:?}");
                                ui::check_line(&t, SharedString::from(format!("ignored-{i}")), checked, &label).track_focus(&self.option_focus(cx))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.app.update(cx, |s, cx| s.toggle_ignored(&file, cx));
                                    }))
                            }))
                    }))
                    .children((!ask.carry_work).then(|| p.lost.first()).flatten().map(|note| {
                        ui::wrap(note.clone())
                            .pt(px(2.))
                            .text_size(crate::ui::font(12.))
                            .line_height(relative(1.35))
                            .text_color(t.dim)
                    }))
                    .into_any_element()
            }
        };
        let go_btn =
            ui::primary_btn(&t, "mv-go", 32.).aria_label(format!("Move to {}", ask.dst_label)).child("Move chat");
        let go_btn = if can_send {
            go_btn.track_focus(&buttons[1]).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.app.update(cx, |s, cx| s.confirm_move(cx));
            }))
        } else {
            go_btn.opacity(ui::OFF)
        };
        let card = div()
            .id("move-ask")
            .role(gpui::Role::Dialog)
            .track_focus(&self.question_focus)
            .aria_label(format!("Move chat to {}", ask.dst_label))
            .max_h(relative(0.92))
            .w(px(480.))
            .max_w(relative(0.92))
            .p(px(18.))
            .rounded(px(ui::R_POP))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(crate::ui::font(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child(format!("Move to {}", ask.dst_label)),
                    )
                    .child(ui::line(ask.title.clone()).text_size(crate::ui::font(12.5)).text_color(t.dim)),
            )
            .child(div().id("mv-options").min_h_0().flex_shrink(1.).overflow_y_scroll().p(px(3.)).child(body))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::line_btn(&t, "mv-cancel", 32.)
                            .track_focus(&buttons[0])
                            .px(px(12.))
                            .control_name("Cancel move")
                            .child("Cancel")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| s.cancel_move(cx));
                            })),
                    )
                    .child(go_btn),
            );
        div()
            .absolute()
            .inset_0()
            .bg(t.scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.app.update(cx, |s, cx| s.cancel_move(cx))),
            )
            .child(card)
    }

    /// Asked when a move would take a chat into a folder Claude was never let into (need "trust").
    fn trust_box(&self, c: &Ctx, ask: &crate::state::TrustAsk) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let answer = |yes: bool| {
            cx.listener(move |this, _: &ClickEvent, _, cx| this.app.update(cx, |s, cx| s.answer_trust(yes, cx)))
        };
        let words = crate::trust::words(&ask.shown, ask.declined, &ask.on, "move it");
        div()
            .absolute()
            .inset_0()
            .bg(t.scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.app.update(cx, |s, cx| s.answer_trust(false, cx))),
            )
            .child(
                div()
                    .id("trust-ask")
                    .role(gpui::Role::Dialog)
                    .track_focus(&self.question_focus)
                    .aria_label(words.title.clone())
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(crate::trust::card(
                        &t,
                        "trust-mv",
                        &ask.shown,
                        words,
                        &self.confirm_buttons,
                        answer(true),
                        answer(false),
                    )),
            )
    }

    /// The confirm goes away unanswered, and the keyboard goes back where it was.
    pub(crate) fn drop_confirm(&mut self) {
        self.confirm = None;
        self.confirm_chrome = false;
        self.confirm_here = false;
        self.confirm_close = None;
        self.confirm_leave = None;
        // question_keys restores the exact field, including a chat composer.
        self.focus_tab = self.asked.is_none() && self.float.is_none();
        self.focus_float = self.asked.is_none() && self.float.is_some();
    }

    #[cfg(test)]
    pub fn confirm_no(&mut self, cx: &mut Context<Self>) {
        self.drop_confirm();
        cx.notify();
    }

    /// What the confirm showing is for, when it is about no one chat. A confirm for a chat (its key is not empty)
    /// never counts, whatever an earlier question left behind.
    pub(crate) fn leave_asked(&self) -> Option<&Leave> {
        self.confirm_leave.as_ref().filter(|_| self.confirm.as_ref().is_some_and(|(k, _)| k.is_empty()))
    }

    /// The confirm's OK: Start fresh, the card's fix (restart with Chrome), closing a busy local terminal, closing
    /// a tab group whose chats stop, or quitting while local terminals run programs.
    pub(crate) fn confirm_ok(&mut self, cx: &mut Context<Self>) {
        let leave = self.leave_asked().cloned();
        self.confirm_leave = None;
        if let Some(tab) = self.confirm_close.take() {
            self.confirm = None;
            self.focus_tab = true;
            if let Some(i) = self.tabs.iter().position(|t| *t == tab) {
                self.force_close_tab(i, cx);
            } else if self.float.as_ref() == Some(&tab) {
                self.force_close_float(cx);
            } else {
                crate::place::close_window_of(&tab, cx);
            }
        } else if let Some(leave) = leave {
            self.confirm = None;
            self.confirm_chrome = false;
            self.confirm_here = false;
            self.focus_tab = true;
            match leave {
                Leave::Quit => cx.quit(),
                Leave::Restart => self.app.update(cx, |s, cx| s.restart_now(cx)),
                Leave::Group(gid) => self.close_group_now(&gid, cx),
                Leave::Install { .. } => {} // it keeps going
                Leave::Setup(to) => {
                    self.asked_from = None;
                    self.discard_setup_choices(cx);
                    match to {
                        Go::Board => {}
                        Go::Tab(id) => {
                            if let Some(i) = self.tab_index(id) {
                                self.set_tab(i + 1, cx);
                            }
                        }
                        Go::History => self.view_history(cx),
                    }
                }
            }
        } else if let Some((key, _)) = self.confirm.take() {
            if std::mem::take(&mut self.confirm_chrome) {
                self.relaunch_chrome(key, cx);
            } else if std::mem::take(&mut self.confirm_here) {
                self.app.update(cx, |s, cx| s.fresh_in_tab(&key, cx));
            } else {
                self.app.update(cx, |s, cx| s.act(ActionId::Fresh, &key, cx));
            }
        }
        cx.notify();
    }

    fn confirm_box(&self, c: &Ctx, conf: &Confirm, marked: bool) -> impl IntoElement {
        let t = c.t;
        // Here OK, Enter and Esc all stay, and the other button is the one that leaves.
        let leaves = match self.leave_asked() {
            Some(Leave::Install { restart, now }) => Some((*restart, *now)),
            _ => None,
        };
        let cx = c.cx;
        div()
            .absolute()
            .inset_0()
            .bg(t.scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drop_confirm();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("confirm")
                    .role(gpui::Role::Dialog)
                    .track_focus(&self.question_focus)
                    .aria_label(format!("{}. {}", conf.title, conf.body))
                    .w(px(440. * ui::text_scale(c.app.settings.ui_text_scale)))
                    .max_w(relative(0.92))
                    .max_h(relative(0.92))
                    .overflow_y_scroll()
                    .p(px(22.))
                    .rounded(px(ui::R_SHEET))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.panel2)
                    .shadow(t.drop())
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_none()
                            .min_w_0()
                            .text_size(ui::font(16.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink)
                            .child(conf.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .min_w_0()
                            .text_size(ui::font(13.))
                            .line_height(relative(1.55))
                            .text_color(t.dim)
                            .child(conf.body.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .mt(px(10.))
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(sb_core::chat_states::GAP))
                            .child(
                                ui::line_btn(&t, "cf-no", 36.)
                                    .track_focus(&self.confirm_buttons[0])
                                    .aria_label(conf.cancel.clone())
                                    .px(px(14.))
                                    .gap(px(sb_core::chat_states::GAP))
                                    .child(conf.cancel.clone())
                                    .when(leaves.is_none(), |b| {
                                        b.child(
                                            div()
                                                .font_family(NUM)
                                                .text_size(ui::font(11.))
                                                .text_color(t.faint)
                                                .child("Esc"),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.drop_confirm();
                                        match leaves {
                                            Some((true, true)) => this.app.update(cx, |s, cx| s.restart_now(cx)),
                                            Some((false, true)) => cx.quit(),
                                            Some((restart, false)) => this.leave_install(restart, cx),
                                            None => {}
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                ui::primary_btn(&t, "cf-ok", 36.)
                                    .track_focus(&self.confirm_buttons[1])
                                    .aria_label(conf.ok.clone())
                                    .px(px(14.))
                                    .child(ui::icon(
                                        if leaves.is_some() {
                                            "check"
                                        } else if matches!(self.leave_asked(), Some(Leave::Quit | Leave::Restart)) {
                                            "out"
                                        } else if self.confirm_close.is_some() || self.leave_asked().is_some() {
                                            "x"
                                        } else if self.confirm_chrome {
                                            "relaunch"
                                        } else {
                                            "fresh"
                                        },
                                        15.,
                                        t.on_accent,
                                    ))
                                    .child(conf.ok.clone())
                                    .when(marked, |b| b.child(ui::kbd_in("↵", t.on_accent, t.on_accent.alpha(0.5))))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_ok(cx))),
                            ),
                    ),
            )
    }

    /// "Press again to close Switchboard", under the header while the second Cmd/Ctrl+W counts.
    fn hint_el(&self, c: &Ctx, text: &'static str) -> impl IntoElement {
        let t = c.t;
        div().absolute().top(px(ui::header() + 14.)).left_0().right_0().flex().justify_center().child(
            div()
                .h(crate::ui::font(34.))
                .px(px(14.))
                .flex()
                .items_center()
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(t.line2)
                .bg(t.panel2)
                .shadow(t.drop())
                .text_size(crate::ui::font(13.))
                .text_color(t.ink)
                .child(text),
        )
    }

    /// Bottom right: running jobs, then toasts.
    fn corner(&self, c: &Ctx, right: f32) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let now = c.now;
        // Let Claude pick for Auto is off: an Auto card says its pick came from the rules, and where to turn it on.
        let rules_only = c.app.prefs.as_ref().and_then(|p| p.option("ai_auto_machine")).is_some_and(|o| !o.on);
        // (a sleeping chat's own page says how its start goes)
        let front = self.tab.checked_sub(1).and_then(|i| self.tabs.get(i)).map(|t| t.read(cx));
        let jobs: Vec<AnyElement> = c
            .app
            .jobs
            .iter()
            .filter(|j| !front.is_some_and(|t| t.tells_job(&j.id)))
            .map(|j| {
                let done = j.state == sb_core::JobState::Done;
                let off = j.cancelled;
                let bad = j.state == sb_core::JobState::Error && !off;
                let ended = done || bad || off;
                let waiting = j.waiting.is_some() && !ended;
                let id = j.id.clone();
                let url = j.url.clone();
                let steps = j.steps().len().max(2) as f32 - 1.0;
                let frac = if done {
                    1.0
                } else {
                    ((j.at(now) as f32 + ((now - j.started) as f32 / 45.0).min(0.85)) / steps).clamp(0.06, 0.96)
                };
                let el = (now - j.started).max(0.0) as u64;
                let calling_off = c.app.busy.contains(&format!("job-off:{}", j.id));
                let kind_icon = match j.kind {
                    sb_core::JobKind::Stop => "stop",
                    sb_core::JobKind::Handoff => "handoff",
                    sb_core::JobKind::Relaunch => "relaunch",
                    sb_core::JobKind::Resume => "resume",
                    sb_core::JobKind::Switch => "cube",
                    _ => "fresh",
                };
                let card = ui::focusable(div().id(SharedString::from(format!("job-{}", j.id))), &t)
                    .role(gpui::Role::Button)
                    .aria_label(j.headline())
                    .w(px(CORNER_W))
                    .relative()
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(if bad { t.bad.alpha(0.5) } else { t.line2 })
                    .bg(t.panel2)
                    .shadow(t.drop())
                    .overflow_hidden()
                    .when(ended, |d| d.cursor_pointer())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(u) = &url {
                            crate::state::open_link(cx, u);
                        }
                        let (id, park) = (id.clone(), url.is_none());
                        this.app.update(cx, |s, cx| s.drop_job(&id, park, cx));
                    }))
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(if off {
                                ui::icon("info", 16., t.dim).into_any_element()
                            } else if done || bad {
                                ui::icon(if done { "check" } else { "warn" }, 16., if done { t.warm } else { t.bad })
                                    .into_any_element()
                            } else if waiting {
                                // Queued behind the chat's own work: it breathes rather than spins.
                                ui::pulse_icon(SharedString::from(format!("job-wait-{}", j.id)), kind_icon, 16., t.ink2)
                            } else {
                                // Still going: the ring keeps turning until the job finishes.
                                ui::spinner(SharedString::from(format!("job-spin-{}", j.id)), 16., t.run)
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(crate::ui::font(12.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(if bad { t.bad } else { t.ink })
                                            .child(j.headline()),
                                    )
                                    .child(
                                        ui::wrap(j.detail(now))
                                            .text_size(crate::ui::font(12.))
                                            .line_height(relative(1.4))
                                            .text_color(t.dim),
                                    ),
                            )
                            .child(if bad && crate::sheet::account_prompt(j.error.as_deref()) {
                                let default =
                                    j.error.as_deref().is_some_and(|e| e.contains("Default") && e.contains("Claude"));
                                let machine = match c.app.snap.machines.as_slice() {
                                    [m] if default && !m.is_offline() => Some(m.name.clone()),
                                    _ => None,
                                };
                                ui::line_btn(&t, SharedString::from(format!("job-login-{}", j.id)), 28.)
                                    .child(if machine.is_some() { "Sign in" } else { "Accounts" })
                                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(m) = machine.clone() {
                                            let account = crate::accounts::blank(sb_core::accounts::DEFAULT_ID);
                                            v.app.update(cx, |s, cx| s.start_sign_in(m, &account, None, cx));
                                        } else {
                                            cx.defer(|cx| crate::accounts::open(None, cx));
                                        }
                                    }))
                                    .into_any_element()
                            } else if let (true, sb_core::JobKind::Stop, Some((m, s))) =
                                (done, j.kind, j.key.as_deref().and_then(|k| k.split_once(':')))
                            {
                                // Stopped: one click brings it back.
                                let jid = j.id.clone();
                                let (m, s, from) = (m.to_string(), s.to_string(), j.from.clone());
                                ui::line_btn(&t, SharedString::from(format!("job-resume-{}", j.id)), 28.)
                                    .px(px(10.))
                                    .text_size(crate::ui::font(12.5))
                                    .child(ui::icon("resume", 13., t.dim))
                                    .aria_label("Resume")
                                    .child("Resume")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        let (id, m, s, f) = (jid.clone(), m.clone(), s.clone(), from.clone());
                                        this.app.update(cx, |st, cx| {
                                            st.drop_job(&id, false, cx);
                                            st.resume_chat(&m, &s, f, cx);
                                        });
                                    }))
                                    .into_any_element()
                            } else if let (true, Some(nk)) = (
                                done,
                                j.new_machine
                                    .as_ref()
                                    .zip(j.new_sid.as_ref())
                                    .map(|(m, s)| format!("{m}:{s}"))
                                    .filter(|_| j.kind != sb_core::JobKind::Handoff),
                            ) {
                                // A fresh start, a resume or a new session is ready: its terminal, one click away.
                                let jid = j.id.clone();
                                let (icon, label) = if c.app.talk_job(&j.id).is_some() {
                                    ("reply", "Open chat")
                                } else {
                                    ("term", "Open terminal")
                                };
                                ui::line_btn(&t, SharedString::from(format!("job-term-{}", j.id)), 28.)
                                    .px(px(10.))
                                    .text_size(crate::ui::font(12.5))
                                    .child(ui::icon(icon, 13., t.dim))
                                    .child(label)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        let id = jid.clone();
                                        this.app.update(cx, |s, cx| s.drop_job(&id, false, cx));
                                        this.open_terminal(nk.clone(), false, cx);
                                    }))
                                    .into_any_element()
                            } else if let Some((m, s)) = j.stopped.as_deref().and_then(|k| k.split_once(':')) {
                                // The switch stopped the old chat's reply and then failed.
                                let (jid, m, s, from) = (j.id.clone(), m.to_string(), s.to_string(), j.from.clone());
                                ui::line_btn(&t, SharedString::from(format!("job-back-{}", j.id)), 28.)
                                    .px(px(10.))
                                    .text_size(crate::ui::font(12.5))
                                    .aria_label("Carry on there")
                                    .child("Carry on there")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        let (id, m, s, f) = (jid.clone(), m.clone(), s.clone(), from.clone());
                                        this.app.update(cx, |st, cx| {
                                            st.drop_job(&id, false, cx);
                                            st.resume_chat(&m, &s, f, cx);
                                        });
                                    }))
                                    .into_any_element()
                            } else if done && j.url.is_some() {
                                div()
                                    .text_size(crate::ui::font(12.))
                                    .text_color(t.accent)
                                    .child("Open")
                                    .into_any_element()
                            } else if ended {
                                div().into_any_element()
                            } else {
                                // How long it has been at it (or, queued, how long it has waited).
                                ui::num(fmt::clock(el), 12., t.faint).into_any_element()
                            })
                            .when(ended, |d| {
                                // A finished card says plainly how it goes away (a click anywhere on it does too).
                                let jid = j.id.clone();
                                d.child(
                                    ui::icon_btn(&t, SharedString::from(format!("job-x-{}", j.id)), "x", 24.)
                                        .aria_label("Dismiss finished job")
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            cx.stop_propagation();
                                            let id = jid.clone();
                                            this.app.update(cx, |s, cx| s.drop_job(&id, true, cx));
                                        })),
                                )
                            }),
                    )
                    .when_some(j.pick(), |d, (who, what)| {
                        let (label, why) = match what.split_once(". ") {
                            Some((l, w)) => (l.to_string(), Some(w.to_string())),
                            None => (what.trim_end_matches('.').to_string(), None),
                        };
                        let waiting = j.label == sb_core::jobs::AUTO;
                        let what = if waiting && rules_only {
                            "Auto is checking what each computer can do.".to_string()
                        } else {
                            what
                        };
                        let by_rules = rules_only && !waiting && j.by.as_deref() != Some("claude");
                        d.child(
                            div()
                                .mx(px(12.))
                                .mb(px(10.))
                                .ml(px(38.))
                                .px(px(10.))
                                .py(px(7.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .rounded(px(ui::R_CTRL))
                                .bg(t.accent.alpha(if t.dark { 0.10 } else { 0.06 }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(ui::icon("auto", 11., t.accent))
                                        .child(ui::lbl(&who, t.accent)),
                                )
                                .child(if waiting {
                                    div().text_size(crate::ui::font(12.)).text_color(t.ink2).child(what)
                                } else {
                                    div()
                                        .text_size(crate::ui::font(12.))
                                        .line_height(relative(1.4))
                                        .text_color(t.ink2)
                                        .child(ui::runs_text(
                                            &[
                                                sb_core::TextRun { text: label, bold: true },
                                                sb_core::TextRun {
                                                    text: why.map(|w| format!(". {w}")).unwrap_or_default(),
                                                    bold: false,
                                                },
                                            ],
                                            t.ink,
                                        ))
                                })
                                .when(by_rules, |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .items_start()
                                            .gap(px(2.))
                                            .text_size(crate::ui::font(11.5))
                                            .line_height(relative(1.4))
                                            .text_color(t.dim)
                                            .child(ui::wrap(crate::sheet::rules_note()))
                                            .child(
                                                ui::link(
                                                    &t,
                                                    SharedString::from(format!("job-ai-{}", j.id)),
                                                    "Open Settings",
                                                )
                                                .on_click(
                                                    |_, _, cx| {
                                                        cx.stop_propagation();
                                                        crate::settings::open_at(crate::settings::Section::Privacy, cx)
                                                    },
                                                ),
                                            ),
                                    )
                                }),
                        )
                    })
                    .when(waiting, |d| {
                        // Nothing has changed yet: it can still be done at once (cutting the work off) or called off.
                        let now_label = match j.kind {
                            sb_core::JobKind::Stop => Some("Stop now"),
                            sb_core::JobKind::Fresh => Some("Start now"),
                            _ => None,
                        };
                        let off_label = if j.kind == sb_core::JobKind::Stop { "Keep running" } else { "Cancel" };
                        let (a, b) = (j.id.clone(), j.id.clone());
                        d.child(
                            div()
                                .ml(px(38.))
                                .mr(px(12.))
                                .mb(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(sb_core::chat_states::GAP))
                                .when(calling_off, |d| d.opacity(0.55))
                                .when_some(now_label, |d, l| {
                                    d.child(
                                        ui::line_btn(&t, SharedString::from(format!("job-now-{}", j.id)), 28.)
                                            .px(px(11.))
                                            .text_size(crate::ui::font(12.5))
                                            .when(j.kind == sb_core::JobKind::Stop, |d| d.text_color(t.bad))
                                            .child(l)
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                if !calling_off {
                                                    let id = a.clone();
                                                    this.app.update(cx, |s, cx| s.job_now(&id, cx));
                                                }
                                            })),
                                    )
                                })
                                .child(
                                    ui::ghost(&t, SharedString::from(format!("job-cancel-{}", j.id)), None, None)
                                        .h(crate::ui::font(28.))
                                        .px(px(10.))
                                        .text_size(crate::ui::font(12.5))
                                        .child(off_label)
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            cx.stop_propagation();
                                            if !calling_off {
                                                let id = b.clone();
                                                this.app.update(cx, |s, cx| s.cancel_job(&id, cx));
                                            }
                                        })),
                                ),
                        )
                    })
                    .when(!ended && !waiting, |d| {
                        d.child(div().absolute().left_0().bottom_0().h(px(2.)).w(relative(frac)).bg(t.run))
                    });
                ui::rise(card, SharedString::from(format!("job-in-{}", j.id)))
            })
            .collect();
        // Setup problems a machine's agent found: each shows once, until its X (or Fix) closes it.
        let multi = c.app.snap.machines.len() > 1;
        let setup: Vec<AnyElement> = c
            .app
            .setup_open()
            .into_iter()
            .map(|(m, label, i)| {
                let bad = i.tone.as_deref() == Some("bad");
                let busy = c.app.busy.contains(&format!("setup:{m}:{}", i.id));
                let (mx, idx) = (m.clone(), i.id.clone());
                let title = if multi { format!("{label}: {}", i.title) } else { i.title.clone() };
                let card = div()
                    .id(SharedString::from(format!("setup-{m}-{}", i.id)))
                    .relative()
                    .w(px(CORNER_W))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(if bad { t.bad.alpha(0.5) } else { t.need.alpha(0.45) })
                    .bg(t.panel2)
                    .shadow(t.drop())
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(ui::icon("warn", 16., if bad { t.bad } else { t.need }).mt(px(1.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                ui::wrap(title)
                                    .text_size(crate::ui::font(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink),
                            )
                            .child(
                                ui::wrap(i.text.clone())
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.45))
                                    .text_color(t.dim),
                            )
                            .when_some(i.fix.clone(), |d, fix| {
                                let (m2, id2) = (m.clone(), i.id.clone());
                                d.child(
                                    div().mt(px(4.)).flex().child(
                                        ui::line_btn(&t, SharedString::from(format!("setup-fix-{m}-{}", i.id)), 28.)
                                            .px(px(12.))
                                            .text_size(crate::ui::font(12.5))
                                            .child(if busy { "Fixing" } else { "Fix" })
                                            .when(busy, |d| d.opacity(0.6))
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                if !busy {
                                                    let (m, id, f) = (m2.clone(), id2.clone(), fix.clone());
                                                    this.app.update(cx, |s, cx| s.fix_setup(&m, &id, &f, cx));
                                                }
                                            })),
                                    ),
                                )
                            }),
                    )
                    .child(
                        ui::icon_btn(&t, SharedString::from(format!("setup-x-{m}-{}", i.id)), "x", 24.)
                            .aria_label("Dismiss setup reminder")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let (m, id) = (mx.clone(), idx.clone());
                                this.app.update(cx, |s, cx| s.park_setup(&m, &id, cx));
                            })),
                    );
                ui::rise(card, SharedString::from(format!("setup-in-{m}-{}", i.id)))
            })
            .collect();
        let toasts: Vec<AnyElement> =
            c.app
                .toasts
                .iter()
                .map(|to| {
                    let id = to.id;
                    let (icon, ic) = if to.bad {
                        ("warn", t.bad)
                    } else if to.ok {
                        ("check", t.warm)
                    } else {
                        ("info", t.dim)
                    };
                    let card =
                        ui::focusable(div().id(SharedString::from(format!("toast-{}", to.id))), &t)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Dismiss {}", to.title))
                            .relative()
                            .w(px(CORNER_W))
                            .pl(px(12.))
                            .pr(px(6.))
                            .py(px(10.))
                            .rounded(px(ui::R_CARD))
                            .border_1()
                            .border_color(if to.bad { t.bad.alpha(0.5) } else { t.line2 })
                            .bg(t.panel2)
                            .shadow(t.drop())
                            .cursor_pointer()
                            // It stays while the pointer is on it.
                            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                this.app.update(cx, |s, _| s.hover_toast(id, *on))
                            }))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| s.drop_toast(id, cx))
                            }))
                            .flex()
                            .items_start()
                            .gap(px(10.))
                            .child(ui::icon(icon, 16., ic).mt(px(1.)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(
                                        ui::wrap(to.title.clone())
                                            .text_size(crate::ui::font(12.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(if to.bad { t.bad } else { t.ink }),
                                    )
                                    .when_some(to.sub.clone(), |d, s| {
                                        d.child(
                                            ui::wrap(s)
                                                .text_size(crate::ui::font(12.))
                                                .line_height(relative(1.4))
                                                .text_color(t.dim),
                                        )
                                    }),
                            )
                            .when_some(to.act.as_ref().map(|a| a.label()), |d, label| {
                                d.child(
                                    ui::line_btn(&t, SharedString::from(format!("toast-act-{}", to.id)), 26.)
                                        .px(px(10.))
                                        .text_size(crate::ui::font(12.5))
                                        .child(label)
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.app.update(cx, |s, cx| s.toast_act(id, cx));
                                        })),
                                )
                            })
                            .child(
                                ui::icon_btn(&t, SharedString::from(format!("toast-x-{}", to.id)), "x", 24.)
                                    .aria_label("Dismiss notification")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.app.update(cx, |s, cx| s.drop_toast(id, cx));
                                    })),
                            );
                    ui::rise(card, SharedString::from(format!("toast-in-{}", to.id)))
                })
                .collect();
        div()
            .absolute()
            .right(px(right))
            .bottom(px(34.))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(sb_core::chat_states::GAP))
            .children(self.optional_card(c))
            .children(setup)
            .children(jobs)
            .children(toasts)
    }
}

/// The width of everything in the bottom-right corner: setup notices, job cards and toasts line up.
pub(crate) const CORNER_W: f32 = 360.;

/// The board grid: an optional label column, then four columns and a slightly narrower Quiet one.
pub fn grid_row(label: Option<AnyElement>, cells: Vec<AnyElement>) -> gpui::Div {
    let mut row = div().flex().flex_row().items_start().gap(px(10.));
    if let Some(l) = label {
        row = row.child(l);
    }
    for (i, cell) in cells.into_iter().enumerate() {
        row = row.child(div().flex_basis(px(0.)).flex_grow(if i == 4 { 0.82 } else { 1.0 }).min_w_0().child(cell));
    }
    row
}

/// What the board's plain keys depend on (BoardView::key_state).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeyState {
    /// The first tab shows, and it shows the board (not History).
    board: bool,
    /// It shows the harbor.
    harbor: bool,
    /// The palette or a sheet is up (the archive list is not one: the keys move along its rows).
    sheet: bool,
    confirm: bool,
    /// A name or a "Needs you" answer is being typed (a group's chip, a chat's name, the card's fields).
    naming: bool,
    /// A text field somewhere in the window has the keyboard.
    field_focus: bool,
    /// A drawer with fields is open: the flags drawer, the empty board's address field.
    drawer: bool,
    /// A question is up over the board (trust, a busy chat, server setup).
    asking: bool,
    /// A terminal floats over the board.
    float: bool,
    /// There is at least one machine (none: the setup screen shows, and no shortcut has anything to act on).
    machines: bool,
}

/// How long a question that took the keyboard from a terminal leaves Enter alone.
const ASKED_JUST_NOW: std::time::Duration = std::time::Duration::from_millis(600);

/// The arrows, Tab, Shift+Enter and Alt+Enter are the board's.
pub(crate) fn nav_keys_ok(s: &KeyState) -> bool {
    s.board && !s.sheet && !s.confirm && !s.naming
}

/// The single-letter shortcuts (j k h l f r c n) are live: the board has the keys and nothing anywhere in the window
/// could be taking the letters as text. A letter that acts instead of typing can resume a chat mid-word.
pub(crate) fn letter_keys_ok(s: &KeyState) -> bool {
    nav_keys_ok(s) && !s.field_focus && !s.drawer && !s.asking && !s.float && s.machines
}

/// A finished job's new chat: this window selects it by itself only when it is idle on the board and its selection
/// was not changed by hand after the job began.
fn job_selects(details_open: bool, idle_on_board: bool, sel_at: f64, started: f64) -> bool {
    details_open && idle_on_board && sel_at <= started
}

/// The selected chat is on the board no more, by the server's own word (a saved snapshot may just be behind), said
/// twice: a row can drop out of one snapshot and be back in the next, so one that was there a snapshot ago stays.
fn sel_gone(live: bool, session: bool, replaced: bool, before: bool) -> bool {
    live && !session && !replaced && !before
}

/// How long "Press again to close Switchboard" stays, and the second press counts.
pub(crate) const CLOSE_AGAIN_SECS: f64 = 2.0;

/// Cmd/Ctrl+W on the board: with terminal tabs open it only says "Press again", unless it said so within the last
/// CLOSE_AGAIN_SECS.
fn close_asks_again(tabs: usize, hinted: Option<f64>, now: f64) -> bool {
    tabs > 0 && !hinted.is_some_and(|at| now >= at && now - at <= CLOSE_AGAIN_SECS)
}

/// Asked before quitting: the programs local terminals are running (none: no question).
fn quit_confirm(busy: &[String]) -> Option<Confirm> {
    let body = match busy {
        [] => return None,
        [one] => format!("{one} is still running in a terminal. Quitting ends it."),
        [a, b] => format!("{a} and {b} are still running in terminals. Quitting ends them."),
        [a, b, rest @ ..] => {
            format!("{a}, {b} and {} more are still running in terminals. Quitting ends them.", rest.len())
        }
    };
    Some(Confirm { title: "Quit Switchboard?".into(), body, ok: "Quit".into(), cancel: "Cancel".into() })
}

/// Asked before restarting into an update: the same, in its words.
fn restart_confirm(busy: &[String]) -> Option<Confirm> {
    let c = quit_confirm(busy)?;
    Some(Confirm {
        title: "Restart Switchboard?".into(),
        body: c.body.replace("Quitting ends", "Restarting to update ends"),
        ok: "Restart".into(),
        cancel: c.cancel,
    })
}

/// What happens to changed switches when setup closes. `saving`: they're on their way, and may have got there.
fn unsaved(saving: bool) -> &'static str {
    if saving {
        "Switchboard is saving your changes. If you leave now, you may need to check which settings were saved."
    } else {
        "Your changes haven't been saved. Closing setup will discard them."
    }
}

/// The same for quitting or restarting while setup has switches that weren't saved.
fn with_unsaved(busy: Option<Confirm>, leave: &Leave, saving: bool) -> Confirm {
    let unsaved = unsaved(saving);
    match busy {
        Some(c) => Confirm { body: format!("{} {unsaved}", c.body), ..c },
        None => {
            let ok = if *leave == Leave::Restart { "Restart" } else { "Quit" };
            let title = format!("{ok} Switchboard?");
            Confirm { title, body: unsaved.into(), ok: ok.into(), cancel: "Cancel".into() }
        }
    }
}

/// A frame asked for and not drawn for this long, in the active window, is worth a line in the log.
const FRAME_LATE: std::time::Duration = std::time::Duration::from_secs(5);

/// What a saved tab does when the tabs reopen.
#[derive(Debug, PartialEq, Eq)]
enum Reopen {
    /// Its chat runs: the terminal opens.
    Open,
    /// Its chat stopped and is starred, or was cut off when its machine restarted: the tab comes back, and resumes
    /// the chat by itself once it is the tab in front (term/revive.rs).
    Stopped,
    /// Its chat stopped or left the board: no tab (it would bring the chat back, and nobody asked for it).
    Skip,
    /// The saved snapshot does not know it and the server has not answered yet: it waits for the server.
    Wait,
}

/// A chat that is not running keeps its tab over a relaunch when it is starred, was cut off when its machine
/// restarted, or was stopped by Switchboard itself (nobody chose that stop, so it takes no tab away). The tab comes
/// back as a stopped one: it resumes the chat only by the usual rules (in front, on the server's own list), never
/// on the saved list alone.
fn stopped_tab_stays(star: bool, cut: bool, auto_stopped: bool) -> bool {
    star || cut || auto_stopped
}

fn tab_stays(s: &sb_core::Session) -> bool {
    // (an Antigravity or OpenCode chat's page starts nothing, so it always comes back)
    s.is_acp() || stopped_tab_stays(s.star, s.cut, s.auto_stopped())
}

/// `known`: the chat as the board has it (running; its tab stays when it is not, `tab_stays`), or None when it is
/// not there.
/// `live`: the board is the server's own, not the snapshot saved by the last launch.
fn reopen(known: Option<(bool, bool)>, live: bool) -> Reopen {
    match known {
        Some((true, _)) => Reopen::Open,
        Some((false, true)) => Reopen::Stopped,
        Some((false, false)) => Reopen::Skip,
        None if live => Reopen::Skip,
        None => Reopen::Wait,
    }
}

/// A chat the list has as stopped is resumed first when its tab is asked for, whoever asks. Not one that is running
/// (its tab attaches), one that cannot be resumed, or one on a computer that is offline (its tab says so, with Try
/// again, as before).
fn resume_first(alive: bool, can_resume: bool, offline: bool) -> bool {
    !alive && can_resume && !offline
}

/// The chat's own actions offer a resume now (actions.rs: not while it is running).
fn can_resume(s: &sb_core::Session, snap: &sb_core::Snapshot) -> bool {
    acts::for_session(s, snap, AppState::now()).iter().any(|a| a.id == ActionId::Resume && !a.disabled)
}

/// A tab reopened from the saved snapshot, once the server has answered: whether it stays.
fn keeps_tab(known: Option<(bool, bool)>, attached: bool) -> bool {
    attached || matches!(known, Some((alive, star)) if alive || star)
}

/// The tabs to save: those that know their chat, in order, then the saved ones still waiting for the server (a launch
/// without live data keeps them rather than forgetting them).
fn saved_keys(open: Vec<Option<String>>, waiting: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = open.into_iter().flatten().collect();
    for k in waiting {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys
}

/// Changes that come in bursts (a window being dragged): written once they stop, or on the way out.
#[derive(Default)]
struct Debounce {
    changed: u64,
    saved: u64,
}

impl Debounce {
    /// A change came in; its number, for the timer that waits after it.
    fn bump(&mut self) -> u64 {
        self.changed += 1;
        self.changed
    }

    /// The wait after change `n` ran out: true (write it) when no other change came since.
    fn settled(&mut self, n: u64) -> bool {
        if n != self.changed || self.saved == n {
            return false;
        }
        self.saved = n;
        true
    }

    /// Leaving: true when a change is not written yet.
    fn flush(&mut self) -> bool {
        self.settled(self.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Debounce, KeyState, Reopen, close_asks_again, job_selects, keeps_tab, letter_keys_ok, nav_keys_ok,
        quit_confirm, reopen, restart_confirm, resume_first, saved_keys, sel_gone,
    };

    #[test]
    fn a_stopped_chat_is_resumed_first_whoever_opens_its_tab() {
        assert!(resume_first(false, true, false), "stopped and resumable: no card that asks");
        assert!(!resume_first(true, false, false), "running: attach");
        assert!(!resume_first(true, true, false));
        assert!(!resume_first(false, false, false), "cannot be resumed: as before");
        assert!(!resume_first(false, true, true), "its computer is offline: the tab says so, with Try again");
    }

    /// The board, idle: every plain key is live.
    fn idle() -> KeyState {
        KeyState { board: true, machines: true, ..Default::default() }
    }

    #[test]
    fn letters_act_only_when_nothing_could_be_typing() {
        assert!(nav_keys_ok(&idle()) && letter_keys_ok(&idle()));
        // each of these alone turns the letters off
        let typing = [
            KeyState { field_focus: true, ..idle() },
            KeyState { drawer: true, ..idle() },
            KeyState { naming: true, ..idle() },
            KeyState { asking: true, ..idle() },
            KeyState { float: true, ..idle() },
            KeyState { sheet: true, ..idle() },
            KeyState { confirm: true, ..idle() },
            KeyState { board: false, ..idle() },
            KeyState { machines: false, ..idle() },
        ];
        for s in typing {
            assert!(!letter_keys_ok(&s), "{s:?}");
        }
    }

    #[test]
    fn tab_and_the_arrows_stay_on_the_setup_screen_and_beside_a_drawer() {
        // no machines yet: Tab still walks the setup screen's buttons, though "n" must type in its address field
        let setup = KeyState { machines: false, drawer: true, field_focus: true, ..idle() };
        assert!(nav_keys_ok(&setup) && !letter_keys_ok(&setup));
        assert!(nav_keys_ok(&KeyState { drawer: true, ..idle() }));
        for s in [
            KeyState { board: false, ..idle() },
            KeyState { sheet: true, ..idle() },
            KeyState { confirm: true, ..idle() },
            KeyState { naming: true, ..idle() },
        ] {
            assert!(!nav_keys_ok(&s), "{s:?}");
        }
    }

    #[gpui::test]
    fn move_above_trust_has_its_own_keyboard_until_dismissed(cx: &mut gpui::TestAppContext) {
        use crate::state::{MoveAsk, TrustAsk, TrustRetry};
        let app = cx.update(crate::state::init_for_test);
        cx.update(super::bind_keys);
        let (v, cx) = cx.add_window_view(|window, cx| super::BoardView::new(None, window, cx));
        cx.run_until_parked();
        app.update(cx, |a, cx| {
            a.trust_ask = Some(TrustAsk {
                shown: "~/project".into(),
                declined: false,
                on: "Studio".into(),
                retry: TrustRetry::Continue {
                    key: "none".into(),
                    to: "studio".into(),
                    when: None,
                    mode: None,
                    carry_work: false,
                    allow_ignored: vec![],
                    request_id: "first".into(),
                },
            });
            a.move_ask = Some(MoveAsk {
                key: "none".into(),
                to: "studio".into(),
                src_label: "Laptop".into(),
                dst_label: "Studio".into(),
                title: "Project".into(),
                preview: None,
                mode: "summary".into(),
                carry_work: false,
                allow_ignored: vec![],
                request_id: "second".into(),
            });
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("space enter");
        assert!(app.read_with(cx, |a, _| a.move_ask.is_some()));
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(crate::ui::probe_name(|| cx.simulate_keystrokes("f12")), "Cancel move");
        v.update_in(cx, |v, window, _| assert!(v.confirm_buttons[0].is_focused(window)));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(app.read_with(cx, |a, _| a.move_ask.is_none() && a.trust_ask.is_some()));
        v.update_in(cx, |v, window, _| assert!(v.question_focus.is_focused(window)));
        cx.simulate_keystrokes("shift-tab");
        v.update_in(cx, |v, window, _| assert!(v.confirm_buttons[1].is_focused(window)));
        cx.simulate_keystrokes("tab");
        v.update_in(cx, |v, window, _| assert!(v.confirm_buttons[0].is_focused(window)));
        cx.simulate_keystrokes("escape");
        assert!(app.read_with(cx, |a, _| a.trust_ask.is_none()));
    }

    #[gpui::test]
    fn keyboard_reaches_every_working_card_on_a_busy_board(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(|cx| {
            let now = super::AppState::now();
            let rows: Vec<_> = (0..200)
                .map(|i| {
                    serde_json::json!({
                        "sid": format!("s{i}"), "title": format!("Work {i}"), "folder": "app",
                        "activity": "working", "status": "busy", "active": now
                    })
                })
                .collect();
            let raw = serde_json::json!({"machines": [
                {"name": "one", "online": true, "sessions": rows},
                {"name": "two", "online": true, "sessions": []}
            ]});
            let snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), now);
            app.update(cx, |s, _| {
                s.settings.group_by_project = false;
                s.snap = snap;
            });
        });
        let w = cx.add_window(|window, cx| super::BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            let order = v.order(cx);
            assert_eq!(order.len(), 200);
            v.sel = Some(order[3].clone());
            v.step(1, cx);
            assert_eq!(v.sel.as_ref(), Some(&order[4]));
        })
        .unwrap();
    }

    #[gpui::test]
    fn pointer_opens_details_without_revealing_the_column(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(|cx| {
            let raw = include_str!("../../sb-core/tests/fixtures/api_sessions.json");
            let snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), super::AppState::now());
            app.update(cx, |s, _| s.snap = snap);
        });
        let w = cx.add_window(|window, cx| super::BoardView::new(None, window, cx));
        w.update(cx, |v, window, cx| {
            for width in [900., 1600.] {
                assert!(v.sel.is_none());
                v.win_w = width;
                let key = v.order(cx).into_iter().last().expect("fixture has chats");
                let (_, col, _) = v.board(cx).locate(&key).unwrap();
                let x = if col.index() == 0 { -300. } else { 0. };
                v.lanes_x.set_offset(gpui::point(gpui::px(x), gpui::px(0.)));
                v.select_board(Some(key.clone()), false, cx);
                assert_eq!(v.sel, Some(key));
                assert_eq!(v.lanes_x.offset().x, gpui::px(x));
                v.on_escape(&super::Escape, window, cx);
                assert!(v.sel.is_none());
                assert_eq!(v.lanes_x.offset().x, gpui::px(x));
            }
        })
        .unwrap();
    }

    #[test]
    fn a_finished_job_selects_its_chat_only_on_an_idle_board_left_alone() {
        assert!(job_selects(true, true, 100., 120.), "selected before the job began: the new chat takes over");
        assert!(!job_selects(false, true, 0., 120.), "a finished job cannot open details");
        assert!(!job_selects(true, true, 130., 120.), "another chat picked while the job ran");
        assert!(!job_selects(true, false, 100., 120.), "typing, in a terminal tab, or under a sheet");
    }

    #[test]
    fn a_selection_goes_when_the_server_says_its_chat_is_gone() {
        assert!(sel_gone(true, false, false, false));
        assert!(!sel_gone(true, true, false, false));
        assert!(!sel_gone(true, false, true, false), "replaced: its row still opens the newer chat");
        assert!(!sel_gone(false, false, false, false), "a saved snapshot may not have it yet");
        assert!(!sel_gone(true, false, false, true), "missing from one snapshot only: it may be back in the next");
        assert!(!sel_gone(true, true, false, true));
    }

    #[test]
    fn closing_the_board_with_tabs_open_takes_a_second_press() {
        assert!(!close_asks_again(0, None, 50.), "no tabs: the window closes at once, as before");
        assert!(close_asks_again(3, None, 50.));
        assert!(!close_asks_again(3, Some(49.), 50.), "pressed again within two seconds");
        assert!(close_asks_again(3, Some(47.), 50.), "too late: it says so again");
        assert!(close_asks_again(3, Some(60.), 50.), "the clock went back");
    }

    #[test]
    fn quitting_asks_only_while_a_local_terminal_runs_a_program() {
        assert!(quit_confirm(&[]).is_none());
        assert!(restart_confirm(&[]).is_none(), "nothing runs: the update restarts without a question");
        let r = restart_confirm(&["cargo".into()]).unwrap();
        assert_eq!(r.title, "Restart Switchboard?");
        assert_eq!(r.body, "cargo is still running in a terminal. Restarting to update ends it.");
        assert_eq!((r.ok.as_str(), r.cancel.as_str()), ("Restart", "Cancel"));
        let r = restart_confirm(&["cargo".into(), "vim".into()]).unwrap();
        assert_eq!(r.body, "cargo and vim are still running in terminals. Restarting to update ends them.");
        let one = quit_confirm(&["cargo".into()]).unwrap();
        assert_eq!(one.body, "cargo is still running in a terminal. Quitting ends it.");
        assert_eq!((one.ok.as_str(), one.cancel.as_str()), ("Quit", "Cancel"));
        let two = quit_confirm(&["cargo".into(), "vim".into()]).unwrap();
        assert_eq!(two.body, "cargo and vim are still running in terminals. Quitting ends them.");
        let four = quit_confirm(&["cargo".into(), "vim".into(), "top".into(), "ssh".into()]).unwrap();
        assert_eq!(four.body, "cargo, vim and 2 more are still running in terminals. Quitting ends them.");
    }

    #[gpui::test]
    fn delayed_restore_keeps_the_tab_opened_while_waiting(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| super::BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            v.restore_due = true;
            v.open_job_terminal("job".into(), "studio".into(), "Studio".into(), "New".into(), cx);
            app.update(cx, |s, _| {
                s.settings.tabs = vec!["studio:unknown".into()];
                s.live = false;
            });
            v.restore_due = false;
            v.focus_tab = false;
            v.restore_tabs(cx);
            assert_eq!(v.tab, 1);
            assert!(!v.focus_tab);
            assert_eq!(v.restore_left, vec!["studio:unknown"]);
        })
        .unwrap();
    }

    #[gpui::test]
    fn board_talk_does_not_address_the_selected_chat(cx: &mut gpui::TestAppContext) {
        let _app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| super::BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            v.setup = None;
            v.sel = Some("m:a".into());
            assert_eq!(v.voice_target(None, cx).as_deref(), Some(""));
        })
        .unwrap();
    }

    #[gpui::test]
    fn restoring_a_known_chat_keeps_board_voice_and_does_not_duplicate_the_tab(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| super::BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            let raw = r#"{"machines":[{"name":"m","sessions":[{"sid":"a","status":"stopped","star":true}]}]}"#;
            app.update(cx, |s, _| {
                s.snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), super::AppState::now());
                s.settings.tabs = vec!["m:a".into()];
                s.settings.tab = 1;
                s.live = false;
            });
            v.restore_due = false;
            v.voice.update(cx, |voice, _| voice.open = true);
            v.restore_tabs(cx);
            assert!(v.voice.read(cx).open);
            assert_eq!(v.tab, 0);
            v.restore_tabs(cx);
            assert_eq!(v.tabs.len(), 1);
            assert_eq!(v.voice_target(v.tabs.first(), cx).as_deref(), Some("m:a"));
            v.float = v.tabs.first().cloned();
            assert_eq!(v.voice_target(None, cx).as_deref(), Some("m:a"));
            v.float = None;
            // Removing a stale tab in the background must leave the keyboard alone.
            app.update(cx, |s, _| s.snap = sb_core::Snapshot::empty());
            v.focus_tab = false;
            v.restore_late(cx);
            assert!(v.tabs.is_empty());
            assert!(!v.focus_tab);
        })
        .unwrap();
    }

    #[gpui::test]
    fn first_tab_opened_before_restore_is_saved(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| super::BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            v.restore_due = true;
            v.open_job_terminal("job".into(), "studio".into(), "Studio".into(), "New".into(), cx);
            v.tabs[0].update(cx, |t, _| t.key = Some("studio:new".into()));
            v.remember_tabs(cx);
            assert!(app.read(cx).settings.tabs.is_empty());
            v.restore_due = false;
            v.restore_tabs(cx);
            assert_eq!(app.read(cx).settings.tabs, vec!["studio:new"]);
            assert_eq!(app.read(cx).settings.tab, 1);
        })
        .unwrap();
    }

    #[test]
    fn saved_tabs_reopen_from_the_snapshot_without_waiting_for_the_server() {
        // the server has not answered: a chat the snapshot has as running opens at once
        assert_eq!(reopen(Some((true, false)), false), Reopen::Open);
        assert_eq!(reopen(Some((false, true)), false), Reopen::Stopped);
        assert_eq!(reopen(Some((false, false)), false), Reopen::Skip);
        // one the snapshot does not know may be newer than it: it waits
        assert_eq!(reopen(None, false), Reopen::Wait);
        // with the server's own list, an unknown chat is gone
        assert_eq!(reopen(None, true), Reopen::Skip);
        assert_eq!(reopen(Some((true, true)), true), Reopen::Open);
    }

    #[test]
    fn a_tab_reopened_from_the_snapshot_goes_if_its_chat_stopped_meanwhile() {
        assert!(keeps_tab(Some((true, false)), false));
        assert!(keeps_tab(Some((false, true)), false), "starred: it says Stopped, with Resume");
        assert!(!keeps_tab(Some((false, false)), false));
        assert!(!keeps_tab(None, false), "left the board");
        assert!(keeps_tab(Some((false, false)), true), "attached after all: the snapshot is behind, not the tab");
    }

    #[test]
    fn a_chat_switchboard_stopped_by_itself_keeps_its_tab_over_a_relaunch() {
        // not starred, not cut off: stopped to free memory while its tab sat behind others
        let stays = super::stopped_tab_stays(false, false, true);
        assert!(stays);
        // as a stopped tab, from the saved list or the server's: never opened (that would bring it back unasked)
        assert_eq!(reopen(Some((false, stays)), false), Reopen::Stopped);
        assert_eq!(reopen(Some((false, stays)), true), Reopen::Stopped);
        assert!(keeps_tab(Some((false, stays)), false), "and it stays once the server has answered");
        // a chat the person stopped, or that ended, still loses its tab
        assert!(!super::stopped_tab_stays(false, false, false));
        assert_eq!(reopen(Some((false, super::stopped_tab_stays(false, false, false))), true), Reopen::Skip);
        assert!(super::stopped_tab_stays(true, false, false) && super::stopped_tab_stays(false, true, false));
    }

    #[test]
    fn a_drag_is_written_once_and_a_quick_quit_still_writes_it() {
        let mut d = Debounce::default();
        let ns: Vec<u64> = (0..100).map(|_| d.bump()).collect();
        assert_eq!(ns.iter().filter(|n| d.settled(**n)).count(), 1);
        assert!(!d.flush(), "written already");
        d.bump();
        assert!(d.flush(), "quit before the wait ran out");
        assert!(!d.flush());
        assert!(!Debounce::default().flush(), "never moved: nothing to write");
    }

    #[test]
    fn tabs_waiting_for_the_server_stay_saved() {
        let open = vec![Some("studio:a".to_string()), None, Some("studio:b".to_string())];
        assert_eq!(saved_keys(open.clone(), &[]), vec!["studio:a", "studio:b"]);
        let waiting = vec!["studio:c".to_string(), "studio:a".to_string()];
        assert_eq!(saved_keys(open, &waiting), vec!["studio:a", "studio:b", "studio:c"], "once, after the open ones");
        assert_eq!(saved_keys(Vec::new(), &waiting), vec!["studio:c", "studio:a"], "none opened: the list stays");
    }
}
