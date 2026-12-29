//! The picture setup shows (the harbor of the `sb-scene` crate) and the strip of words and buttons under it.
//!
//! `Picture` owns the scene: a thread draws it while something moves, and each finished picture becomes a GPUI image.
//! The one before is dropped at once. Without a graphics chip, or when drawing fails or is too slow, it shows the
//! crate's still pictures. Dropping the `Picture` ends the thread and gives the graphics memory back.
//!
//! The words, switches and fields are ordinary controls. Each screen (serversetup.rs, firstrun.rs) fills in a `Strip`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, ClickEvent, Context, Corners, CursorStyle, DispatchPhase, FocusHandle,
    FontWeight, HitboxBehavior, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PinchEvent, Pixels, Point, RenderImage, Role, ScrollDelta, ScrollHandle, ScrollWheelEvent,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, prelude::*,
    px, relative,
};
use sb_core::hostsetup::{Choices, HERE, Install, StepState};
use sb_scene::harbor::{Hand, Press};
use sb_scene::{Account, Device, Flag, Kind, Link, Names, News, Setup, Sign, Spot, Stage, Step, Still, View};

use crate::serversetup::Page;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx, Left, Next, Prev, Right};

/// The settings that have a flag, in the scene's order: the key, its sign, and which page (stretch of pier) it's on.
const FLAGS: [(&str, Sign, u8); 10] = [
    ("ai_ask_cards", Sign::ALL[0], 0),
    ("ai_chat_names", Sign::ALL[1], 0),
    ("ai_auto_machine", Sign::ALL[2], 0),
    ("ai_stop_check", Sign::ALL[3], 0),
    ("setup_subagent_rule", Sign::ALL[4], 1),
    ("setup_explore_agent", Sign::ALL[5], 1),
    ("setup_compact_window", Sign::ALL[6], 1),
    ("setup_shared_context", Sign::ALL[7], 1),
    ("notifications", Sign::ALL[8], 2),
    (HERE, Sign::ALL[9], 2),
];

/// A flag for every setting this server has, up when its switch is on. None until the list is here: a flag that is down
/// says "off", and that isn't known yet.
pub fn flags(c: Option<&Choices>) -> Vec<Flag> {
    let flag = |&(key, sign, page): &(&str, Sign, u8)| {
        let on = c?.rows.iter().find(|o| o.key == key)?.on;
        Some(Flag { sign, page, on })
    };
    FLAGS.iter().filter_map(flag).collect()
}

/// The pages of optional settings: the stretch of pier, and which of `Choices::rows` are on it. A setting this app has
/// no flag for goes on the last page, and a page with nothing on it is left out.
pub fn option_pages(c: &Choices) -> Vec<(u8, Vec<usize>)> {
    let flag = |i: usize| FLAGS.iter().position(|f| f.0 == c.rows[i].key);
    let rows = |p| {
        let mut v: Vec<usize> = (0..c.rows.len()).filter(|&i| flag(i).map_or(2, |f| FLAGS[f].2) == p).collect();
        // Keep the switches in the same order as their flags.
        v.sort_by_key(|&i| flag(i).unwrap_or(FLAGS.len()));
        v
    };
    (0..3).map(|p| (p, rows(p))).filter(|(_, r)| !r.is_empty()).collect()
}

/// A setting's flag, when it has one.
pub fn sign(key: &str) -> Option<Sign> {
    FLAGS.iter().find(|f| f.0 == key).map(|f| f.1)
}

/// If a setting has a flag.
pub fn has_flag(key: &str) -> bool {
    sign(key).is_some()
}

/// The names for what's in the picture. None: that computer or chat isn't there, or isn't known by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Who {
    pub here: Option<String>,
    pub host: Option<String>,
    pub chat: Option<String>,
    /// In the order of `Setup::devices`.
    pub devices: Vec<String>,
    /// In the order of `Setup::accounts`.
    pub accounts: Vec<String>,
}

/// How many computers, and how many phones, there's room for.
const ROOM: usize = 4;

/// Puts what's connected in the picture: an id that stays the same, a name and what it is, in the order it came. When
/// there are too many it's the newest ones.
pub fn connect(now: &mut Setup, who: &mut Who, all: Vec<(String, String, Kind)>) {
    let number = |id: &str| {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        id.hash(&mut h);
        h.finish()
    };
    let of = |boat: bool| all.iter().filter(move |d| d.2.boat() == boat);
    for boat in [false, true] {
        for (id, name, kind) in of(boat).skip(of(boat).count().saturating_sub(ROOM)) {
            now.devices.push(Device { id: number(id), kind: *kind });
            who.devices.push(name.clone());
        }
    }
    // The beam goes to the last one of what the step is about.
    let last = |boat| now.devices.iter().rev().find(|d| d.kind.boat() == boat).map(|d| d.id);
    now.newest = match now.step {
        Step::Phone => last(true),
        Step::Computers => last(false),
        _ => None,
    };
}

#[derive(Debug, Clone, PartialEq)]
struct Name {
    spot: Spot,
    text: String,
    on: bool,
}

/// Which names show at a step, and whether each one's light is on. `small`: too little room for the less needed ones.
fn names(s: &Setup, who: &Who, small: bool) -> Vec<Name> {
    let mut v = vec![];
    let mut say = |spot, text: &str, on| v.push(Name { spot, text: text.into(), on });
    match s.step {
        Step::Disk | Step::Install | Step::Options(_) => return v,
        // Nothing runs, and the picture is close to the ground.
        _ if s.failed() => return v,
        Step::Account => {
            let all = s.accounts.iter().zip(&who.accounts).zip(0..);
            for ((a, name), i) in all.take(if small { 2 } else { 6 }) {
                say(Spot::Account(i), name, *a == Account::On);
            }
            return v;
        }
        _ => {}
    }
    say(Spot::Here, who.here.as_deref().unwrap_or("This computer"), s.here == Link::On);
    if s.joining() {
        let name = who.host.as_ref().map(|h| format!("{h}, home"));
        say(Spot::Host, name.as_deref().unwrap_or("Your home computer"), s.host == Link::On);
    }
    for (d, name) in s.devices.iter().zip(&who.devices) {
        if !small || s.step == Step::Done || s.newest == Some(d.id) {
            say(Spot::Device(d.id), name, true);
        }
    }
    if s.step == Step::Phone && !s.devices.iter().any(|d| d.kind.boat()) {
        say(Spot::Waiting, "Your phone", false);
    }
    if s.chat && matches!(s.step, Step::Chat | Step::Done) {
        say(Spot::Chat, who.chat.as_deref().unwrap_or("Your first chat"), true);
    }
    v
}

/// How many of a still's pixels are one of `around`'s, and how many of those there are beside and above the still.
const COARSE: usize = 8;
const BESIDE: [usize; 2] = [1000, 150];

/// Manhattan distance across the three color channels (BGRA).
fn color_dist(a: [u8; 4], b: [u8; 4]) -> u32 {
    (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum()
}

/// Component-wise median of a non-empty list of BGRA pixels.
fn median_px(list: &[[u8; 4]]) -> [u8; 4] {
    let mut out = [0u8; 4];
    for ch in 0..4 {
        let mut vals: Vec<u8> = list.iter().map(|p| p[ch]).collect();
        vals.sort_unstable();
        out[ch] = vals[vals.len() / 2];
    }
    out
}

/// Linear blend between two BGRA pixels (`t` in 0..=1).
fn mix_px(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round().clamp(0., 255.) as u8)
}

