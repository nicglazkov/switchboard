//! The Lanes tokens, for dark and light.
//! State colors keep their meaning everywhere: need (pink), working (blue), warm (green), cold (amber), offline (red).

use gpui::{App, BoxShadow, Global, Hsla, Rgba, point, px, rgb, rgba};
use sb_core::chat_states;
use sb_core::{Lamp, MachineLamp};

pub const UI: &str = "Instrument Sans";
pub const NUM: &str = "JetBrains Mono";
pub const BRAND: &str = "Manrope";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    System,
    Dark,
    Light,
}

impl Mode {
    pub fn parse(s: Option<&str>) -> Mode {
        match s {
            #[cfg(feature = "shots")]
            Some("graphite-dark" | "harbor-dark") => Mode::Dark,
            #[cfg(feature = "shots")]
            Some("graphite-light" | "harbor-light") => Mode::Light,
            Some("dark") => Mode::Dark,
            Some("light") => Mode::Light,
            _ => Mode::System,
        }
    }
    pub fn name(self) -> Option<&'static str> {
        match self {
            Mode::Dark => Some("dark"),
            Mode::Light => Some("light"),
            Mode::System => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Season {
    Spring,
    Summer,
    Autumn,
    Winter,
}

impl Season {
    pub const ALL: [Season; 4] = [Season::Spring, Season::Summer, Season::Autumn, Season::Winter];

    pub fn key(self) -> &'static str {
        match self {
            Season::Spring => "spring",
            Season::Summer => "summer",
            Season::Autumn => "autumn",
            Season::Winter => "winter",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Season::Spring => "Spring",
            Season::Summer => "Summer",
            Season::Autumn => "Autumn",
            Season::Winter => "Winter",
        }
    }

    /// Meteorological season from 0-indexed month (0 = Jan .. 11 = Dec). Flipped by 6 months in the southern hemisphere.
    pub fn from_month(month: u32, south: bool) -> Season {
        let m = if south { (month + 6) % 12 } else { month % 12 };
        match m {
            11 | 0 | 1 => Season::Winter,
            2..=4 => Season::Spring,
            5..=7 => Season::Summer,
            _ => Season::Autumn,
        }
    }

    pub fn to_scene(self) -> sb_scene::harbor::Season {
        match self {
            Season::Spring => sb_scene::harbor::Season::Spring,
            Season::Summer => sb_scene::harbor::Season::Summer,
            Season::Autumn => sb_scene::harbor::Season::Autumn,
            Season::Winter => sb_scene::harbor::Season::Winter,
        }
    }
}

/// Seasonal theme preference (#506): Off by default, Automatic by calendar date, or one fixed season.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SeasonPref {
    #[default]
    Off,
    Auto,
    Fixed(Season),
}

impl SeasonPref {
    pub fn parse(s: Option<&str>) -> SeasonPref {
        match s {
            Some("auto") => SeasonPref::Auto,
            Some("spring") => SeasonPref::Fixed(Season::Spring),
            Some("summer") => SeasonPref::Fixed(Season::Summer),
            Some("autumn") => SeasonPref::Fixed(Season::Autumn),
            Some("winter") => SeasonPref::Fixed(Season::Winter),
            _ => SeasonPref::Off,
        }
    }

