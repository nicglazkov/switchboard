//! Switchboard for the desktop: the Swimlanes board for Claude Code sessions on every machine.
//! The first frame paints from the snapshot saved by the last run; live data replaces it as soon as the server
//! answers. Nothing on screen waits on the network.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod about;
mod accounts;
mod acct_ui;
mod agents_win;
mod alerts;
mod archive;
mod askcard;
mod assets;
mod browser;
mod changes;
mod changes_view;
mod chatpage;
mod chrome;
mod claude_app;
mod detached;
mod evidence;
mod files;
mod find;
mod firstrun;
mod flagsui;
mod foryou;
mod frame;
mod hang;
mod harbor;
mod history;
mod home_update;
mod inspector;
mod lanes;
mod library;
mod limit_switch;
mod link;
mod logs;
mod master;
mod menu;
mod menubar;
mod modelcard;
mod modelswitch;
mod nav;
mod notices;
mod optional;
mod palette;
mod panics;
mod perf;
mod place;
mod prep;
mod provider_icons;
mod pull_form;
mod qr;
#[cfg(unix)]
mod removal;
mod removal_inventory;
mod rename;
mod requests;
mod said;
mod save;
mod serversetup;
mod settings;
mod settings_context;
mod setupscene;
mod sheet;
mod slider;
mod startask;
mod state;
mod status_item;
mod stop;
mod sublist;
mod subs;
mod tabgroups;
mod term;
mod theme;
mod trust;
mod typed;
mod ui;
mod update;
mod usage;
mod view;
mod voice;
mod waiting;
mod wake;

use gpui::{App, WindowAppearance};

use crate::state::AppState;
use crate::theme::{Mode, Theme};

/// When main() began, for SB_TIMING.
pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn open_alert(app: &gpui::Entity<AppState>, key: String, cx: &mut App) {
    let a = app.read(cx);
    let key = if key == "needs" {
        status_item::waiting(a, AppState::now()).next().map(str::to_owned)
    } else {
        let complete = !key.starts_with("-:")
            || (a.live
                && a.snap.machines.iter().all(|m| m.online == Some(true) && m.error.is_none() && m.slow != Some(true)));
        alerts::resolve_chat(&key, a.snap.machines.iter().flat_map(|m| &m.sessions).map(|s| s.key.as_str()), complete)
    };
    for w in cx.windows() {
        let Some(board) = w.downcast::<view::BoardView>() else { continue };
        if board
            .update(cx, |v, window, cx| {
                if v.solo.is_some() {
                    return false;
                }
                window.activate_window();
                let Some(key) = key.as_ref() else {
                    v.set_tab(0, cx);
                    v.view_board(cx);
                    v.select(None, cx);
                    return true;
                };
                let state = app.read(cx);
                if state.live && state.snap.session(key).is_some_and(|s| s.alive && (s.background() || s.is_acp())) {
                    v.enter(key.to_owned(), cx);
                } else {
                    v.set_tab(0, cx);
                    v.view_board(cx);
                    v.select(None, cx);
                    app.update(cx, |s, cx| s.select(key.to_owned(), cx));
                }
                true
            })
            .unwrap_or(false)
        {
            return;
        }
    }
}

