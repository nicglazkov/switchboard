//! A provider's own icon in place of the built-in shape. None ship with the app: they're PNG files in the folder
//! `provider-icons` beside settings.json, `<name>.png`: an agent's (claude, codex, antigravity, opencode, silk) or a model maker's
//! (accounts.rs, `MAKERS`). `<name>-dark.png` is the one for the dark look and `<name>-small.png` /
//! `<name>-small-dark.png` the ones for small sizes, where there are any. They keep their own colors. No file, or one
//! that can't be used: the built-in shape.
//!
//! They're read and prepared away from the drawing thread, at the start and when the folder has changed (`look`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, Div, ParentElement, RenderImage, Styled, div, img, px};
use image::codecs::png::PngDecoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageBuffer, Rgba, RgbaImage};
use sb_core::accounts::{Agent, MAKERS, Runs};

/// The largest file that's read, and its longest side.
const MAX_BYTES: u64 = 256 << 10;
const MAX_SIDE: u32 = 512;
/// Every size (px) an icon is drawn at. Only these are kept, at twice the size. Another one uses the next larger.
const SIZES: [u32; 10] = [13, 14, 15, 17, 18, 22, 24, 26, 28, 36];
/// Up to this size (px) the file for small sizes is used, if there is one.
const SMALL: u32 = 16;
/// How much of its place the drawing fills.
const FILL: f32 = 0.88;
const KINDS: [&str; 4] = ["", "-dark", "-small", "-small-dark"];

/// All prepared pictures together can't take more than this.
const MAX_KEPT: usize = 2 << 20;
const _: () = {
    let (mut one, mut i) = (0, 0);
    while i < SIZES.len() {
        one += (SIZES[i] * SIZES[i] * 4 * 4) as usize;
        i += 1;
    }
    assert!(one * 2 * (Agent::ALL.len() + MAKERS.len()) <= MAX_KEPT);
};

