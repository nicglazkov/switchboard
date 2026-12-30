//! v2: Files, a Mac-like browser of each machine (every machine one click away). A sidebar of places (the Claude
//! folder, Home and its usual folders, iCloud Drive, the places added at the machine), each with its state; a path
//! bar; folders first, then files with their icon, size and date; and a preview pane (keys and secrets are listed
//! but never opened). The keyboard: arrows, Enter, Left or Cmd+Up for the folder above, Space for a quick look.
//! New chat here, and the chats in that folder with their terminal one click away (a file's path can go straight
//! into one). Folders macOS keeps closed, a missing place, "Anywhere in home" off and an older agent each say so
//! calmly, with the one button that helps. And Add a machine, a pairing code and the one line that links a new
//! machine. Each opens in a window of its own.

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, div, prelude::*, px, relative, size,
};
use sb_core::api::{ApiFile, ApiPair, ApiPlace};
use sb_core::fmt;
use sb_core::model::Machine;
use sb_core::places::{self, FileKind};

use crate::nav::{Closed, Nav};
use crate::state::{AppEvent, AppState, copy_text};
use crate::theme::{NUM, Theme};
use crate::ui::{self, ControlName};

const PREVIEW_LINES: usize = 2000;
const SIDEBAR_W: f32 = 214.;
const PANE_W: f32 = 380.;

// Leave room for the path, navigation and New chat here above the file names.
fn stack_preview(width: f32) -> bool {
    width < SIDEBAR_W + PANE_W + 410.
}

fn choose_accessible_name(label: &str, blocked: bool) -> String {
    if blocked { format!("{label}, unavailable") } else { label.to_owned() }
}

fn show_file_picker(machines: &[(String, String, bool)], current: &str) -> bool {
    machines.len() != 1 || machines[0].0 != current
}

fn machine_segments(width: f32, machines: &[(String, String, bool)]) -> bool {
    // Leave space for Files, Add a computer, Reload, insets and gaps.
    let buttons = machines.iter().map(|(_, label, _)| 44. + label.chars().count() as f32 * 13.).sum::<f32>();
    machines.len() <= (if stack_preview(width) { 2 } else { 4 })
        && machines.iter().all(|(_, label, _)| label.chars().count() <= 15)
        && buttons + 310. <= width
}
const ROW_H: f32 = 32.;
/// The list's size and date columns.
const SIZE_W: f32 = 76.;
const DATE_W: f32 = 92.;

gpui::actions!(files, [FxUp, FxDown, FxOpen, FxParent, FxInto, FxLook, FxCancel, FxBack, FxFwd]);

pub fn bind_keys(cx: &mut App) {
    let f = Some("Files");
    cx.bind_keys([
        gpui::KeyBinding::new("tab", crate::view::FocusNext, f),
        gpui::KeyBinding::new("shift-tab", crate::view::FocusPrev, f),
        gpui::KeyBinding::new("up", FxUp, f),
        gpui::KeyBinding::new("down", FxDown, f),
        gpui::KeyBinding::new("enter", FxOpen, f),
        gpui::KeyBinding::new("right", FxInto, f),
        gpui::KeyBinding::new("left", FxParent, f),
        gpui::KeyBinding::new("backspace", FxParent, f),
        gpui::KeyBinding::new("secondary-up", FxParent, f),
        gpui::KeyBinding::new("secondary-down", FxOpen, f),
        gpui::KeyBinding::new("space", FxLook, f),
        gpui::KeyBinding::new("escape", FxCancel, f),
        gpui::KeyBinding::new("secondary-[", FxBack, f),
        gpui::KeyBinding::new("secondary-]", FxFwd, f),
    ]);
}

pub(crate) fn files_ok(m: &Machine) -> bool {
    m.online != Some(false) && m.features.iter().any(|f| f == "files")
}

/// A window's title. A Mac's title bar and Window menu name the window alone ("Settings"): the menu bar already
/// says whose it is. Windows and Linux keep the app's name, which is what their task bars and switchers show.
pub(crate) fn window_title(title: &str, mac: bool) -> &str {
    if mac { title.strip_suffix(", Switchboard").unwrap_or(title) } else { title }
}

pub(crate) fn options(title: &str, w: f32, h: f32, min: (f32, f32), cx: &App) -> WindowOptions {
    // On Windows the window draws its own caption (frame::framed), inside the size asked for: the page keeps its
    // height.
    let h = if cfg!(target_os = "windows") { h + crate::ui::header() } else { h };
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui::Bounds::centered(None, size(px(w), px(h)), cx))),
        titlebar: Some(TitlebarOptions {
            title: Some(window_title(title, crate::ui::MAC).to_string().into()),
            appears_transparent: cfg!(target_os = "windows"),
            traffic_light_position: None,
        }),
        window_min_size: Some(size(px(min.0), px(min.1))),
        app_id: Some("switchboard".into()),
        window_background: WindowBackgroundAppearance::Opaque,
        window_decorations: Some(WindowDecorations::Server),
        ..Default::default()
    }
}

/// Opens Files, or brings it forward when it is open.
pub fn open_files(cx: &mut App) {
    let app = crate::state::app(cx);
    if app.update(cx, |s, cx| s.needs_home(cx)) {
        return;
    }
    if let Some(h) = app.read(cx).files_win
        && h.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let opts = options("Files, Switchboard", 1180., 740., (860., 500.), cx);
    match cx.open_window(opts, |window, cx| cx.new(|cx| FilesView::new(window, cx))) {
        Ok(h) => app.update(cx, |s, _| s.files_win = Some(h.into())),
        Err(e) => log::error!("could not open Files: {e:#}"),
    }
}

/// Opens Add a machine, or brings it forward when it is open.
pub fn open_pair(cx: &mut App) {
    let app = crate::state::app(cx);
    if let Some(h) = app.read(cx).pair_win
        && h.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let opts = options("Add a computer, Switchboard", 600., 600., (480., 460.), cx);
    match cx.open_window(opts, |window, cx| cx.new(|cx| PairView::new(window, cx))) {
        Ok(h) => app.update(cx, |s, _| s.pair_win = Some(h.into())),
        Err(e) => log::error!("could not open Add a computer: {e:#}"),
    }
}

// ---------- pieces Files and the New sheet's folder picker share ----------

/// A place's icon, by its kind.
pub fn place_icon(kind: &str) -> &'static str {
    match kind {
        "claude" => "spark",
        "home" => "home",
        "desktop" => "desktop",
        "documents" => "docs",
        "downloads" => "download",
        "code" => "code",
        "icloud" => "cloud",
        "place" => "drive",
        _ => "folder",
    }
}

/// A file's icon, by what it looks like.
pub fn file_icon(name: &str) -> &'static str {
    match places::file_kind(name) {
        FileKind::Text => "docs",
        FileKind::Code => "fcode",
        FileKind::Data => "fdata",
        FileKind::Image => "image",
        FileKind::Media => "media",
        FileKind::Archive => "archive",
        FileKind::Other => "file",
    }
}