    pub fn key(self) -> Option<&'static str> {
        match self {
            SeasonPref::Off => None,
            SeasonPref::Auto => Some("auto"),
            SeasonPref::Fixed(s) => Some(s.key()),
        }
    }

    /// Active season for the given 0-indexed month and hemisphere. None when Off.
    pub fn resolve(self, month: u32, south: bool) -> Option<Season> {
        match self {
            SeasonPref::Off => None,
            SeasonPref::Auto => Some(Season::from_month(month, south)),
            SeasonPref::Fixed(s) => Some(s),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub season: Option<Season>,
    pub bg: Hsla,
    pub bg2: Hsla,
    pub panel: Hsla,
    pub panel2: Hsla,
    pub panel3: Hsla,
    pub line: Hsla,
    pub line2: Hsla,
    pub rule: Hsla,
    pub track: Hsla,
    pub fill: Hsla,
    pub ink: Hsla,
    pub ink2: Hsla,
    pub label: Hsla,
    pub dim: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub run: Hsla,
    pub warm: Hsla,
    pub cold: Hsla,
    pub need: Hsla,
    pub bad: Hsla,
    pub idle: Hsla,
    pub stall: Hsla,
    pub sel: Hsla,
    pub press: Hsla,
    pub hover: Hsla,
    pub chip_bg: Hsla,
    pub chip_ink: Hsla,
    pub scrim: Hsla,
    pub shadow: Hsla,
    shadow_y: f32,
    shadow_blur: f32,
}

impl Global for Theme {}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}
fn ca(hex: u32) -> Hsla {
    rgba(hex).into()
}

impl Theme {
    pub fn dark() -> Theme {
        Theme {
            dark: true,
            season: None,
            bg: c(0x121416),
            bg2: c(0x121416),
            panel: c(0x1D2125),
            panel2: c(0x1D2125),
            panel3: c(0x24292E),
            line: c(0x262A2F),
            line2: c(0x353A40),
            rule: c(0x262A2F),
            track: c(0x2C3136),
            fill: c(0xB8BDC3),
            ink: c(0xEDEFF1),
            ink2: c(0xB8BDC3),
            label: c(0xB8BDC3),
            dim: c(0x9AA0A7),
            // The quietest text still reads at 4.5:1 on every surface, the raised one (panel3) included.
            faint: c(0x8B9198),
            accent: c(0x3CC7C2),
            on_accent: c(0x072624),
            run: c(chat_states::RUN_DARK),
            warm: c(chat_states::WARM_DARK),
            cold: c(chat_states::COLD_DARK),
            need: c(chat_states::NEED_DARK),
            bad: c(chat_states::BAD_DARK),
            idle: c(chat_states::IDLE_DARK),
            stall: c(chat_states::STALL_DARK),
            sel: ca(0x3CC7C221),
            press: ca(0xEDEFF112),
            hover: ca(0xEDEFF10F),
            chip_bg: c(0x24292E),
            chip_ink: c(0xB8BDC3),
            scrim: ca(0x00000080),
            shadow: ca(0x0000008C),
            shadow_y: 20.,
            shadow_blur: 56.,
        }
    }

    pub fn light() -> Theme {
        Theme {
            dark: false,
            season: None,
            bg: c(0xF4F5F5),
            bg2: c(0xF4F5F5),
            panel: c(0xFFFFFF),
            panel2: c(0xFFFFFF),
            panel3: c(0xEEF0F1),
            line: c(0xE3E5E7),
            line2: c(0xD0D4D8),
            rule: c(0xE3E5E7),
            track: c(0xE3E5E7),
            fill: c(0x454B52),
            ink: c(0x15191C),
            ink2: c(0x454B52),
            label: c(0x454B52),
            // Both greys are text colors, so both pass 4.5:1 on the window, a panel and a raised panel.
            dim: c(0x5C6269),
            faint: c(0x686E76),
            accent: c(0x0C7480),
            on_accent: c(0xFFFFFF),
            run: c(chat_states::RUN_LIGHT),
            warm: c(chat_states::WARM_LIGHT),
            cold: c(chat_states::COLD_LIGHT),
            need: c(chat_states::NEED_LIGHT),
            bad: c(chat_states::BAD_LIGHT),
            idle: c(chat_states::IDLE_LIGHT),
            stall: c(chat_states::STALL_LIGHT),
            sel: ca(0x0C74801A),
            press: ca(0x15191C0F),
            hover: ca(0x15191C0D),
            chip_bg: c(0xEEF0F1),
            chip_ink: c(0x454B52),
            scrim: ca(0x15191C42),
            shadow: ca(0x15191C2E),
            shadow_y: 18.,
            shadow_blur: 50.,
        }
    }

