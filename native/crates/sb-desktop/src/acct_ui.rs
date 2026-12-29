//! What every accounts view draws with: an agent's mark in a profile's color, the limit meter (it fills from where it
//! was, never replays on a redraw), a window as "label, meter, number", and the reduced-motion switch.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnimationExt, Div, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
    relative, svg,
};
use sb_core::Tone;
use sb_core::accounts::{Account, Color, Runs, Shape, State, Win};

use crate::provider_icons;
use crate::theme::{NUM, Theme};

/// How long a meter takes to fill, and the gap between rows that fill one after another.
pub const FILL: Duration = Duration::from_millis(700);
pub const STAGGER_MS: u64 = 50;

/// The user asked the system for less motion (macOS: Accessibility > Display > Reduce motion; Windows: Accessibility >
/// Visual effects > Animation effects; GNOME: Accessibility > Reduce animation). SB_REDUCE_MOTION=1 forces it, for
/// checking.
/// Read again at most every 2 seconds: it is asked on every frame that draws a meter.
pub fn reduce_motion() -> bool {
    SEEN.with(|c| match c.get() {
        Some((at, on)) if at.elapsed().as_secs() < 2 => on,
        _ => {
            let on = read_reduce_motion();
            c.set(Some((std::time::Instant::now(), on)));
            on
        }
    })
}

thread_local! {
    static SEEN: std::cell::Cell<Option<(std::time::Instant, bool)>> = const { std::cell::Cell::new(None) };
}

/// What the desktop said about less motion, once it was asked (`ask_desktop`).
#[cfg(target_os = "linux")]
static LESS: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// On Linux a program has to be started to know this, so ask away from the screen's thread when setup
/// or the board opens or regains focus. Hold still until it answers or the two-second timeout expires.
pub fn ask_desktop<T: 'static>(cx: &mut gpui::Context<T>) {
    #[cfg(target_os = "linux")]
    {
        static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if ASKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let less = cx
                .background_executor()
                .spawn(async move {
                    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
                    if desktop.split(':').any(|name| name.eq_ignore_ascii_case("KDE")) {
                        for exe in ["/usr/bin/kreadconfig6", "/usr/bin/kreadconfig5"] {
                            if !std::path::Path::new(exe).is_file() {
                                continue;
                            }
                            let mut ask = sb_core::quiet::command(exe);
                            ask.args([
                                "--file",
                                "kdeglobals",
                                "--group",
                                "KDE",
                                "--key",
                                "AnimationDurationFactor",
                                "--default",
                                "1",
                            ]);
                            return said_within(ask, Duration::from_secs(2)).as_deref().and_then(plasma_motion);
                        }
                        return None;
                    }
                    let mut ask = sb_core::quiet::command("/usr/bin/gsettings");
                    ask.args(["get", "org.gnome.desktop.interface", "enable-animations"]);
                    said_within(ask, Duration::from_secs(2)).as_deref().and_then(motion_setting)
                })
                .await;
            if let Some(value) = less {
                *LESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
            }
            ASKED.store(false, std::sync::atomic::Ordering::Relaxed);
            SEEN.with(|c| c.set(None));
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cx;
}