/// The small badge beside a place that cannot be opened as it is.
pub fn place_badge(t: &Theme, p: &ApiPlace) -> Option<gpui::Div> {
    let (text, color) = if p.privacy() {
        ("No permission", t.cold)
    } else if p.missing() {
        ("Missing", t.faint)
    } else {
        return None;
    };
    Some(
        div()
            .flex_none()
            .h(crate::ui::font(18.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(ui::R_CHIP))
            .bg(color.alpha(if t.dark { 0.16 } else { 0.12 }))
            .text_size(crate::ui::font(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .when(p.privacy(), |d| d.child(ui::icon("lock", 9., color)))
            .child(text),
    )
}

/// One sidebar row: a place's icon, its name and its badge.
pub fn place_row(t: &Theme, id: impl Into<gpui::ElementId>, p: &ApiPlace, on: bool) -> gpui::Stateful<gpui::Div> {
    let hover = t.hover;
    let ink = if on { t.ink } else { t.ink2 };
    ui::focusable_flat(div().id(id.into()), t)
        .role(gpui::Role::Button)
        .aria_label(p.name.clone())
        .tooltip(ui::tip_text(p.name.clone()))
        .active(|d| d.opacity(0.8))
        .h(crate::ui::font(30.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(9.))
        .rounded(px(ui::R_CTRL))
        .cursor_pointer()
        .when(on, |d| d.bg(t.sel))
        .when(!on, |d| d.hover(move |s| s.bg(hover)))
        .child(ui::icon(place_icon(&p.kind), 15., if on { t.accent } else { t.dim }))
        .child(
            ui::line(p.name.clone())
                .flex_1()
                .text_size(crate::ui::font(13.))
                .text_color(if p.missing() { t.faint } else { ink })
                .when(on, |d| d.font_weight(FontWeight::SEMIBOLD)),
        )
        .children(place_badge(t, p))
}

/// A calm card in the middle of an empty list: an icon, what is going on, and what helps.
pub fn state_card(t: &Theme, ic: &str, tint: Hsla, title: String, body: String, actions: Vec<AnyElement>) -> gpui::Div {
    div().size_full().flex().items_center().justify_center().p(px(24.)).child(
        div()
            .w(px(380.))
            .max_w(relative(1.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(52.))
                    .rounded(px(14.))
                    .bg(tint.alpha(if t.dark { 0.16 } else { 0.1 }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(ic, 24., tint)),
            )
            .child(
                ui::wrap(title)
                    .mt(px(4.))
                    .text_size(crate::ui::font(15.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.ink)
                    .text_center()
                    .line_height(relative(1.35)),
            )
            .child(
                ui::wrap(body)
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.dim)
                    .text_center()
                    .line_height(relative(1.5)),
            )
            .when(!actions.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(sb_core::chat_states::GAP))
                        .children(actions),
                )
            }),
    )
}

/// The words for a folder that shows no list, and the label of the button that helps (the caller wires it).
pub struct ClosedWords {
    pub icon: &'static str,
    pub warm: bool,
    pub title: String,
    pub body: String,
    pub button: Option<String>,
}

pub fn closed_words(c: &Closed, name: &str, machine: &str, opened: bool) -> ClosedWords {
    match c {
        Closed::Privacy { .. } if opened => ClosedWords {
            icon: "lock",
            warm: true,
            title: format!("Allow folder access on {machine}"),
            body: format!(
                "On {machine}, open System Settings > Privacy & Security > Files and Folders. Allow {name} for the \
                 app running the Switchboard helper. Then choose Check again here."
            ),
            button: Some("Check again".into()),
        },
        Closed::Privacy { .. } => ClosedWords {
            icon: "lock",
            warm: true,
            title: format!("Switchboard can't read {name} on {machine}"),
            body: "macOS may be blocking access. Check System Settings > Privacy & Security > Files and Folders on \
                   that computer."
                .into(),
            button: Some(format!("Open permission settings on {machine}")),
        },
        Closed::Missing => ClosedWords {
            icon: "folder",
            warm: false,
            title: format!("Switchboard can't find {name} on {machine}"),
            body: "Check whether it moved, was renamed or is on a disconnected drive.".into(),
            button: Some("Open the start folder".into()),
        },
        Closed::RoamOff => ClosedWords {
            icon: "home",
            warm: false,
            title: format!("Allow home folder access is off for {machine}"),
            body: "To browse more of its home folder, turn on Allow home folder access in Settings. New folders may \
                   still need your approval before an agent can work there."
                .into(),
            button: Some("Open Settings".into()),
        },
        Closed::Error(e) => ClosedWords {
            icon: "warn",
            warm: true,
            title: "Couldn't open this folder".into(),
            body: format!("{e} Check the computer's connection and folder permissions, then try again."),
            button: Some("Try again".into()),
        },
    }
}

/// "3 folders, 12 files", "1 file", "Empty".
pub fn counts(dirs: usize, files: usize) -> String {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    match (dirs, files) {
        (0, 0) => "Empty".into(),
        (d, 0) => n(d, "folder", "folders"),
        (0, f) => n(f, "file", "files"),
        (d, f) => format!("{}, {}", n(d, "folder", "folders"), n(f, "file", "files")),
    }
}

// ---------- Files ----------

/// Files as a folder chooser, like a Mac's Open panel (the New chat window's Choose...): the same sidebar, path bar
/// and list, on one machine. A click picks a folder and a double-click opens it; files show greyed out; Choose and
/// Cancel sit at the foot, and Enter and Esc answer them.
pub struct Choose {
    /// "Choose a folder", "Add a folder Claude may also use".
    pub title: String,
    /// The button: "Choose", "Add".
    pub ok: String,
    /// Folders chats used lately, newest first (addresses), shown as Recent at the top of the sidebar.
    pub recent: Vec<String>,
    /// The folder clicked in the list; None chooses the folder that is open.
    picked: Option<String>,
    /// Choosing an extra folder: the Claude folder itself is already the chat's, so it can't be the choice.
    pub root_ok: bool,
}

pub enum FilesEvent {
    /// A folder address, as the New chat window takes it ("" is the Claude folder).
    Chosen(String),
    Cancel,
}

impl EventEmitter<FilesEvent> for FilesView {}

pub struct FilesView {
    app: Entity<AppState>,
    /// Some when this is a folder chooser rather than the Files window.
    choose: Option<Choose>,
    /// Back and Forward, like Finder's: the folders left, and the ones gone back from.
    back: Vec<String>,
    fwd: Vec<String>,
    nav: Entity<Nav>,
    focus: FocusHandle,
    ends: [FocusHandle; 2],
    file: Option<String>,
    preview: Option<Result<ApiFile, String>>,
    /// Bumped per file opened, so a preview that comes back late does not replace the one picked after it.
    file_seq: u64,
    /// The row the keyboard is on (folders first, then files).
    cur: usize,
    /// The folder the keyboard row belongs to (a new folder starts at the top).
    cur_of: String,
    /// The folder's rows: only the ones on screen are drawn (a uniform list of 32 px rows).
    list: gpui::UniformListScrollHandle,
    /// The machine dropdown, when there are more than four machines.
    drop: ui::Drop,
    pane: ScrollHandle,
    side: ScrollHandle,
    _subs: Vec<Subscription>,
}

/// One row of the list, for the keyboard.
enum Row {
    Dir(String),
    File(String, bool),
}

impl FilesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> FilesView {
        let app = crate::state::app(cx);
        let machine =
            app.read(cx).snap.machines.iter().find(|m| files_ok(m)).map(|m| m.name.clone()).unwrap_or_default();
        // Shots: SB_FILES=<machine>:<folder>[:<file>] opens that folder (and file) first.
        #[cfg(feature = "shots")]
        let shot: Option<(String, String, Option<String>)> = std::env::var("SB_FILES").ok().map(|v| {
            let mut it = v.splitn(3, ':');
            let m = it.next().unwrap_or("").to_string();
            let f = it.next().unwrap_or("").to_string();
            (m, f, it.next().map(str::to_string).filter(|x| !x.is_empty()))
        });
        #[cfg(not(feature = "shots"))]
        let shot: Option<(String, String, Option<String>)> = None;
        let (machine, folder) = match &shot {
            Some((m, f, _)) if !m.is_empty() => (m.clone(), f.clone()),
            _ => (machine, String::new()),
        };
        let nav = cx.new(|cx| Nav::new(app.clone(), machine, folder, cx));
        let subs = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.observe(&nav, Self::on_nav),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut v = FilesView {
            app,
            choose: None,
            back: Vec::new(),
            fwd: Vec::new(),
            nav,
            focus,
            ends: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
            file: None,
            preview: None,
            file_seq: 0,
            cur: 0,
            cur_of: String::new(),
            list: gpui::UniformListScrollHandle::new(),
            drop: ui::Drop::default(),
            pane: ScrollHandle::new(),
            side: ScrollHandle::new(),
            _subs: subs,
        };
        if let Some((_, _, Some(name))) = shot {
            v.open_file(name, cx);
        }
        v
    }

    /// A folder chooser on `machine`, open at `folder`.
    pub fn chooser(
        app: Entity<AppState>,
        machine: String,
        folder: String,
        choose: Choose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FilesView {
        let nav = cx.new(|cx| Nav::new(app.clone(), machine, folder.clone(), cx));
        let subs = vec![cx.observe(&app, |_, _, cx| cx.notify()), cx.observe(&nav, Self::on_nav)];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        FilesView {
            app,
            choose: Some(choose),
            back: Vec::new(),
            fwd: Vec::new(),
            nav,
            focus,
            ends: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
            file: None,
            preview: None,
            file_seq: 0,
            cur: 0,
            cur_of: folder,
            list: gpui::UniformListScrollHandle::new(),
            drop: ui::Drop::default(),
            pane: ScrollHandle::new(),
            side: ScrollHandle::new(),
            _subs: subs,
        }
    }

    pub fn choose_parts(title: &str, ok: &str, recent: Vec<String>) -> Choose {
        Choose { title: title.into(), ok: ok.into(), recent, picked: None, root_ok: true }
    }

    /// Another folder opened: the keyboard starts at its top, and nothing in it is picked yet.
    fn on_nav(&mut self, nav: Entity<Nav>, cx: &mut Context<Self>) {
        let f = nav.read(cx).folder.clone();
        if f != self.cur_of {
            self.cur_of = f;
            self.cur = 0;
            self.list.scroll_to_item(0, gpui::ScrollStrategy::Top);
            if let Some(c) = &mut self.choose {
                c.picked = None;
            }
        }
        cx.notify()
    }

    /// Choose can't take what's showing: an open folder that can't be read with nothing in it picked, or the Claude
    /// folder itself where it can't be the choice.
    fn choose_blocked(&self, cx: &App) -> bool {
        let Some(c) = &self.choose else { return true };
        (c.picked.is_none() && self.nav.read(cx).closed().is_some()) || (!c.root_ok && self.choice(cx).is_empty())
    }

    /// What Choose takes: the folder clicked, or the one open.
    fn choice(&self, cx: &App) -> String {
        self.choose.as_ref().and_then(|c| c.picked.clone()).unwrap_or_else(|| self.nav.read(cx).folder.clone())
    }

    /// The choice as people read it: a full path where the machine said one.
    fn choice_text(&self, cx: &App) -> String {
        let nav = self.nav.read(cx);
        let f = self.choice(cx);
        let claude = nav.claude_name();
        if places::is_outside(&f) {
            return match nav.shown_listing() {
                Some(l) if l.folder == f && !l.shown.is_empty() => l.shown.clone(),
                _ => places::shown(&f, &claude),
            };
        }
        match nav.shown_listing().map(|l| l.root.clone()).filter(|r| !r.is_empty()) {
            Some(r) if f.is_empty() => r,
            Some(r) => {
                let sep = if r.contains('\\') && !r.contains('/') { "\\" } else { "/" };
                format!("{}{sep}{}", r.trim_end_matches(['/', '\\']), f.replace('/', sep))
            }
            None => places::shown(&f, &claude),
        }
    }

    /// Choose: the picked folder goes back to the window that asked. Not while the open folder can't be read and
    /// nothing in it is picked.
    fn choose_now(&mut self, cx: &mut Context<Self>) {
        if self.choose_blocked(cx) {
            return;
        }
        let f = self.choice(cx);
        cx.emit(FilesEvent::Chosen(f));
    }

    fn open_focused(&mut self, _: &FxOpen, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            cx.propagate();
        } else if self.choose.is_some() {
            self.choose_now(cx);
        } else {
            self.open_cur(cx);
        }
    }

    fn machine(&self, cx: &App) -> String {
        self.nav.read(cx).machine.clone()
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        // Reload retires any preview request. Its answer can no longer finish the loading pane.
        self.file = None;
        self.preview = None;
        if let Some(c) = &mut self.choose {
            c.picked = None;
        }
        self.nav.update(cx, |n, cx| n.reload(cx));
    }

    fn row(&self, cx: &App) -> Option<Row> {
        let l = self.nav.read(cx).shown_listing()?;
        if let Some(d) = l.dirs.get(self.cur) {
            return Some(Row::Dir(d.folder.clone()));
        }
        if self.choose.is_some() {
            return None;
        }
        l.files.get(self.cur - l.dirs.len()).map(|f| Row::File(f.name.clone(), f.open))
    }

    fn step(&mut self, d: i32, cx: &mut Context<Self>) {
        let Some(l) = self.nav.read(cx).shown_listing() else { return };
        let n = l.dirs.len() + if self.choose.is_none() { l.files.len() } else { 0 };
        if n == 0 {
            return;
        }
        let first_pick = self.choose.as_ref().is_some_and(|c| c.picked.is_none());
        self.cur = if first_pick { 0 } else { (self.cur as i32 + d).clamp(0, n as i32 - 1) as usize };
        self.list.scroll_to_item(self.cur, gpui::ScrollStrategy::Nearest);
        match self.row(cx) {
            Some(Row::Dir(f)) if self.choose.is_some() => {
                if let Some(c) = &mut self.choose {
                    c.picked = Some(f);
                }
            }
            Some(Row::File(name, true)) => {
                if self.file.as_ref() != Some(&name) {
                    self.open_file(name, cx);
                }
            }
            _ => {
                self.file = None;
                self.preview = None;
                self.file_seq += 1;
            }
        }
        cx.notify();
    }

    fn open_cur(&mut self, cx: &mut Context<Self>) {
        if self.choose.is_some() {
            return self.choose_now(cx);
        }
        match self.row(cx) {
            Some(Row::Dir(f)) => self.go(f, cx),
            Some(Row::File(name, true)) => self.open_file(name, cx),
            _ => {}
        }
    }

    fn parent(&mut self, cx: &mut Context<Self>) {
        let here = self.nav.read(cx).folder.clone();
        if places::parent(&here).is_some() {
            self.back.push(here);
            self.fwd.clear();
        }
        self.file = None;
        self.preview = None;
        self.nav.update(cx, |n, cx| {
            n.up(cx);
        });
    }

    /// The full path of a file in this folder, on its machine (for pasting into a terminal there).
    fn path_of(&self, name: &str, cx: &App) -> String {
        let nav = self.nav.read(cx);
        match nav.shown_listing() {
            Some(l) => file_path(&l.shown, &l.root, &nav.folder, name),
            None => name.to_string(),
        }
    }

    /// Chats on this machine whose folder is this one (or inside it), newest first.
    /// The first six are listed; the number is how many more there are.
    fn chats_here(&self, cx: &App) -> (Vec<(String, String, bool, sb_core::accounts::Runs)>, usize) {
        let nav = self.nav.read(cx);
        let app = self.app.read(cx);
        let Some(m) = app.snap.machine(&nav.machine) else { return (Vec::new(), 0) };
        let here = nav.folder.trim_end_matches('/');
        let all: Vec<_> = m
            .sessions
            .iter()
            .filter(|s| {
                let f = s.folder_addr.trim_end_matches('/');
                !s.stale && if here.is_empty() { f.is_empty() } else { places::contains(here, f) }
            })
            .map(|s| (s.key.clone(), s.topic.clone(), s.alive, app.runs(s)))
            .collect();
        let more = all.len().saturating_sub(6);
        (all.into_iter().take(6).collect(), more)
    }

    fn go(&mut self, folder: String, cx: &mut Context<Self>) {
        let here = self.nav.read(cx).folder.clone();
        if here != folder {
            self.back.push(here);
            self.fwd.clear();
        }
        self.visit(folder, cx);
    }

    /// Back (or Forward, `fwd`): the folder before, as Finder's arrows go.
    fn step_history(&mut self, fwd: bool, cx: &mut Context<Self>) {
        let here = self.nav.read(cx).folder.clone();
        let to = if fwd { self.fwd.pop() } else { self.back.pop() };
        let Some(to) = to else { return };
        if fwd {
            self.back.push(here)
        } else {
            self.fwd.push(here)
        }
        self.visit(to, cx);
    }

    /// Opens a folder without touching Back and Forward.
    fn visit(&mut self, folder: String, cx: &mut Context<Self>) {
        self.file = None;
        self.preview = None;
        self.nav.update(cx, |n, cx| n.go(folder, cx));
    }

    fn set_machine(&mut self, machine: String, cx: &mut Context<Self>) {
        self.back.clear();
        self.fwd.clear();
        self.file = None;
        self.preview = None;
        // The keyboard starts at the top on the new machine too (on_nav only sees a change of folder, and both
        // machines may be at their Claude folder).
        self.cur = 0;
        self.list.scroll_to_item(0, gpui::ScrollStrategy::Top);
        if let Some(c) = &mut self.choose {
            c.picked = None;
        }
        self.nav.update(cx, |n, cx| n.set_machine(machine, cx));
    }

    fn open_file(&mut self, name: String, cx: &mut Context<Self>) {
        self.file = Some(name.clone());
        self.preview = None;
        self.file_seq += 1;
        cx.notify();
        let nav = self.nav.read(cx);
        let (core, m, f) = (self.app.read(cx).core.clone(), nav.machine.clone(), nav.folder.clone());
        let (seq, file_seq) = (nav.seq, self.file_seq);
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.files(&m, &f, Some(&name)) }).await;
            let _ = this.update(cx, |s, cx| {
                if !still_asked((seq, file_seq), (s.nav.read(cx).seq, s.file_seq)) {
                    return;
                }
                s.preview = Some(match res {
                    Ok(r) => r
                        .file
                        .ok_or_else(|| "The computer returned no file. Select the file again to retry.".to_string()),
                    Err(e) => Err(e.to_string()),
                });
                s.pane.scroll_to_item(0);
                cx.notify();
            });
        })
        .detach();
    }

    fn new_here(&mut self, cx: &mut Context<Self>) {
        let nav = self.nav.read(cx);
        let (machine, folder) = (nav.machine.clone(), nav.folder.clone());
        self.app.update(cx, |_, cx| cx.emit(AppEvent::NewIn { machine, folder }));
    }

    // ---------- the sidebar ----------

    fn sidebar(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let nav = self.nav.read(cx);
        let label = nav.machine_label(cx);
        let heading = if sb_core::board::hide_computers(&self.app.read(cx).snap) {
            "Places".to_string()
        } else {
            format!("On {label}")
        };
        let folder = nav.folder.clone();
        let mut col = div()
            .id("fx-side")
            .size_full()
            .flex()
            .flex_col()
            .gap(px(1.))
            .overflow_y_scroll()
            .track_scroll(&self.side)
            .px(px(10.))
            .pt(px(14.))
            .pb(px(12.));
        let group = |text: String| div().px(px(8.)).pt(px(4.)).pb(px(6.)).child(ui::lbl(&text, t.faint));
        let Some(p) = nav.places().cloned() else {
            // Not in yet (or the server could not say): the Claude folder is always there.
            let claude = ApiPlace {
                kind: "claude".into(),
                name: "Claude folder".into(),
                state: "ok".into(),
                ..Default::default()
            };
            col = col.child(group(heading.clone())).child(
                place_row(t, "fx-p-claude", &claude, places::contains("", &folder))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go(String::new(), cx))),
            );
            col = col.child(match nav.places_error() {
                Some(e) => ui::wrap(e.to_string())
                    .px(px(8.))
                    .pt(px(8.))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.faint)
                    .into_any_element(),
                None => ui::loading(t, "fx-p-load", "Loading folders")
                    .px(px(8.))
                    .pt(px(8.))
                    .text_size(crate::ui::font(12.))
                    .into_any_element(),
            });
            return col.into_any_element();
        };
        let on_place = p.place_of(&folder).map(|x| x.folder.clone());
        let row = |pl: &ApiPlace, i: usize| {
            let to = pl.folder.clone();
            place_row(t, SharedString::from(format!("fx-p-{i}")), pl, on_place.as_deref() == Some(pl.folder.as_str()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(to.clone(), cx)))
                .into_any_element()
        };
        // Choosing: the folders chats used lately, first, like Recents in a Mac's Open panel.
        let recent = self.choose.as_ref().map(|c| c.recent.clone()).unwrap_or_default();
        if !recent.is_empty() {
            let claude = nav.claude_name();
            col = col.child(group("Recent".into()));
            for (i, f) in recent.into_iter().take(5).enumerate() {
                let pl = ApiPlace {
                    kind: "recent".into(),
                    name: places::name_of(&f, &claude),
                    folder: f.clone(),
                    state: "ok".into(),
                    ..Default::default()
                };
                let on = folder.trim_end_matches('/') == f.trim_end_matches('/');
                col = col.child(
                    place_row(t, SharedString::from(format!("fx-r-{i}")), &pl, on)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(f.clone(), cx))),
                );
            }
            col = col.child(div().h(px(12.)));
        }
        col = col.child(group(heading.clone()));
        for (i, pl) in p.usual().enumerate() {
            col = col.child(row(pl, i));
        }
        let added: Vec<&ApiPlace> = p.added().collect();
        if !added.is_empty() {
            col = col.child(div().h(px(12.))).child(group("Folders added on this computer".into()));
            for (i, pl) in added.into_iter().enumerate() {
                col = col.child(row(pl, 100 + i));
            }
        }
        // What the sidebar cannot show, said once at its foot.
        let foot = if p.old {
            Some((
                "update",
                format!("Update Switchboard on {label} to browse its home folder, Desktop and Documents."),
                None,
            ))
        } else if !p.roam {
            Some((
                "home",
                "Allow home folder access is off. You can browse the start folder and folders you've added."
                    .to_string(),
                Some("Settings"),
            ))
        } else {
            None
        };
        if let Some((ic, text, link)) = foot {
            let m = nav.machine.clone();
            col = col.child(div().flex_1().min_h(px(16.))).child(
                div()
                    .mx(px(2.))
                    .p(px(10.))
                    .rounded(px(ui::R_CARD))
                    .bg(t.bg2)
                    .border_1()
                    .border_color(t.line)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(sb_core::chat_states::GAP))
                            .child(div().pt(px(1.)).child(ui::icon(ic, 13., t.dim)))
                            .child(
                                ui::wrap(text)
                                    .flex_1()
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.45))
                                    .text_color(t.dim),
                            ),
                    )
                    .children(link.map(|l| {
                        div().pl(px(21.)).child(
                            ui::link(t, "fx-roam-settings", l).text_size(crate::ui::font(12.)).on_click(cx.listener(
                                move |_, _: &ClickEvent, _, cx| crate::settings::open_machine(m.clone(), cx),
                            )),
                        )
                    })),
            );
        }
        col.into_any_element()
    }

    // ---------- the path bar ----------

    fn path_bar(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let nav = self.nav.read(cx);
        let place = nav.places().and_then(|p| p.place_of(&nav.folder)).cloned();
        let crumbs = places::crumbs(&nav.folder, place.as_ref(), &nav.claude_name());
        let n = crumbs.len();
        let hover = t.hover;
        let mut row = div().flex_1().min_w_0().flex().items_center().gap(px(1.)).overflow_hidden();
        for (i, c) in crumbs.into_iter().enumerate() {
            let last = i + 1 == n && self.file.is_none();
            if i > 0 {
                row = row.child(div().flex_none().px(px(1.)).child(ui::icon("chev", 10., t.faint)));
            }
            let ic = (i == 0).then(|| {
                place_icon(place.as_ref().map(|p| p.kind.as_str()).unwrap_or(if c.folder.starts_with('~') {
                    "home"
                } else if c.folder.starts_with('@') {
                    "place"
                } else {
                    "claude"
                }))
            });
            let to = c.folder.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("fx-c-{i}")))
                    .flex_shrink(1.)
                    .min_w(px(24.))
                    .h(crate::ui::font(26.))
                    .px(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(ui::R_ITEM))
                    .text_size(crate::ui::font(13.))
                    .text_color(if last { t.ink } else { t.dim })
                    .when(last, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .tooltip(ui::tip_text(c.label.clone()))
                    .when(!last, |d| {
                        ui::focusable_flat(d, t)
                            .role(gpui::Role::Button)
                            .aria_label(c.label.clone())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .active(|s| s.opacity(0.8))
                    })
                    .children(ic.map(|i| ui::icon(i, 13., if last { t.accent } else { t.dim })))
                    .child(ui::line(c.label))
                    .when(!last, |d| {
                        d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(to.clone(), cx)))
                    }),
            );
        }
        if let Some(f) = &self.file {
            row = row.child(div().flex_none().px(px(1.)).child(ui::icon("chev", 10., t.faint))).child(
                div()
                    .flex_shrink(1.)
                    .min_w(px(24.))
                    .h(crate::ui::font(26.))
                    .px(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(crate::ui::font(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::icon(file_icon(f), 13., t.dim))
                    .child(ui::line(f.clone())),
            );
        }
        let has_up = places::parent(&nav.folder).is_some();
        let closed = nav.closed().is_some() || nav.machine.is_empty();
        div()
            .flex_none()
            .h(crate::ui::font(46.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(sb_core::chat_states::GAP))
            .border_b_1()
            .border_color(t.rule)
            .child(
                ui::icon_btn(t, "fx-back", "back", 28.)
                    .aria_label("Back")
                    .when(self.back.is_empty(), |d| d.opacity(0.35).cursor_default())
                    .when(!self.back.is_empty(), |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step_history(false, cx)))
                    }),
            )
            .child(
                ui::icon_btn(t, "fx-fwd", "chev", 28.)
                    .aria_label("Forward")
                    .when(self.fwd.is_empty(), |d| d.opacity(0.35).cursor_default())
                    .when(!self.fwd.is_empty(), |d| {
                        d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step_history(true, cx)))
                    }),
            )
            .child(
                ui::icon_btn(t, "fx-up", "up", 28.)
                    .aria_label("Parent folder")
                    .when(!has_up, |d| d.opacity(0.35).cursor_default())
                    .when(has_up, |d| d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.parent(cx)))),
            )
            .child(row)
            .when(self.choose.is_none(), |d| {
                d.child(
                    ui::primary_btn(t, "fx-new", 30.)
                        .px(px(12.))
                        .text_size(crate::ui::font(12.5))
                        .when(closed, |d| d.opacity(0.45).cursor_default())
                        .child(ui::icon("plus", 12., t.on_accent))
                        .child("New chat here")
                        .when(!closed, |d| d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.new_here(cx)))),
                )
            })
            .into_any_element()
    }

    // ---------- the list ----------

    fn entry(
        t: &Theme,
        id: String,
        ic: &str,
        tint: Hsla,
        name: String,
        on: bool,
        enabled: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let (hover, sel) = (t.hover, t.sel);
        div()
            .id(SharedString::from(id))
            .h(crate::ui::font(ROW_H - 2.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(ui::R_CTRL))
            .when(on, |d| d.bg(sel))
            .when(enabled && !on, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .child(ui::icon(ic, 15., if enabled { tint } else { t.faint }))
            .child(ui::line(name).flex_1().text_size(crate::ui::font(13.)).text_color(if enabled {
                t.ink
            } else {
                t.dim
            }))
    }

    fn column_head(t: &Theme) -> gpui::Div {
        let h = |text: &'static str| {
            div().text_size(crate::ui::font(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.faint).child(text)
        };
        div()
            .flex_none()
            .h(crate::ui::font(28.))
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.rule)
            .child(div().w(px(15.)))
            .child(h("Name").flex_1())
            .child(h("Size").w(px(SIZE_W)).flex().justify_end())
            .child(h("Changed").w(px(DATE_W)).flex().justify_end())
    }

    fn list(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let nav = self.nav.read(cx);
        if nav.machine.is_empty() {
            return state_card(
                t,
                "desktop",
                t.dim,
                "No computers available in Files".into(),
                "Add a computer or update Switchboard on a computer you've already added.".into(),
                vec![],
            )
            .into_any_element();
        }
        if let Some(c) = nav.closed() {
            return self.closed_card(t, &c, cx);
        }
        let Some(l) = nav.shown_listing() else {
            return ui::loading(t, "fx-load", "Reading the folder").p(px(22.)).into_any_element();
        };
        let (nd, n) = (l.dirs.len(), l.dirs.len() + l.files.len());
        if n == 0 {
            return state_card(
                t,
                "folder",
                t.dim,
                "No visible files or folders".into(),
                "Switchboard hides private folders and files whose names begin with a dot.".into(),
                vec![],
            )
            .into_any_element();
        }
        let rows = gpui::uniform_list(
            "fx-list",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let t = Theme::get(cx);
                let now = crate::state::AppState::now();
                let nav = this.nav.read(cx);
                let Some(l) = nav.shown_listing() else { return Vec::new() };
                let meta = |text: String, w: f32| {
                    div()
                        .flex_none()
                        .w(px(w))
                        .flex()
                        .justify_end()
                        .font_family(NUM)
                        .text_size(crate::ui::font(11.5))
                        .text_color(t.faint)
                        .child(text)
                };
                let mut out = Vec::with_capacity(range.len());
                for i in range {
                    let e = if let Some(d) = l.dirs.get(i) {
                        let to = d.folder.clone();
                        let id = format!("fx-d-{}", d.folder);
                        let on = match &this.choose {
                            Some(c) => c.picked.as_deref() == Some(d.folder.as_str()),
                            None => this.cur == i,
                        };
                        let choosing = this.choose.is_some();
                        Self::entry(&t, id, "folder", t.accent, d.name.clone(), on, true)
                            .child(meta(String::new(), SIZE_W))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(DATE_W))
                                    .flex()
                                    .justify_end()
                                    .child(ui::icon("chev", 11., t.faint)),
                            )
                            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                // Choosing, like a Mac's Open panel: a click picks the folder, a double-click opens it.
                                if choosing && ev.click_count() < 2 {
                                    this.cur = i;
                                    if let Some(c) = &mut this.choose {
                                        c.picked = Some(to.clone());
                                    }
                                    return cx.notify();
                                }
                                this.go(to.clone(), cx)
                            }))
                    } else if let Some(f) = i.checked_sub(nd).and_then(|j| l.files.get(j)) {
                        let choosing = this.choose.is_some();
                        let on = !choosing && (this.file.as_deref() == Some(f.name.as_str()) || this.cur == i);
                        let id = format!("fx-f-{}", f.name);
                        let ic = if f.open { file_icon(&f.name) } else { "lock" };
                        // Choosing a folder: files are there to recognise it by, greyed out.
                        let mut e = Self::entry(&t, id, ic, t.dim, f.name.clone(), on, f.open && !choosing)
                            .child(meta(size_text(f.size), SIZE_W))
                            .child(meta(fmt::when(f.mtime, now), DATE_W));
                        if f.open && !choosing {
                            let name = f.name.clone();
                            let k = i;
                            e = e.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.cur = k;
                                this.open_file(name.clone(), cx)
                            }));
                        }
                        e
                    } else {
                        continue;
                    };
                    out.push(div().h(crate::ui::font(ROW_H)).child(e));
                }
                out
            }),
        )
        .track_scroll(&self.list)
        .size_full()
        .px(px(10.))
        .py(px(6.));
        let mut col = div()
            .size_full()
            .flex()
            .flex_col()
            .child(Self::column_head(t))
            .child(div().relative().flex_1().min_h_0().child(rows).child(ui::scrollbar(&self.list)));
        let foot = format!(
            "{}{}",
            counts(l.dirs.len(), l.files.len()),
            if l.more { ". Showing up to 400 folders and 400 files." } else { "" }
        );
        col = col.child(
            div()
                .flex_none()
                .min_h(crate::ui::font(28.))
                .py(px(4.))
                .px(px(20.))
                .flex()
                .items_center()
                .border_t_1()
                .border_color(t.rule)
                .text_size(crate::ui::font(11.5))
                .text_color(t.faint)
                .child(foot),
        );
        col.into_any_element()
    }

    fn closed_card(&self, t: &Theme, c: &Closed, cx: &Context<Self>) -> AnyElement {
        let nav = self.nav.read(cx);
        let opened = nav.privacy_opened.as_deref() == Some(nav.folder.as_str());
        let w = closed_words(c, &nav.name(), &nav.machine_label(cx), opened);
        let tint = if w.warm { t.cold } else { t.dim };
        let machine = nav.machine.clone();
        let mut actions = Vec::new();
        if let Some(b) = w.button {
            let btn = ui::primary_btn(t, "fx-closed-go", 32.).px(px(14.)).text_size(crate::ui::font(12.5)).child(b);
            let btn = match c {
                Closed::Privacy { .. } if !opened => btn.on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.nav.update(cx, |n, cx| n.open_privacy(cx))),
                ),
                Closed::Missing => btn.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go(String::new(), cx))),
                Closed::RoamOff => btn.on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| crate::settings::open_machine(machine.clone(), cx)),
                ),
                _ => btn.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx))),
            };
            actions.push(btn.into_any_element());
        }
        if !matches!(c, Closed::Missing) {
            actions.push(
                ui::line_btn(t, "fx-closed-home", 32.)
                    .px(px(14.))
                    .text_size(crate::ui::font(12.5))
                    .aria_label("Open the Claude folder")
                    .child("Open the Claude folder")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go(String::new(), cx)))
                    .into_any_element(),
            );
        }
        state_card(t, w.icon, tint, w.title, w.body, actions).into_any_element()
    }

    // ---------- the preview pane ----------

    /// The right pane with the shared scrollbar over it.
    fn pane(&self, t: &Theme, now: f64, cx: &Context<Self>) -> AnyElement {
        div()
            .size_full()
            .relative()
            .child(self.pane_body(t, now, cx))
            .child(ui::scrollbar(&self.pane))
            .into_any_element()
    }

    fn chats_block(&self, t: &Theme, cx: &Context<Self>) -> Option<gpui::Div> {
        let (chats, more) = self.chats_here(cx);
        if chats.is_empty() {
            return None;
        }
        let path = self.file.as_ref().map(|n| self.path_of(n, cx));
        let hover = t.hover;
        let mut c =
            div().flex().flex_col().gap(px(2.)).child(div().pb(px(4.)).child(ui::lbl("Chats in this folder", t.faint)));
        for (key, topic, alive, runs) in chats {
            let (k1, k2, p) = (key.clone(), key.clone(), path.clone());
            c = c.child(
                div()
                    .id(SharedString::from(format!("fx-chat-{key}")))
                    .min_h(crate::ui::font(34.))
                    .px(px(8.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .rounded(px(ui::R_CTRL))
                    .hover(move |s| s.bg(hover))
                    .child(crate::acct_ui::said_mark(t, runs, 14.))
                    .child(ui::line(topic).flex_1().min_w_0().text_size(crate::ui::font(13.)).text_color(t.ink))
                    .when_some(p, |d, p| {
                        d.child(
                            ui::ghost(t, SharedString::from(format!("fx-paste-{k2}")), Some("Paste the path"), None)
                                .h(crate::ui::font(26.))
                                .px(px(8.))
                                .text_size(crate::ui::font(12.))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (key, text) = (k2.clone(), pasted(&p));
                                    this.app.update(cx, |_, cx| cx.emit(AppEvent::PasteInto { key, text }));
                                })),
                        )
                    })
                    .child(
                        ui::line_btn(t, SharedString::from(format!("fx-open-{k1}")), 26.)
                            .px(px(9.))
                            .text_size(crate::ui::font(12.))
                            .aria_label("Open terminal")
                            .child("Open terminal")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let key = k1.clone();
                                this.app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key, resume: !alive }));
                            })),
                    ),
            );
        }
        if more > 0 {
            c = c.child(
                div()
                    .px(px(8.))
                    .pt(px(4.))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.faint)
                    .child(format!("{more} more chats. Open the board to see them.")),
            );
        }
        Some(c)
    }

    /// The folder on screen, when no file is open: what it is, where, and whether Claude may work there yet.
    fn folder_card(&self, t: &Theme, cx: &Context<Self>) -> gpui::Div {
        let nav = self.nav.read(cx);
        let place = nav.places().and_then(|p| p.place_of(&nav.folder)).cloned();
        let at_place =
            place.as_ref().is_some_and(|p| p.folder.trim_end_matches('/') == nav.folder.trim_end_matches('/'));
        let ic = if at_place { place_icon(place.as_ref().map(|p| p.kind.as_str()).unwrap_or("")) } else { "folder" };
        let listing = nav.shown_listing();
        let shown = listing.map(|l| l.shown.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| nav.shown());
        let shown = places::shown(&shown, &nav.claude_name());
        let meta = listing.filter(|l| !l.privacy_blocked()).map(|l| counts(l.dirs.len(), l.files.len()));
        let trust = listing.and_then(|l| l.trust.clone());
        let closed = nav.closed().is_some();
        let (tic, tcol, ttext) = match trust.as_deref() {
            _ if closed => ("info", t.faint, ""),
            Some("ask") => ("info", t.dim, "Claude Code needs your permission before starting a chat in this folder."),
            Some("no") => (
                "warn",
                t.cold,
                "You previously declined access to this folder. Claude Code will ask again before starting a chat here.",
            ),
            Some(_) | None if listing.is_some() => ("check", t.warm, "Claude Code can work in this folder."),
            _ => ("info", t.faint, ""),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(44.))
                            .rounded(px(12.))
                            .bg(t.accent.alpha(if t.dark { 0.16 } else { 0.1 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui::icon(ic, 22., t.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                ui::wrap(nav.name())
                                    .text_size(crate::ui::font(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink),
                            )
                            .children(meta.map(|m| div().text_size(crate::ui::font(12.)).text_color(t.dim).child(m))),
                    ),
            )
            .child(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.bg2)
                    .border_1()
                    .border_color(t.line)
                    .font_family(NUM)
                    .text_size(crate::ui::font(11.5))
                    .text_color(t.ink2)
                    .child(ui::wrap(shown)),
            )
            .when(!ttext.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(sb_core::chat_states::GAP))
                        .child(div().pt(px(1.)).child(ui::icon(tic, 13., tcol)))
                        .child(
                            ui::wrap(ttext)
                                .flex_1()
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.45))
                                .text_color(t.dim),
                        ),
                )
            })
    }

    fn pane_body(&self, t: &Theme, now: f64, cx: &Context<Self>) -> AnyElement {
        let col = div()
            .id("fx-pane")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.pane)
            .p(px(18.))
            .gap(px(16.));
        let Some(name) = &self.file else {
            let nav = self.nav.read(cx);
            if let Some(c) = nav.closed() {
                // The machine's own words for a closed folder (macOS privacy), else nothing more to say here.
                let hint = match c {
                    Closed::Privacy { hint } => hint,
                    _ => None,
                };
                return col
                    .child(self.folder_card(t, cx))
                    .children(hint.map(|h| {
                        ui::wrap(h).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.faint)
                    }))
                    .into_any_element();
            }
            return col
                .child(self.folder_card(t, cx))
                .children(self.chats_block(t, cx))
                .child(
                    ui::wrap(
                        "Choose a file to preview it. Use the arrow keys to move through the list. Switchboard won't \
                         open files that look like keys or secrets.",
                    )
                    .text_size(crate::ui::font(12.))
                    .line_height(relative(1.45))
                    .text_color(t.faint),
                )
                .into_any_element();
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .size(px(44.))
                    .rounded(px(12.))
                    .bg(t.panel3)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(file_icon(name), 22., t.dim)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        ui::wrap(name.clone())
                            .text_size(crate::ui::font(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.ink),
                    )
                    .children(match &self.preview {
                        Some(Ok(f)) => Some(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(format!(
                            "{}, changed {}",
                            size_text(f.size),
                            fmt::ago(f.mtime, now)
                        ))),
                        _ => None,
                    }),
            );
        let mut col = col.child(head);
        let say = |text: &str| div().text_size(crate::ui::font(13.)).text_color(t.dim).child(text.to_string());
        col = match &self.preview {
            None => col.child(ui::loading(t, "fx-col-load", "Reading").text_size(crate::ui::font(12.5))),
            Some(Err(e)) => col.child(ui::wrap(e.clone()).text_size(crate::ui::font(12.5)).text_color(t.bad)),
            Some(Ok(f)) if f.secret => {
                col.child(say("This looks like a key or a secret, so Switchboard won't open it."))
            }
            Some(Ok(f)) => match f.text.as_ref().filter(|_| !f.binary) {
                None => col.child(say("This file has no text preview.")),
                Some(text) => {
                    let mut body = div()
                        .p(px(12.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.bg2)
                        .font_family(NUM)
                        .text_size(crate::ui::font(12.))
                        .text_color(t.ink)
                        .flex()
                        .flex_col();
                    let lines: Vec<&str> = text.lines().collect();
                    for l in lines.iter().take(PREVIEW_LINES) {
                        body = body.child(div().min_h(crate::ui::font(16.)).child(l.replace('\t', "    ")));
                    }
                    col = col.child(body);
                    if f.cut || lines.len() > PREVIEW_LINES {
                        col = col.child(
                            div()
                                .text_size(crate::ui::font(12.))
                                .text_color(t.faint)
                                .child("Preview only. The rest of the file isn't shown."),
                        );
                    }
                    col
                }
            },
        };
        col.children(self.chats_block(t, cx)).into_any_element()
    }
}

