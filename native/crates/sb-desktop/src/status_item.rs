//! Only a count crosses the native tray boundary. Clicks return to GPUI's thread.
use gpui::App;
use std::sync::atomic::{AtomicBool, Ordering};

static CLICK: AtomicBool = AtomicBool::new(false);

pub fn install(app: gpui::Entity<crate::AppState>, links: std::sync::mpsc::Receiver<String>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut previous = None;
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                if let Some(key) = next_link(&links, app.read(cx).live) {
                    cx.activate(true);
                    crate::open_alert(&app, key, cx);
                }
            });
            if CLICK.swap(false, Ordering::Relaxed) {
                cx.update(|cx| {
                    cx.activate(true);
                    let a = app.read(cx);
                    let now = crate::AppState::now();
                    previous = tray_target(waiting(a, now), previous.as_deref());
                    if let Some(key) = previous.clone() {
                        return crate::open_alert(&app, key, cx);
                    }
                    for w in cx.windows() {
                        let Some(board) = w.downcast::<crate::view::BoardView>() else { continue };
                        let _ = board.update(cx, |v, window, cx| {
                            if v.solo.is_none() {
                                window.activate_window();
                                v.set_tab(0, cx);
                                v.view_board(cx);
                            }
                        });
                    }
                });
            }
        }
    })
    .detach();
}

pub fn show(count: Option<usize>) {
    thread_local! {
        static LAST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }
    if LAST.replace(count) == count {
        return;
    }
    #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
    platform::show(count);
}