fn main() {
    // The installer calls these two steps synchronously under its installation lock.
    use sb_core::hostsetup::{Kit, Os, rollback};
    #[cfg(all(windows, windows_kit))]
    Kit::bundle(include_bytes!(env!("SB_WINDOWS_KIT")));
    match std::env::args_os().nth(1).as_deref().and_then(|a| a.to_str()) {
        Some("--setup-check") => {
            if rollback::fresh(Os::this()) {
                println!("SB_FIRST_HOME");
            }
            return;
        }
        Some("--setup-receipt") => {
            if let Some(kit) = Kit::find()
                && let Some(receipt) = rollback::Receipt::capture(Os::this(), &kit)
                && let Ok(line) = serde_json::to_string(&receipt)
            {
                println!("SB_RECEIPT {line}");
            }
            return;
        }
        _ => {}
    }
    #[cfg(windows)]
    term::local::interrupt_helper();
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == "--status-item") {
        status_item::run();
        return;
    }
    STARTED.get_or_init(std::time::Instant::now);
    panics::install();
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("Switchboard {}", sb_core::version());
        return;
    }
    logs::install();
    log::info!("Switchboard {} starting", sb_core::version());
    // A deliberate crash, to check that a build's crash file and symbols match (docs/building.md).
    if std::env::var_os("SB_PANIC_TEST").is_some() {
        panic!("SB_PANIC_TEST is set: a test crash");
    }
    let cli_urls: Vec<String> = std::env::args_os().skip(1).filter_map(|s| s.into_string().ok()).collect();
    #[cfg(not(target_os = "macos"))]
    let link_port_file = logs::dir().map(|d| d.join("link-port"));
    #[cfg(not(target_os = "macos"))]
    if let Some(ref pf) = link_port_file {
        #[cfg(windows)]
        if alerts::try_activate(pf, &cli_urls) {
            return;
        }
        let mut forwarded = false;
        for arg in &cli_urls {
            if alerts::try_forward_link(pf, arg) {
                forwarded = true;
            }
        }
        if forwarded {
            return;
        }
    }
    // The first start after an update: count it, or put the previous version back if this one failed before.
    update::at_launch();
    #[cfg(target_os = "windows")]
    update::sweep_old();
    let application = gpui_platform::application().with_assets(assets::Assets);
    let (links, incoming) = std::sync::mpsc::channel();
    #[cfg(not(target_os = "macos"))]
    let _link_guard = link_port_file.and_then(|pf| alerts::start_link_listener(pf, links.clone()));
    for arg in cli_urls {
        if let Some(key) = alerts::session_link(&arg) {
            let _ = links.send(key);
        }
    }
    #[cfg(target_os = "macos")]
    application.on_open_urls(move |urls| {
        for url in urls {
            if let Some(key) = alerts::session_link(&url) {
                let _ = links.send(key);
            }
        }
    });
    application.run(move |cx: &mut App| {
        // Windows shows notifications only for an app with an AppUserModelID (the Start menu shortcut carries the
        // same one, so the taskbar groups the window with it).
        #[cfg(target_os = "windows")]
        cx.set_app_identity(sb_core::brand::DESKTOP_ID, "Switchboard");
        assets::load_fonts(cx);
        gpui_base::init(cx);

        let app = AppState::init(cx);
        provider_icons::look(cx);
        // Screenshots of setup show it without being the first start.
        let shot = cfg!(feature = "shots") && std::env::var("SB_SHOT").is_ok_and(|s| s.starts_with("setup="));
        if app.read(cx).core.needs_server() || shot {
            setupscene::get_ready(cx);
        }
        // The theme before the first window, so the first frame is already the right one.
        let mode = std::env::var("SB_THEME")
            .ok()
            .map(|v| Mode::parse(Some(v.as_str())))
            .unwrap_or_else(|| Mode::parse(app.read(cx).settings.theme.as_deref()));
        let dark = match mode {
            Mode::Dark => true,
            Mode::Light => false,
            Mode::System => !matches!(cx.window_appearance(), WindowAppearance::Light | WindowAppearance::VibrantLight),
        };
        theme::sync_native(mode, cx);
        if mode != Mode::System {
            app.update(cx, |s, _| s.settings.theme = mode.name().map(str::to_string));
        }
        let season = theme::active_season(&app.read(cx).settings, state::AppState::now());
        Theme::for_look(dark, season).install(cx);

        view::bind_keys(cx);
        perf::watch(cx);
        hang::start(cx);
        // The shells for Cmd+T, found off the main thread (Windows asks wsl.exe for its distros).
        state::find_shells(cx);
        menubar::install(cx);

        // Clicking a needs-you notification brings the board forward with that chat selected.
        let a2 = app.clone();
        cx.on_system_notification_response(move |r, cx| {
            cx.activate(true);
            let key = r.tag.to_string();
            open_alert(&a2, key, cx);
        });

        // The main window closing quits; a torn-off lane closing does not.
        if let Some(main) = view::open_window(None, cx) {
            cx.on_window_closed(move |cx, id| {
                if id == main || cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
        }
        status_item::install(app.clone(), incoming, cx);
        cx.on_app_quit(|_| {
            status_item::show(None);
            async {}
        })
        .detach();
        // Setup's picture may still be giving its graphics memory back: closing the window dropped it a moment ago. After
        // the window's own handler, so what that one saves is saved first.
        cx.on_app_quit(|_| {
            setupscene::wait_closed();
            async {}
        })
        .detach();
        cx.activate(true);
    });
    // The same for a picture that only went with its window. On a Mac the program has ended before this.
    setupscene::wait_closed();
}

#[cfg(test)]
#[path = "../../../testdir.rs"]
mod testdir;
