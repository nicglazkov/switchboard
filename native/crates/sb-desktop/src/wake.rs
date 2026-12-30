//! A window that comes back (uncovered, unminimized, a display waking) gets its frames going again, and so does one
//! whose frames stop while it is in front.
//!
//! GPUI's Mac window restarts its display link when it turns visible, but skips that while AppKit briefly reports no
//! screen (a display waking or reconfiguring). The window then draws nothing until something restarts the link: a
//! resize does, through the view's displayLayer:. So on coming back we ask for that same displayLayer: a few times,
//! as a resize would, until the screen is there again.
//!
//! The active window has also stopped drawing for 7 to 42 seconds with the main thread alive and no visibility
//! change to hang a nudge on. Nothing drawn can notice that, so a timer does (`FrameWatch`): it keeps one frame
//! callback asked for, and when the window is in front and on screen and the callback has not come for a second, it
//! nudges the same way. Past three seconds it logs the window's state and samples the app once, so the next freeze
//! says what stopped.
//!
//! A nudge is only for a window whose frames have stopped. In displayLayer: GPUI switches the layer to presenting with
//! Core Animation's transaction and back. When that happens while ordinary frames are on their way to the screen, macOS can
//! keep the old picture up and drop every later frame, though GPUI goes on drawing (seen on a real Mac: the main thread
//! waits a second for the layer, then the picture stays old for half a minute). So a window that comes back is asked for
//! an ordinary frame first, and nudged only when none has come after `PATIENCE`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, Subscription, Window};

/// After the first nudge, again at these delays: the screen can take a few seconds to come back after a wake.
const AGAIN: [u64; 3] = [800, 2500, 6000];

/// An ordinary frame asked for and not come for this long: the display link is off, so no frame is on its way that a
/// nudge could get in front of.
const PATIENCE: Duration = Duration::from_millis(250);

/// How often the frame watchdog looks.
const TICK: Duration = Duration::from_millis(500);
/// How often it looks while the window is not in front or not on screen: there is nothing to judge then, only
/// the window's return to notice.
const IDLE_TICK: Duration = Duration::from_secs(2);

/// How often a window that macOS reports covered, but that is in use, is drawn from here: 20 times a second. A look
/// that finds nothing changed draws nothing.
const PUMP: Duration = Duration::from_millis(50);
/// The covered-but-in-use state is said in the log at most this often.
const SAY_COVERED_EVERY: Duration = Duration::from_secs(60);

/// The wait before the next look.
fn next_look(watching: bool) -> Duration {
    if watching { TICK } else { IDLE_TICK }
}

/// A look this long after the one before says the main thread was busy or the computer slept: no frame could have
/// come either, so nothing is judged.
const TICK_LATE: Duration = Duration::from_secs(1);
/// A frame asked for and not come for this long, in the active window on screen: nudge it.
pub const KICK_AFTER: Duration = Duration::from_secs(1);
/// Frames stopped for this long: say so in the log, with the window's state.
pub const REPORT_AFTER: Duration = Duration::from_secs(3);
/// After this many nudges in one stall they come only every `SLOW_KICK`: a nudge draws a frame, so the window keeps
/// showing what changed, but nothing here can spin.
const QUICK_KICKS: u32 = 10;
const SLOW_KICK: Duration = Duration::from_secs(5);
/// At most one sample per this long.
const SAMPLE_EVERY: Duration = Duration::from_secs(600);

/// What the frame watchdog does on one look.
#[derive(Debug, Default, PartialEq)]
pub struct Look {
    /// Ask the window for a frame callback.
    pub arm: bool,
    /// Nudge the window: its frames have stopped.
    pub kick: bool,
    /// Frames have been stopped for `REPORT_AFTER`: log it (once per stall), and sample when `sample`.
    pub report: Option<Report>,
    /// Frames come by themselves again, after this long and this many nudges.
    pub back: Option<(Duration, u32)>,
}

#[derive(Debug, PartialEq)]
pub struct Report {
    pub stalled: Duration,
    pub kicks: u32,
    pub sample: bool,
}

/// The frame callback asked for and not seen yet.
struct Asked {
    /// Since when it counts as waited for (None: nothing to judge it by just now).
    since: Option<Instant>,
    /// It was nudged, so when it comes it says nothing about frames coming by themselves.
    kicked: bool,
}