fn size_text(bytes: f64) -> String {
    if bytes <= 0. {
        "Empty".into()
    } else if bytes >= 1_000_000_000. {
        format!("{:.1} GB", bytes / 1_000_000_000.)
    } else if bytes >= 1_000_000. {
        format!("{:.1} MB", bytes / 1_000_000.)
    } else {
        format!("{} KB", (bytes / 1000.).round().max(1.) as u64)
    }
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(16. * ui::text_scale(self.app.read(cx).settings.ui_text_scale)));
        let body = self.body(window, cx);
        if self.choose.is_some() {
            // Drawn inside the window that asked, which has its own frame.
            return body.into_any_element();
        }
        crate::frame::framed(window, &Theme::get(cx), "Files", body).into_any_element()
    }
}

impl FilesView {
    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let now = AppState::now();
        let cur_machine = self.machine(cx);
        let machines: Vec<(String, String, bool)> =
            self.app.read(cx).snap.machines.iter().map(|m| (m.name.clone(), m.label.clone(), files_ok(m))).collect();
        let scale = ui::text_scale(self.app.read(cx).settings.ui_text_scale);
        let width = f32::from(window.viewport_size().width) / scale;
        let stacked = stack_preview(width);
        let show_picker = show_file_picker(&machines, &cur_machine);
        let mseg = if scale <= 1. && machine_segments(width, &machines) {
            let mut seg = ui::seg_box(&t);
            for (name, label, ok) in machines {
                let on = cur_machine == name;
                let mut b = ui::seg_btn(&t, SharedString::from(format!("fx-m-{name}")), on, !ok)
                    .aria_label(label.clone())
                    .child(ui::machine_icon(&name, 14., t.dim))
                    .child(label);
                if ok {
                    b = b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_machine(name.clone(), cx)));
                }
                seg = seg.child(b);
            }
            seg.into_any_element()
        } else {
            let open = self.drop.is_open("fx-machine");
            let cur = machines.iter().find(|m| m.0 == cur_machine).map(|m| m.1.clone()).unwrap_or_default();
            let trigger = ui::dropdown(&t, "fx-machine", Some(ui::machine_glyph(&cur_machine)), cur, open).on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.drop.toggle_from("fx-machine", window, cx);
                    cx.notify();
                }),
            );
            let menu = open.then(|| {
                let items = machines
                    .into_iter()
                    .map(|(name, label, ok)| ui::DropItem {
                        label: label.into(),
                        on: cur_machine == name,
                        off: !ok,
                        pick: Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.drop.dismiss(window, cx);
                            this.set_machine(name.clone(), cx);
                        })),
                        sub: None,
                        fold: None,
                        about: None,
                        icon: None,
                    })
                    .collect();
                ui::drop_menu(
                    &t,
                    "fx-machine",
                    items,
                    None,
                    cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        this.drop.close_out();
                        cx.notify();
                    }),
                )
            });
            div().relative().flex_none().child(trigger).children(menu).into_any_element()
        };
        if let Some(c) = &self.choose {
            return self.chooser_body(&t, c.title.clone(), c.ok.clone(), cx).into_any_element();
        }
        let header = div()
            .flex_none()
            .min_h(ui::font(52.))
            .flex_wrap()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.rule)
            .bg(t.bg2)
            .child(div().flex_none().text_size(crate::ui::font(15.)).font_weight(FontWeight::BOLD).child("Files"))
            .when(show_picker, |d| d.child(mseg))
            .child(div().flex_1())
            .child(
                ui::ghost(&t, "fx-pair", None, None)
                    .aria_label("Add a computer")
                    .h(crate::ui::font(28.))
                    .text_size(crate::ui::font(12.5))
                    .child(ui::icon("plus", 12., t.dim))
                    .child("Add a computer")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| open_pair(cx))),
            )
            .child(
                ui::icon_btn(&t, "fx-reload", "restore", 28.)
                    .aria_label("Reload files")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx))),
            );

        div()
            .id("files")
            .key_context("Files")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FxUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &FxDown, _, cx| this.step(1, cx)))
            .on_action(|_: &crate::view::FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &crate::view::FocusPrev, window, cx| window.focus_prev(cx))
            .on_action(cx.listener(Self::open_focused))
            .on_action(cx.listener(|this, _: &FxCancel, window, cx| {
                if this.drop.any_open() {
                    this.drop.dismiss(window, cx);
                    cx.notify();
                } else {
                    window.focus(&this.focus, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FxInto, _, cx| {
                if let Some(Row::Dir(f)) = this.row(cx) {
                    this.go(f, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FxParent, _, cx| this.parent(cx)))
            .on_action(cx.listener(|this, _: &FxBack, _, cx| this.step_history(false, cx)))
            .on_action(cx.listener(|this, _: &FxFwd, _, cx| this.step_history(true, cx)))
            .on_action(cx.listener(
                |this, _: &FxLook, window, cx| {
                    if this.focus.is_focused(window) { this.open_cur(cx) } else { cx.propagate() }
                },
            ))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .font_family(crate::theme::UI)
            .text_color(t.ink)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(stacked, |d| d.flex_col())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(SIDEBAR_W))
                                    .h_full()
                                    .min_h_0()
                                    .border_r_1()
                                    .border_color(t.rule)
                                    .bg(t.panel)
                                    .child(self.sidebar(&t, cx)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .child(self.path_bar(&t, cx))
                                    .child(div().flex_1().min_h_0().child(self.list(&t, cx))),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .when(stacked, |d| d.w_full().h(relative(0.42)).border_t_1())
                            .when(!stacked, |d| d.w(px(PANE_W)).h_full().border_l_1())
                            .min_h_0()
                            .border_color(t.rule)
                            .bg(t.panel)
                            .child(self.pane(&t, now, cx)),
                    ),
            )
            .into_any_element()
    }

    /// The chooser: a title, the sidebar and the folder's list, and Cancel and Choose at the foot.
    fn chooser_body(&self, t: &Theme, title: String, ok: String, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let label = if sb_core::board::hide_computers(&self.app.read(cx).snap) {
            String::new()
        } else {
            format!("on {}", self.nav.read(cx).machine_label(cx))
        };
        let blocked = self.choose_blocked(cx);
        let picked_name = self.choose.as_ref().and_then(|c| c.picked.as_ref()).map(|f| {
            let claude = self.nav.read(cx).claude_name();
            places::name_of(f, &claude)
        });
        let choose_label = match picked_name {
            Some(n) => format!("{ok} \u{201c}{n}\u{201d}"),
            None => format!("{ok} this folder"),
        };
        let header = div()
            .flex_none()
            .h(crate::ui::font(48.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(t.rule)
            .bg(t.bg2)
            .child(ui::icon("folder", 15., t.accent))
            .child(
                div()
                    .flex_none()
                    .text_size(crate::ui::font(sb_core::chat_states::BODY))
                    .font_weight(FontWeight::BOLD)
                    .child(title.clone()),
            )
            .child(ui::line(label).flex_1().min_w_0().text_size(ui::font(12.5)).text_color(t.dim))
            .child(
                ui::icon_btn(t, "fx-reload", "restore", 28.)
                    .track_focus(&self.ends[0])
                    .aria_label("Reload files")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx))),
            );
        let foot = div()
            .flex_none()
            .h(ui::font(54.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_t_1()
            .border_color(t.rule)
            .bg(t.bg2)
            .child(ui::icon("folder", 14., t.dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(NUM)
                    .text_size(crate::ui::font(11.5))
                    .text_color(t.ink2)
                    .child(ui::line(self.choice_text(cx))),
            )
            .child(
                ui::line_btn(t, "fx-cancel", 32.)
                    .px(px(14.))
                    .text_size(crate::ui::font(13.))
                    .control_name("Cancel")
                    .child("Cancel")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(FilesEvent::Cancel))),
            )
            .child(
                ui::primary_btn(t, "fx-choose", 32.)
                    .track_focus(&self.ends[1])
                    .px(px(16.))
                    .text_size(crate::ui::font(13.))
                    .when(blocked, |d| d.opacity(0.45).cursor_default())
                    .max_w(relative(0.55))
                    .min_w_0()
                    .aria_label(choose_accessible_name(&choose_label, blocked))
                    .tooltip(ui::tip_text(choose_label.clone()))
                    .child(ui::line(choose_label))
                    .when(!blocked, |d| d.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_now(cx)))),
            );
        div()
            .id("files-choose")
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .key_context("Files")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FxUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &FxDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(Self::open_focused))
            .on_action(cx.listener(|this, _: &crate::view::FocusNext, window, cx| {
                if this.focus.is_focused(window) {
                    window.focus(&this.ends[0], cx);
                } else if this.ends[1].is_focused(window) {
                    window.focus(&this.focus, cx);
                } else {
                    window.focus_next(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::view::FocusPrev, window, cx| {
                if this.focus.is_focused(window) {
                    window.focus(&this.ends[1], cx);
                } else if this.ends[0].is_focused(window) {
                    window.focus(&this.focus, cx);
                } else {
                    window.focus_prev(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FxInto, _, cx| {
                if let Some(Row::Dir(f)) = this.row(cx) {
                    this.go(f, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FxParent, _, cx| this.parent(cx)))
            .on_action(cx.listener(|this, _: &FxBack, _, cx| this.step_history(false, cx)))
            .on_action(cx.listener(|this, _: &FxFwd, _, cx| this.step_history(true, cx)))
            .on_action(cx.listener(|_, _: &FxCancel, _, cx| cx.emit(FilesEvent::Cancel)))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .font_family(crate::theme::UI)
            .text_color(t.ink)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .w(px(SIDEBAR_W - 20.))
                            .h_full()
                            .min_h_0()
                            .border_r_1()
                            .border_color(t.rule)
                            .bg(t.panel)
                            .child(self.sidebar(t, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.path_bar(t, cx))
                            .child(div().flex_1().min_h_0().child(self.list(t, cx))),
                    ),
            )
            .child(foot)
    }
}

/// A file's full path on its machine: the Claude folder, the folder under it, the name (Windows roots keep "\\").
/// A file's path on its machine. `shown` is the folder as the machine wrote it ("~/Claude/notes", or a full path
/// outside home) and is what to use: `root` is only the Claude folder's name under home ("Claude"), so a path
/// built from it means nothing to a chat running somewhere else. An older machine sends no `shown`.
fn file_path(shown: &str, root: &str, folder: &str, name: &str) -> String {
    if shown.is_empty() {
        return remote_path(root, folder, name);
    }
    let sep = if shown.contains('\\') && !shown.contains('/') { "\\" } else { "/" };
    format!("{}{sep}{name}", shown.trim_end_matches(['/', '\\']))
}

/// The path as it is pasted into a chat: in quotes when it has a space, so it reads as one thing.
fn pasted(path: &str) -> String {
    if path.contains(' ') { format!("\"{path}\" ") } else { format!("{path} ") }
}

fn remote_path(root: &str, folder: &str, name: &str) -> String {
    let win = root.contains('\\') && !root.contains('/');
    let sep = if win { "\\" } else { "/" };
    let mut p = root.trim_end_matches(['/', '\\']).to_string();
    for part in folder.split('/').filter(|x| !x.is_empty()) {
        p.push_str(sep);
        p.push_str(part);
    }
    p.push_str(sep);
    p.push_str(name);
    p
}

const OSES: [(&str, &str); 3] = [("mac", "Mac"), ("linux", "Linux"), ("windows", "Windows")];

fn current_code(home: &str, current: &str, left: f64, line: &str) -> bool {
    home == current && left > 0. && !line.trim().is_empty()
}

pub struct PairView {
    home: String,
    app: Entity<AppState>,
    focus: FocusHandle,
    os: &'static str,
    r: Option<ApiPair>,
    error: Option<String>,
    busy: bool,
    copied: bool,
    /// The machines there were when the code was made: one that is on the board and not in here is the one that
    /// was just linked. None until the server has listed them (a saved or empty snapshot is not taken for it).
    known: Option<Vec<String>>,
    /// Counts codes, so the redraw timer of an older one stops.
    ticks: u64,
    _subs: Vec<Subscription>,
}

/// The machines on the board now that were not there when the code was made. With no list from the server yet
/// there is nothing to tell a new one by: none.
fn newly_linked<'a>(known: Option<&[String]>, now: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let Some(known) = known else { return Vec::new() };
    now.filter(|n| !known.iter().any(|k| k == n)).collect()
}

/// The machines to tell a newly linked one from: the server's own list, the first one there is once a code shows.
fn known_machines<'a>(live: bool, now: impl Iterator<Item = &'a str>) -> Option<Vec<String>> {
    live.then(|| now.map(str::to_string).collect())
}

/// A pairing code's time left, in words. `left` is in seconds.
fn code_left(left: f64) -> String {
    if left > 0. {
        format!("Works once, for {} more min", ((left / 60.).ceil() as i64).max(1))
    } else {
        "Expired. Get a new one.".to_string()
    }
}

impl PairView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> PairView {
        let app = crate::state::app(cx);
        let subs = vec![
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            // The board's machines: the window says so when the new one has joined.
            cx.observe(&app, |this: &mut PairView, _, cx| {
                this.sync_home(cx);
                this.note_known(cx);
                cx.notify()
            }),
        ];
        let os = if cfg!(target_os = "macos") {
            "mac"
        } else if cfg!(windows) {
            "windows"
        } else {
            "linux"
        };
        PairView {
            home: app.read(cx).chat_home(),
            app,
            focus: cx.focus_handle(),
            os,
            r: None,
            error: None,
            busy: false,
            copied: false,
            known: None,
            ticks: 0,
            _subs: subs,
        }
    }

    /// Notes the machines there are, once a code shows and the server has listed them.
    fn note_known(&mut self, cx: &mut Context<Self>) {
        if self.r.is_none() || self.known.is_some() {
            return;
        }
        let app = self.app.read(cx);
        self.known = known_machines(app.live, app.snap.machines.iter().map(|m| m.name.as_str()));
    }

    fn sync_home(&mut self, cx: &mut Context<Self>) {
        let home = self.app.read(cx).chat_home();
        if self.home != home {
            self.home = home;
            self.ticks += 1;
            self.busy = false;
            self.copied = false;
            self.r = None;
            self.known = None;
            self.error = None;
        }
    }

    fn get_code(&mut self, cx: &mut Context<Self>) {
        self.sync_home(cx);
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        let ticket = self.ticks;
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.pair() }).await;
            let _ = this.update(cx, |s, cx| {
                s.sync_home(cx);
                if s.ticks != ticket {
                    cx.notify();
                    return;
                }
                s.busy = false;
                s.copied = false;
                match res {
                    Ok(r) => {
                        s.r = Some(r);
                        s.known = None;
                        s.note_known(cx);
                        s.tick(cx);
                    }
                    Err(e) => s.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Draws again every quarter minute while a code shows, so its minutes count down and "Expired" appears
    /// when it is (nothing else would draw this window while it sits open).
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticks += 1;
        let ticket = self.ticks;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(15)).await;
                let go_on = this.update(cx, |s, cx| {
                    cx.notify();
                    s.ticks == ticket && s.r.as_ref().is_some_and(|r| pair_expiry(r.expires) - AppState::now() > -30.)
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn line(&self) -> Option<String> {
        self.r.as_ref().filter(|r| !local_hub(&r.hub)).and_then(|r| r.install.get(self.os).cloned())
    }
}

impl Render for PairView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_home(cx);
        let body = self.body(window, cx);
        crate::frame::framed(window, &Theme::get(cx), "Add a computer", body)
    }
}

impl PairView {
    fn body(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let now = AppState::now();
        let mut col = div()
            .id("pair")
            .key_context("Pair")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(24.))
            .bg(t.bg)
            .font_family(crate::theme::UI)
            .text_color(t.ink)
            .child(div().text_size(crate::ui::font(18.)).font_weight(FontWeight::BOLD).child("Add a computer"))
            .child(div().text_size(crate::ui::font(13.)).text_color(t.dim).child(
                "Connect another computer to your home computer. The new computer makes the connection over your \
                 network or Tailscale. You don't need SSH.",
            ));
        let err = self.error.clone().map(|e| div().text_size(crate::ui::font(12.5)).text_color(t.bad).child(e));
        if self.app.read(cx).keys.on() {
            return col
                .child(ui::wrap("Install Switchboard on the other Mac or Windows PC and open it."))
                .child(ui::wrap("Here, open Devices and choose Add a device. Copy the link or code."))
                .child(ui::wrap("On the new computer, paste it and choose Connect. If asked, enter the address shown with the link."))
                .child(
                    ui::primary_btn(&t, "pair-invite", 36.)
                        .child("Open Devices")
                        .on_click(|_: &ClickEvent, _, cx| {
                            crate::settings::open_at(crate::settings::Section::Devices, cx)
                        }),
                )
                .into_any_element();
        }
        let Some(r) = self.r.clone() else {
            let steps = [
                "Get a code. You can use it once within 10 minutes.",
                "Copy the command and run it in a terminal on the new computer.",
                "The computer should appear on the board in about a minute.",
            ];
            for (i, s) in steps.iter().enumerate() {
                col = col.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .text_size(crate::ui::font(13.))
                        .child(
                            div()
                                .flex_none()
                                .w(px(18.))
                                .font_family(NUM)
                                .text_color(t.faint)
                                .child(format!("{}.", i + 1)),
                        )
                        .child(div().flex_1().text_color(t.ink2).child(*s)),
                );
            }
            return col
                .children(err)
                .child(
                    div().flex().child(
                        ui::primary_btn(&t, "pair-code", 36.)
                            .px(px(18.))
                            .text_size(crate::ui::font(13.))
                            .child(if self.busy { "Getting a code" } else { "Get a code" })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.get_code(cx))),
                    ),
                )
                .into_any_element();
        };
        if local_hub(&r.hub) {
            return col
                .child(ui::wrap("This address only works on the home computer. In Devices, choose Add a device and use a network address for the invitation."))
                .child(
                    ui::line_btn(&t, "pair-devices", 34.)
                        .child("Open Devices")
                        .on_click(|_: &ClickEvent, _, cx| {
                            crate::settings::open_at(crate::settings::Section::Devices, cx)
                        }),
                )
                .into_any_element();
        }
        let left = pair_expiry(r.expires) - now;

        let spaced: String = r.code.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" ");
        // The computer the code was for has joined: say so here, where the user is looking.
        let joined: Vec<String> = {
            let snap = &self.app.read(cx).snap;
            newly_linked(self.known.as_deref(), snap.machines.iter().map(|m| m.name.as_str()))
                .into_iter()
                .map(|n| snap.label_of(n).unwrap_or_else(|| n.to_string()))
                .collect()
        };
        if !joined.is_empty() {
            col = col.child(
                div()
                    .p(px(14.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(t.run.alpha(0.5))
                    .bg(t.run.alpha(0.08))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(ui::icon("check", 14., t.run))
                    .child(
                        ui::wrap(format!(
                            "{} is connected and on the board. Choose its start folder for chats.",
                            sb_core::hostsetup::and_list(&joined)
                        ))
                        .flex_1()
                        .min_w(px(200.))
                        .text_size(crate::ui::font(13.))
                        .text_color(t.ink),
                    )
                    .child(
                        ui::line_btn(&t, "pair-linked", 30.)
                            .px(px(12.))
                            .text_size(crate::ui::font(13.))
                            .aria_label("Choose start folder")
                            .child("Choose start folder")
                            .on_click(|_: &ClickEvent, _, cx| {
                                crate::settings::open_at(crate::settings::Section::Machines, cx)
                            }),
                    ),
            );
        }
        col = col.child(
            div()
                .p(px(16.))
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(t.line)
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(ui::lbl("Code", t.faint))
                .child(div().font_family(NUM).text_size(crate::ui::font(30.)).child(spaced))
                .child(
                    div()
                        .text_size(crate::ui::font(12.5))
                        .text_color(if left <= 0. { t.bad } else { t.dim })
                        .child(code_left(left)),
                ),
        );
        let mut seg = ui::seg_box(&t);
        for (k, label) in OSES {
            seg = seg.child(
                ui::seg_btn(&t, SharedString::from(format!("pair-os-{k}")), self.os == k, false).child(label).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.os = k;
                        this.copied = false;
                        cx.notify();
                    }),
                ),
            );
        }
        let line = self.line().unwrap_or_default();
        let home = self.home.clone();
        let disabled = !current_code(&home, &self.app.read(cx).chat_home(), left, &line);
        let note = r.note.clone().filter(|s| !s.is_empty());
        col.child(div().flex().child(seg))
            .children(note.clone().map(ui::wrap))
            .child(div().text_size(crate::ui::font(12.5)).text_color(t.dim).child(if self.os == "windows" {
                "Run this command in PowerShell on the new computer."
            } else {
                "Run this command in Terminal on the new computer."
            }))
            .child(
                div()
                    .p(px(12.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg2)
                    .font_family(NUM)
                    .text_size(crate::ui::font(12.))
                    .child(line.clone()),
            )
            .children(err)
            .child(
                div()
                    .flex()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::primary_btn(&t, "pair-copy", 34.)
                            .px(px(16.))
                            .text_size(crate::ui::font(13.))
                            // An expired code's line no longer links anything: New code is the button then.
                            .when(disabled, |d| d.opacity(0.45).cursor_default())
                            .child(ui::icon(if self.copied { "check" } else { "copy" }, 12., t.on_accent))
                            .child(if self.copied { "Copied" } else { "Copy command" })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let left = pair_expiry(r.expires) - AppState::now();
                                if !current_code(&home, &this.app.read(cx).chat_home(), left, &line)
                                    || this.line().as_ref() != Some(&line)
                                {
                                    cx.notify();
                                    return;
                                }
                                copy_text(cx, line.clone());
                                this.copied = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::line_btn(&t, "pair-new", 34.)
                            .px(px(14.))
                            .text_size(crate::ui::font(13.))
                            .child(if self.busy { "Getting a code" } else { "Get a new code" })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.get_code(cx))),
                    ),
            )
            .when(note.is_none(), |d| {
                d.child(div().text_size(crate::ui::font(12.)).text_color(t.faint).child(
                "The command downloads the Switchboard helper, connects it with the code and starts it at login. It \
                 also adds Switchboard to Claude Code if needed. Existing Claude Code integration stays as it is.",
            ))
            })
            .into_any_element()
    }
}