/// One icon for one look, in each of `SIZES`.
type Sizes = Vec<Option<Arc<RenderImage>>>;
type Icons = HashMap<(&'static str, bool), Sizes>;
/// What the files were when they were read: a change of it means reading again.
type Stamp = Vec<(PathBuf, u64, Option<SystemTime>)>;

thread_local! {
    static ICONS: RefCell<Icons> = RefCell::default();
    static STAMP: RefCell<Option<Stamp>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static FOLDER: Cell<bool> = const { Cell::new(false) };
}

/// `provider-icons` beside the settings in use. Tests never read this computer's own.
fn folder() -> Option<PathBuf> {
    let settings = match std::env::var_os("SB_SETTINGS") {
        _ if cfg!(test) => None,
        Some(p) => PathBuf::from(p).parent().map(Path::to_path_buf),
        None => sb_core::cache::settings_dir(),
    };
    settings.map(|d| d.join("provider-icons"))
}

/// Reads the icons if the folder has changed since the last look, one look at a time. Called at the start and when a
/// window comes to the front.
pub fn look(cx: &mut App) {
    let Some(dir) = folder() else { return };
    if BUSY.replace(true) {
        return;
    }
    let last = STAMP.with_borrow(|s| s.clone());
    if last.is_none() {
        // Only whether it's there, beside the settings that were just read: a link isn't followed to a slow disk.
        FOLDER.set(std::fs::symlink_metadata(&dir).is_ok());
    }
    cx.spawn(async move |cx| {
        let read = async move {
            let now = stamp(&dir);
            (last.as_ref() != Some(&now)).then(|| (std::fs::symlink_metadata(&dir).is_ok(), read_all(&dir), now))
        };
        let new = cx.background_executor().spawn(read).await;
        cx.update(|cx| {
            BUSY.set(false);
            let Some((there, icons, now)) = new else { return };
            FOLDER.set(there);
            STAMP.set(Some(now));
            for old in ICONS.replace(icons).into_values().flatten().flatten() {
                cx.drop_image(old, None);
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

thread_local! {
    static ART: RefCell<HashMap<String, Option<Arc<RenderImage>>>> = RefCell::new(HashMap::new());
}

pub fn projects(snap: &sb_core::Snapshot, cx: &mut App) {
    let mut todo = Vec::new();
    ART.with_borrow_mut(|cache| {
        for s in snap.sessions() {
            let Some(hex) = s.chat_icon.as_ref().filter(|x| x.starts_with("89504e47") && x.len() <= 16384) else {
                continue;
            };
            if cache.len() >= 256 || cache.contains_key(hex) {
                continue;
            }
            cache.insert(hex.clone(), None);
            todo.push(hex.clone());
        }
    });
    if todo.is_empty() {
        return;
    }
    cx.spawn(async move |cx| {
        let done = cx
            .background_executor()
            .spawn(async move {
                todo.into_iter()
                    .filter_map(|hex| {
                        let data = hex
                            .as_bytes()
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|b| u8::from_str_radix(std::str::from_utf8(b).ok()?, 16).ok())
                            .collect::<Option<Vec<_>>>()?;
                        Some((hex, Some(fit(&decode(&data)?, 52))))
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        cx.update(|cx| {
            ART.with_borrow_mut(|cache| cache.extend(done));
            cx.refresh_windows();
        });
    })
    .detach();
}

pub fn project(value: &str, size: f32) -> Div {
    let picture = ART.with_borrow(|cache| cache.get(value).cloned().flatten());
    let tile = div().size(px(size)).text_size(px(size * 0.76));
    match picture {
        Some(image) => tile.child(img(image).size_full()),
        None => tile.child(if value.len() > 16 { "◇" } else { value }.to_string()),
    }
}

fn names() -> impl Iterator<Item = &'static str> {
    Agent::ALL.into_iter().map(Agent::key).chain(MAKERS.into_iter().map(|(_, icon)| icon))
}

fn file(dir: &Path, name: &str, kind: &str) -> PathBuf {
    dir.join(format!("{name}{kind}.png"))
}

fn stamp(dir: &Path) -> Stamp {
    let files = names().flat_map(|n| KINDS.map(|k| file(dir, n, k)));
    files.filter_map(|p| std::fs::metadata(&p).ok().map(|m| (p, m.len(), m.modified().ok()))).collect()
}

fn read_all(dir: &Path) -> Icons {
    let mut out = Icons::new();
    for name in names() {
        let [base, dark, small, small_dark] = KINDS.map(|kind| {
            let path = file(dir, name, kind);
            let icon = read(&path).and_then(|b| decode(&b));
            if icon.is_none() && path.exists() {
                log::warn!("provider-icons: {name}{kind}.png can't be used");
            }
            icon
        });
        let light = sizes(base.as_ref(), small.as_ref().or(base.as_ref()));
        let dark = match (&dark, &small_dark) {
            (None, None) => light.clone(),
            _ => {
                let large = dark.as_ref().or(base.as_ref());
                sizes(large, small_dark.as_ref().or(small.as_ref()).or(large))
            }
        };
        out.insert((name, false), light);
        out.insert((name, true), dark);
    }
    out
}

fn read(path: &Path) -> Option<Vec<u8>> {
    // (a pipe would never end, so only a plain file)
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut out = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX_BYTES).then_some(out)
}

/// The width and height a PNG says at its start. None: not a PNG.
fn sides(b: &[u8]) -> Option<(u32, u32)> {
    if !b.starts_with(b"\x89PNG\r\n\x1a\n") || b.get(12..16)? != b"IHDR" {
        return None;
    }
    let at = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    Some((at(16)?, at(20)?))
}

/// The drawing in a PNG, without the clear space around it. Nothing is unpacked before its size is known to be fine.
fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let (w, h) = sides(bytes)?;
    if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
        return None;
    }
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(MAX_SIDE), Some(MAX_SIDE));
    limits.max_alloc = Some(8 << 20);
    let png = PngDecoder::with_limits(std::io::Cursor::new(bytes), limits).ok()?;
    let all = DynamicImage::from_decoder(png).ok()?.into_rgba8();
    let (mut x, mut y) = ((w, 0), (h, 0));
    for (i, j, _) in all.enumerate_pixels().filter(|(_, _, p)| p[3] > 8) {
        (x, y) = ((x.0.min(i), x.1.max(i + 1)), (y.0.min(j), y.1.max(j + 1)));
    }
    // (nothing to see)
    (x.0 < x.1).then(|| imageops::crop_imm(&all, x.0, y.0, x.1 - x.0, y.1 - y.0).to_image())
}

/// `large` and `small`: what the larger and the small sizes are made from.
fn sizes(large: Option<&RgbaImage>, small: Option<&RgbaImage>) -> Sizes {
    SIZES.map(|s| if s <= SMALL { small } else { large }.map(|i| fit(i, s * 2))).into()
}

/// The drawing in the middle of a square of `side`, as the renderer takes it (BGRA).
fn fit(icon: &RgbaImage, side: u32) -> Arc<RenderImage> {
    // Colors count by how much of them is seen, or the clear part's color would show at the edges.
    let soft: ImageBuffer<Rgba<f32>, Vec<f32>> = ImageBuffer::from_fn(icon.width(), icon.height(), |x, y| {
        let [r, g, b, a] = icon.get_pixel(x, y).0.map(|v| f32::from(v) / 255.);
        Rgba([r * a, g * a, b * a, a])
    });
    let k = side as f32 * FILL / icon.width().max(icon.height()) as f32;
    let long = |v: u32| ((v as f32 * k).round() as u32).clamp(1, side);
    let (w, h) = (long(icon.width()), long(icon.height()));
    let small = imageops::resize(&soft, w, h, FilterType::CatmullRom);
    let mut out = RgbaImage::new(side, side);
    for (x, y, p) in small.enumerate_pixels().filter(|(_, _, p)| p[3] > 0.) {
        let [r, g, b, a] = p.0;
        let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        out.put_pixel(x + (side - w) / 2, y + (side - h) / 2, Rgba([byte(b / a), byte(g / a), byte(r / a), byte(a)]));
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(out)]))
}

/// The provider's own icon in a place of `size`, None without one.
pub fn icon(runs: &Runs, dark: bool, size: f32) -> Option<Div> {
    match runs {
        Runs::Agent(a) => named(a.key(), dark, size),
        Runs::OwnApi | Runs::Unknown(_) => None,
    }
}

/// The icon of who makes `model`, None without one or when the maker isn't known. Its place stays free while the files
/// are read.
pub fn maker(model: &str, dark: bool, size: f32) -> Option<Div> {
    let name = sb_core::accounts::maker(model)?;
    let reading = || (folder_there() && STAMP.with_borrow(|s| s.is_none())).then(|| div().flex_none().size(px(size)));
    named(name, dark, size).or_else(reading)
}

fn named(name: &'static str, dark: bool, size: f32) -> Option<Div> {
    let at = SIZES.iter().position(|s| *s as f32 >= size).unwrap_or(SIZES.len() - 1);
    let image = ICONS.with_borrow(|c| c.get(&(name, dark))?.get(at)?.clone())?;
    Some(div().flex_none().size(px(size)).child(img(image).size_full()))
}

/// Whether this computer has the folder, known from the first frame on: what icons need beside them has its place
/// before they're read.
pub fn folder_there() -> bool {
    FOLDER.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];

    /// A clear picture with a block of `color` in it.
    fn png(side: (u32, u32), at: (u32, u32), block: (u32, u32), color: [u8; 4]) -> Vec<u8> {
        let inside = |v: u32, from: u32, len: u32| v >= from && v < from + len;
        let i = RgbaImage::from_fn(side.0, side.1, |x, y| {
            Rgba(if inside(x, at.0, block.0) && inside(y, at.1, block.1) { color } else { [0; 4] })
        });
        let mut out = std::io::Cursor::new(Vec::new());
        i.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn pixel(i: &RenderImage, x: usize, y: usize) -> [u8; 4] {
        let at = (y * i.size(0).width.0 as usize + x) * 4;
        i.as_bytes(0).unwrap()[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn an_icon_keeps_its_color_and_shape_and_sits_in_the_middle() {
        let icon = decode(&png((256, 256), (10, 20), (100, 50), RED)).expect("a plain icon");
        assert_eq!(icon.dimensions(), (100, 50), "without the space around it");
        let d = fit(&icon, 40);
        assert_eq!((d.size(0).width.0, d.size(0).height.0), (40, 40));
        assert_eq!(pixel(&d, 20, 20), [0, 0, 255, 255], "red, as BGRA");
        assert_eq!((pixel(&d, 20, 8)[3], pixel(&d, 1, 20)[3]), (0, 0), "still twice as wide as high");
        // however thin a drawing is, its picture is no larger
        let thin = fit(&decode(&png((512, 512), (0, 0), (1, 512), RED)).unwrap(), 26);
        assert_eq!((thin.size(0).width.0, thin.size(0).height.0), (26, 26));
    }

    #[test]
    fn a_file_that_cant_be_used_is_no_icon() {
        let good = png((64, 64), (8, 8), (48, 48), RED);
        assert!(decode(&good).is_some());
        assert!(decode(&png((512, 512), (8, 8), (48, 48), RED)).is_some());
        // its header says more than there is: refused before anything is unpacked
        let says = |w: u32, h: u32| {
            let mut b = good.clone();
            b[16..20].copy_from_slice(&w.to_be_bytes());
            b[20..24].copy_from_slice(&h.to_be_bytes());
            b
        };
        for bad in [
            Vec::new(),
            b"not a picture".to_vec(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M1 1h8v8z"/></svg>"#.to_vec(),
            good[..20].to_vec(),
            good[..good.len() / 2].to_vec(),
            png((513, 8), (0, 0), (8, 8), RED),
            png((8, 513), (0, 0), (8, 8), RED),
            says(60000, 60000),
            says(0, 64),
            png((64, 64), (0, 0), (0, 0), RED),
        ] {
            assert!(decode(&bad).is_none(), "{} bytes", bad.len());
        }
    }

    #[test]
    fn a_file_is_read_up_to_its_limit() {
        let dir = crate::testdir::path("provider-icons");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("claude.png");
        assert_eq!(read(&p), None);
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(read(&p).as_deref(), Some(&b"abc"[..]));
        std::fs::write(&p, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(read(&p), None);
        assert_eq!(read(&dir), None, "a folder");
    }

    #[test]
    fn the_file_made_for_the_look_and_size_comes_first() {
        let dir = crate::testdir::path("provider-icons-kinds");
        std::fs::create_dir_all(&dir).unwrap();
        let empty = stamp(&dir);
        // each kind has its own red
        for (i, kind) in KINDS.iter().enumerate() {
            std::fs::write(file(&dir, "claude", kind), png((9, 9), (0, 0), (9, 9), [100 + i as u8, 0, 0, 255]))
                .unwrap();
        }
        std::fs::write(file(&dir, "codex", ""), png((9, 9), (0, 0), (9, 9), [100, 0, 0, 255])).unwrap();
        std::fs::write(file(&dir, "codex", "-dark"), b"broken").unwrap();
        std::fs::write(dir.join("silk.svg"), "<svg/>").unwrap();
        assert_ne!(stamp(&dir), empty, "a change is seen");
        assert_eq!(stamp(&dir), stamp(&dir));
        let all = read_all(&dir);
        let which = |name, dark, size: u32| {
            let i = all[&(name, dark)][SIZES.iter().position(|s| *s == size).unwrap()].as_ref()?;
            Some(pixel(i, size as usize, size as usize)[2] - 100)
        };
        assert_eq!([which("claude", false, 22), which("claude", true, 22)], [Some(0), Some(1)]);
        assert_eq!([which("claude", false, 14), which("claude", true, 14)], [Some(2), Some(3)]);
        assert_eq!([which("codex", true, 14), which("codex", true, 22)], [Some(0); 2], "one good file does for all");
        assert_eq!(which("silk", true, 22), None, "only PNG");
        assert!(icon(&Agent::Antigravity.into(), false, 22.).is_none(), "tests don't read this computer's folder");
    }
}