/// Plain sky and water color for each coarse row `y` of a still.
///
/// Tracks sky downward from row 0 without bridging across water, tracks water upward from the bottom row
/// (bridging across rows fully covered by islands or boat houses), and interpolates any remaining gap rows.
fn plain_rows(small: &[[u8; 4]], smooth: &[bool], cw: usize, ch: usize) -> Vec<[u8; 4]> {
    let row_seed = |y: usize| -> [u8; 4] {
        let row = &small[y * cw..(y + 1) * cw];
        let flat: Vec<[u8; 4]> = row.iter().enumerate().filter(|&(x, _)| smooth[y * cw + x]).map(|(_, &p)| p).collect();
        if flat.len() >= 2 { median_px(&flat) } else { median_px(row) }
    };

    let mut top: Vec<Option<([u8; 4], usize)>> = vec![None; ch];
    let mut prev_sky = row_seed(0);
    let min_sky = (cw / 8).max(2);
    for y in 0..ch {
        let matches: Vec<[u8; 4]> = (0..cw)
            .filter_map(|x| {
                let idx = y * cw + x;
                (smooth[idx] && color_dist(small[idx], prev_sky) <= 45).then_some(small[idx])
            })
            .collect();
        if matches.len() >= min_sky {
            let m = median_px(&matches);
            top[y] = Some((m, matches.len()));
            prev_sky = m;
        } else if y == 0 {
            top[0] = Some((prev_sky, 1));
        } else {
            break;
        }
    }

    let mut bot: Vec<Option<([u8; 4], usize)>> = vec![None; ch];
    let mut prev_water = row_seed(ch - 1);
    let mut consecutive = true;
    let min_water = (cw / 16).max(2);
    for y in (0..ch).rev() {
        if let Some((sky, n)) = top[y]
            && n >= cw / 3
            && color_dist(sky, prev_water) > 45
        {
            break;
        }
        let tol = if consecutive { 45 } else { 75 };
        let matches: Vec<[u8; 4]> = (0..cw)
            .filter_map(|x| {
                let idx = y * cw + x;
                (smooth[idx] && color_dist(small[idx], prev_water) <= tol).then_some(small[idx])
            })
            .collect();
        if matches.len() >= min_water {
            let m = median_px(&matches);
            bot[y] = Some((m, matches.len()));
            prev_water = m;
            consecutive = true;
        } else if y == ch - 1 {
            bot[y] = Some((prev_water, 1));
        } else {
            consecutive = false;
        }
    }

    let mut known: Vec<Option<[u8; 4]>> = (0..ch)
        .map(|y| match (top[y], bot[y]) {
            (Some((s, ns)), Some((w, nw))) => Some(if ns >= nw { s } else { w }),
            (Some((s, _)), None) => Some(s),
            (None, Some((w, _))) => Some(w),
            (None, None) => None,
        })
        .collect();

    // Fill any completely occluded rows by interpolating between the nearest plain rows above and below.
    let mut y = 0;
    while y < ch {
        if known[y].is_some() {
            y += 1;
            continue;
        }
        let start = y;
        while y < ch && known[y].is_none() {
            y += 1;
        }
        let end = y;
        let above = start.checked_sub(1).and_then(|i| known[i]);
        let below = (end < ch).then(|| known[end]).flatten();
        for (row, slot) in known.iter_mut().enumerate().take(end).skip(start) {
            *slot = Some(match (above, below) {
                (Some(a), Some(b)) => {
                    let t = (row - start + 1) as f32 / (end - start + 1) as f32;
                    mix_px(a, b, t)
                }
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => row_seed(row),
            });
        }
    }
    known.into_iter().map(|p| p.unwrap_or([0, 0, 0, 255])).collect()
}

/// What goes around a still where it doesn't fill the space: plain sky and water, carried on without smearing
/// structures (boat houses, piers, lighthouse) that touch the edges. Blue, green, red, alpha, like `from` (`w` by `h`).
fn around(from: &[u8], w: usize, h: usize) -> Option<image::RgbaImage> {
    let (cw, ch) = (w / COARSE, h / COARSE);
    if cw == 0 || ch == 0 || from.len() < w * h * 4 {
        return None;
    }
    let mut small = Vec::with_capacity(cw * ch);
    let mut mad = Vec::with_capacity(cw * ch);
    for n in 0..cw * ch {
        let (x, y) = (n % cw * COARSE, n / cw * COARSE);
        let mut sum = [0u32; 4];
        for row in y..y + COARSE {
            for p in from[(row * w + x) * 4..][..COARSE * 4].chunks(4) {
                (0..4).for_each(|i| sum[i] += p[i] as u32);
            }
        }
        let mean = sum.map(|v| (v / (COARSE * COARSE) as u32) as u8);
        let mut dev = 0u32;
        for row in y..y + COARSE {
            for p in from[(row * w + x) * 4..][..COARSE * 4].chunks(4) {
                dev += (0..3).map(|i| p[i].abs_diff(mean[i]) as u32).sum::<u32>();
            }
        }
        small.push(mean);
        mad.push(dev / (COARSE * COARSE * 3) as u32);
    }

    let [bx, by] = BESIDE;
    let size = [cw + 2 * bx, ch + 2 * by].map(|v| v as u32);
    if cw < 4 || ch < 3 {
        return Some(image::RgbaImage::from_fn(size[0], size[1], |x, y| {
            let (x, y) = ((x as usize).clamp(bx, bx + cw - 1) - bx, (y as usize).clamp(by, by + ch - 1) - by);
            image::Rgba(small[y * cw + x])
        }));
    }

    let smooth: Vec<bool> = (0..cw * ch)
        .map(|idx| {
            if mad[idx] > 8 {
                return false;
            }
            let (x, y) = (idx % cw, idx / cw);
            let left_ok = x > 0 && color_dist(small[idx], small[idx - 1]) <= 24;
            let right_ok = x + 1 < cw && color_dist(small[idx], small[idx + 1]) <= 24;
            let up_ok = y > 0 && color_dist(small[idx], small[idx - cw]) <= 24;
            let down_ok = y + 1 < ch && color_dist(small[idx], small[idx + cw]) <= 24;
            (left_ok || right_ok) && (up_ok || down_ok)
        })
        .collect();

    let bg = plain_rows(&small, &smooth, cw, ch);
    let edge_ok = |x: usize, y: usize| -> bool {
        let idx = y * cw + x;
        smooth[idx] && color_dist(small[idx], bg[y]) <= 32
    };
    let left_edge: Vec<[u8; 4]> = (0..ch).map(|y| if edge_ok(0, y) { small[y * cw] } else { bg[y] }).collect();
    let right_edge: Vec<[u8; 4]> =
        (0..ch).map(|y| if edge_ok(cw - 1, y) { small[y * cw + cw - 1] } else { bg[y] }).collect();
    let top_edge: Vec<[u8; 4]> = (0..cw).map(|x| if edge_ok(x, 0) { small[x] } else { bg[0] }).collect();
    let bot_edge: Vec<[u8; 4]> =
        (0..cw).map(|x| if edge_ok(x, ch - 1) { small[(ch - 1) * cw + x] } else { bg[ch - 1] }).collect();

    Some(image::RgbaImage::from_fn(size[0], size[1], |x, y| {
        let (x, y) = (x as usize, y as usize);
        let px = if x <= bx {
            let cy = y.clamp(by, by + ch - 1) - by;
            left_edge[cy]
        } else if x >= bx + cw - 1 {
            let cy = y.clamp(by, by + ch - 1) - by;
            right_edge[cy]
        } else if y <= by {
            top_edge[x - bx]
        } else if y >= by + ch - 1 {
            bot_edge[x - bx]
        } else {
            small[(y - by) * cw + (x - bx)]
        };
        image::Rgba(px)
    }))
}

/// Match the two side edges to the water and sky behind the still. Do this once per
/// still, in image coordinates, so resizing keeps the names and the tower in place.
fn blend_sides(still: &mut image::RgbaImage, surround: &image::RgbaImage) {
    let (w, h) = still.dimensions();
    let [bx, by] = BESIDE.map(|v| v as u32);
    let (cw, ch) = (w / COARSE as u32, h / COARSE as u32);
    let strip = (w / 14).max(2);
    for y in 0..h {
        // Sample between coarse row centers, as the scaled background does.
        let row = by as f32 + (y as f32 + 0.5) * ch as f32 / h as f32 - 0.5;
        for (left, col) in [(true, bx), (false, bx + cw - 1)] {
            let bg =
                mix_px(surround.get_pixel(col, row as u32).0, surround.get_pixel(col, row as u32 + 1).0, row.fract());
            for dx in 0..strip {
                let t = dx as f32 / (strip - 1) as f32;
                let pixel = still.get_pixel_mut(if left { dx } else { w - 1 - dx }, y);
                pixel.0 = mix_px(bg, pixel.0, t * t * (3. - 2. * t));
            }
        }
    }
}