    /// Calm, readable seasonal tint layered onto Light or Dark (#506). Returns the base theme untouched when `season`
    /// is None (off by default, zero extra memory or allocations). Every text/surface pair keeps >= 4.5:1 contrast.
    pub fn for_look(dark: bool, season: Option<Season>) -> Theme {
        let mut t = if dark { Theme::dark() } else { Theme::light() };
        let Some(s) = season else { return t };
        t.season = Some(s);
        // Subtle tint toward a calm seasonal hue while keeping surfaces neutral and readable.
        let (tint, accent_dark, accent_light, on_dark) = match s {
            Season::Spring => (c(0x63B387), c(0x47CFA0), c(0x13795A), c(0x06241B)),
            Season::Summer => (c(0x52A8D8), c(0x3CC7C2), c(0x0C7480), c(0x072624)),
            Season::Autumn => (c(0xC88A4B), c(0xE0A352), c(0x9A5812), c(0x241505)),
            Season::Winter => (c(0x7EA8D8), c(0x68B9E8), c(0x1C659A), c(0x071C2B)),
        };
        let (bg_k, panel_k, line_k) = if dark { (0.045, 0.03, 0.05) } else { (0.045, 0.015, 0.06) };
        t.bg = mix(t.bg, tint, bg_k);
        t.bg2 = mix(t.bg2, tint, bg_k);
        t.panel = mix(t.panel, tint, panel_k);
        t.panel2 = mix(t.panel2, tint, panel_k);
        t.panel3 = mix(t.panel3, tint, bg_k);
        t.line = mix(t.line, tint, line_k);
        t.line2 = mix(t.line2, tint, line_k);
        t.rule = mix(t.rule, tint, line_k);
        t.chip_bg = mix(t.chip_bg, tint, bg_k);
        // Keep quiet text (dim, faint) strictly >= 4.5:1 on tinted surfaces in both light and dark.
        if dark {
            t.faint = mix(t.faint, t.ink, 0.06);
        } else {
            t.dim = mix(t.dim, t.ink, 0.08);
            t.faint = mix(t.faint, t.ink, 0.14);
        }
        if dark {
            t.accent = accent_dark;
            t.on_accent = on_dark;
            t.sel = accent_dark.alpha(0.14);
        } else {
            t.accent = accent_light;
            t.on_accent = c(0xFFFFFF);
            t.sel = accent_light.alpha(0.11);
        }
        t
    }

    // Surface studies for the review build. State colors always come from chat_states.
    #[cfg(any(test, feature = "shots"))]
    fn review_colors(mut self, name: &str) -> Self {
        let [bg, card, ink, dim, line, soft, accent, on, tint] = match name {
            "graphite-light" => {
                [0xf5f5f4, 0xffffff, 0x18181a, 0x5c5c60, 0xe1e1df, 0xebebe9, 0x242427, 0xffffff, 0xe6e6e4]
            }
            "graphite-dark" => {
                [0x0f0f10, 0x1a1a1c, 0xf1f1f0, 0xa7a7ab, 0x2d2d30, 0x262629, 0xececea, 0x161618, 0x333337]
            }
            "harbor-light" => {
                [0xf2f5f9, 0xffffff, 0x131c28, 0x536072, 0xdce3ec, 0xe5ebf3, 0x0b57a4, 0xffffff, 0xdfebf9]
            }
            "harbor-dark" => [0x0b1118, 0x151d27, 0xebf1f8, 0x9dabbc, 0x27323f, 0x1f2935, 0x85bdfa, 0x04203f, 0x17304d],
            _ => return self,
        }
        .map(c);
        self.bg = bg;
        self.bg2 = bg;
        self.panel = card;
        self.panel2 = card;
        self.panel3 = soft;
        self.line = line;
        self.rule = line;
        self.ink = ink;
        self.dim = dim;
        self.accent = accent;
        self.on_accent = on;
        self.sel = tint;
        self
    }

    pub fn get(cx: &App) -> Theme {
        *cx.global::<Theme>()
    }