// The hub comes back as host:port, with brackets around IPv6.
fn local_hub(addr: &str) -> bool {
    let host = addr.rsplit_once(':').map_or(addr, |(h, _)| h).trim_matches(&['[', ']'][..]).trim_end_matches('.');
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| {
            let ip = ip.to_canonical();
            ip.is_loopback() || ip.is_unspecified()
        })
}

/// When a pairing code runs out, in seconds (the server may send milliseconds).
fn pair_expiry(expires: f64) -> f64 {
    if expires > 1e12 { expires / 1000. } else { expires }
}

/// A preview read for (folder, file) `asked` is still the one wanted: no other folder or file was opened since.
fn still_asked(asked: (u64, u64), now: (u64, u64)) -> bool {
    asked == now
}

#[cfg(test)]
mod tests {
    #[test]
    fn choose_announces_when_the_folder_cannot_be_used() {
        assert_eq!(super::choose_accessible_name("Choose this folder", false), "Choose this folder");
        assert_eq!(super::choose_accessible_name("Choose this folder", true), "Choose this folder, unavailable");
    }

    #[test]
    fn file_preview_moves_below_the_list_before_names_run_out_of_space() {
        assert!(super::stack_preview(760.));
        assert!(super::stack_preview(900.));
        assert!(!super::stack_preview(1024.));
    }