/// Where `around` goes when its still is at `at`.
fn outer((x, y, w, h): Place, (iw, ih): (f32, f32)) -> Place {
    // Match the whole cells used by around(), including stills with a partial last cell.
    let px = w / (iw / COARSE as f32).floor().max(1.);
    let py = h / (ih / COARSE as f32).floor().max(1.);
    let [bx, by] = BESIDE.map(|v| v as f32);
    (x - bx * px, y - by * py, w + 2. * bx * px, h + 2. * by * py)
}

/// Stays on disk while the driver is in use. Two abnormal exits trigger still pictures on the next launch.
pub struct Mark(PathBuf);

impl Mark {
    /// None: the last `tries` starts all left it there, so don't start the chip. With more than one try, asking again
    /// after that gets one more.
    fn start(dir: &Path, name: &str, version: &str, tries: usize) -> Option<Mark> {
        let at = dir.join(name);
        // One line per attempt that did not close cleanly.
        let write = |n: usize| std::fs::write(&at, vec![version; n].join("\n"));
        let failed = std::fs::read_to_string(&at).map_or(0, |s| s.lines().filter(|v| *v == version).count());
        if failed >= tries {
            if tries > 1 {
                let _ = write(tries - 1);
            }
            return None;
        }
        let _ = std::fs::create_dir_all(dir);
        let _ = write(failed + 1);
        Some(Mark(at))
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The harbor's own mark. None: the app ended before a picture, twice in a row.
pub fn harbor_mark(dir: &Path) -> Option<Mark> {
    Mark::start(dir, "harbor-starting", sb_core::version(), 2)
}

const MARK: &str = "setup-picture-starting";

/// The folder of the app's settings.
pub fn folder() -> Option<PathBuf> {
    match std::env::var_os("SB_SETTINGS") {
        Some(p) => PathBuf::from(p).parent().map(Path::to_owned),
        None => sb_core::cache::settings_dir(),
    }
}

// The probe and renderer can overlap. Keep one mark until both threads finish,
// including late driver calls on resize and shutdown. One forced quit gets a retry.
fn setup_mark() -> Option<Arc<Mark>> {
    static ACTIVE: Mutex<std::sync::Weak<Mark>> = Mutex::new(std::sync::Weak::new());
    static STILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::Relaxed;
    let mut slot = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(mark) = slot.upgrade() {
        return Some(mark);
    }
    if STILL.load(Relaxed) {
        return None;
    }
    let Some(mark) = Mark::start(&folder()?, MARK, sb_core::version(), 2) else {
        STILL.store(true, Relaxed);
        return None;
    };
    let mark = Arc::new(mark);
    *slot = Arc::downgrade(&mark);
    Some(mark)
}

/// SB_SCENE=off shows the still pictures, for checking them and for a computer whose driver misbehaves.
pub fn off() -> bool {
    cfg!(test) || std::env::var("SB_SCENE").is_ok_and(|v| v == "off")
}

// Keep the probe's attempt count through the handoff even when the window opens slowly.
static PROBE: Mutex<Option<Arc<Mark>>> = Mutex::new(None);

/// Setup is about to be shown: looks for the graphics chip while the window opens. Windows needs half a second for that.
pub fn get_ready(cx: &gpui::App) {
    if off() {
        return;
    }
    if let Some(mark) = setup_mark() {
        *PROBE.lock().unwrap_or_else(PoisonError::into_inner) = Some(mark.clone());
        cx.on_app_quit(|_| {
            PROBE.lock().unwrap_or_else(PoisonError::into_inner).take();
            async {}
        })
        .detach();
        std::thread::spawn(move || {
            sb_scene::find_chip();
            drop(mark);
        });
    }
}

/// The app is ending: closes the scene, and only then waits for it.
pub fn leave<S>(stage: &mut Option<S>, wait: impl FnOnce()) {
    *stage = None;
    wait();
}

/// Waits until the scene has given its graphics memory back, at most 2 s however often it's called. In the handlers for
/// quitting it has to wait right there: GPUI gives the futures they return 200 ms, and on a Mac the program ends after
/// them, without coming back to `main`.
pub fn wait_closed() {
    if !sb_scene::wait_closed(Duration::from_secs(2)) {
        log::warn!("setup picture: the graphics chip was still busy when the app ended");
    }
}

/// How long the space stays empty while the chip starts. After that a still picture fills in: Windows takes a second.
const EMPTY: Duration = Duration::from_millis(300);
/// How long the scene's first picture takes to come in, and a still, which is late already.
const COME: f32 = 0.4;
const FILL: f32 = 0.15;
/// How long it takes from a still to the scene. They line up, so the scene comes in over the still.
const TURN: f32 = 0.35;

/// The picture's name for a screen reader.
const LABEL: &str = "Harbor view. Use the arrow keys to rotate, plus and minus to zoom, and Home to reset the view.";

/// Where a picture is painted in its space: x, y, width, height.
type Place = (f32, f32, f32, f32);

/// The picture that's under the one that comes in.
struct Was {
    img: Arc<RenderImage>,
    around: Option<Arc<RenderImage>>,
    at: Place,
    /// How much of it showed.
    o: f32,
}

impl Was {
    fn all(self) -> impl Iterator<Item = Arc<RenderImage>> {
        [Some(self.img), self.around].into_iter().flatten()
    }
}

/// The scene in one window.
pub struct Picture {
    stage: Option<Stage>,
    /// What's shown now: the newest picture of the scene, or a still.
    img: Option<Arc<RenderImage>>,
    /// The still that is in `img`, so that it isn't read again. None while the scene draws.
    still: Option<Still>,
    /// What's around the still in `img`.
    around: Option<Arc<RenderImage>>,
    /// What was shown before, until this one is all there, and since when it comes in.
    was: Option<Was>,
    since: Instant,
    /// The first picture takes too long.
    late: bool,
    spots: Names,
    setup: Setup,
    who: Who,
    calm: bool,
    /// The page of setup it's for. None: it's the one over the empty board.
    page: Option<Page>,
    at: Bounds<Pixels>,
    view: Option<View>,
    press: Option<Press>,
    /// It was moved by hand, and isn't where the step puts it.
    turned: bool,
    /// The arrow keys are the picture's while it has the keyboard: after a click on it, or with Tab.
    pub focus: FocusHandle,
    _tasks: [Task<()>; 2],
    _subs: Vec<Subscription>,
}

impl Picture {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Picture {
        let (tx, rx) = smol::channel::unbounded();
        let off = off();
        let probe = PROBE.lock().unwrap_or_else(PoisonError::into_inner).take();
        let mark = if off { None } else { probe.or_else(setup_mark) };
        let stage = mark.map(|mark| {
            Stage::open(move |n| {
                let _keep_until_renderer_exits = &mark;
                let _ = tx.try_send(n);
            })
        });
        if let Some(s) = &stage {
            s.seen(window.is_visible());
        }
        let news = cx.spawn(async move |this, cx| {
            while let Ok(n) = rx.recv().await {
                let gone = this.update(cx, |p: &mut Picture, cx| {
                    if let News::Still(why) = n {
                        log::info!("setup picture: still ({why:?})");
                        p.stage = None;
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    break;
                }
            }
        });
        let late = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EMPTY).await;
            let _ = this.update(cx, |p: &mut Picture, cx| {
                p.late = p.img.is_none();
                cx.notify();
            });
        });
        let quit = cx.on_app_quit(|p: &mut Picture, _| {
            leave(&mut p.stage, wait_closed);
            async {}
        });
        let seen = cx.observe_window_visibility(window, |p, v, _, _| {
            if let Some(s) = &p.stage {
                s.seen(v.is_visible());
            }
        });
        let end = cx.on_release(|p, cx| {
            for i in p.img.take().into_iter().chain(p.around.take()).chain(p.was.take().into_iter().flat_map(Was::all))
            {
                cx.drop_image(i, None);
            }
        });
        Picture {
            stage,
            img: None,
            still: None,
            around: None,
            was: None,
            since: Instant::now(),
            late: false,
            spots: vec![],
            setup: Setup::default(),
            who: Who::default(),
            calm: false,
            page: None,
            at: Bounds::default(),
            view: None,
            press: None,
            turned: false,
            focus: cx.focus_handle(),
            _tasks: [news, late],
            _subs: vec![seen, end, quit],
        }
    }

    /// What is true now. The scene moves there.
    fn show(&mut self, setup: Setup, who: Who, calm: bool, page: Option<Page>) {
        self.who = who;
        // The next page is seen from where it should be. Some pages have the same step.
        let next = (setup.step, page) != (self.setup.step, self.page);
        if let Some(s) = &self.stage {
            if calm != self.calm {
                s.calm(calm);
            }
            if setup != self.setup || self.img.is_none() {
                s.set(setup.clone());
            }
            // (a button that's still down has hold of the camera)
            if next && (self.turned || self.press.is_some()) {
                s.hand(Hand::Reset);
            }
        }
        if next {
            (self.turned, self.press) = (false, None);
        }
        (self.calm, self.setup, self.page) = (calm, setup, page);
    }

    /// Where the flags of a page are, from and to, 0 to 1 across, also before the scene has drawn them. None when there's
    /// only a still picture, which isn't cut the same way, or it was moved by hand: the switches are the real controls.
    pub fn flags_at(&self) -> Option<[[f32; 2]; 4]> {
        (self.stage.is_some() && !self.turned)
            .then_some(self.view.as_ref())
            .flatten()
            .map(|v| sb_scene::islands::flags_at(&self.setup, v))
    }

    fn local(&self, p: Point<Pixels>) -> [f32; 2] {
        [f32::from(p.x - self.at.origin.x), f32::from(p.y - self.at.origin.y)]
    }

    /// A still can't be moved.
    fn hand(&mut self, h: Hand, cx: &mut Context<Self>) {
        let Some(s) = self.stage.as_ref().filter(|_| self.img.is_some() && self.still.is_none()) else { return };
        s.hand(h);
        let turned = match h {
            Hand::Hold | Hand::LetGo => self.turned,
            Hand::Reset => false,
            _ => true,
        };
        if turned != self.turned {
            self.turned = turned;
            cx.notify();
        }
    }

    fn down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        self.press = Some(Press::new(self.local(e.position), e.button == MouseButton::Right || e.modifiers.shift));
        self.hand(Hand::Hold, cx);
    }