    /// Installs the theme and hands the same colors to gpui-base's inputs.
    pub fn install(self, cx: &mut App) {
        let t = self;
        #[cfg(feature = "shots")]
        let t = t.review_colors(std::env::var("SB_THEME").as_deref().unwrap_or(""));
        cx.set_global(t);
        let tok = &mut gpui_base::Theme::global_mut(cx).tokens.colors;
        tok.background = t.bg2;
        tok.foreground = t.ink;
        tok.surface = t.panel;
        tok.surface_foreground = t.ink;
        tok.primary = t.accent;
        tok.primary_foreground = t.on_accent;
        tok.muted = t.panel3;
        tok.muted_foreground = t.faint;
        tok.accent = t.accent;
        tok.accent_foreground = t.on_accent;
        tok.border = t.line;
        tok.input = t.line;
        tok.ring = t.accent;
        tok.selection = t.accent.alpha(if t.dark { 0.32 } else { 0.22 });
    }

    pub fn lamp(&self, l: Lamp) -> Hsla {
        match l {
            Lamp::Held | Lamp::Wait => self.need,
            Lamp::Run => self.run,
            Lamp::Stall => self.stall,
            Lamp::Warm => self.warm,
            Lamp::Cold => self.cold,
            Lamp::Idle => self.idle,
        }
    }

    pub fn machine(&self, l: MachineLamp) -> Hsla {
        match l {
            MachineLamp::On => self.warm,
            MachineLamp::Off => self.bad,
            MachineLamp::Warn => self.cold,
        }
    }

    /// The soft drop shadow under popovers, sheets and the floating inspector.
    pub fn drop(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.shadow,
            offset: point(px(0.), px(self.shadow_y)),
            blur_radius: px(self.shadow_blur),
            spread_radius: px(0.),
            inset: false,
        }]
    }

    /// The same, small, for what lies on a picture: `drop` smudges it.
    pub fn lift(&self) -> Vec<BoxShadow> {
        let mut s = self.drop();
        (s[0].offset.y, s[0].blur_radius) = (px(2.), px(10.));
        s
    }

    /// A 1px ring drawn inside the box (no layout shift).
    pub fn ring(color: Hsla) -> BoxShadow {
        BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true }
    }

    /// The keyboard focus ring of something without a background: 2 px just inside it.
    pub fn ring_in(accent: Hsla) -> Vec<BoxShadow> {
        vec![BoxShadow { spread_radius: px(2.), inset: true, ..Self::focus_ring(accent).remove(0) }]
    }

    /// The keyboard focus ring: 2 px of the accent just outside the control, so it never covers the label.
    pub fn focus_ring(accent: Hsla) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: accent.alpha(0.75),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: false,
        }]
    }
}

/// What the Mac draws around the app's own pixels (title bars, traffic lights, menus, the folder dialog) in a look:
/// Light or Dark when the app is set to one, and the system's own, None, when the app follows the system.
pub fn native_look(mode: Mode) -> Option<gpui::WindowAppearance> {
    match mode {
        Mode::Dark => Some(gpui::WindowAppearance::Dark),
        Mode::Light => Some(gpui::WindowAppearance::Light),
        Mode::System => None,
    }
}

/// Tells the Mac which look its own parts of the windows take, so a dark Settings window does not wear a light
/// title bar when the system is light. Only when it changes: the Mac repaints every window's frame for it.
pub fn sync_native(mode: Mode, cx: &App) {
    static LAST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);
    if !cfg!(target_os = "macos") {
        return;
    }
    let now = mode as u8;
    if LAST.swap(now, std::sync::atomic::Ordering::Relaxed) != now {
        cx.set_window_appearance(native_look(mode));
    }
}

/// Active season from the saved settings and current local calendar month. None when off (default).
pub fn active_season(settings: &crate::state::Settings, now: f64) -> Option<Season> {
    SeasonPref::parse(settings.season_theme.as_deref()).resolve(sb_core::fmt::month(now), settings.south_hemisphere)
}