struct Stall {
    since: Instant,
    kicks: u32,
    reported: bool,
}

/// The frame watchdog's memory between looks.
#[derive(Default)]
pub struct FrameWatch {
    last_look: Option<Instant>,
    served: u64,
    asked: Option<Asked>,
    stall: Option<Stall>,
    last_sample: Option<Instant>,
}

/// Whether the display sleeps, as last heard. Asking macOS can take long (a saved trace of a freeze was in that call,
/// #251), so it's asked from a background thread, and only while the answer matters: the window looks covered, or a
/// frame is late.
#[derive(Default)]
pub struct Display {
    asking: bool,
    heard: Option<(Instant, bool)>,
}

impl Display {
    /// One look at `now`. True: ask, and hand the answer to `answer`.
    pub fn ask(&mut self, needed: bool, now: Instant) -> bool {
        if self.asking {
            return false;
        }
        if !needed {
            self.heard = None;
            return false;
        }
        self.asking = self.heard.is_none_or(|(at, _)| now.saturating_duration_since(at) >= IDLE_TICK);
        self.asking
    }

    pub fn answer(&mut self, asleep: bool, now: Instant) {
        self.asking = false;
        self.heard = Some((now, asleep));
    }

    /// None: not asked, or no answer yet.
    pub fn asleep(&self) -> Option<bool> {
        self.heard.map(|(_, asleep)| asleep)
    }

    /// For the log.
    fn words(&self) -> &'static str {
        match self.asleep() {
            Some(true) => "display asleep",
            Some(false) => "display awake",
            None => "display not asked",
        }
    }
}

impl FrameWatch {
    /// One look, at `now`. `served` counts the frame callbacks that have run; `watching`: the window is the active
    /// one and on screen, so its frames should be coming.
    pub fn look(&mut self, served: u64, watching: bool, now: Instant) -> Look {
        let late = self.last_look.is_some_and(|t| now.saturating_duration_since(t) > TICK_LATE);
        self.last_look = Some(now);
        let mut out = Look::default();
        if served != self.served {
            self.served = served;
            // one that came without a nudge: frames flow
            if self.asked.take().is_some_and(|a| !a.kicked)
                && let Some(st) = self.stall.take()
            {
                out.back = Some((now.saturating_duration_since(st.since), st.kicks));
            }
        }
        if !watching || late {
            if let Some(a) = &mut self.asked {
                a.since = None;
            }
            self.stall = None;
            return out;
        }
        match &mut self.asked {
            None => {
                self.asked = Some(Asked { since: Some(now), kicked: false });
                out.arm = true;
            }
            Some(a) => {
                let since = *a.since.get_or_insert(now);
                let kicks = self.stall.as_ref().map_or(0, |s| s.kicks);
                let wait = if kicks < QUICK_KICKS { KICK_AFTER } else { SLOW_KICK };
                if now.saturating_duration_since(since) >= wait {
                    a.kicked = true;
                    a.since = Some(now);
                    self.stall.get_or_insert(Stall { since, kicks: 0, reported: false }).kicks += 1;
                    out.kick = true;
                }
            }
        }
        if let Some(st) = &mut self.stall {
            let stalled = now.saturating_duration_since(st.since);
            if !st.reported && stalled >= REPORT_AFTER {
                st.reported = true;
                let sample = self.last_sample.is_none_or(|t| now.saturating_duration_since(t) >= SAMPLE_EVERY);
                if sample {
                    self.last_sample = Some(now);
                }
                out.report = Some(Report { stalled, kicks: st.kicks, sample });
            }
        }
        out
    }
}

// When the board last asked for a frame and last drew one, in milliseconds since the app started (0: never): the
// report says both, so a stall shows whether content was waiting.
static BOARD_WANTS: AtomicU64 = AtomicU64::new(0);
static BOARD_DREW: AtomicU64 = AtomicU64::new(0);

fn since_start() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// The board changed and wants a frame.
pub fn board_wants() {
    BOARD_WANTS.store(since_start(), Ordering::Relaxed);
}

/// The board is drawing a frame.
pub fn board_drew() {
    BOARD_DREW.store(since_start(), Ordering::Relaxed);
    DRAWN.fetch_add(1, Ordering::Relaxed);
}