    fn moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if e.pressed_button.is_none() {
            // It was let go where this window didn't hear it.
            self.let_go(cx);
        }
        let at = self.local(e.position);
        if let Some(h) = self.press.as_mut().and_then(|p| p.moved(at)) {
            self.hand(h, cx);
        }
    }

    /// Ends a press. True if it was a click.
    fn let_go(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.press.take() else { return false };
        self.hand(Hand::LetGo, cx);
        cx.notify();
        !p.dragged()
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.secondary() || k.modifiers.alt || k.modifiers.control {
            return;
        }
        let Some(v) = self.view else { return };
        let zoom = |by| Hand::Zoom { by, at: [v.w / 2., v.free[3] / 2.] };
        let h = match k.key.as_str() {
            "=" | "+" => zoom(NEARER),
            "-" | "_" => zoom(1. / NEARER),
            "home" | "0" => Hand::Reset,
            _ => return,
        };
        self.hand(h, cx);
        cx.stop_propagation();
    }

    /// What the mouse does over the picture. The flags and the strip lie on top of it.
    fn water(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity();
        let held = self.press.as_ref().is_some_and(Press::dragged);
        let cursor = if held { CursorStyle::ClosedHand } else { CursorStyle::OpenHand };
        let moves = self.stage.is_some() && self.still.is_none();
        canvas(
            |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |_, hit, window, _| {
                if !moves {
                    return;
                }
                window.set_cursor_style(cursor, &hit);
                let bubble = |p: DispatchPhase| p == DispatchPhase::Bubble;
                let (h, over) = (me.clone(), hit.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, p, window, cx| {
                    if bubble(p) && e.button != MouseButton::Middle && over.is_hovered(window) {
                        h.update(cx, |h, cx| h.down(e, cx));
                    }
                });
                let h = me.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, p, _, cx| {
                    if bubble(p) {
                        h.update(cx, |h, cx| h.moved(e, cx));
                    }
                });
                let h = me.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, p, _, cx| {
                    if bubble(p) {
                        h.update(cx, |h, cx| {
                            if h.let_go(cx) && e.button == MouseButton::Left && e.click_count == 2 {
                                h.hand(Hand::Reset, cx);
                            }
                        });
                    }
                });
                let h = me.clone();
                window.on_mouse_event(move |e: &ScrollWheelEvent, p, window, cx| {
                    if bubble(p) && hit.should_handle_scroll(window) {
                        h.update(cx, |h, cx| h.hand(wheel(e, h.local(e.position)), cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// The strip's top edge, once it's laid out: what's above it is free for the picture.
    fn free_to(&mut self, y: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let (w, h) = (f32::from(self.at.size.width), f32::from(self.at.size.height));
        let free = f32::from(y - self.at.origin.y).clamp(0., h);
        let v = View { free: [0., 0., w, free], ..View::full(w, h, window.scale_factor()) };
        if w < 1. || h < 1. || self.view == Some(v) {
            return;
        }
        self.view = Some(v);
        if let Some(s) = &self.stage {
            s.view(v);
        }
        // The names, and a still picture, go by the size: they're placed again in the next frame.
        let me = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            let _ = me.update(cx, |_, cx| cx.notify());
        });
    }

    /// Shows another picture. Between a still and the scene the new one comes in over the one before.
    fn swap(&mut self, img: Arc<RenderImage>, still: Option<Still>, window: &mut Window) {
        let (at, o) = (self.place(), self.shows());
        let layers = still.as_ref().and_then(|_| {
            let size = img.size(0);
            let (w, h) = (size.width.0 as u32, size.height.0 as u32);
            let bytes = img.as_bytes(0)?;
            let surround = around(bytes, w as usize, h as usize)?;
            let mut picture = image::RgbaImage::from_raw(w, h, bytes.to_vec())?;
            blend_sides(&mut picture, &surround);
            Some((Arc::new(RenderImage::new(vec![image::Frame::new(picture)])), Some(surround)))
        });
        let (img, around) = layers.unwrap_or((img, None));
        let around = around.map(|i| Arc::new(RenderImage::new(vec![image::Frame::new(i)])));
        let around = std::mem::replace(&mut self.around, around);
        let mut old = self.img.replace(img).map(|img| Was { img, around, at, o });
        if old.is_none() || self.still.is_some() != still.is_some() {
            self.since = Instant::now();
            old = std::mem::replace(&mut self.was, old);
        }
        self.still = still;
        for i in old.into_iter().flat_map(Was::all) {
            let _ = window.drop_image(i);
        }
    }

    /// A still that no longer fits goes, and the sky is there until the scene is.
    fn clear(&mut self) {
        let (at, o) = (self.place(), self.shows());
        let Some(img) = self.img.take() else { return };
        self.was = Some(Was { img, around: self.around.take(), at, o });
        (self.still, self.since) = (None, Instant::now());
    }

    /// How much of the picture shows.
    fn shows(&self) -> f32 {
        let len = match (&self.was, &self.still) {
            _ if self.calm => return 1.,
            (Some(_), _) => TURN,
            (None, Some(_)) => FILL,
            (None, None) => COME,
        };
        (self.since.elapsed().as_secs_f32() / len).min(1.)
    }

    /// Takes the newest picture, or reads the still for this step when there's no scene.
    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(stage) = &self.stage {
            let new = stage.take().and_then(|f| Some((f.names, image::RgbaImage::from_raw(f.w, f.h, f.bgra)?)));
            if let Some((spots, buf)) = new {
                self.spots = spots;
                self.swap(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])), None, window);
                return;
            }
            // The last picture stays until there's a new one. A still one only fills in for the very first.
            if !self.late || (self.img.is_some() && self.still.is_none()) {
                return;
            }
            // A click on a flag goes by the scene's flags. A still has all of them, and this server may not.
            if !sb_scene::same_flags(&self.setup) {
                self.clear();
                return;
            }
        }
        let s = sb_scene::still(&self.setup);
        // While the scene is on its way the names are already where it will have them, so they stay where they are.
        self.spots = match (&self.stage, &self.view) {
            (Some(_), Some(v)) => sb_scene::islands::names_at(&self.setup, v),
            _ => sb_scene::islands::names_in(&self.setup, &s),
        };
        if self.still.as_ref().is_some_and(|o| o.name == s.name) {
            return;
        }
        let img = gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, s.jpeg.to_vec());
        match img.to_image_data(cx.svg_renderer()) {
            Ok(i) => {
                self.swap(i, Some(s), window);
            }
            Err(e) => log::warn!("setup picture: {e}"),
        }
    }

    fn place(&self) -> Place {
        let (w, h) = (f32::from(self.at.size.width), f32::from(self.at.size.height));
        match (&self.still, &self.view) {
            (Some(s), Some(v)) => sb_scene::islands::line_up(&self.setup, s, v).into(),
            _ => (0., 0., w, h),
        }
    }
}