    #[test]
    fn computer_picker_keeps_long_labels_out_of_the_toolbar() {
        let short = vec![("id".into(), "Studio".into(), true); 3];
        assert!(!super::show_file_picker(&short[..1], "id"));
        assert!(super::show_file_picker(&short[..1], "previous"));
        assert!(super::show_file_picker(&short, "id"));
        assert!(super::machine_segments(1024., &short));
        let wide = vec![("id".into(), "W".repeat(15), true); 4];
        assert!(!super::machine_segments(1024., &wide));
        assert!(super::machine_segments(1440., &wide));
        assert!(!super::machine_segments(900., &short));
        assert!(!super::machine_segments(1024., &[("id".into(), "A very long computer name".into(), true)]));
    }

    #[test]
    fn a_mac_window_is_titled_by_what_it_is_and_the_others_keep_the_apps_name() {
        use super::window_title;
        assert_eq!(window_title("Settings, Switchboard", true), "Settings");
        assert_eq!(window_title("Add a computer, Switchboard", true), "Add a computer");
        assert_eq!(window_title("Settings, Switchboard", false), "Settings, Switchboard");
        assert_eq!(window_title("Switchboard", true), "Switchboard");
    }

    #[gpui::test]
    fn file_navigation_retires_stale_previews_and_picks(cx: &mut gpui::TestAppContext) {
        use super::FilesView;
        use sb_core::api::{ApiFileDir, ApiFileEntry, ApiFiles};

        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| {
            let choose = FilesView::choose_parts("Folder", "Choose", vec![]);
            FilesView::chooser(app, String::new(), String::new(), choose, window, cx)
        });
        w.update(cx, |s, _, cx| {
            s.nav.update(cx, |nav, _| {
                nav.listing = Some(ApiFiles {
                    dirs: vec![
                        ApiFileDir { folder: "one".into(), ..Default::default() },
                        ApiFileDir { folder: "two".into(), ..Default::default() },
                    ],
                    files: vec![ApiFileEntry { name: "note".into(), open: true, ..Default::default() }],
                    ..Default::default()
                });
            });
            s.step(1, cx);
            assert_eq!(s.choice(cx), "one");
            s.step(1, cx);
            assert_eq!(s.choice(cx), "two");
            s.reload(cx);
            assert_eq!(s.choice(cx), "");
            s.choose = None;
            s.cur = 2;
            s.file = Some("note".into());
            let seq = s.file_seq;
            s.step(1, cx);
            assert_eq!(s.file_seq, seq, "holding Down at the end does not request the file again");
            s.step(-1, cx);
            assert!(s.file.is_none() && s.file_seq != seq);
            s.file = Some("note".into());
            s.reload(cx);
            assert!(s.file.is_none() && s.preview.is_none());
        })
        .unwrap();
    }

    #[test]
    fn a_preview_that_comes_back_late_is_dropped() {
        use super::still_asked;
        assert!(still_asked((1, 2), (1, 2)));
        assert!(!still_asked((1, 1), (1, 2)), "A picked, then B: A's preview is dropped");
        assert!(!still_asked((1, 2), (2, 2)), "another folder");
    }

    #[test]
    fn local_install_addresses_need_an_invitation() {
        for addr in ["localhost.:8137", "127.0.0.2:8137", "0.0.0.0:8137", "[::]:8137", "[::ffff:127.0.0.1]:8137"] {
            assert!(super::local_hub(addr));
        }
        assert!(!super::local_hub("home.local:8137"));
    }

    #[test]
    fn copy_checks_the_home_and_expiry_at_click_time() {
        use super::current_code;
        assert!(current_code("one", "one", 1., "install"));
        assert!(!current_code("one", "two", 1., "install"));
        assert!(!current_code("one", "one", 0., "install"));
        assert!(!current_code("one", "one", 1., ""));
    }

    #[test]
    fn the_add_a_machine_window_knows_the_new_one_and_the_time_left() {
        use super::{code_left, known_machines, newly_linked, pair_expiry};
        let known = vec!["studio".to_string(), "laptop".to_string()];
        assert!(newly_linked(Some(&known), ["studio", "laptop"].into_iter()).is_empty());
        assert_eq!(newly_linked(Some(&known), ["studio", "tower", "laptop"].into_iter()), vec!["tower"]);
        // the code came before the server's list did: nothing counts as new until there is a list to compare with
        assert_eq!(known_machines(false, ["studio"].into_iter()), None, "a saved snapshot is not the list");
        assert!(newly_linked(None, ["studio", "laptop"].into_iter()).is_empty());
        let first = known_machines(true, ["studio", "laptop"].into_iter());
        assert_eq!(first, Some(known.clone()));
        assert!(newly_linked(first.as_deref(), ["studio", "laptop"].into_iter()).is_empty());
        assert_eq!(code_left(600.), "Works once, for 10 more min");
        assert_eq!(code_left(61.), "Works once, for 2 more min");
        assert_eq!(code_left(5.), "Works once, for 1 more min");
        assert_eq!(code_left(0.), "Expired. Get a new one.");
        assert_eq!(pair_expiry(1_800_000_000_000.), 1_800_000_000.);
        assert_eq!(pair_expiry(1_800_000_000.), 1_800_000_000.);
    }

    #[test]
    fn a_files_path_on_its_machine() {
        assert_eq!(
            super::remote_path("/Users/you/Claude/", "notes/today", "a.md"),
            "/Users/you/Claude/notes/today/a.md"
        );
        assert_eq!(super::remote_path("C:\\Users\\you\\code", "", "b.txt"), "C:\\Users\\you\\code\\b.txt");
        // What a machine really sends: the Claude folder's name under home as `root`, the folder itself as `shown`.
        assert_eq!(super::file_path("~/Claude/notes", "Claude", "notes", "a.md"), "~/Claude/notes/a.md");
        assert_eq!(super::file_path("~", "Claude", "~", "a.md"), "~/a.md");
        assert_eq!(super::file_path("D:\\Work\\site", "Claude", "@Work/site", "b.txt"), "D:\\Work\\site\\b.txt");
        assert_eq!(super::file_path("", "/Users/you/Claude", "notes", "a.md"), "/Users/you/Claude/notes/a.md");
        assert_eq!(super::pasted("~/Claude/a.md"), "~/Claude/a.md ");
        assert_eq!(super::pasted("~/Claude/my notes/a.md"), "\"~/Claude/my notes/a.md\" ");
    }
}