/// The tray icon's own program on Linux, so a missing library there never touches the app.
#[cfg(target_os = "linux")]
pub fn run() {
    platform::run();
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
mod platform {
    use super::*;
    use objc::runtime::{Object, Sel};
    use objc::{class, msg_send, sel, sel_impl};
    use std::cell::Cell;

    thread_local! {
        static ITEM: Cell<*mut Object> = const { Cell::new(std::ptr::null_mut()) };
        static TARGET: *mut Object = unsafe {
            let mut cls = objc::declare::ClassDecl::new("SwitchboardStatusTarget", class!(NSObject)).unwrap();
            cls.add_method(sel!(showBoard:), click as extern "C" fn(&Object, Sel, *mut Object));
            let class = cls.register();
            msg_send![class, new]
        };
    }
    extern "C" fn click(_: &Object, _: Sel, _: *mut Object) {
        CLICK.store(true, Ordering::Relaxed);
    }

    pub fn show(count: Option<usize>) {
        // GPUI updates this on the main thread. The status bar owns the item until removal.
        unsafe {
            let bar: *mut Object = msg_send![class!(NSStatusBar), systemStatusBar];
            let mut item = ITEM.get();
            let Some(n) = count else {
                if !item.is_null() {
                    let _: () = msg_send![bar, removeStatusItem: item];
                    let _: () = msg_send![item, release];
                    ITEM.set(std::ptr::null_mut());
                }
                return;
            };
            if item.is_null() {
                item = msg_send![bar, statusItemWithLength: -1.0_f64];
                let _: *mut Object = msg_send![item, retain]; // (the status bar doesn't keep it for us)
                ITEM.set(item);
            }
            let button: *mut Object = msg_send![item, button];
            TARGET.with(|target| {
                let _: () = msg_send![button, setTarget: *target];
                let _: () = msg_send![button, setAction: sel!(showBoard:)];
            });
            let title = std::ffi::CString::new(format!("SB {n}")).unwrap();
            let string: *mut Object = msg_send![class!(NSString), stringWithUTF8String: title.as_ptr()];
            let _: () = msg_send![button, setTitle: string];
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::cell::Cell;

    // NOTIFYICONDATAW, version 2. The message-only window lives on GPUI's message loop.
    #[repr(C)]
    struct Icon {
        size: u32,
        window: isize,
        id: u32,
        flags: u32,
        message: u32,
        icon: isize,
        tip: [u16; 128],
        state: u32,
        mask: u32,
        info: [u16; 256],
        version: u32,
        title: [u16; 64],
        info_flags: u32,
        guid: [u8; 16],
        balloon: isize,
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(action: u32, data: *const Icon) -> i32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            owner: isize,
            menu: isize,
            module: isize,
            param: isize,
        ) -> isize;
        fn SetWindowLongPtrW(window: isize, index: i32, value: isize) -> isize;
        fn CallWindowProcW(old: isize, window: isize, msg: u32, w: usize, l: isize) -> isize;
        fn LoadIconW(module: isize, id: usize) -> isize;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
    }
    thread_local! {
        static WINDOW: Cell<isize> = const { Cell::new(0) };
        static OLD: Cell<isize> = const { Cell::new(0) };
    }
    const EVENT: u32 = 0x8001;
    unsafe extern "system" fn receive(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
        if msg == EVENT {
            if l == 0x202 {
                CLICK.store(true, Ordering::Relaxed);
            }
            return 0;
        }
        unsafe { CallWindowProcW(OLD.get(), hwnd, msg, w, l) }
    }

    pub fn show(count: Option<usize>) {
        unsafe {
            let module = GetModuleHandleW(std::ptr::null()) as isize;
            if WINDOW.get() == 0 {
                let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
                let hwnd = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, -3, 0, module, 0);
                if hwnd == 0 {
                    return;
                }
                let old = SetWindowLongPtrW(hwnd, -4, receive as *const () as isize);
                if old == 0 {
                    return;
                }
                OLD.set(old);
                WINDOW.set(hwnd);
            }
            let mut data: Icon = std::mem::zeroed();
            data.size = std::mem::size_of::<Icon>() as u32;
            data.window = WINDOW.get();
            data.id = 1;
            let Some(n) = count else {
                Shell_NotifyIconW(2, &data);
                return;
            };
            data.flags = 7;
            data.message = EVENT;
            data.icon = LoadIconW(module, 1);
            if data.icon == 0 {
                data.icon = LoadIconW(0, 32512);
            }
            for (dest, ch) in data.tip.iter_mut().zip(format!("Switchboard · Needs you ({n})").encode_utf16()) {
                *dest = ch;
            }
            if Shell_NotifyIconW(1, &data) == 0 {
                Shell_NotifyIconW(0, &data);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::ffi::{CString, c_char, c_void};
    use std::io::{BufRead, Write};
    use std::process::Stdio;
    use std::sync::{OnceLock, mpsc};

    // GTK owns its event loop. Isolate it from GPUI, and only try the desktop's existing
    // indicators. Without one the minimized taskbar button still carries the count.
    pub fn show(count: Option<usize>) {
        static TX: OnceLock<mpsc::Sender<Option<usize>>> = OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Option<usize>>();
            std::thread::spawn(move || {
                let Ok(exe) = std::env::current_exe() else { return };
                let Ok(mut child) = sb_core::quiet::command(exe)
                    .arg("--status-item")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                else {
                    return;
                };
                let mut input = child.stdin.take().unwrap();
                let output = child.stdout.take().unwrap();
                std::thread::spawn(move || {
                    for line in std::io::BufReader::new(output).lines().map_while(Result::ok) {
                        if line == "open" {
                            CLICK.store(true, Ordering::Relaxed);
                        }
                    }
                    let _ = child.wait();
                });
                for n in rx {
                    if writeln!(input, "{}", n.map(|i| i.to_string()).unwrap_or_default()).is_err() {
                        break;
                    }
                }
            });
            tx
        });
        let _ = tx.send(count);
    }

    type Ptr = *mut c_void;
    unsafe extern "C" fn clicked(_: Ptr, _: Ptr) {
        let _ = writeln!(std::io::stdout(), "open");
    }
    pub fn run() {
        unsafe {
            let mut lib = libc::dlopen(c"libayatana-appindicator3.so.1".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                lib = libc::dlopen(c"libappindicator3.so.1".as_ptr(), libc::RTLD_NOW);
            }
            if lib.is_null() {
                return;
            }
            macro_rules! symbol {
                ($name:literal, $ty:ty) => {{
                    let address = libc::dlsym(lib, concat!($name, "\0").as_ptr().cast());
                    if address.is_null() {
                        return;
                    }
                    std::mem::transmute::<Ptr, $ty>(address)
                }};
            }
            let init = symbol!("gtk_init_check", unsafe extern "C" fn(Ptr, Ptr) -> i32);
            let make = symbol!("app_indicator_new", unsafe extern "C" fn(*const c_char, *const c_char, i32) -> Ptr);
            let menu = symbol!("gtk_menu_new", unsafe extern "C" fn() -> Ptr);
            let item = symbol!("gtk_menu_item_new_with_label", unsafe extern "C" fn(*const c_char) -> Ptr);
            let append = symbol!("gtk_menu_shell_append", unsafe extern "C" fn(Ptr, Ptr));
            let connect = symbol!(
                "g_signal_connect_data",
                unsafe extern "C" fn(
                    Ptr,
                    *const c_char,
                    unsafe extern "C" fn(Ptr, Ptr),
                    Ptr,
                    Ptr,
                    i32,
                ) -> libc::c_ulong
            );
            let show = symbol!("gtk_widget_show_all", unsafe extern "C" fn(Ptr));
            let attach = symbol!("app_indicator_set_menu", unsafe extern "C" fn(Ptr, Ptr));
            let status = symbol!("app_indicator_set_status", unsafe extern "C" fn(Ptr, i32));
            let label = symbol!("app_indicator_set_label", unsafe extern "C" fn(Ptr, *const c_char, *const c_char));
            let title = symbol!("gtk_menu_item_set_label", unsafe extern "C" fn(Ptr, *const c_char));
            let pump = symbol!("gtk_main_iteration_do", unsafe extern "C" fn(i32) -> i32);
            let nil = std::ptr::null_mut();
            if init(nil, nil) == 0 {
                return;
            }
            let indicator = make(c"switchboard".as_ptr(), c"switchboard".as_ptr(), 0);
            if indicator.is_null() {
                return;
            }
            let list = menu();
            let button = item(c"Open Switchboard".as_ptr());
            connect(button, c"activate".as_ptr(), clicked, nil, nil, 0);
            append(list, button);
            show(list);
            attach(indicator, list);
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    if tx.send(line.parse::<usize>().ok()).is_err() {
                        break;
                    }
                }
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_millis(40)) {
                    Ok(Some(n)) => {
                        let text = CString::new(format!("Open Switchboard · Needs you ({n})")).unwrap();
                        title(button, text.as_ptr());
                        label(indicator, CString::new(n.to_string()).unwrap().as_ptr(), c"99".as_ptr());
                        status(indicator, 1);
                    }
                    Ok(None) => status(indicator, 0),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                for _ in 0..8 {
                    pump(0);
                }
            }
        }
    }
}