impl Render for Picture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.next(window, cx);
        let o = self.shows();
        if o >= 1. {
            for i in self.was.take().into_iter().flat_map(Was::all) {
                let _ = window.drop_image(i);
            }
        }
        let shown = self.img.is_some();
        if (shown || self.was.is_some()) && o < 1. {
            window.request_animation_frame();
        }
        let calm = self.calm;
        let me = cx.entity();
        let space = canvas(move |b, _, cx| me.update(cx, |p, _| p.at = b), |_, _, _, _| {}).absolute().inset_0();
        let at = self.place();
        let (x, y, w, h) = if self.still.is_some() && self.stage.is_some() {
            // The names go by the scene that's coming, which fills the space.
            (0., 0., f32::from(self.at.size.width), f32::from(self.at.size.height))
        } else {
            at
        };
        let now = self.img.clone().map(|i| paint(i, self.around.clone(), at));
        let was = self.was.as_ref().map(|w| (paint(w.img.clone(), w.around.clone(), w.at), w.o));
        // A still is two pictures on top of each other, so it's never half clear itself: the scene is, on top of it, or
        // the sky is.
        let (under, over, sky) = match was {
            None => (now, None, 1. - o),
            // Only the sky comes after it.
            Some((was, w)) if now.is_none() => (Some(was), None, 1. - w * (1. - o)),
            Some((was, w)) if self.still.is_some() => (now, Some(was.opacity(1. - o)), (1. - w) * (1. - o)),
            Some((was, w)) => (Some(was), now.map(|d| d.opacity(o)), (1. - w) * (1. - o)),
        };
        let sky = div().absolute().inset_0().bg(gpui::rgb(sb_scene::BACK)).opacity(sky);
        let small = self.view.is_some_and(|v| v.w < 760.);
        // The strip covers the rest of the picture.
        let end = self.view.map_or(f32::from(self.at.size.height), |v| v.free[1] + v.free[3]);
        let tags = names(&self.setup, &self.who, small).into_iter().filter_map(|n| {
            let [fx, fy] = self.spots.iter().find(|s| s.0 == n.spot)?.1;
            if !shown || !(0. ..=1.).contains(&fx) || !(0. ..=1.).contains(&fy) {
                return None;
            }
            Some((n, x + fx * w, whole(y + fy * h, end)?))
        });
        let tags: Vec<_> = tags.collect();
        let at: Vec<_> = tags.iter().filter(|t| t.0.spot != Spot::Chat).map(|t| (t.1, t.2)).collect();
        let tags = tags.into_iter().map(|(n, x, y)| {
            let id = SharedString::from(format!("name-{:?}-{}", n.spot, n.text));
            let most = room((x, y), &at);
            tag(n, (x, y), most, id, calm)
        });
        let t = Theme::get(cx);
        let front = self.turned.then(|| {
            div().absolute().left(px(12.)).top(px(12.)).child(
                side_btn(&t, "picture-front", "Reset view")
                    .bg(t.panel2)
                    .occlude()
                    .on_click(cx.listener(|p, _: &ClickEvent, _, cx| p.hand(Hand::Reset, cx))),
            )
        });
        let moves = shown && self.stage.is_some() && self.still.is_none();
        let key = |by: [f32; 2]| move |p: &mut Self, cx: &mut Context<Self>| p.hand(Hand::Turn(by), cx);
        let (left, right, up, down) =
            (key([STEER[0], 0.]), key([-STEER[0], 0.]), key([0., STEER[1]]), key([0., -STEER[1]]));
        div()
            .id("picture")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(gpui::rgb(sb_scene::BACK))
            .track_focus(&self.focus)
            .when(moves, |d| {
                d.tab_index(0)
                    .role(Role::Image)
                    .aria_label(LABEL)
                    .on_action(cx.listener(move |p, _: &Left, _, cx| left(p, cx)))
                    .on_action(cx.listener(move |p, _: &Right, _, cx| right(p, cx)))
                    .on_action(cx.listener(move |p, _: &Prev, _, cx| up(p, cx)))
                    .on_action(cx.listener(move |p, _: &Next, _, cx| down(p, cx)))
                    .on_key_down(cx.listener(|p, e: &KeyDownEvent, _, cx| p.key(e, cx)))
                    .on_pinch(cx.listener(|p, e: &PinchEvent, _, cx| p.hand(pinch(e, p.local(e.position)), cx)))
            })
            .child(space)
            .children(under)
            .children(over)
            .child(sky)
            .child(self.water(cx))
            .children(tags)
            // A ring as a shadow would color all of the picture, and the strip would cover its lower edge.
            .when(moves && self.focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .left(px(3.))
                        .right(px(3.))
                        .h(px(end - 6.))
                        .rounded(px(6.))
                        .border_2()
                        .border_color(t.accent),
                )
            })
            .children(front)
    }
}

/// One picture, with what's around it.
fn paint(i: Arc<RenderImage>, around: Option<Arc<RenderImage>>, at: Place) -> gpui::Div {
    let one = |i: Arc<RenderImage>, (x, y, w, h): Place| {
        let pic = canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let at = gpui::point(b.origin.x + px(x), b.origin.y + px(y));
                let to = Bounds::new(at, gpui::size(px(w), px(h)));
                let _ = window.paint_image(b, to, Corners::default(), i, 0, false);
            },
        );
        pic.absolute().inset_0()
    };
    let size = i.size(0);
    let out = around.map(|a| one(a, outer(at, (size.width.0 as f32, size.height.0 as f32))));
    div().absolute().inset_0().children(out).child(one(i, at))
}

// Several pages share one lighthouse view. Give the action its own one-shot
// cue even with still pictures. No elapsed time stands for work completed.
fn cue(page: Option<Page>) -> &'static str {
    match page {
        None => "link",
        Some(Page::Again) => "gear",
        Some(Page::Intro) => "server",
        Some(Page::Checks) => "search",
        Some(Page::Confirm) => "docs",
        Some(Page::Running) => "download",
        Some(Page::Failed) => "info",
        Some(Page::Home) => "pencil",
        Some(Page::Connections) => "home",
        Some(Page::Options) => "flag",
        Some(Page::Account) => "key",
        Some(Page::Phone) => "phone",
        Some(Page::Computers) => "desktop",
        Some(Page::Chat) => "send",
        Some(Page::Done) => "check",
        Some(Page::SoFar) => "history",
    }
}

/// Speak only a change of installer step. Log output and animation frames are not progress.
pub fn install_status(install: &Install) -> Option<String> {
    install.steps.iter().find_map(|step| {
        let status = match step.state {
            StepState::Now => "In progress",
            StepState::Failed => "Failed",
            StepState::Todo | StepState::Done => return None,
        };
        Some(format!("{status}. {}", step.title))
    })
}

pub fn busy(cx: &gpui::App, id: impl Into<gpui::ElementId>, size: f32, color: gpui::Hsla) -> AnyElement {
    if calm(cx) { ui::icon("clock", size, color).into_any_element() } else { ui::spinner(id, size, color) }
}

/// Fades in once, after `wait` of the time has passed.
fn fade(d: gpui::Div, id: impl Into<gpui::ElementId>, wait: f32, calm: bool) -> AnyElement {
    if calm {
        return d.into_any_element();
    }
    let a = Animation::new(std::time::Duration::from_millis(400));
    d.with_animation(id, a, move |d, k| d.opacity(((k - wait) / (1. - wait)).clamp(0., 1.))).into_any_element()
}