#[cfg(target_os = "linux")]
fn motion_setting(output: &str) -> Option<bool> {
    match output.trim() {
        "true" => Some(false),
        "false" => Some(true),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn plasma_motion(output: &str) -> Option<bool> {
    let factor = output.trim().parse::<f32>().ok()?;
    (factor.is_finite() && factor >= 0.).then_some(factor == 0.)
}

#[cfg(any(windows, test))]
fn windows_reduced_motion(read_ok: i32, animations: i32) -> bool {
    read_ok != 0 && animations == 0
}

#[test]
fn windows_animation_setting_only_counts_after_a_successful_read() {
    assert!(windows_reduced_motion(1, 0));
    assert!(!windows_reduced_motion(1, 1));
    assert!(!windows_reduced_motion(0, 0));
}

#[cfg(target_os = "linux")]
fn desktop_motion(less: Option<bool>) -> bool {
    less.unwrap_or(true)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn still_while_reading_motion_preference() {
    assert_eq!(motion_setting("false\n"), Some(true));
    assert_eq!(motion_setting("true"), Some(false));
    assert_eq!(motion_setting(""), None);
    assert_eq!(plasma_motion("0.0\n"), Some(true));
    assert_eq!(plasma_motion("0.5"), Some(false));
    assert_eq!(plasma_motion("NaN"), None);
    assert!(desktop_motion(None));
    assert!(desktop_motion(Some(true)));
    assert!(!desktop_motion(Some(false)));
}

/// What a program prints. None if it can't be started or isn't done in time: then it's ended.
#[cfg(target_os = "linux")]
fn said_within(mut cmd: std::process::Command, limit: Duration) -> Option<String> {
    use std::io::{ErrorKind, Read};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::Stdio;

    // Only a boolean or a number is expected. A descendant can keep stdout open even after the program exits.
    let (mut output, writer) = UnixStream::pair().ok()?;
    output.set_nonblocking(true).ok()?;
    let mut child = cmd.stdin(Stdio::null()).stdout(OwnedFd::from(writer)).stderr(Stdio::null()).spawn().ok()?;
    drop(cmd);
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let mut bytes = Vec::new();
                match output.by_ref().take(129).read_to_end(&mut bytes) {
                    Ok(n) if n <= 128 => return String::from_utf8(bytes).ok(),
                    Err(e) if e.kind() == ErrorKind::WouldBlock && bytes.len() <= 128 => {
                        return String::from_utf8(bytes).ok();
                    }
                    _ => return None,
                }
            }
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn a_program_that_hangs_is_ended() {
    let cmd = |p: &str, a: &str| {
        let mut c = sb_core::quiet::command(p);
        c.arg(a);
        c
    };
    assert_eq!(said_within(cmd("echo", "false"), Duration::from_secs(10)).as_deref(), Some("false\n"));
    let start = std::time::Instant::now();
    assert_eq!(said_within(cmd("sleep", "30"), Duration::from_millis(100)), None);
    assert!(start.elapsed() < Duration::from_secs(20));
    let mut failed = cmd("sh", "-c");
    failed.arg("echo true && exit 1");
    assert_eq!(said_within(failed, Duration::from_secs(2)), None);
    assert_eq!(said_within(cmd("echo", &"x".repeat(200)), Duration::from_secs(2)), None);
    assert_eq!(said_within(cmd("no-such-program", ""), Duration::from_secs(1)), None);
}

#[allow(unexpected_cfgs)] // objc 0.2's msg_send! checks a cfg newer rustc does not know
fn read_reduce_motion() -> bool {
    if std::env::var("SB_REDUCE_MOTION").is_ok_and(|v| v == "1") {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        use objc::{class, msg_send, sel, sel_impl};
        // SAFETY: a read-only property of the shared workspace, answered on any thread.
        unsafe {
            let ws: *mut objc::runtime::Object = msg_send![class!(NSWorkspace), sharedWorkspace];
            if ws.is_null() {
                return false;
            }
            let on: objc::runtime::BOOL = msg_send![ws, accessibilityDisplayShouldReduceMotion];
            on != objc::runtime::NO
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, out: *mut core::ffi::c_void, change: u32) -> i32;
        }
        const GET_CLIENT_AREA_ANIMATION: u32 = 0x1042;
        let mut on: i32 = 1;
        // SAFETY: this action writes one BOOL to `out`, which outlives the call, and changes nothing.
        let ok = unsafe { SystemParametersInfoW(GET_CLIENT_AREA_ANIMATION, 0, (&raw mut on).cast(), 0) };
        windows_reduced_motion(ok, on)
    }
    #[cfg(target_os = "linux")]
    {
        desktop_motion(*LESS.lock().unwrap_or_else(|e| e.into_inner()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    false
}

/// The design's ease: cubic-bezier(.22, 1, .36, 1), close enough as an ease-out quint.
pub fn ease(x: f32) -> f32 {
    1. - (1. - x.clamp(0., 1.)).powi(5)
}

/// A profile color as the theme draws it.
pub fn color(c: Color, t: &Theme) -> Hsla {
    gpui::rgb(c.rgb(t.dark)).into()
}

pub fn tone_color(t: &Theme, tone: Tone) -> Hsla {
    match tone {
        Tone::Ok => t.fill,
        Tone::Warn => t.cold,
        Tone::Bad => t.bad,
    }
}

/// The number's color: ink while fine, the tone past 80.
pub fn value_color(t: &Theme, tone: Tone) -> Hsla {
    match tone {
        Tone::Ok => t.ink,
        Tone::Warn => t.cold,
        Tone::Bad => t.bad,
    }
}

fn shape_icon(s: Shape, outline: bool) -> &'static str {
    match (s, outline) {
        (Shape::Circle, false) => "icons/agent-circle.svg",
        (Shape::Hexagon, false) => "icons/agent-hex.svg",
        (Shape::Gem, false) => "icons/agent-gem.svg",
        (Shape::Square, false) => "icons/agent-square.svg",
        (Shape::Circle, true) => "icons/agent-circle-o.svg",
        (Shape::Hexagon, true) => "icons/agent-hex-o.svg",
        (Shape::Gem, true) => "icons/agent-gem-o.svg",
        (Shape::Square, true) => "icons/agent-square-o.svg",
    }
}

/// The built-in shape and what's written on it, or None when the agent isn't known (shown as our plain chat bubble).
fn built_in(runs: &Runs) -> Option<(Shape, &'static str)> {
    match runs {
        Runs::Agent(a) => Some((a.shape(), a.letter())),
        Runs::OwnApi => Some((Shape::Square, "{}")),
        Runs::Unknown(_) => None,
    }
}

/// Plain chat bubble for a chat whose agent is not known (never the wrong provider).
fn unknown_bubble(size: f32, ink: Hsla) -> Div {
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path("icons/agent-chat.svg").size(px(size)).text_color(ink))
}

/// An agent's mark: the provider's own icon as it is (provider_icons.rs), else the built-in shape filled with the
/// profile's color, the letter on it (or our plain chat bubble when the agent is not known).
pub fn mark(t: &Theme, runs: impl Into<Runs>, c: Color, size: f32) -> Div {
    let runs = runs.into();
    if let Some(d) = provider_icons::icon(&runs, t.dark, size) {
        return d;
    }
    let Some((shape, letter)) = built_in(&runs) else {
        return unknown_bubble(size, t.dim);
    };
    let ink: Hsla = gpui::rgb(Color::letter_rgb(t.dark)).into();
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(shape_icon(shape, false)).absolute().top_0().left_0().size(px(size)).text_color(color(c, t)))
        .child(
            div()
                .relative()
                .font_family(NUM)
                .font_weight(FontWeight::BOLD)
                .text_size(crate::ui::font((size * 0.46).max(7.)))
                .line_height(crate::ui::font(size))
                .text_color(ink)
                .child(letter),
        )
}

/// Only peers of the same provider need a color dot.
pub fn usage_mark(t: &Theme, runs: Runs, c: Color, size: f32, multiple: bool) -> Div {
    if multiple { color_mark(t, runs, c, size) } else { outline_mark(t, runs, size, t.ink) }
}

pub fn acct_mark(t: &Theme, a: &Account, size: f32) -> gpui::Stateful<Div> {
    let runs = a.runs();
    let tip = crate::ui::tip_text(runs.name().to_string());
    color_mark(t, runs, a.color, size).id(SharedString::from(format!("whose-{}", a.id))).tooltip(tip)
}

/// An agent's mark with an account's color. A provider's own icon never takes that color: it's a dot beside the icon,
/// outside the clear space an icon asks for. A built-in shape is filled with it, and keeps the dot's room where there's a
/// folder with icons, so the names stay in line and nothing moves once they're read.
pub fn color_mark(t: &Theme, runs: Runs, c: Color, size: f32) -> Div {
    let (gap, dot) = (px(size * 0.41), px((size * 0.32).clamp(8., 10.)));
    let row = || div().flex_none().flex().items_center().gap(gap);
    match provider_icons::icon(&runs, t.dark, size) {
        Some(icon) => row().child(icon).child(div().flex_none().size(dot).rounded_full().bg(color(c, t))),
        None if provider_icons::folder_there() => {
            row().child(mark(t, runs, c, size)).child(div().flex_none().size(dot))
        }
        None => mark(t, runs, c, size),
    }
}

/// The agent's mark beside a name or a group's header: the provider's own icon, else the built-in shape as an outline
/// in `ink` (or our plain chat bubble when the agent is not known).
pub fn outline_mark(t: &Theme, runs: impl Into<Runs>, size: f32, ink: Hsla) -> Div {
    let runs = runs.into();
    if let Some(d) = provider_icons::icon(&runs, t.dark, size) {
        return d;
    }
    let Some((shape, letter)) = built_in(&runs) else {
        return unknown_bubble(size, ink);
    };
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(shape_icon(shape, true)).absolute().top_0().left_0().size(px(size)).text_color(ink))
        .child(
            div()
                .relative()
                .font_family(NUM)
                .font_weight(FontWeight::BOLD)
                .text_size(crate::ui::font((size * 0.45).max(6.)))
                .line_height(crate::ui::font(size))
                .text_color(ink)
                .child(letter),
        )
}

/// The mark before a chat's title, the same size everywhere: beside the title's first line, `line` px high.
pub fn chat_mark(t: &Theme, runs: Runs, line: f32) -> Div {
    div().flex_none().h(px(line)).flex().items_center().child(outline_mark(t, runs, 14., t.dim))
}

/// The same where nothing around it says the provider: its tooltip does, and a screen reader, once per chat.
pub fn said_mark(t: &Theme, runs: Runs, line: f32) -> gpui::Stateful<Div> {
    let name = SharedString::from(runs.name().to_string());
    let mark = chat_mark(t, runs, line).id("runs-on").role(gpui::Role::Image).aria_label(name.clone());
    mark.tooltip(crate::ui::tip_text(name))
}

thread_local! {
    /// Per meter: the epoch it was drawn in, and the value it filled from and to.
    static METERS: RefCell<HashMap<SharedString, (u64, f32, f32)>> = RefCell::new(HashMap::new());
}

/// Where a meter fills from: zero the first time it is drawn in `epoch` (a panel that just opened), else the value
/// it showed last, so a live update moves on from there and a redraw changes nothing.
fn meter_from(id: &SharedString, epoch: u64, to: f32) -> f32 {
    METERS.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry(id.clone()).or_insert((epoch, 0., to));
        if e.0 != epoch {
            *e = (epoch, 0., to);
        } else if (e.2 - to).abs() > 0.0005 {
            *e = (epoch, e.2, to);
        }
        e.1
    })
}