pub(crate) fn waiting(a: &crate::AppState, now: f64) -> impl Iterator<Item = &str> {
    let subs = a.sub_notify_on();
    a.snap
        .machines
        .iter()
        .flat_map(|m| &m.sessions)
        .filter(move |s| a.live && !s.stale && !a.is_hidden(&s.key) && s.needs_you(now) && (subs || s.parent.is_none()))
        .map(|s| s.key.as_str())
}

// Step through the current count, including questions that have no checklist entry.
fn tray_target<'a>(mut keys: impl Iterator<Item = &'a str>, previous: Option<&str>) -> Option<String> {
    let first = keys.next()?;
    let mut last = first;
    for key in keys {
        if Some(last) == previous {
            return Some(key.to_owned());
        }
        last = key;
    }
    Some(first.to_owned())
}

#[test]
fn tray_cycles_waiting_chats_and_skips_answered_ones() {
    let chats = ["one", "two", "three"];
    assert_eq!(tray_target(std::iter::empty(), Some("one")), None);
    assert_eq!(tray_target(["one"].into_iter(), Some("one")).as_deref(), Some("one"));
    assert_eq!(tray_target(chats.into_iter(), None).as_deref(), Some("one"));
    assert_eq!(tray_target(chats.into_iter(), Some("two")).as_deref(), Some("three"));
    assert_eq!(tray_target(chats.into_iter(), Some("three")).as_deref(), Some("one"));
    assert_eq!(tray_target(chats.into_iter(), Some("gone")).as_deref(), Some("one"));
}

fn next_link(links: &std::sync::mpsc::Receiver<String>, live: bool) -> Option<String> {
    if live { links.try_recv().ok() } else { None }
}

#[test]
fn links_wait_for_the_board_and_open_in_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send("a:1".into()).unwrap();
    tx.send("b:2".into()).unwrap();
    assert_eq!(next_link(&rx, false), None);
    assert_eq!(next_link(&rx, true).as_deref(), Some("a:1"));
    assert_eq!(next_link(&rx, true).as_deref(), Some("b:2"));
    assert_eq!(next_link(&rx, true), None);
}