/// Where a name's top goes so that all of it is above `end`: a little higher if need be. None if its spot is under there.
fn whole(y: f32, end: f32) -> Option<f32> {
    (y < end).then(|| y.min(end - NAME - 4.).max(4.))
}

/// How tall a name is, and how wide at most.
const NAME: f32 = 25.;
const WIDE: f32 = 240.;

/// How wide the name at `me` can be beside the ones at `all`, itself among them, so that none covers another.
fn room(me: (f32, f32), all: &[(f32, f32)]) -> f32 {
    let beside = all.iter().filter(|a| **a != me && (a.1 - me.1).abs() < NAME + 2.);
    beside.map(|a| (a.0 - me.0).abs() - 6.).fold(WIDE, f32::min).max(56.)
}

/// One name, centered under its spot; the chat's stands to the right of its mast. The same in light and dark: it's on
/// the picture, which has a light of its own.
fn tag(n: Name, (x, y): (f32, f32), most: f32, id: SharedString, calm: bool) -> AnyElement {
    let side = n.spot == Spot::Chat;
    let dot = div().flex_none().size(px(8.)).rounded_full();
    let dot = if n.on { dot.bg(gpui::rgb(0xe07b00)) } else { dot.border_1().border_color(gpui::rgb(0x6f7d95)) };
    let pill = div()
        .max_w(px(most))
        .h(px(NAME))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(7.))
        .rounded(px(6.))
        .bg(gpui::rgb(0xf8f6f0))
        .text_color(gpui::rgb(0x14223d))
        .text_size(crate::ui::font(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(dot)
        .child(ui::line(n.text));
    let row = div()
        .absolute()
        .left(px(if side { x + 8. } else { x - WIDE / 2. }))
        .top(px(y))
        .w(px(WIDE))
        .flex()
        .when(!side, |d| d.justify_center())
        .child(pill);
    fade(row, id, 0.4, calm)
}

/// What a screen puts under the picture.
#[derive(Default)]
pub struct Strip {
    pub title: String,
    pub sub: String,
    /// The title on top of the body instead of beside it.
    pub wide: bool,
    /// A few quiet words beside the buttons ("1 of 3").
    pub hint: Option<String>,
    pub body: Option<AnyElement>,
    /// Left to right, the main one last.
    pub buttons: Vec<AnyElement>,
}

/// The strip's parts that outlive a frame.
pub struct Held<'a> {
    pub focus: Option<&'a FocusHandle>,
    pub scroll: Option<&'a ScrollHandle>,
    /// Over the picture: the close button, or what a click on the flags does.
    pub over: Vec<AnyElement>,
}

/// A button that also tells a screen reader what it is.
pub fn named(b: Stateful<gpui::Div>, label: impl Into<SharedString>) -> Stateful<gpui::Div> {
    let label = label.into();
    b.role(Role::Button).aria_label(label.clone()).child(label)
}

/// The strip's main button.
pub fn main_btn(t: &Theme, id: &'static str, label: impl Into<SharedString>) -> Stateful<gpui::Div> {
    named(ui::primary_btn(t, id, 36.).px(px(18.)), label)
}

/// The strip's other buttons.
pub fn side_btn(t: &Theme, id: &'static str, label: impl Into<SharedString>) -> Stateful<gpui::Div> {
    named(ui::line_btn(t, id, 36.).px(px(16.)).text_size(crate::ui::font(13.)), label)
}

/// How far an arrow key turns setup's picture and the harbor, around and up, as if they were dragged by that many pixels.
/// With `NEARER`, the step of + and -, it's what the design's preview does: 0.16 and 0.096 radians.
pub const STEER: [f32; 2] = [31., 23.];
pub const NEARER: f32 = 1.17;

/// What scrolling does to either picture. A wheel zooms. Two fingers on a trackpad move the picture, as they do in maps;
/// with Cmd or Ctrl they zoom too.
pub fn wheel(e: &ScrollWheelEvent, at: [f32; 2]) -> Hand {
    // (as fast as in the design's preview; a line is 33 pixels there)
    let zoom = |y: f32| Hand::Zoom { by: (y * 0.0016).exp().clamp(0.5, 2.), at };
    match e.delta {
        ScrollDelta::Pixels(d) if !e.modifiers.secondary() => Hand::Pan([f32::from(d.x), f32::from(d.y)]),
        ScrollDelta::Pixels(d) => zoom(f32::from(d.y) * 6.),
        ScrollDelta::Lines(d) => zoom((d.y * 33.).clamp(-160., 160.)),
    }
}

/// What a pinch does to either picture.
pub fn pinch(e: &PinchEvent, at: [f32; 2]) -> Hand {
    Hand::Zoom { by: (1. + e.delta).clamp(0.5, 2.), at }
}

/// Whether the system or the app asks for less motion.
pub fn calm(cx: &gpui::App) -> bool {
    crate::acct_ui::reduce_motion() || cx.reduce_motion()
}

fn stack_strip(width: f32, wide_body: bool) -> bool {
    wide_body || width < 1140.
}