/// A limit meter. `id` names it across redraws, `epoch` says when it was opened (0: always there), `delay` staggers
/// rows. `tick` is the even pace (0 to 1). `absent`: the plan has no such window, a dashed track.
#[allow(clippy::too_many_arguments)]
pub fn meter(
    t: &Theme,
    id: impl Into<SharedString>,
    epoch: u64,
    delay_ms: u64,
    frac: f32,
    fill: Hsla,
    tick: Option<f32>,
    h: f32,
    absent: bool,
) -> Div {
    let base = div().relative().w_full().h(px(h)).flex_none();
    if absent {
        let mut dash = div().absolute().inset_0().flex().gap(px(4.)).overflow_hidden().opacity(0.7);
        for _ in 0..40 {
            dash = dash.child(div().flex_none().w(px(4.)).h_full().rounded(px(1.)).bg(t.track));
        }
        return base.child(dash);
    }
    let to = frac.clamp(0., 1.);
    let id: SharedString = id.into();
    let from = meter_from(&id, epoch, to);
    let bar = div().absolute().top_0().left_0().h_full().rounded_full().bg(fill);
    let bar = if reduce_motion() || (from - to).abs() < 0.0005 {
        bar.w(relative(to)).into_any_element()
    } else {
        let total = FILL.as_millis() as u64 + delay_ms;
        let wait = delay_ms as f32 / total as f32;
        bar.with_animation(
            SharedString::from(format!("{id}-{epoch}-{from:.4}-{to:.4}")),
            gpui::Animation::new(Duration::from_millis(total))
                .with_easing(move |x| if x <= wait { 0. } else { ease((x - wait) / (1. - wait)) }),
            move |d, k| d.w(relative(from + (to - from) * k)),
        )
        .into_any_element()
    };
    base.rounded_full().bg(t.track).child(bar).when_some(tick, |d, k| {
        d.child(
            div().absolute().top(px(-2.)).h(px(h + 4.)).w(px(2.)).left(relative(k.clamp(0., 1.))).bg(t.ink.alpha(0.55)),
        )
    })
}