/// Frames the root view has drawn since the app started.
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// The root view has waited seconds for a frame while it was the active window.
static VIEW_LATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The root view changed seconds ago and has not been drawn though the window was active: the watchdog's next look
/// draws it by hand and writes down what macOS thinks of the window.
pub fn view_late() {
    VIEW_LATE.store(true, Ordering::Relaxed);
}

/// What the window last looked like to AppKit, and when: the watchdog writes it on every look, the quit line reads it.
static LAST_SEEN: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);
/// The last presses and releases the window got.
static POINTER: std::sync::Mutex<std::collections::VecDeque<(Instant, String)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

/// A press or release reached the window: kept for the quit line (and written now under SB_INPUT_LOG).
pub fn pointer(what: String) {
    if input_log() {
        log::info!("input: {what}");
    }
    if let Ok(mut q) = POINTER.lock() {
        if q.len() == 8 {
            q.pop_front();
        }
        q.push_back((Instant::now(), what));
    }
}

/// For the log as the app quits: a quit because the window "froze" leaves here whether it was drawing, what AppKit
/// thought of it, and whether its clicks arrived.
pub fn quit_report() -> String {
    let seen = match LAST_SEEN.lock().ok().and_then(|g| g.clone()) {
        Some((at, line)) => format!("{:.1}s ago: {line}", at.elapsed().as_secs_f32()),
        None => "never looked".into(),
    };
    let pointer = match POINTER.lock() {
        Ok(q) if !q.is_empty() => q
            .iter()
            .map(|(at, what)| format!("{what} {:.1}s ago", at.elapsed().as_secs_f32()))
            .collect::<Vec<_>>()
            .join(", "),
        _ => "none".into(),
    };
    format!("{} frames in all; {}; the window {seen}; pointer: {pointer}", DRAWN.load(Ordering::Relaxed), board_state())
}

fn board_state() -> String {
    let now = since_start();
    let ago = |at: u64| match at {
        0 => "never".to_string(),
        at => format!("{:.1}s ago", now.saturating_sub(at) as f64 / 1000.),
    };
    let (wants, drew) = (BOARD_WANTS.load(Ordering::Relaxed), BOARD_DREW.load(Ordering::Relaxed));
    let waiting = if wants > drew { "a change is waiting to be drawn since" } else { "nothing waits; it last changed" };
    format!("the board: {waiting} {}, last drew {}", ago(wants), ago(drew))
}

/// Keep this for the life of the window's root view.
pub fn watch(window: &Window) -> Subscription {
    // Only the Mac window has stalled this way, and only there is the nudge known to restart frames.
    if cfg!(target_os = "macos") {
        window.on_next_frame(frames);
    }
    if input_log() {
        window.on_next_frame(|window, cx| {
            window
                .spawn(cx, async move |cx| {
                    let mut before = 0;
                    loop {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        let now = DRAWN.load(Ordering::Relaxed);
                        let line = cx.update(|window, _| describe(window)).unwrap_or_else(|e| format!("{e:#}"));
                        log::info!("diag: {} frames in 2s; {line}", now - before);
                        before = now;
                    }
                })
                .detach();
        });
    }
    window.observe_window_visibility(|v, window, cx| {
        if v.is_visible() {
            soon(window, cx);
        }
    })
}