/// Saves the app's look (System follows the window's appearance) and repaints every window.
pub fn set_mode(mode: Mode, window: &gpui::Window, cx: &mut App) {
    save_look(cx, |s| s.theme = mode.name().map(str::to_string));
    sync_native(mode, cx);
    let dark = match mode {
        Mode::Dark => true,
        Mode::Light => false,
        Mode::System => {
            matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
        }
    };
    let season = active_season(&crate::state::app(cx).read(cx).settings, crate::state::AppState::now());
    Theme::for_look(dark, season).install(cx);
    cx.refresh_windows();
}

/// Saves the seasonal theme choice (Off, Auto, or a fixed season) and repaints every window.
pub fn set_season(pref: SeasonPref, window: &gpui::Window, cx: &mut App) {
    save_look_here(cx, |s| s.season_theme = pref.key().map(str::to_string));
    reinstall_current(window, cx);
}

/// Saves Northern vs Southern hemisphere for Automatic seasonal themes and repaints every window.
pub fn set_hemisphere(south: bool, window: &gpui::Window, cx: &mut App) {
    save_look_here(cx, |s| s.south_hemisphere = south);
    reinstall_current(window, cx);
}

fn reinstall_current(window: &gpui::Window, cx: &mut App) {
    let app = crate::state::app(cx).read(cx);
    let mode = Mode::parse(app.settings.theme.as_deref());
    let dark = match mode {
        Mode::Dark => true,
        Mode::Light => false,
        Mode::System => {
            matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
        }
    };
    let season = active_season(&app.settings, crate::state::AppState::now());
    Theme::for_look(dark, season).install(cx);
    cx.refresh_windows();
}

/// Changes the saved look (theme or terminal), syncs it to the server and repaints every window.
pub fn save_look(cx: &mut App, f: impl FnOnce(&mut crate::state::Settings)) {
    crate::state::app(cx).update(cx, |s, cx| {
        f(&mut s.settings);
        s.save_settings();
        s.sync_appearance(cx);
    });
    cx.refresh_windows();
}

/// Changes a part of the look that each computer keeps for itself (the terminal's text size) and repaints every
/// window. Nothing is sent: the server does not hold it.
pub fn save_look_here(cx: &mut App, f: impl FnOnce(&mut crate::state::Settings)) {
    crate::state::app(cx).update(cx, |s, _| {
        f(&mut s.settings);
        s.save_settings();
    });
    cx.refresh_windows();
}

/// Saves the terminal's color scheme and repaints every window.
pub fn set_term_colors(id: &str, cx: &mut App) {
    let id = id.to_string();
    save_look(cx, |s| s.term_colors = Some(id));
}