/// A window's meter as it is drawn everywhere.
pub fn win_meter(t: &Theme, id: impl Into<SharedString>, epoch: u64, delay: u64, w: &Win, h: f32) -> Div {
    meter(t, id, epoch, delay, w.frac(), tone_color(t, w.tone()), w.pace, h, w.absent)
}

/// A number in mono, bold, colored by its tone.
pub fn value(t: &Theme, text: impl Into<SharedString>, tone: Tone, size: f32) -> Div {
    div()
        .flex_none()
        .font_family(NUM)
        .font_weight(FontWeight::BOLD)
        .text_size(crate::ui::font(size))
        .text_color(value_color(t, tone))
        .child(text.into())
}

/// "This chat": accent text in an accent ring, pill shaped.
pub fn this_chat(t: &Theme) -> Div {
    div()
        .flex_none()
        .h(crate::ui::font(18.))
        .px(px(7.))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(t.accent)
        .text_size(crate::ui::font(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(t.accent)
        .child("This chat")
}

/// The state pill of the Accounts table: a dot and the word, on a tint of its color.
pub fn state_pill(t: &Theme, a: &Account, now: f64) -> Div {
    let (word, c): (String, Hsla) = if a.limit(now).is_some() && a.state.ok() {
        ("Limit reached".into(), t.bad)
    } else if a.state.alarm() {
        (a.word(), t.bad)
    } else if a.state == State::SignedIn {
        (a.word(), t.warm)
    } else {
        (a.word(), t.dim)
    };
    div()
        .flex_none()
        .h(crate::ui::font(24.))
        .px(px(9.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .bg(c.alpha(if t.dark { 0.16 } else { 0.12 }))
        .text_size(crate::ui::font(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if c == t.warm && !t.dark { gpui::rgb(0x23804A).into() } else { c })
        .child(div().size(px(6.)).rounded_full().bg(c))
        .child(word)
}

/// The quiet run lamp's color for counts.
pub fn run_text(t: &Theme, text: impl Into<SharedString>, running: bool) -> Div {
    div()
        .flex_none()
        .text_size(crate::ui::font(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(if running { t.run } else { t.dim })
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_agent_has_no_provider_shape_and_uses_plain_chat_bubble() {
        assert_eq!(built_in(&Runs::Unknown(None)), None);
        assert_eq!(built_in(&Runs::Unknown(Some("mystery".into()))), None);
        assert!(built_in(&Runs::Agent(sb_core::accounts::Agent::Claude)).is_some());
        assert!(built_in(&Runs::Agent(sb_core::accounts::Agent::Codex)).is_some());
    }
}