/// The frame watchdog for one window, until it closes. It runs off a timer, never from a draw. Asking for a frame
/// callback is itself a call for a frame (GPUI wakes the display link for it), so an idle window in front answers
/// each one; a callback that does not come is a window that has stopped drawing, not one with nothing to draw.
fn frames(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let served = Rc::new(Cell::new(0u64));
            let mut watch = FrameWatch::default();
            let mut wait = TICK;
            let mut covered_since: Option<Instant> = None;
            let mut last_said: Option<Instant> = None;
            let display = Rc::new(RefCell::new(Display::default()));
            loop {
                cx.background_executor().timer(wait).await;
                let looked = cx.update(|window, cx| {
                    let asleep = display.borrow().asleep();
                    let says = display.borrow().words();
                    // macOS says the window is covered, so GPUI has stopped its display link, yet it is the key
                    // window of the active app: someone is using it. Draw it from here until that ends.
                    let looks_covered = covered_in_use(window);
                    let covered = looks_covered && asleep == Some(false);
                    if covered {
                        if covered_since.is_none() {
                            covered_since = Some(Instant::now());
                            if last_said.is_none_or(|t| t.elapsed() >= SAY_COVERED_EVERY) {
                                last_said = Some(Instant::now());
                                log::warn!(
                                    "window: macOS reports it covered though it is the key window of the active app; drawing it by timer. {}, {says}; in front: {}",
                                    describe(window),
                                    in_front(window)
                                );
                            }
                        }
                        poke(window);
                    } else if let Some(t) = covered_since.take() {
                        log::warn!("window: no longer reported covered, after {:.1}s", t.elapsed().as_secs_f32());
                    }
                    if let Ok(mut seen) = LAST_SEEN.lock() {
                        *seen = Some((Instant::now(), gist(window)));
                    }
                    if (window.visibility().is_visible() || covered) && VIEW_LATE.swap(false, Ordering::Relaxed) {
                        log::warn!(
                            "window: a change waited seconds for a frame; drawing it by hand. {}, {says}; in front: {}; {}",
                            describe(window),
                            in_front(window),
                            board_state()
                        );
                        nudge(window);
                    }
                    let front = window.is_window_active() && on_screen(window);
                    let watching = front && asleep != Some(true);
                    let look = watch.look(served.get(), watching, Instant::now());
                    // A frame that came is asked for again at once (`arm`): then nothing about the display matters.
                    if display.borrow_mut().ask(looks_covered || (front && !look.arm), Instant::now()) {
                        let (display, asked) =
                            (display.clone(), cx.background_executor().spawn(async { display_asleep() }));
                        cx.spawn(async move |_| {
                            let asleep = asked.await;
                            display.borrow_mut().answer(asleep, Instant::now());
                        })
                        .detach();
                    }
                    if look.arm {
                        let served = served.clone();
                        window.on_next_frame(move |_, _| served.set(served.get() + 1));
                    }
                    if look.kick {
                        nudge(window);
                    }
                    if let Some(r) = &look.report {
                        log::warn!(
                            "window: no frames for {:.0}s though it is the active window and the main thread is alive ({} nudges); {}, {says}; {}",
                            r.stalled.as_secs_f32(),
                            r.kicks,
                            describe(window),
                            board_state()
                        );
                        if r.sample {
                            // on a thread of its own: sampling takes seconds, and the main thread should show as it is
                            let _ = std::thread::Builder::new()
                                .name("sb-frames".into())
                                .spawn(|| crate::hang::capture("frames"));
                        }
                    }
                    if let Some((after, kicks)) = look.back {
                        log::warn!(
                            "window: frames stopped for {:.1}s and come again ({kicks} nudges)",
                            after.as_secs_f32()
                        );
                    }
                    // (covered with no answer about the display yet: look again soon)
                    (watching, looks_covered && asleep != Some(true))
                });
                match looked {
                    Ok((_, true)) => wait = PUMP,
                    Ok((watching, false)) => wait = next_look(watching),
                    // The window is in the middle of an update (a look that ran inside one) or is closing: look
                    // again later. A closed window ends the task with it.
                    Err(_) => wait = IDLE_TICK,
                }
            }
        })
        .detach();
}

/// AppKit can already see a window on a waking display before GPUI catches up.
fn can_draw(visible: bool, native_visible: impl FnOnce() -> bool) -> bool {
    visible || native_visible()
}

pub fn drawing(window: &Window) -> bool {
    can_draw(window.visibility().is_visible(), || on_screen(window) || covered_in_use(window))
}

/// Draws the window now and a few more times over the next seconds: by an ordinary frame when they come, else by a
/// nudge.
pub fn soon(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let mut slept = 0;
            for at in std::iter::once(0).chain(AGAIN) {
                cx.background_executor().timer(Duration::from_millis(at.saturating_sub(slept))).await;
                slept = slept.max(at);
                let came = Rc::new(Cell::new(false));
                let asked = cx.update(|window, _| {
                    if at > 0 && !drawing(window) {
                        return false;
                    }
                    let came = came.clone();
                    window.refresh();
                    window.on_next_frame(move |_, _| came.set(true));
                    true
                });
                if !asked.unwrap_or(false) {
                    break;
                }
                loop {
                    let asked_at = Instant::now();
                    cx.background_executor().timer(PATIENCE).await;
                    slept += PATIENCE.as_millis() as u64;
                    if came.get() {
                        break;
                    }
                    // This look came late: the main thread was busy, and the frame may be next in its queue. Wait again.
                    if asked_at.elapsed() < PATIENCE * 2 {
                        #[cfg(test)]
                        tests::NUDGED.with(|n| n.set(n.get() + 1));
                        let _ = cx.update(|window, _| nudge(window));
                        break;
                    }
                }
            }
        })
        .detach();
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // objc 0.2's msg_send! checks a cfg newer rustc does not know
mod mac {
    use gpui::Window;
    use objc::runtime::{BOOL, NO, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// NSWindowOcclusionStateVisible.
    const OCCLUSION_VISIBLE: usize = 1 << 1;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayIsAsleep(display: u32) -> u32;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut Object;
    }