impl BoardView {
    /// Opens, feeds or ends the picture, by what's on the screen. From render, before anything is drawn.
    pub fn picture_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((mut setup, who)) = self.scene_now(cx) else {
            self.picture = None;
            return;
        };
        setup.season = crate::theme::active_season(&self.app.read(cx).settings, crate::AppState::now())
            .map(crate::theme::Season::to_scene)
            .unwrap_or_default();
        if self.picture.is_none() && !cfg!(test) {
            crate::acct_ui::ask_desktop(cx);
        }
        let p = self.picture.get_or_insert_with(|| cx.new(|cx| Picture::new(window, cx))).clone();
        let calm = calm(cx);
        let page = self.setup_page_shown();
        p.update(cx, |p, _| p.show(setup, who, calm, page));
    }

    /// The setup screen, or the empty board's: the picture with the strip under it.
    pub fn scene_screen(&self, c: &Ctx, s: Strip, held: Held) -> AnyElement {
        let t = c.t;
        // Allow a full column each for the heading, instructions and actions.
        let tall = stack_strip(self.win_w / ui::text_scale(c.app.settings.ui_text_scale), s.wide);
        let heading_width = (self.win_w - 800.).clamp(340., 390.);
        // The strip takes at most this much, and scrolls inside: its buttons stay in sight.
        let most = ((self.win_h - ui::header()) * 0.64).max(200.);
        let icon = cue(self.setup.as_ref().map(|setup| setup.page));
        let mark = fade(
            div().flex_none().pt(px(3.)).child(ui::icon(icon, 22., t.accent)),
            SharedString::from(format!("setup-cue-{icon}")),
            0.,
            calm(c.cx),
        );
        let head = div()
            .flex_none()
            .when(!tall, |d| d.w(px(heading_width)))
            .max_w(px(if tall { 760. } else { heading_width }))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div().flex().items_start().gap(px(10.)).child(mark).child(
                    ui::wrap(s.title.clone())
                        .min_w_0()
                        .text_size(crate::ui::font(24.))
                        .line_height(relative(1.2))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.ink),
                ),
            )
            .child(ui::wrap(s.sub).text_size(crate::ui::font(14.)).line_height(relative(1.5)).text_color(t.ink2));
        let words = div()
            .id(SharedString::from(format!("strip-{}", s.title)))
            .min_w_0()
            .when(!tall, |d| d.flex_1().flex().items_start().gap(px(40.)))
            .when(tall, |d| d.w_full().flex().flex_col().gap(px(16.)))
            .max_h(px(most - 48. - if tall { 52. } else { 0. }))
            .overflow_y_scroll()
            // Room for a focused button's ring, which the scrolling would cut.
            .p(px(3.))
            .m(px(-3.))
            .when_some(held.scroll.cloned(), |d, h| d.track_scroll(&h))
            .child(head)
            .children(s.body.map(|b| div().min_w_0().when(!tall, |d| d.flex_1()).child(b)));
        let foot = (!s.buttons.is_empty() || s.hint.is_some()).then(|| {
            div()
                .flex_none()
                .when(!tall, |d| d.self_end())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .children(s.hint.map(|h| {
                    div().when(tall, |d| d.flex_1()).text_size(crate::ui::font(13.)).text_color(t.ink2).child(h)
                }))
                .children(s.buttons)
        });
        let picture = self.picture.clone();
        let strip = div()
            .id("setup-strip")
            .role(Role::Group)
            .aria_label(s.title)
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .px(px(if self.win_w < 760. { 20. } else { 40. }))
            .py(px(24.))
            .bg(t.panel2)
            .border_t_1()
            .border_color(t.line)
            .occlude()
            .flex()
            .when(tall, |d| d.flex_col())
            .gap(px(if tall { 16. } else { 32. }))
            .when_some(held.focus, |d, f| d.track_focus(f))
            .child(
                canvas(
                    move |b, window, cx| {
                        if let Some(p) = picture {
                            p.update(cx, |p, cx| p.free_to(b.origin.y, window, cx));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(words)
            .children(foot);
        div()
            .id("setup-screen")
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .children(self.picture.clone())
            .children(held.over)
            .child(strip)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb_core::api::{ApiSetupOption, ApiSetupOptions};

    #[test]
    fn setup_leaves_room_for_instructions_beside_the_buttons() {
        assert!(stack_strip(760., false));
        assert!(stack_strip(900., false));
        assert!(stack_strip(1024., false));
        assert!(stack_strip(1280., true));
        assert!(stack_strip(1280. / 1.25, false));
        assert!(stack_strip(1280. / 1.5, false));
        assert!(!stack_strip(1280., false));
    }

    #[test]
    fn installer_speaks_step_changes_and_failure_without_repeating_log_lines() {
        let mut install = Install::new(&["Checking this PC", "Running it"]);
        assert_eq!(install_status(&install), None);
        install.line("== Checking this PC");
        let first = install_status(&install);
        assert_eq!(first.as_deref(), Some("In progress. Checking this computer"));
        install.line("One more detail");
        assert_eq!(install_status(&install), first);
        install.line("== Running it");
        assert_eq!(install_status(&install).as_deref(), Some("In progress. Starting the server"));
        let mut success = install.clone();
        success.finish(true);
        assert_eq!(install_status(&success), None);
        install.finish(false);
        assert_eq!(install_status(&install).as_deref(), Some("Failed. Starting the server"));
    }

    #[test]
    fn steps_sharing_the_home_scene_have_their_own_cues() {
        let mut seen = std::collections::HashSet::new();
        for page in [
            Page::Again,
            Page::Intro,
            Page::Checks,
            Page::Confirm,
            Page::Running,
            Page::Failed,
            Page::Home,
            Page::Connections,
            Page::Options,
            Page::Account,
            Page::Phone,
            Page::Computers,
            Page::Chat,
            Page::Done,
            Page::SoFar,
        ] {
            let icon = cue(Some(page));
            assert!(crate::assets::has_icon(icon) && seen.insert(icon));
        }
        assert!(crate::assets::has_icon(cue(None)));
    }

    fn choices(keys: &[&str]) -> Choices {
        let options = keys.iter().map(|k| ApiSetupOption { key: k.to_string(), ..Default::default() }).collect();
        Choices::new(ApiSetupOptions { options, ..Default::default() }, false)
    }

    #[test]
    fn setup_mark_survives_the_first_frame_and_window_close() {
        let dir = crate::testdir::path("scene-late");
        let probe = Arc::new(Mark::start(&dir, MARK, "1", 2).unwrap());
        let render = probe.clone();
        drop(probe);
        assert!(dir.join(MARK).exists());
        drop(render);
        assert!(!dir.join(MARK).exists());
    }

    #[test]
    fn a_crash_while_the_chip_starts_means_still_pictures_next_time() {
        let dir = crate::testdir::path("sb-mark");
        // It went well: nothing is left behind.
        drop(Mark::start(&dir, MARK, "1", 1).expect("nothing is known yet"));
        // It crashed, so nobody took the file away.
        std::mem::forget(Mark::start(&dir, MARK, "1", 1).expect("it went well the last time"));
        assert!(Mark::start(&dir, MARK, "1", 1).is_none());
        assert!(Mark::start(&dir, MARK, "1", 1).is_none(), "and it stays that way");
        // A new version may try again.
        assert!(Mark::start(&dir, MARK, "2", 1).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_force_quit_does_not_take_the_harbor_away() {
        let dir = crate::testdir::path("sb-harbor-mark");
        let start = |v: &str| Mark::start(&dir, MARK, v, 2);
        let killed = |v: &str| std::mem::forget(start(v).expect("it may start"));
        killed("1");
        // The next start gets to a picture, so the first one is forgotten.
        drop(start("1").expect("once is no pattern"));
        killed("1");
        killed("1");
        assert!(start("1").is_none(), "twice in a row");
        // "Try again" gets one more start, and after a picture all is well.
        killed("1");
        assert!(start("1").is_none());
        drop(start("1").expect("asked for again"));
        killed("1");
        killed("1");
        killed("2"); // (a new version begins anew)
        assert!(start("2").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_flag_goes_up_with_its_own_switch() {
        let mut c = choices(&["ai_ask_cards", "ai_stop_check", "setup_explore_agent", "notifications"]);
        assert!(flags(None).is_empty(), "nothing is known yet, so nothing is shown as off");
        assert!(flags(Some(&c)).iter().all(|f| !f.on), "all off at first");
        // A still shows all four of the first page, so it's no stand-in here.
        let on_page = |p, flags| sb_scene::same_flags(&Setup { step: Step::Options(p), flags, ..Default::default() });
        assert!(!on_page(0, flags(Some(&c))));
        let every = choices(&FLAGS.map(|f| f.0)[..9]);
        assert!((0..3).all(|p| on_page(p, flags(Some(&every)))));
        // This server has four of them, and the last one is this computer's own.
        assert_eq!(flags(Some(&c)).len(), 5);
        c.toggle("setup_explore_agent");
        c.toggle(HERE);
        let up: Vec<_> = flags(Some(&c)).into_iter().filter(|f| f.on).map(|f| (f.sign, f.page)).collect();
        assert_eq!(up, [(Sign::ALL[5], 1), (Sign::ALL[9], 2)]);
    }

    #[test]
    fn every_setting_is_on_one_page_and_no_page_is_empty() {
        let c = choices(&["ai_chat_names", "notifications", "a_new_one"]);
        // The last row is this computer's own notifications, which Choices adds.
        assert_eq!(option_pages(&c), [(0, vec![0]), (2, vec![1, 3, 2])]);
    }

    #[test]
    fn quitting_closes_the_scene_before_it_waits() {
        struct Fake<'a>(&'a std::cell::RefCell<Vec<&'static str>>);
        impl Drop for Fake<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().push("closed");
            }
        }
        let log = std::cell::RefCell::new(vec![]);
        let mut stage = Some(Fake(&log));
        leave(&mut stage, || log.borrow_mut().push("waited"));
        assert!(stage.is_none());
        assert_eq!(*log.borrow(), ["closed", "waited"]);
    }

    #[test]
    fn a_name_is_whole_or_not_there() {
        assert_eq!(whole(100., 400.), Some(100.));
        assert_eq!(whole(396., 400.), Some(371.));
        assert_eq!(whole(401., 400.), None);
        assert_eq!(whole(-3., 400.), Some(4.));
    }

    #[test]
    fn names_say_what_is_there() {
        let add = |mut s: Setup, all: &[(&str, Kind)]| {
            let mut who =
                Who { host: Some("Studio".into()), accounts: vec!["Claude".into(), "Codex".into()], ..Who::default() };
            connect(&mut s, &mut who, all.iter().map(|(n, k)| (format!("id {n}"), n.to_string(), *k)).collect());
            (s, who)
        };
        let texts = |s: &Setup, all: &[(&str, Kind)], small| {
            let (s, who) = add(s.clone(), all);
            names(&s, &who, small).into_iter().map(|n| (n.text, n.on)).collect::<Vec<_>>()
        };
        let say = |v: &[(&str, bool)]| v.iter().map(|(t, on)| (t.to_string(), *on)).collect::<Vec<_>>();
        let on = Setup { here: Link::On, ..Default::default() };
        assert!(texts(&Setup { step: Step::Options(1), ..on.clone() }, &[], false).is_empty());
        let account = Setup { step: Step::Account, accounts: vec![Account::On, Account::Off], ..on.clone() };
        assert_eq!(texts(&account, &[], false), say(&[("Claude", true), ("Codex", false)]));
        let joined = Setup { step: Step::Home, host: Link::On, ..on.clone() };
        assert_eq!(texts(&joined, &[], false), say(&[("This computer", true), ("Studio, home", true)]));
        let some = [("Tower", Kind::Desktop), ("Phone", Kind::Phone), ("Laptop", Kind::Desktop)];
        let two = Setup { step: Step::Computers, ..on.clone() };
        let all = [("This computer", true), ("Tower", true), ("Laptop", true), ("Phone", true)];
        assert_eq!(texts(&two, &some, false), say(&all));
        assert_eq!(texts(&two, &some, true), say(&[all[0], all[2]]), "a small picture names the newest");
        let phone = Setup { step: Step::Phone, ..on.clone() };
        assert_eq!(texts(&phone, &[], false), say(&[("This computer", true), ("Your phone", false)]));
        assert_eq!(texts(&phone, &some[1..2], false), say(&[("This computer", true), ("Phone", true)]));
        assert!(texts(&Setup { step: Step::Home, here: Link::Failed, ..on.clone() }, &[], false).is_empty());
        // Five phones: the oldest has no place.
        let five: Vec<_> = ["A", "B", "C", "D", "E"].map(|n| (n, Kind::Phone)).into();
        let (s, who) = add(phone, &five);
        assert_eq!(who.devices, ["B", "C", "D", "E"]);
        assert_eq!(s.newest, Some(s.devices[3].id));
    }

    #[test]
    fn a_long_name_leaves_its_neighbor_room() {
        let all = [(100., 50.), (190., 60.), (600., 50.), (120., 200.)];
        let wide = |i: usize| room(all[i], &all);
        assert_eq!((wide(0), wide(1)), (84., 84.));
        assert!((wide(0) + wide(1)) / 2. <= all[1].0 - all[0].0);
        assert_eq!((wide(2), wide(3)), (WIDE, WIDE), "nobody beside it");
    }

    #[test]
    fn both_edges_match_the_surround_without_moving_the_center() {
        let water = image::Rgba([92, 124, 210, 255]);
        let wall = image::Rgba([240, 240, 240, 255]);
        let mut still = image::RgbaImage::from_pixel(140, 40, wall);
        let [bx, by] = BESIDE.map(|v| v as u32);
        let surround = image::RgbaImage::from_pixel(2 * bx + 17, 2 * by + 5, water);
        blend_sides(&mut still, &surround);
        for y in 0..40 {
            assert_eq!(*still.get_pixel(0, y), water);
            assert_eq!(*still.get_pixel(139, y), water);
            assert_eq!(*still.get_pixel(70, y), wall);
            assert!((93..240).contains(&still.get_pixel(5, y).0[0]));
        }
    }

    #[test]
    fn a_stills_edges_go_on_around_it() {
        // Two blocks wide, one high: blue, then red.
        let px = |x: usize| if x < COARSE { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
        let from: Vec<u8> = (0..2 * COARSE * COARSE).flat_map(|n| px(n % (2 * COARSE))).collect();
        let a = around(&from, 2 * COARSE, COARSE).expect("it's big enough");
        let [bx, by] = BESIDE.map(|v| v as u32);
        assert_eq!(a.dimensions(), (2 + 2 * bx, 1 + 2 * by));
        for (x, y) in [(0, 0), (bx, by), (bx, 2 * by)] {
            assert_eq!(a.get_pixel(x, y).0, [255, 0, 0, 255]);
            assert_eq!(a.get_pixel(1 + 2 * bx - x, y).0, [0, 0, 255, 255]);
        }
        assert!(around(&from[4..], 2 * COARSE, COARSE).is_none());
        // Its middle is exactly under the still.
        let (x, y, w, h) = outer((10., 20., 32., 16.), (16., 8.));
        assert_eq!(outer((10., 20., 32., 16.), (19., 11.)), (x, y, w, h));
        let one = w / a.width() as f32;
        assert!((x + bx as f32 * one - 10.).abs() < 0.01 && (y + by as f32 * one - 20.).abs() < 0.01);
        assert!((h / a.height() as f32 - one).abs() < 0.01);
    }

    #[test]
    fn around_fills_edges_with_plain_sky_and_water_without_smearing_structures() {
        // Synthetic harbor: sky on top rows, water on bottom rows, boat house cut off at left edge,
        // wooden pier cut off at right edge, and lighthouse touching the top edge.
        let (cw, ch) = (20, 12);
        let (w, h) = (cw * COARSE, ch * COARSE);
        let sky = [240u8, 225, 215, 255];
        let water = [190u8, 125, 70, 255];
        let house_wall = [245u8, 245, 245, 255];
        let house_roof = [170u8, 40, 15, 255];
        let pier = [70u8, 130, 175, 255];
        let mut from = vec![0u8; w * h * 4];
        for py in 0..h {
            let cy = py / COARSE;
            for px in 0..w {
                let cx = px / COARSE;
                let col = if cy < 4 {
                    if (8..11).contains(&cx) { house_wall } else { sky }
                } else if (5..9).contains(&cy) && cx < 4 {
                    if cy == 5 { house_roof } else { house_wall }
                } else if (6..8).contains(&cy) && cx >= cw - 3 {
                    pier
                } else {
                    water
                };
                let off = (py * w + px) * 4;
                from[off..off + 4].copy_from_slice(&col);
            }
        }
        let a = around(&from, w, h).expect("around image");
        let [bx, by] = BESIDE.map(|v| v as u32);
        // Left margin beside the boat house rows must be plain water, never roof or white wall.
        for cy in 5..9u32 {
            let left = a.get_pixel(0, by + cy).0;
            let seam = a.get_pixel(bx, by + cy).0;
            assert!(color_dist(left, water) <= 5, "left row {cy} smeared: {left:?}");
            assert!(color_dist(seam, water) <= 5, "left seam {cy} smeared: {seam:?}");
        }
        // Right margin beside the pier rows must be plain water, never brown pier.
        for cy in 6..8u32 {
            let right = a.get_pixel(bx + cw as u32 + 10, by + cy).0;
            assert!(color_dist(right, water) <= 5, "right row {cy} smeared: {right:?}");
        }
        // Top margin above the lighthouse must be plain sky, never white tower.
        for cx in 8..11u32 {
            let top = a.get_pixel(bx + cx, 0).0;
            assert!(color_dist(top, sky) <= 5, "top col {cx} smeared: {top:?}");
        }
    }

    #[test]
    fn real_stills_never_smear_boat_houses_or_piers_into_side_margins() {
        for still in sb_scene::all_stills() {
            let img = image::load_from_memory_with_format(still.jpeg, image::ImageFormat::Jpeg)
                .expect("decode embedded still")
                .into_rgba8();
            // Convert RGBA -> BGRA as GPUI RenderImage stores it.
            let (w, h) = (img.width() as usize, img.height() as usize);
            let mut bgra = img.into_raw();
            for p in bgra.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let a = around(&bgra, w, h).expect("around for still");
            let [bx, by] = BESIDE.map(|v| v as u32);
            let cw = (w / COARSE) as u32;
            let ch = (h / COARSE) as u32;
            // Side margins must transition smoothly row-to-row (no sudden boat-house roof/wall/pier stripes).
            for (side, x) in [("left", 0u32), ("right", bx + cw + 10)] {
                let mut worst = 0u32;
                let mut worst_y = 0u32;
                for cy in 1..ch {
                    let prev = a.get_pixel(x, by + cy - 1).0;
                    let curr = a.get_pixel(x, by + cy).0;
                    let d = color_dist(prev, curr);
                    if d > worst {
                        worst = d;
                        worst_y = cy;
                    }
                }
                assert!(
                    worst <= 90,
                    "still '{}' {} margin has a harsh jump ({worst}) at row {worst_y}",
                    still.name,
                    side
                );
            }
            // Top margin must stay uniform sky across the whole width (no lighthouse stretched upward).
            let mut top_worst = 0u32;
            for cx in 1..cw {
                let d = color_dist(a.get_pixel(bx + cx - 1, 0).0, a.get_pixel(bx + cx, 0).0);
                top_worst = top_worst.max(d);
            }
            assert!(top_worst <= 60, "still '{}' top margin has a harsh jump ({top_worst})", still.name);
        }
    }
}