/// `a` moved toward `b` by `t`, in RGB.
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    Rgba { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel_lum(h: Hsla) -> f32 {
        let rgb = h.to_rgb();
        let lin = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (l1, l2) = (rel_lum(a), rel_lum(b));
        (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
    }

    #[test]
    fn the_mac_frame_follows_the_app_when_it_is_set_and_the_system_when_it_is_not() {
        assert_eq!(native_look(Mode::Dark), Some(gpui::WindowAppearance::Dark));
        assert_eq!(native_look(Mode::Light), Some(gpui::WindowAppearance::Light));
        assert_eq!(native_look(Mode::System), None, "System: the Mac keeps following its own setting");
    }

    #[test]
    fn a_fixed_season_survives_reopening_dates_and_hemispheres() {
        for season in Season::ALL {
            let fixed = SeasonPref::parse(SeasonPref::Fixed(season).key());
            for month in 0..12 {
                for south in [true, false] {
                    assert_eq!(fixed.resolve(month, south), Some(season));
                }
            }
        }
    }

    #[test]
    fn seasonal_themes_default_off_and_flip_for_southern_hemisphere() {
        assert_eq!(SeasonPref::parse(None), SeasonPref::Off);
        assert_eq!(SeasonPref::Off.resolve(0, false), None);
        // Northern hemisphere: Dec/Jan/Feb = Winter, Mar/Apr/May = Spring, Jun/Jul/Aug = Summer, Sep/Oct/Nov = Autumn
        let north: Vec<Season> = (0..12).map(|m| Season::from_month(m, false)).collect();
        let south: Vec<Season> = (0..12).map(|m| Season::from_month(m, true)).collect();
        assert_eq!(north[0], Season::Winter);
        assert_eq!(north[3], Season::Spring);
        assert_eq!(north[6], Season::Summer);
        assert_eq!(north[9], Season::Autumn);
        for m in 0..12 {
            assert_eq!(south[m], north[(m + 6) % 12], "month {m} flips by 6 months in the southern hemisphere");
        }
        // Off returns exact base theme with zero seasonal tint
        let base_d = Theme::dark();
        let off_d = Theme::for_look(true, None);
        assert_eq!((base_d.bg, base_d.accent, off_d.season), (off_d.bg, off_d.accent, None));
    }

    #[test]
    fn both_appearances_use_the_shared_state_colors() {
        for (t, dark) in [(Theme::light(), false), (Theme::dark(), true)] {
            for (lamp, light, night) in [
                (Lamp::Wait, chat_states::NEED_LIGHT, chat_states::NEED_DARK),
                (Lamp::Run, chat_states::RUN_LIGHT, chat_states::RUN_DARK),
                (Lamp::Warm, chat_states::WARM_LIGHT, chat_states::WARM_DARK),
                (Lamp::Cold, chat_states::COLD_LIGHT, chat_states::COLD_DARK),
                (Lamp::Idle, chat_states::IDLE_LIGHT, chat_states::IDLE_DARK),
                (Lamp::Stall, chat_states::STALL_LIGHT, chat_states::STALL_DARK),
            ] {
                assert_eq!(t.lamp(lamp), c(if dark { night } else { light }));
                assert!(contrast(t.lamp(lamp), t.panel) >= 4.5);
            }
        }
    }

    #[test]
    fn workspace_reviews_keep_legible_states_and_buttons() {
        for name in ["graphite-dark", "graphite-light", "harbor-dark", "harbor-light"] {
            let base = Theme::for_look(name.ends_with("dark"), None);
            let t = base.review_colors(name);
            assert!(contrast(t.accent, t.on_accent) >= 4.5);
            for bg in [t.panel, t.bg] {
                for ink in [t.ink, t.dim, t.need, t.run, t.warm, t.cold, t.idle, t.stall, t.bad] {
                    assert!(contrast(ink, bg) >= 4.5, "{name}");
                }
            }
        }
    }

    #[test]
    fn every_seasonal_theme_keeps_text_contrast_readable() {
        for dark in [false, true] {
            for s in std::iter::once(None).chain(Season::ALL.into_iter().map(Some)) {
                let t = Theme::for_look(dark, s);
                for fill in [t.accent, mix(t.accent, t.ink, 0.1), mix(t.accent, t.ink, 0.2)] {
                    assert!(contrast(t.on_accent, fill) >= 4.5, "button in {s:?} (dark={dark})");
                }
                for (sname, surf) in [
                    ("bg", t.bg),
                    ("bg2", t.bg2),
                    ("panel", t.panel),
                    ("panel2", t.panel2),
                    ("panel3", t.panel3),
                    ("chip", t.chip_bg),
                ] {
                    for (tname, ink) in [
                        ("ink", t.ink),
                        ("ink2", t.ink2),
                        ("label", t.label),
                        ("link", t.accent),
                        ("dim", t.dim),
                        ("faint", t.faint),
                        ("need", t.need),
                        ("run", t.run),
                        ("warm", t.warm),
                        ("cold", t.cold),
                        ("idle", t.idle),
                        ("stall", t.stall),
                        ("offline", t.bad),
                    ] {
                        let ratio = contrast(ink, surf);
                        assert!(ratio >= 4.5, "low contrast {ratio:.2} for {tname} on {sname} in {s:?} (dark={dark})");
                    }
                }
            }
        }
    }
}