    fn view(window: &Window) -> Option<*mut Object> {
        // the trait's handle (GPUI's own method of this name is its window id)
        let h = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(h) = h.as_raw() else { return None };
        Some(h.ns_view.as_ptr() as *mut Object)
    }

    pub fn nudge(window: &mut Window) {
        window.refresh();
        let Some(view) = view(window) else { return };
        // SAFETY: GPUI's own NSView, alive while the window is; messages to it on the main thread, where we are.
        unsafe {
            let _: () = msg_send![view, setNeedsDisplay: YES];
            let layer: *mut Object = msg_send![view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setNeedsDisplay];
            }
        }
    }

    /// Asks the layer to display, as a resize does: GPUI draws a frame then if anything changed, and nothing if not.
    pub fn poke(window: &Window) {
        let Some(view) = view(window) else { return };
        // SAFETY: as in `nudge`.
        unsafe {
            let layer: *mut Object = msg_send![view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setNeedsDisplay];
            }
        }
    }

    /// Whether the main display sleeps. This can block, so it's never called on the main thread.
    pub fn display_asleep() -> bool {
        // SAFETY: neither call takes a pointer or belongs to AppKit.
        unsafe { CGDisplayIsAsleep(CGMainDisplayID()) != 0 }
    }

    /// The window is the key window of the active app and not minimized, and AppKit still says it is not visible.
    /// GPUI stops drawing a window AppKit calls covered; unless its display sleeps, this one is being used, so it
    /// must draw.
    pub fn covered_in_use(window: &Window) -> bool {
        let Some(view) = view(window) else { return false };
        // SAFETY: as in `nudge`; the window and the app are nil-checked.
        unsafe {
            let win: *mut Object = msg_send![view, window];
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            if win.is_null() || app.is_null() {
                return false;
            }
            let occlusion: usize = msg_send![win, occlusionState];
            if occlusion & OCCLUSION_VISIBLE != 0 {
                return false;
            }
            let key: BOOL = msg_send![win, isKeyWindow];
            let mini: BOOL = msg_send![win, isMiniaturized];
            let active: BOOL = msg_send![app, isActive];
            key != NO && mini == NO && active != NO
        }
    }

    /// The windows in front of this one that cover a good part of it: which app, which level, where. For the log,
    /// when macOS calls the window covered while it is in use. Names and frames only, which need no permission.
    pub fn in_front(window: &Window) -> String {
        const ABOVE: u32 = 1 << 1; // kCGWindowListOptionOnScreenAboveWindow
        let Some(view) = view(window) else { return "no view".into() };
        // SAFETY: as in `nudge`. The list is a CFArray of CFDictionary, read as the NSArray and NSDictionary they
        // bridge to; every value is nil-checked, and the list is released when read.
        unsafe {
            let win: *mut Object = msg_send![view, window];
            if win.is_null() {
                return "no window".into();
            }
            let number: isize = msg_send![win, windowNumber];
            let list = CGWindowListCopyWindowInfo(ABOVE, number as u32);
            if list.is_null() {
                return "unknown".into();
            }
            let key = |name: &str| -> *mut Object {
                let s = std::ffi::CString::new(name).unwrap_or_default();
                msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()]
            };
            let num = |d: *mut Object, name: &str| -> f64 {
                let v: *mut Object = msg_send![d, objectForKey: key(name)];
                if v.is_null() { 0. } else { msg_send![v, doubleValue] }
            };
            let count: usize = msg_send![list, count];
            let mut out = Vec::new();
            for i in 0..count {
                let w: *mut Object = msg_send![list, objectAtIndex: i];
                let b: *mut Object = msg_send![w, objectForKey: key("kCGWindowBounds")];
                if b.is_null() {
                    continue;
                }
                let (bw, bh) = (num(b, "Width"), num(b, "Height"));
                if bw * bh < 200. * 200. {
                    continue;
                }
                let owner: *mut Object = msg_send![w, objectForKey: key("kCGWindowOwnerName")];
                let owner = if owner.is_null() {
                    "?".to_string()
                } else {
                    let c: *const std::os::raw::c_char = msg_send![owner, UTF8String];
                    if c.is_null() { "?".into() } else { std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned() }
                };
                out.push(format!(
                    "{owner} (level {}, {}x{} at {},{}, alpha {:.2})",
                    num(w, "kCGWindowLayer"),
                    bw,
                    bh,
                    num(b, "X"),
                    num(b, "Y"),
                    num(w, "kCGWindowAlpha")
                ));
                if out.len() == 8 {
                    break;
                }
            }
            let _: () = msg_send![list, release];
            if out.is_empty() { "nothing large".into() } else { out.join("; ") }
        }
    }

    /// AppKit shows the window (not covered, not on another Space, not minimized).
    pub fn on_screen(window: &Window) -> bool {
        let Some(view) = view(window) else { return false };
        // SAFETY: as in `nudge`; the view's window is nil-checked.
        unsafe {
            let win: *mut Object = msg_send![view, window];
            if win.is_null() {
                return false;
            }
            let occlusion: usize = msg_send![win, occlusionState];
            occlusion & OCCLUSION_VISIBLE != 0
        }
    }

    /// What AppKit says about the window and the screens, for a line in the log. Only when one is written: the
    /// screens are a question about the displays.
    pub fn describe(window: &Window) -> String {
        let gist = gist(window);
        let Some(view) = view(window) else { return gist };
        // SAFETY: as in `nudge`; a message to a nil window or list answers nil or 0.
        unsafe {
            let win: *mut Object = msg_send![view, window];
            let screen: *mut Object = msg_send![win, screen];
            let screens: *mut Object = msg_send![class!(NSScreen), screens];
            let count: usize = msg_send![screens, count];
            format!("{gist}, has a screen {} of {count}", !screen.is_null())
        }
    }

    /// What the window itself knows, which costs next to nothing: kept at every look for the quit line.
    pub fn gist(window: &Window) -> String {
        let gpui = format!("gpui: active {}, visible {}", window.is_window_active(), window.visibility().is_visible());
        let Some(view) = view(window) else { return format!("{gpui}; no view") };
        // SAFETY: as in `nudge`; every object is nil-checked before it is messaged for anything but a count.
        unsafe {
            let win: *mut Object = msg_send![view, window];
            if win.is_null() {
                return format!("{gpui}; the view has no window");
            }
            let yes = |b: BOOL| b != NO;
            let occlusion: usize = msg_send![win, occlusionState];
            let visible: BOOL = msg_send![win, isVisible];
            let key: BOOL = msg_send![win, isKeyWindow];
            let mini: BOOL = msg_send![win, isMiniaturized];
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            let app_active: BOOL = if app.is_null() { NO } else { msg_send![app, isActive] };
            format!(
                "{gpui}; AppKit: occlusion {occlusion:#x} (visible {}), on screen {}, key {}, minimized {}, app active {}",
                occlusion & OCCLUSION_VISIBLE != 0,
                yes(visible),
                yes(key),
                yes(mini),
                yes(app_active)
            )
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::poke;
#[cfg(target_os = "macos")]
use mac::{covered_in_use, describe, display_asleep, gist, in_front, nudge, on_screen};

#[cfg(not(target_os = "macos"))]
fn nudge(window: &mut Window) {
    window.refresh();
}

// The watchdog only runs on a Mac; these keep `frames` compiling elsewhere.
#[cfg(not(target_os = "macos"))]
fn on_screen(_: &Window) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn describe(_: &Window) -> String {
    String::new()
}

#[cfg(not(target_os = "macos"))]
fn gist(_: &Window) -> String {
    String::new()
}

#[cfg(not(target_os = "macos"))]
fn display_asleep() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn covered_in_use(_: &Window) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn in_front(_: &Window) -> String {
    String::new()
}

#[cfg(not(target_os = "macos"))]
pub fn poke(_: &Window) {}

/// SB_INPUT_LOG=1 writes every press, release and tab change to the log: for chasing clicks that do nothing.
pub fn input_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SB_INPUT_LOG").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Nudges `soon` has given.
        pub(super) static NUDGED: Cell<u32> = const { Cell::new(0) };
    }

    struct Empty;
    impl gpui::Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    /// Ten seconds after the window came back, with ordinary frames coming or not: the nudges it got.
    fn nudges_after_coming_back(frames: bool, cx: &mut gpui::TestAppContext) -> u32 {
        NUDGED.with(|n| n.set(0));
        let w = cx.add_window(|_, _| Empty);
        w.update(cx, |_, window, cx| soon(window, cx)).unwrap();
        assert_eq!(NUDGED.with(Cell::get), 0, "a nudge before an ordinary frame had its chance");
        for _ in 0..200 {
            cx.run_until_parked();
            if frames {
                w.update(cx, |_, window, cx| window.simulate_next_frame(cx)).unwrap();
            }
            cx.executor().advance_clock(ms(50));
        }
        cx.run_until_parked();
        NUDGED.with(Cell::get)
    }

    /// A nudge while ordinary frames are on their way to the screen can leave the old picture up for good.
    #[gpui::test]
    fn a_window_that_comes_back_drawing_is_never_nudged(cx: &mut gpui::TestAppContext) {
        assert_eq!(nudges_after_coming_back(true, cx), 0);
    }

    #[gpui::test]
    fn a_window_that_comes_back_without_frames_is_nudged_each_time(cx: &mut gpui::TestAppContext) {
        assert_eq!(nudges_after_coming_back(false, cx), 4);
    }

    #[test]
    fn a_visible_window_on_either_report_keeps_drawing() {
        assert!(can_draw(true, || panic!("no native check needed")));
        assert!(can_draw(false, || true));
        assert!(!can_draw(false, || false));
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn frames_that_come_are_asked_for_again_and_nothing_else() {
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        for i in 0..20 {
            // each one asked for has come by the next look
            let look = w.look(u64::from(i), true, t0 + TICK * i);
            assert_eq!(look, Look { arm: true, ..Look::default() }, "look {i}");
        }
    }

    #[test]
    fn a_frame_that_never_comes_is_nudged_after_a_second_and_reported_once() {
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        assert!(w.look(0, true, t0).arm);
        assert_eq!(w.look(0, true, t0 + ms(500)), Look::default(), "half a second is no stall");
        assert_eq!(w.look(0, true, t0 + ms(1000)), Look { kick: true, ..Look::default() });
        assert_eq!(w.look(0, true, t0 + ms(1500)), Look::default(), "one nudge a second");
        assert_eq!(w.look(0, true, t0 + ms(2000)), Look { kick: true, ..Look::default() });
        assert_eq!(w.look(0, true, t0 + ms(2500)), Look::default());
        let look = w.look(0, true, t0 + ms(3000));
        assert_eq!(
            look,
            Look { kick: true, report: Some(Report { stalled: ms(3000), kicks: 3, sample: true }), ..Look::default() }
        );
        // a long stall: reported once, nudged at a bounded rate
        let (mut kicks, mut reports) = (3, 0);
        for i in 7..=240 {
            let look = w.look(0, true, t0 + TICK * i);
            kicks += u32::from(look.kick);
            reports += u32::from(look.report.is_some());
            assert!(!look.arm && look.back.is_none());
        }
        assert_eq!(reports, 0, "one report per stall");
        assert_eq!(kicks, QUICK_KICKS + 22, "every second ten times, then every five seconds for 110 s");
    }

    #[test]
    fn a_nudged_frame_keeps_the_stall_open_until_one_comes_by_itself() {
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        assert!(w.look(0, true, t0).arm);
        w.look(0, true, t0 + ms(500));
        assert!(w.look(0, true, t0 + ms(1000)).kick);
        // the nudge drew a frame, which ran the callback: asked again, and the stall is not over
        assert_eq!(w.look(1, true, t0 + ms(1500)), Look { arm: true, ..Look::default() });
        w.look(1, true, t0 + ms(2000));
        assert!(w.look(1, true, t0 + ms(2500)).kick, "still no frame by itself");
        let look = w.look(2, true, t0 + ms(3000));
        assert!(look.arm && look.report.is_some_and(|r| r.kicks == 2 && r.sample), "three seconds in");
        // this one comes without a nudge: the link runs again
        assert_eq!(w.look(3, true, t0 + ms(3500)), Look { arm: true, back: Some((ms(3500), 2)), ..Look::default() });
        assert_eq!(w.look(4, true, t0 + ms(4000)), Look { arm: true, ..Look::default() });
    }

    #[test]
    fn a_window_that_is_not_in_front_or_not_on_screen_is_left_alone() {
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        for i in 0..40 {
            assert_eq!(w.look(0, false, t0 + TICK * i), Look::default());
        }
        // in front again: the wait starts now, not when it left
        let t1 = t0 + TICK * 40;
        assert!(w.look(0, true, t1).arm);
        assert_eq!(w.look(0, true, t1 + ms(500)), Look::default());
        assert!(w.look(0, true, t1 + ms(1000)).kick);
        // hidden in the middle of a stall: dropped, and no word when frames return
        assert_eq!(w.look(0, false, t1 + ms(1500)), Look::default());
        assert_eq!(w.look(1, true, t1 + ms(2000)), Look { arm: true, ..Look::default() });
    }

    #[test]
    fn a_window_behind_is_looked_at_less_often_and_watched_again_when_it_returns() {
        assert_eq!(next_look(true), TICK);
        assert_eq!(next_look(false), IDLE_TICK);
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        for i in 0..10 {
            assert_eq!(w.look(0, false, t0 + IDLE_TICK * i), Look::default());
        }
        // in front again, seen at the next slow look: that look judges nothing (it came late), the next one asks
        let t1 = t0 + IDLE_TICK * 10;
        assert_eq!(w.look(0, true, t1), Look::default());
        assert!(w.look(0, true, t1 + TICK).arm);
        assert_eq!(w.look(1, true, t1 + TICK * 2), Look { arm: true, ..Look::default() }, "frames come: no nudge");
    }

    #[test]
    fn a_late_look_says_the_main_thread_was_busy_and_judges_nothing() {
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        assert!(w.look(0, true, t0).arm);
        // the main thread was stuck for ten seconds (or the computer slept): no frame could come
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(w.look(0, true, t1), Look::default());
        assert_eq!(w.look(0, true, t1 + ms(500)), Look::default(), "the wait starts over");
        assert!(w.look(0, true, t1 + ms(1500)).kick);
    }

    #[test]
    fn the_display_is_only_asked_about_while_frames_are_late() {
        let (mut d, mut w) = (Display::default(), FrameWatch::default());
        let t0 = Instant::now();
        // frames come: never asked
        for i in 0..20 {
            let look = w.look(u64::from(i), true, t0 + TICK * i);
            assert!(!d.ask(!look.arm, t0 + TICK * i), "look {i}");
        }
        // one is late: asked at the look before the first nudge, and not again while the answer is on its way
        let t1 = t0 + TICK * 20;
        let look = w.look(19, true, t1);
        assert!(!look.arm && !look.kick && d.ask(!look.arm, t1));
        assert_eq!(d.asleep(), None);
        assert!(!d.ask(true, t1 + Duration::from_secs(60)));
        d.answer(true, t1 + ms(100));
        assert_eq!(d.asleep(), Some(true));
        // asleep: asked again every two seconds until it wakes
        assert!(!d.ask(true, t1 + ms(600)));
        assert!(d.ask(true, t1 + ms(2100)));
        d.answer(false, t1 + ms(2200));
        assert_eq!(d.asleep(), Some(false));
        // nobody needs it any more: forgotten, so an old answer is never used
        assert!(!d.ask(false, t1 + ms(2600)));
        assert_eq!(d.asleep(), None);
    }

    #[test]
    fn a_second_stall_soon_after_is_reported_but_not_sampled() {
        let mut w = FrameWatch::default();
        let t0 = Instant::now();
        let stall = |w: &mut FrameWatch, from: Instant, served: u64| {
            let mut report = None;
            for i in 0..=8 {
                if let Some(r) = w.look(served, true, from + TICK * i).report {
                    report = Some(r.sample);
                }
            }
            // the nudged frame, then one by itself, which ends it
            w.look(served + 1, true, from + TICK * 9);
            assert!(w.look(served + 2, true, from + TICK * 10).back.is_some());
            report
        };
        assert_eq!(stall(&mut w, t0, 0), Some(true));
        assert_eq!(stall(&mut w, t0 + Duration::from_secs(60), 2), Some(false));
        assert_eq!(stall(&mut w, t0 + SAMPLE_EVERY + Duration::from_secs(60), 4), Some(true));
    }
}
