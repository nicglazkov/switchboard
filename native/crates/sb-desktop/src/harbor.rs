//! The harbor: the board's chats as ships at sea, for people who'd rather look at that. The same chats, the same words
//! and the same way to open one; nothing is asked of the server for it.
//!
//! `HarborView` owns the scene (sb-scene's `harbor`). It's made when the harbor comes up and dropped when anything else
//! does, and with it go the drawing thread and the graphics memory. The board window (at the end here) says when that
//! is, and puts the status line above it and the box for a new chat (sheetquick.rs) under it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AccessibleAction, AnyElement, Bounds, ClickEvent, Context, Corners, CursorStyle, DispatchPhase, Entity,
    EventEmitter, FocusHandle, FontWeight, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, PinchEvent, Pixels, Point, RenderImage, Role, ScrollWheelEvent, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, prelude::*, px, relative,
};
use sb_core::harbor::{Berth, Harbor, Ship, Tower};
use sb_scene::harbor::{self as scene, Agent, Doing, Hand, Kind, Map, Press, Season, Stage, What};
use sb_scene::{News, View, Why};

use crate::setupscene::{self, Mark};
use crate::sheet::{NewSheet, QUICK_ASK, SheetEvent};
use crate::state::{AppState, NoticeAct};
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx, Main};

/// Names on the picture look the same in light and dark: they're on the picture, as in setup.
const PILL: u32 = 0xF8F6F0;
const PILL_INK: u32 = 0x14223D;
const NAME_SIZE: f32 = 12.5;
const NAME_H: f32 = 24.;
/// A name takes at most this much, and then ends in dots.
const NAME_W: f32 = 230.;
/// How long until it says that it's still opening.
const SLOW: Duration = Duration::from_millis(700);
/// How often the lines that count time are made again when nothing else changes ("For 12m").
const AGE_S: f64 = 20.;

pub enum HarborEvent {
    /// Open this chat as the board does.
    Open(String),
    /// `lost` was set: time to look at it.
    Gone,
}

/// Why the harbor went back to the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    NoChip,
    /// It did draw, but too slowly, or it stopped.
    Slow,
    /// The app ended before the first picture, twice in a row.
    Ended,
}

pub struct HarborView {
    app: Entity<AppState>,
    /// The board window's own focus, for when a click lands on the water.
    root: FocusHandle,
    stage: Option<Stage>,
    mark: Option<Mark>,
    img: Option<Arc<RenderImage>>,
    map: Map,
    /// The names in the last picture drawn. A click on one is a click on what it names.
    tags: Vec<scene::Tag>,
    at: Bounds<Pixels>,
    view: Option<View>,
    model: Harbor,
    /// When `model` was made; 0 makes it again.
    made: f64,
    told: Option<scene::Harbor>,
    calm: Option<bool>,
    /// What the keyboard was on when it last drew.
    keyed: Option<What>,
    /// What the pointer is on, and what was picked: its card shows.
    under: Option<What>,
    on_name: bool,
    pick: Option<What>,
    /// Why there's no picture and won't be. The board looks at this, so it can't miss it.
    lost: Option<Lost>,
    /// The card in the last picture drawn.
    carded: Option<What>,
    focus_card: bool,
    card: FocusHandle,
    press: Option<Press>,
    keys: HashMap<What, FocusHandle>,
    widths: HashMap<SharedString, f32>,
    opened: Instant,
    _tasks: [Task<()>; 2],
    _subs: Vec<Subscription>,
}

impl EventEmitter<HarborEvent> for HarborView {}

impl HarborView {
    fn new(app: Entity<AppState>, root: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> HarborView {
        let (tx, rx) = smol::channel::unbounded();
        let (mark, lost) = match Self::begin(cx) {
            Ok(mark) => (mark, None),
            Err(why) => (None, Some(why)),
        };
        #[cfg(test)]
        if let Some(p) = cx.try_global::<Pretend>() {
            p.news.replace(Some(tx.clone()));
        }
        // (a test has no picture and looks at the rest)
        let stage = (lost.is_none() && !cfg!(test)).then(|| {
            Stage::open(move |n| {
                let _ = tx.try_send(n);
            })
        });
        if let Some(s) = &stage {
            s.seen(window.is_visible());
        }
        let news = cx.spawn(async move |this, cx| {
            while let Ok(n) = rx.recv().await {
                let gone = this.update(cx, |h: &mut HarborView, cx| {
                    if let News::Still(why) = n {
                        log::info!("harbor: no picture ({why:?})");
                        (h.stage, h.mark) = (None, None);
                        h.lost = Some(if matches!(why, Why::NoChip(_)) { Lost::NoChip } else { Lost::Slow });
                        cx.emit(HarborEvent::Gone);
                    }
                    cx.notify();
                });
                if gone.is_err() {
                    break;
                }
            }
        });
        let slow = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        let subs = vec![
            cx.observe(&app, |h: &mut HarborView, _, cx| {
                h.made = 0.;
                cx.notify();
            }),
            cx.on_app_quit(|h: &mut HarborView, _| {
                h.mark = None;
                setupscene::leave(&mut h.stage, setupscene::wait_closed);
                async {}
            }),
            cx.observe_window_visibility(window, |h, v, _, _| {
                if let Some(s) = &h.stage {
                    s.seen(v.is_visible());
                }
            }),
            cx.on_release(|h, cx| {
                if let Some(i) = h.img.take() {
                    cx.drop_image(i, None);
                }
            }),
        ];
        HarborView {
            app,
            root,
            stage,
            mark,
            lost,
            img: None,
            map: Map::default(),
            tags: vec![],
            at: Bounds::default(),
            view: None,
            model: Harbor::default(),
            made: 0.,
            told: None,
            calm: None,
            keyed: None,
            under: None,
            on_name: false,
            pick: None,
            carded: None,
            focus_card: false,
            card: cx.focus_handle(),
            press: None,
            keys: HashMap::new(),
            widths: HashMap::new(),
            opened: Instant::now(),
            _tasks: [news, slow],
            _subs: subs,
        }
    }

    /// Whether a picture may be tried, and the mark that's there until it has come.
    fn begin(cx: &gpui::App) -> Result<Option<Mark>, Lost> {
        #[cfg(test)]
        let (off, dir) = match cx.try_global::<Pretend>() {
            Some(p) => (p.off, p.dir.clone()),
            None => return Ok(None),
        };
        #[cfg(not(test))]
        let (_, off, dir) = (cx, setupscene::off(), setupscene::folder());
        if off {
            log::info!("harbor: turned off");
            return Err(Lost::NoChip);
        }
        let Some(dir) = dir else { return Ok(None) };
        setupscene::harbor_mark(&dir).map(Some).ok_or_else(|| {
            log::info!("harbor: the app ended before the picture, twice in a row");
            Lost::Ended
        })
    }

    fn size(&self) -> [f32; 2] {
        [f32::from(self.at.size.width), f32::from(self.at.size.height)]
    }

    fn local(&self, p: Point<Pixels>) -> [f32; 2] {
        [f32::from(p.x - self.at.origin.x), f32::from(p.y - self.at.origin.y)]
    }

    pub fn hand(&self, h: Hand) {
        if let Some(s) = &self.stage {
            s.hand(h);
        }
    }

    /// Zooms around the middle, for keys and buttons.
    fn zoom(&self, by: f32) {
        let [w, h] = self.size();
        self.hand(Hand::Zoom { by, at: [w / 2., h / 2.] });
    }

    /// The window drew: the strip under the picture starts at `y`, and all that matters goes above it.
    fn free_to(&mut self, y: Pixels, window: &mut Window) {
        let [w, h] = self.size();
        let free = f32::from(y - self.at.origin.y).clamp(0., h);
        let v = View { free: [0., 0., w, free], ..View::full(w, h, window.scale_factor()) };
        if v.ok() && self.view != Some(v) {
            self.view = Some(v);
            if let Some(s) = &self.stage {
                s.view(v);
            }
        }
    }

    /// The chat or computer whose card shows. None closes it.
    pub fn show(&mut self, what: Option<What>, cx: &mut Context<Self>) {
        // The boat for many has no card: its ship's lists them.
        let many = |w: &What| matches!(w, What::Chat(k) if self.model.rest(k).is_some());
        let what = if what.as_ref().is_some_and(many) { what.and_then(|w| self.parent(&w)) } else { what };
        if self.pick != what {
            self.pick = what;
            cx.notify();
        }
    }

    /// The mouse went up where it went down. Twice on a ship opens it, twice on the water resets the view.
    fn click(&mut self, on: Option<What>, count: usize, cx: &mut Context<Self>) {
        match on {
            Some(What::Chat(k)) if count == 2 && self.model.rest(&k).is_none() => cx.emit(HarborEvent::Open(k)),
            None if count == 2 => self.hand(Hand::Reset),
            on if count < 2 => self.show(on, cx),
            _ => {}
        }
    }

    fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The keys are the harbor's again, and not the box's.
        window.focus(&self.root, cx);
        window.prevent_default();
        self.press = Some(Press::new(self.local(e.position), e.button == MouseButton::Right || e.modifiers.shift));
        self.hand(Hand::Hold);
    }

    fn moved(&mut self, e: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        let at = self.local(e.position);
        if e.pressed_button.is_none() {
            // It was let go where this window didn't hear it.
            self.let_go();
        }
        if let Some(p) = &mut self.press {
            if let Some(h) = p.moved(at) {
                self.hand(h);
            }
            return;
        }
        if let Some(s) = self.stage.as_ref().filter(|_| over) {
            s.awake();
        }
        let name = self.tag_at(at).cloned().filter(|_| over);
        let below = over.then(|| self.map.under(at, self.size()).cloned()).flatten();
        // A name lights up nothing new: that would move it to another place, away from the pointer. What was lit stays
        // so while the pointer is on it or on its name.
        let under = match &name {
            Some(_) => self.under.clone().filter(|u| name.as_ref() == Some(u) || below.as_ref() == Some(u)),
            None => below,
        };
        if self.on_name != name.is_some() {
            self.on_name = name.is_some();
            cx.notify();
        }
        if under != self.under {
            self.under = under;
            cx.notify();
        }
    }

    /// Whose name is there.
    fn tag_at(&self, [x, y]: [f32; 2]) -> Option<&What> {
        let on = |t: &&scene::Tag| (t.x..t.x + t.w).contains(&x) && (t.y..t.y + t.h).contains(&y);
        self.tags.iter().find(on).map(|t| &t.what)
    }

    /// Ends a press. True if it was a click.
    fn let_go(&mut self) -> bool {
        let Some(p) = self.press.take() else { return false };
        // (also after a click: every press took hold of the camera)
        self.hand(Hand::LetGo);
        !p.dragged()
    }

    fn up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.let_go() && e.button == MouseButton::Left {
            let at = self.local(e.position);
            let on = self.tag_at(at).or_else(|| self.map.under(at, self.size())).cloned();
            self.click(on, e.click_count, cx);
        }
    }

    fn wheel(&mut self, e: &ScrollWheelEvent) {
        self.hand(setupscene::wheel(e, self.local(e.position)));
    }

    /// Reads the chats again if they may have changed, and tells the scene.
    fn refresh(&mut self, focused: Option<&What>, dark: bool, cx: &mut Context<Self>) {
        let now = AppState::now();
        if (now - self.made).abs() > AGE_S {
            let app = self.app.read(cx);
            self.model = Harbor::build(&app.snap, now, &app.hidden_set(), app.link_up());
            self.made = now;
            self.widths.clear();
            let model = &self.model;
            let there = |w: &What| match w {
                What::Chat(k) => model.ship(k).is_some(),
                What::Computer(m) => model.towers.iter().any(|t| t.machine == *m),
            };
            // One without a boat isn't drawn, and can't keep the keyboard.
            let drawn = |k: &str| model.ship(k).is_some_and(|s| s.drawn) || model.rest(k).is_some();
            self.keys.retain(|w, _| match w {
                What::Chat(k) => drawn(k),
                _ => there(w),
            });
            if self.pick.as_ref().is_some_and(|w| !there(w)) {
                self.pick = None;
            }
        }
        let hot = focused.or(self.under.as_ref()).or(self.pick.as_ref()).cloned();
        let pref_season = {
            let st = &self.app.read(cx).settings;
            crate::theme::active_season(st, now).map(crate::theme::Season::to_scene)
        };
        let mut next = for_scene(&self.model, hot, dark, sb_core::fmt::month(now));
        if let Some(s) = pref_season {
            next.season = s;
        } else if crate::theme::SeasonPref::parse(self.app.read(cx).settings.season_theme.as_deref())
            == crate::theme::SeasonPref::Off
        {
            next.season = Season::Summer;
        }
        if self.told.as_ref() != Some(&next) {
            if let Some(s) = &self.stage {
                s.set(next.clone());
            }
            self.told = Some(next);
        }
        let calm = setupscene::calm(cx);
        if self.calm != Some(calm) {
            self.calm = Some(calm);
            if let Some(s) = &self.stage {
                s.calm(calm);
            }
        }
    }

    /// The newest picture, if there's one that hasn't been shown.
    fn next(&mut self, window: &mut Window) {
        let Some(p) = self.stage.as_ref().and_then(Stage::take) else { return };
        let Some(buf) = image::RgbaImage::from_raw(p.w, p.h, p.bgra) else { return };
        (self.map, self.mark) = (p.map, None);
        let new = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
        if let Some(old) = self.img.replace(new) {
            let _ = window.drop_image(old);
        }
    }

    fn name_of(&self, w: &What) -> Option<(SharedString, Option<Berth>, bool)> {
        match w {
            What::Chat(k) => match self.model.rest(k) {
                Some((_, r)) => Some((r.name.clone().into(), Some(r.berth), true)),
                None => self.model.ship(k).map(|s| (s.name.clone().into(), Some(s.berth), true)),
            },
            What::Computer(m) => self
                .model
                .towers
                .iter()
                .find(|t| t.machine == *m)
                .map(|t| (if t.on { t.label.clone() } else { format!("{}, off", t.label) }.into(), None, t.on)),
        }
    }

    /// The names that show now, each with a place of its own.
    fn names(&mut self, hot: Option<&What>, t: &Theme, window: &Window) -> Vec<AnyElement> {
        let size = self.size();
        if self.img.is_none() || size[0] < 40. {
            self.tags.clear();
            return vec![];
        }
        // A ship whose card is open shows the names of its boats too.
        let show = |m: &scene::Mark| {
            let picked = |w: Option<&What>| w.is_some() && w == self.pick.as_ref();
            m.named || Some(&m.what) == hot || picked(Some(&m.what)) || picked(self.parent(&m.what).as_ref())
        };
        let texts: HashMap<What, _> = self
            .map
            .marks
            .iter()
            .filter(|m| show(m))
            .filter_map(|m| Some((m.what.clone(), self.name_of(&m.what)?)))
            .collect();
        for (text, ..) in texts.values() {
            if !self.widths.contains_key(text) {
                self.widths.insert(text.clone(), measure(text, window));
            }
        }
        let wide = |what: &What| {
            let (text, berth, _) = texts.get(what)?;
            let dot = if berth.is_none() || *berth == Some(Berth::Needs) { 13. } else { 0. };
            Some([(self.widths.get(text)? + 20. + dot).min(NAME_W).min(size[0] - 16.), NAME_H])
        };
        let mut tags = self.map.tags(size, hot, |m| wide(&m.what));
        // The keyboard is on a ship that's out of the picture: its name still shows, at the top.
        if let Some(h) = hot.filter(|h| !tags.iter().any(|t| t.what == **h))
            && let Some([w, h_]) =
                self.name_of(h).map(|(text, ..)| [measure(&text, window).min(NAME_W - 20.) + 20., NAME_H])
        {
            tags.push(scene::Tag { what: h.clone(), x: (size[0] - w) / 2., y: 12., w, h: h_ });
        }
        self.tags = tags;
        self.tags
            .iter()
            .filter_map(|g| {
                let (text, berth, on) = self.name_of(&g.what)?;
                let dot = match berth {
                    Some(Berth::Needs) => Some(t.need),
                    None if on => Some(gpui::rgb(0xE0A030).into()),
                    None => Some(gpui::rgb(0x8A8F98).into()),
                    _ => None,
                };
                Some(
                    div()
                        .absolute()
                        .left(px(g.x))
                        .top(px(g.y))
                        .w(px(g.w))
                        .h(px(g.h))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .rounded(px(ui::R_ITEM))
                        .bg(gpui::rgb(PILL))
                        .text_color(gpui::rgb(PILL_INK))
                        .text_size(crate::ui::font(NAME_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .children(dot.map(|c| div().flex_none().size(px(7.)).rounded_full().bg(c)))
                        .child(ui::line(text))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// Everything the keyboard and a screen reader can reach: the ships and boats, those that need you first, then the
    /// computers. Each lies over its place in the picture. The mouse is handled by the picture as a whole.
    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let size = self.size();
        let ships = in_picture(&self.model);
        let n = ships.len();
        let mut list = div()
            .id("harbor-list")
            .role(Role::List)
            .aria_label(format!("Chats in the harbor. {}", self.model.sum()))
            .aria_size_of_set(n)
            .absolute()
            .inset_0();
        let towers = self.model.towers.iter().map(|t| (What::Computer(t.machine.clone()), say_tower(t, &self.model)));
        let all: Vec<_> = ships.into_iter().chain(towers).enumerate().collect();
        for (i, (what, say)) in all {
            let focus =
                self.keys.entry(what.clone()).or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true)).clone();
            // One that isn't in the picture is still in the list. A sub-chat with no boat is over its chat's ship.
            let ship = || self.map.find(&self.parent(&what)?);
            let (at, half) = self.map.find(&what).or_else(ship).map_or(([0.; 2], [0.; 2]), |m| (m.at, m.half));
            let [w, h] = [0, 1].map(|k| (half[k] * size[k] * 2.).max(24.));
            let (x, y) = (at[0] * size[0] - w / 2., at[1] * size[1] - h / 2.);
            let id = match &what {
                What::Chat(k) => format!("ship-{k}"),
                What::Computer(m) => format!("light-{m}"),
            };
            let press = what.clone();
            list = list.child(
                div()
                    .id(SharedString::from(id))
                    .role(Role::Button)
                    .aria_label(say)
                    .when(i < n, |d| d.aria_position_in_set(i))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(ui::R_CARD))
                    .track_focus(&focus)
                    // (a shadow would cover the ship: nothing lies over it here)
                    .border_2()
                    .border_color(gpui::transparent_black())
                    .focus_visible(|s| s.border_color(gpui::white()))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |h, e: &ClickEvent, _, cx| {
                        if matches!(e, ClickEvent::Keyboard(_)) {
                            h.press_on(&what, cx);
                        }
                    }))
                    .on_a11y_action(AccessibleAction::Click, {
                        let me = cx.weak_entity();
                        move |_, _, cx| {
                            let _ = me.update(cx, |h, cx| h.press_on(&press, cx));
                        }
                    }),
            );
        }
        list.into_any_element()
    }

    /// Enter on something: a ship opens, a lighthouse shows its chats, and the boat for many shows its ship's list.
    fn press_on(&mut self, what: &What, cx: &mut Context<Self>) {
        match what {
            What::Chat(k) if self.model.rest(k).is_none() => cx.emit(HarborEvent::Open(k.clone())),
            _ => {
                self.focus_card = true;
                self.show(Some(what.clone()), cx);
            }
        }
    }

    fn card(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let [w, h] = self.size();
        let (title, sub, body) = match self.pick.as_ref()? {
            What::Chat(k) => {
                let s = self.model.ship(k)?;
                (s.name.clone(), None, self.ship_card(t, s, h, cx))
            }
            What::Computer(m) => {
                let tower = self.model.towers.iter().find(|x| x.machine == *m)?;
                let mut sub =
                    format!("{} · {}", sb_core::model::computer_kind(tower.form.as_deref()), count(tower, &self.model));
                match self.told.as_ref().map_or(0, |h| h.away(m)) {
                    0 => {}
                    n => sub += &format!(". There's no room for {n} of the ships, but here they all are."),
                }
                (tower.label.clone(), Some(sub), self.tower_card(t, tower, h, cx))
            }
        };
        Some(
            div()
                .id("harbor-card")
                .track_focus(&self.card)
                .role(Role::Group)
                .aria_label(title.clone())
                .absolute()
                .top(px(14.))
                .right(px(14.))
                .w(px(320f32.min(w - 28.)))
                .p(px(16.))
                .rounded(px(ui::R_POP))
                .bg(t.panel)
                .border_1()
                .border_color(t.line)
                .shadow(t.lift())
                .occlude()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            ui::wrap(title)
                                .flex_1()
                                .text_size(crate::ui::font(15.))
                                .line_height(relative(1.3))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink)
                                .line_clamp(3),
                        )
                        .child(
                            ui::icon_btn(t, "harbor-card-x", "x", 24.)
                                .role(Role::Button)
                                .aria_label("Close")
                                .on_click(cx.listener(|h, _: &ClickEvent, _, cx| h.show(None, cx))),
                        ),
                )
                .children(sub.map(|s| div().text_size(crate::ui::font(13.)).text_color(t.ink2).child(s)))
                .child(body)
                .into_any_element(),
        )
    }

    /// The ship of the chat that this one is a sub-chat of.
    fn parent(&self, what: &What) -> Option<What> {
        let What::Chat(k) = what else { return None };
        if let Some((ship, _)) = self.model.rest(k) {
            return Some(What::Chat(ship.key.clone()));
        }
        self.model.ship(k)?.under.as_ref().map(|(k, _)| What::Chat(k.clone()))
    }

    fn ship_card(&self, t: &Theme, s: &Ship, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let key = s.key.clone();
        let parent = s.under.as_ref().map(|(k, name)| {
            let k = k.clone();
            ui::focusable(div().id("harbor-parent"), t)
                .role(Role::Button)
                .aria_label(format!("Sub-chat of {name}. Show it"))
                .rounded(px(ui::R_ITEM))
                .cursor_pointer()
                .child(ui::line(format!("Sub-chat of {name}")).text_color(t.ink2))
                .hover(|s| s.underline())
                .on_click(cx.listener(move |h, _: &ClickEvent, _, cx| h.show(Some(What::Chat(k.clone())), cx)))
        });
        let subs: Vec<&Ship> =
            self.model.ships.iter().filter(|x| x.under.as_ref().is_some_and(|(k, _)| *k == s.key)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .text_size(crate::ui::font(13.))
                    .line_height(relative(1.45))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(div().flex_none().size(px(8.)).rounded_full().bg(color(t, s.berth)))
                            .child(ui::line(format!("{} on {}", s.berth.word(), s.computer)).text_color(t.ink)),
                    )
                    .children(parent)
                    .when(!s.line.is_empty(), |d| d.child(ui::wrap(s.line.clone()).text_color(t.ink2).line_clamp(4)))
                    .when(!s.subs.is_empty(), |d| d.child(ui::wrap(s.subs.clone()).text_color(t.ink2))),
            )
            .when(!subs.is_empty(), |d| d.child(self.rows(t, subs.into_iter().map(|s| (s, false)), h - 330., cx)))
            .child(
                div().flex().child(
                    ui::primary_btn(t, "harbor-open", 32.)
                        .role(Role::Button)
                        .aria_label(format!("Open {}", s.name))
                        .child(if s.berth == Berth::Needs { "Answer" } else { "Open chat" })
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(HarborEvent::Open(key.clone())))),
                ),
            )
            .into_any_element()
    }

    /// A computer's chats.
    fn tower_card(&self, t: &Theme, tower: &Tower, h: f32, cx: &mut Context<Self>) -> AnyElement {
        let here = |k: &str| self.model.ship(k).is_some_and(|p| p.machine == tower.machine);
        let ships = self.model.ships.iter().filter(|s| s.machine == tower.machine);
        // A sub-chat is right under its chat, if that one is in this list too.
        self.rows(t, ships.map(|s| (s, s.under.as_ref().is_some_and(|(k, _)| here(k)))), h - 260., cx)
    }

    /// A list of chats, set in a little if they're under the one above. A click shows one, a double click opens it.
    fn rows<'a>(
        &self,
        t: &Theme,
        ships: impl Iterator<Item = (&'a Ship, bool)>,
        h: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (hover, press) = (t.hover, t.press);
        let rows = ships.map(|(s, below)| {
            let key = s.key.clone();
            ui::focusable(div().id(SharedString::from(format!("harbor-row-{}", s.key))), t)
                .role(Role::Button)
                .aria_label(s.say())
                .flex_none()
                .min_h(crate::ui::font(32.))
                .px(px(8.))
                .when(below, |d| d.pl(px(24.)))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(ui::R_ITEM))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .child(div().flex_none().size(px(8.)).rounded_full().bg(color(t, s.berth)))
                .child(ui::line(s.name.clone()).flex_1().text_size(crate::ui::font(13.)).text_color(t.ink))
                .child(div().flex_none().text_size(crate::ui::font(12.)).text_color(t.dim).child(s.berth.word()))
                .on_click(cx.listener(move |h, e: &ClickEvent, _, cx| match e {
                    ClickEvent::Keyboard(_) => cx.emit(HarborEvent::Open(key.clone())),
                    e if e.click_count() == 2 => cx.emit(HarborEvent::Open(key.clone())),
                    _ => h.show(Some(What::Chat(key.clone())), cx),
                }))
        });
        div()
            .id("harbor-rows")
            .max_h(px(h.max(120.)))
            .overflow_y_scroll()
            .mx(px(-8.))
            // Room for a focused row's ring.
            .p(px(3.))
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }

    /// The count at the top left, and the buttons for the camera.
    fn corner(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let btn = |id: &'static str, icon: &str, tip: &'static str| {
            ui::icon_btn(t, id, icon, 28.).role(Role::Button).aria_label(tip).tooltip(ui::tip_text(tip))
        };
        div()
            .absolute()
            .top(px(14.))
            .left(px(14.))
            .occlude()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(12.))
            .pr(px(4.))
            .h(crate::ui::font(36.))
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .border_1()
            .border_color(t.line)
            .child(
                ui::line(self.model.sum())
                    .mr(px(8.))
                    .max_w(px((self.size()[0] - 180.).max(80.)))
                    .text_size(crate::ui::font(13.))
                    .text_color(t.ink),
            )
            .child(
                btn("harbor-out", "zoomout", "Zoom out")
                    .on_click(cx.listener(|h, _: &ClickEvent, _, _| h.zoom(1. / ZOOM))),
            )
            .child(btn("harbor-in", "zoomin", "Zoom in").on_click(cx.listener(|h, _: &ClickEvent, _, _| h.zoom(ZOOM))))
            .child(
                btn("harbor-reset", "fit", "Reset with 0. Arrows turn, Shift and arrows move, plus and minus zoom.")
                    .on_click(cx.listener(|h, _: &ClickEvent, _, _| h.hand(Hand::Reset))),
            )
            .into_any_element()
    }

    /// The picture, and the mouse over it.
    fn water(&self, cx: &mut Context<Self>) -> AnyElement {
        let (me, me2, img) = (cx.entity(), cx.entity(), self.img.clone());
        let cursor = match (&self.press, &self.under) {
            (Some(p), _) if p.dragged() => CursorStyle::ClosedHand,
            (_, on) if on.is_some() || self.on_name => CursorStyle::PointingHand,
            _ => CursorStyle::OpenHand,
        };
        canvas(
            move |b, window, cx| {
                me.update(cx, |h, _| h.at = b);
                window.insert_hitbox(b, HitboxBehavior::Normal)
            },
            move |b, hit, window, _| {
                if let Some(i) = img {
                    let _ = window.paint_image(b, b, Corners::default(), i, 0, false);
                }
                window.set_cursor_style(cursor, &hit);
                let bubble = |p: DispatchPhase| p == DispatchPhase::Bubble;
                let (h, over) = (me2.clone(), hit.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, p, window, cx| {
                    if bubble(p) && e.button != MouseButton::Middle && over.is_hovered(window) {
                        h.update(cx, |h, cx| h.down(e, window, cx));
                    }
                });
                let (h, over) = (me2.clone(), hit.clone());
                window.on_mouse_event(move |e: &MouseMoveEvent, p, window, cx| {
                    if bubble(p) {
                        let over = over.is_hovered(window);
                        h.update(cx, |h, cx| h.moved(e, over, cx));
                    }
                });
                let h = me2.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, p, _, cx| {
                    if bubble(p) {
                        h.update(cx, |h, cx| h.up(e, cx));
                    }
                });
                let (h, over) = (me2.clone(), hit.clone());
                window.on_mouse_event(move |e: &ScrollWheelEvent, p, window, cx| {
                    if bubble(p) && over.should_handle_scroll(window) {
                        h.update(cx, |h, _| h.wheel(e));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

const ZOOM: f32 = 1.25;

impl Render for HarborView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let focused = self.keys.iter().find(|(_, f)| f.is_focused(window)).map(|(w, _)| w.clone());
        if self.keyed != focused {
            self.keyed = focused.clone();
            if let Some(s) = &self.stage {
                s.awake();
            }
        }
        self.refresh(focused.as_ref(), t.dark, cx);
        // What had the keys can go away (a ship whose chat ended, a card): without this no shortcut would work.
        let carded = self.carded != self.pick && self.card.contains_focused(window, cx);
        self.carded = self.pick.clone();
        if std::mem::take(&mut self.focus_card) && self.pick.is_some() {
            window.focus(&self.card, cx);
        } else if carded || window.focused(cx).is_none() {
            window.focus(&self.root, cx);
        }
        self.next(window);
        let hot = self.told.as_ref().and_then(|h| h.hot.clone());
        let names = self.names(hot.as_ref(), &t, window);
        let water = self.water(cx);
        let waiting = self.img.is_none() && self.stage.is_some() && self.opened.elapsed() >= SLOW;
        div()
            .id("harbor")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .bg(gpui::rgb(sb_scene::BACK))
            .on_pinch(cx.listener(|h, e: &PinchEvent, _, _| h.hand(setupscene::pinch(e, h.local(e.position)))))
            .child(water)
            .children(names)
            .child(self.list(cx))
            .when(waiting, |d| {
                d.child(div().absolute().inset_0().flex().items_center().justify_center().child(
                    div().px(px(14.)).py(px(8.)).rounded(px(ui::R_CARD)).bg(t.panel).child(ui::loading(
                        &t,
                        "harbor-wait",
                        "Opening the harbor",
                    )),
                ))
            })
            .child(self.corner(&t, cx))
            .children(self.card(&t, cx))
    }
}

/// How wide a name is.
fn measure(text: &SharedString, window: &Window) -> f32 {
    // A name with a line break in it can't be measured as one line.
    let one: SharedString = if text.contains('\n') { text.replace('\n', " ").into() } else { text.clone() };
    let style = window.text_style();
    let font = gpui::Font { weight: FontWeight::SEMIBOLD, ..style.font() };
    let run = gpui::TextRun {
        len: one.len(),
        font,
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(window.text_system().shape_line(one, px(NAME_SIZE), &[run], None).width).ceil() + 1.
}

fn color(t: &Theme, b: Berth) -> gpui::Hsla {
    match b {
        Berth::Needs => t.need,
        Berth::Working => t.run,
        Berth::Still => t.stall,
        Berth::Home => t.idle,
    }
}

fn count(tower: &Tower, h: &Harbor) -> String {
    let chats = match h.ships.iter().filter(|s| s.machine == tower.machine).count() {
        0 => "No chats".to_string(),
        1 => "1 chat".to_string(),
        n => format!("{n} chats"),
    };
    if tower.on { chats } else { format!("Off. {chats}") }
}

fn say_tower(tower: &Tower, h: &Harbor) -> String {
    format!("{}, {}. {}", tower.label, sb_core::model::computer_kind(tower.form.as_deref()), count(tower, h))
}

/// What the picture has of the chats, with the words for a screen reader. A boat for many comes after the ship's others.
fn in_picture(h: &Harbor) -> Vec<(What, String)> {
    let mut out = vec![];
    for group in h.ships.chunk_by(|_, next| next.under.is_some()) {
        out.extend(group.iter().filter(|s| s.drawn).map(|s| (What::Chat(s.key.clone()), s.say())));
        out.extend(group.iter().filter_map(|s| s.rest.as_ref()).map(|r| (What::Chat(r.key.clone()), r.say.clone())));
    }
    out
}

/// The scene's words for what the board says.
fn for_scene(h: &Harbor, hot: Option<What>, dark: bool, month: u32) -> scene::Harbor {
    let kind = |t: &Tower| match t.form.as_deref() {
        Some("laptop") => Kind::Laptop,
        Some("server") => Kind::Server,
        _ => Kind::default(),
    };
    let computers = h.towers.iter().map(|t| scene::Computer {
        id: t.machine.clone(),
        name: t.label.clone(),
        kind: kind(t),
        online: t.on,
    });
    // The boats stay in the board's order: the first ones are the ones that show.
    let (mut ships, boats): (Vec<&Ship>, Vec<&Ship>) =
        h.ships.iter().filter(|s| s.drawn).partition(|s| s.under.is_none());
    let doing = |berth, lit| match berth {
        Berth::Needs => Doing::NeedsYou,
        Berth::Working => Doing::Working,
        Berth::Still => Doing::Stopped,
        Berth::Home if lit => Doing::Idle,
        Berth::Home => Doing::Finished,
    };
    let rests = h.ships.iter().filter_map(|s| {
        let r = s.rest.as_ref()?;
        Some(scene::Chat {
            id: r.key.clone(),
            title: r.name.clone(),
            agent: if s.codex { Agent::Codex } else { Agent::Claude },
            computer: r.machine.clone(),
            doing: doing(r.berth, r.lit),
            under: Some(s.key.clone()),
            named: true,
        })
    });
    ships.sort_by(|a, b| a.active.total_cmp(&b.active));
    let chats = ships.into_iter().chain(boats).map(|s| scene::Chat {
        id: s.key.clone(),
        title: s.name.clone(),
        agent: if s.codex { Agent::Codex } else { Agent::Claude },
        computer: s.machine.clone(),
        doing: doing(s.berth, s.lit),
        under: s.under.as_ref().map(|(k, _)| k.clone()),
        named: false,
    });
    // One that has no boat itself: its ship stands out.
    let hot = hot.map(|w| match &w {
        What::Chat(k) => match h.ship(k).filter(|s| !s.drawn).and_then(|s| s.under.as_ref()) {
            Some((ship, _)) => What::Chat(ship.clone()),
            None => w,
        },
        What::Computer(_) => w,
    });
    let season = match month {
        11 | 0 | 1 => Season::Winter,
        2..=4 => Season::Spring,
        5..=7 => Season::Summer,
        _ => Season::Autumn,
    };
    scene::Harbor {
        computers: computers.collect(),
        chats: chats.chain(rests).collect(),
        // The dark look is an evening.
        hour: if dark { 1. } else { 0. },
        season,
        hot,
    }
}

/// The harbor's part of the board window.
#[derive(Default)]
pub struct Pier {
    /// The harbor is what the first tab shows instead of the board. Remembered in the settings.
    pub on: bool,
    /// While it shows.
    pub view: Option<(Entity<HarborView>, Subscription)>,
    /// Around the harbor and its box: tells whether the keys are somewhere in it.
    pub area: Option<FocusHandle>,
    /// A chat to show there once it's up.
    pub pick: Option<String>,
    /// The box for a new chat, once someone has clicked into it. It outlives the view: leaving while a chat starts
    /// must not lose what was typed, nor let it start again.
    pub quick: Option<(Entity<NewSheet>, Subscription)>,
    pub offered_empty: bool,
}

/// How a key moves the camera.
pub enum Steer {
    Turn(f32, f32),
    Pan(f32, f32),
    Zoom(f32),
    Reset,
}

impl BoardView {
    /// The first tab shows the harbor, when it shows chats at all: with no computers it's the usual first screen.
    pub fn harbor_picked(&self, app: &AppState) -> bool {
        self.pier.on && self.solo.is_none() && !app.snap.machines.is_empty()
    }

    fn harbor_shows(&self, cx: &gpui::App) -> bool {
        self.tab == 0 && self.main == Main::Board && self.setup.is_none() && self.harbor_picked(self.app.read(cx))
    }

    /// Makes or drops the harbor, by what's on the screen. From render, before anything is drawn.
    pub fn harbor_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pier.quick.as_ref().is_some_and(|(q, _)| q.read(cx).home != self.app.read(cx).chat_home()) {
            self.pier.quick = None;
        }
        if self.overlay.is_none() && self.pier.quick.as_ref().is_some_and(|(q, _)| q.read(cx).trust_open()) {
            self.quick_whole(window, cx);
        }
        if !self.harbor_shows(cx) {
            self.pier.view = None;
            return;
        }
        if self.pier.view.is_none() {
            if !cfg!(test) {
                crate::acct_ui::ask_desktop(cx);
            }
            let (app, root) = (self.app.clone(), self.focus.clone());
            let view = cx.new(|cx| HarborView::new(app, root, window, cx));
            let sub = cx.subscribe(&view, |this, _, e: &HarborEvent, cx| match e {
                HarborEvent::Open(k) => {
                    if this.app.read(cx).snap.session(k).is_none() {
                        this.app.update(cx, |a, cx| a.toast("That chat has ended.", None, false, cx));
                    } else {
                        this.enter(k.clone(), cx);
                    }
                }
                HarborEvent::Gone => cx.notify(),
            });
            self.pier.view = Some((view, sub));
            self.pier.area.get_or_insert_with(|| cx.focus_handle());
        }
        if let Some(why) = self.pier.view.as_ref().and_then(|(v, _)| v.read(cx).lost) {
            // Keys that were in the harbor go to the board. A dialog on top of it keeps them.
            if window.focused(cx).is_none() || self.pier.area.as_ref().is_some_and(|a| a.contains_focused(window, cx)) {
                window.focus(&self.focus, cx);
            }
            // The board is drawn in its place at once. The rest waits for the end of this drawing.
            (self.pier.view, self.pier.on) = (None, false);
            let me = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = me.update(cx, |v, cx| v.harbor_gone(why, cx));
            });
            return;
        }
        if let (Some(k), Some((v, _))) = (self.pier.pick.take(), &self.pier.view) {
            v.update(cx, |v, cx| v.show(Some(What::Chat(k)), cx));
        }
        // The box can't ask by itself: the whole sheet does.
        let asks = self.pier.quick.as_ref().is_some_and(|(q, _)| q.read(cx).trust_open());
        if asks && self.overlay.is_none() {
            self.quick_whole(window, cx);
        }
    }

    /// A chat was picked somewhere else (a notification, the palette): its card shows in the harbor.
    pub fn harbor_pick(&mut self, key: Option<&String>) {
        if self.pier.on {
            self.pier.pick = key.cloned();
        }
    }

    /// No picture: the board, now and from now on, and a button where it may work another time.
    fn harbor_gone(&mut self, why: Lost, cx: &mut Context<Self>) {
        self.set_harbor(false, cx);
        let say = match why {
            Lost::NoChip => "This computer can't display the harbor. Switchboard opened the board instead.",
            Lost::Slow => "The harbor was running slowly. Switchboard opened the board instead.",
            Lost::Ended => "The harbor failed to open twice. Switchboard opened the board instead.",
        };
        let act = (why != Lost::NoChip).then_some(NoticeAct::Harbor);
        self.app.update(cx, |s, cx| s.toast_with(say, None, false, act, cx));
    }

    fn set_harbor(&mut self, on: bool, cx: &mut Context<Self>) {
        self.pier.on = on;
        self.app.update(cx, |s, _| {
            if s.settings.harbor != on {
                s.settings.harbor = on;
                s.save_settings();
            }
        });
        cx.notify();
    }

    /// The menus, the shortcut and the button: the harbor, or back to the board.
    pub fn show_harbor(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.solo.is_some() || !self.leave_setup(crate::view::Go::Board, cx) {
            return;
        }
        if on && self.app.read(cx).snap.machines.is_empty() {
            self.app.update(cx, |s, cx| s.toast("The harbor needs a computer first. Add one here.", None, false, cx));
            return;
        }
        self.set_harbor(on, cx);
        // Open again by another way than its button: "here's the board" isn't true any more.
        self.app.update(cx, |s, _| s.toasts.retain(|t| !matches!(t.act, Some(NoticeAct::Harbor))));
        self.set_tab(0, cx);
        self.view_board(cx);
        window.focus(&self.focus, cx);
    }

    pub fn on_toggle_harbor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = !self.harbor_shows(cx);
        self.show_harbor(on, window, cx);
    }

    pub fn on_steer(&mut self, s: Steer, cx: &mut Context<Self>) {
        let Some((v, _)) = &self.pier.view else { return };
        v.update(cx, |v, _| match s {
            Steer::Turn(x, y) => v.hand(Hand::Turn([x, y])),
            Steer::Pan(x, y) => v.hand(Hand::Pan([x, y])),
            Steer::Zoom(by) => v.zoom(by),
            Steer::Reset => v.hand(Hand::Reset),
        });
    }

    /// Esc in the harbor: out of the box, then the card closes.
    pub fn harbor_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.pier.quick.as_ref().is_some_and(|(q, _)| q.read(cx).message_focused(window, cx));
        if typing {
            return window.focus(&self.focus, cx);
        }
        if let Some((v, _)) = &self.pier.view {
            v.update(cx, |v, cx| v.show(None, cx));
        }
    }

    /// Tab on the open harbor starts with its first ship, not with the window's header. False: Tab does what it does.
    pub fn harbor_tab(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((v, _)) = self.pier.view.as_ref().filter(|_| self.focus.is_focused(window)) else { return false };
        let v = v.read(cx);
        let Some(ship) = v.model.ships.first().and_then(|s| v.keys.get(&What::Chat(s.key.clone()))).cloned() else {
            return false;
        };
        window.focus(&ship, cx);
        true
    }

    /// Board | Harbor, at the end of the status line.
    pub fn view_switch(&self, c: &Ctx) -> Option<AnyElement> {
        if self.solo.is_some() {
            return None;
        }
        let on = self.harbor_picked(c.app);
        let key = if ui::MAC { "Shift H".to_string() } else { "Shift+H".to_string() };
        let btn = |id: &'static str, icon: &str, label: &'static str, is: bool| {
            ui::seg_btn(&c.t, id, is, false)
                .role(Role::Button)
                .aria_label(label)
                .aria_selected(is)
                .tooltip(ui::tip_text(format!("Switch between Board and Harbor ({})", ui::mod_cap(&key))))
                .child(ui::icon(icon, 13., if is { c.t.accent } else { c.t.dim }))
                .child(label)
        };
        Some(
            ui::seg_box(&c.t)
                .child(
                    btn("view-board", "grid", "Board", !on).on_click(
                        c.cx.listener(|this, _: &ClickEvent, window, cx| this.show_harbor(false, window, cx)),
                    ),
                )
                .child(
                    btn("view-harbor", "ship", "Harbor", on)
                        .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.show_harbor(true, window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Clicking into the box: only now is it a real one, which reads the setups and the draft as the New sheet does.
    pub fn open_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.update(cx, |s, cx| s.needs_home(cx)) {
            return;
        }
        if self.pier.quick.is_none() {
            let app = self.app.clone();
            let sheet = cx.new(|cx| NewSheet::quick(app, window, cx));
            let sub = cx.subscribe_in(&sheet, window, |this, sheet, ev: &SheetEvent, window, cx| match ev {
                SheetEvent::Close => {
                    if sheet.read(cx).message_focused(window, cx) {
                        window.focus(&this.focus, cx);
                    }
                    this.pier.quick = None;
                    cx.notify();
                }
                SheetEvent::More => this.quick_whole(window, cx),
                // In the harbor the box says it.
                SheetEvent::Failed(why) if this.pier.view.is_none() => {
                    this.app.update(cx, |s, cx| s.toast(why.clone(), None, true, cx))
                }
                SheetEvent::Failed(_) | SheetEvent::Started { .. } => {}
            });
            self.pier.quick = Some((sheet, sub));
        }
        if let Some((q, _)) = &self.pier.quick {
            q.update(cx, |q, cx| q.focus_message(window, cx));
        }
        cx.notify();
    }

    /// The box becomes the New sheet, with what's in it.
    pub fn quick_whole(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((sheet, _)) = self.pier.quick.take() else { return };
        sheet.update(cx, |s, cx| s.whole(window, cx));
        self.show_sheet(sheet, window, cx);
    }

    /// A New sheet is about to open beside the box. True: the box became it. A box that's sending stays as it is.
    pub fn quick_yields(&mut self, any_machine: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((q, _)) = self.pier.quick.as_ref() else { return false };
        if q.read(cx).is_sending() {
            return true;
        }
        if any_machine {
            self.quick_whole(window, cx);
            return true;
        }
        q.update(cx, |q, cx| q.flush_draft(cx));
        self.pier.quick = None;
        false
    }

    fn quick_needs(app: &AppState, now: f64) -> impl Iterator<Item = &sb_core::Session> {
        app.snap
            .sessions()
            .into_iter()
            .filter(move |s| s.needs_you(now) && (app.snap.sub_notify || s.parent.is_none()) && !app.is_hidden(&s.key))
    }

    pub fn quick_page(&self, c: &Ctx) -> AnyElement {
        let t = c.t;
        let mut panel = div().w_full().max_w(px(680.)).flex().flex_col().gap(px(14.)).child(
            ui::wrap("Start a chat").text_size(crate::ui::font(26.)).font_weight(FontWeight::BOLD).text_color(t.ink),
        );
        if let Some((sheet, _)) = &self.pier.quick {
            panel = panel.child(sheet.clone()).child(
                ui::line_btn(&t, "quick-back", 32.).aria_label("Back to board").child("Back to board").on_click(
                    c.cx.listener(|v, _: &ClickEvent, window, cx| {
                        if let Some((q, _)) = &v.pier.quick {
                            if q.read(cx).is_sending() {
                                return;
                            }
                            q.update(cx, |s, cx| s.flush_draft(cx));
                        }
                        v.pier.quick = None;
                        window.focus(&v.focus, cx);
                        cx.notify();
                    }),
                ),
            );
        } else {
            panel = panel.child(
                ui::line_btn(&t, "quick-empty", 88.)
                    .aria_label(QUICK_ASK)
                    .child(QUICK_ASK)
                    .on_drop(c.cx.listener(|v, paths: &gpui::ExternalPaths, window, cx| {
                        v.open_quick(window, cx);
                        if let Some((q, _)) = &v.pier.quick {
                            q.update(cx, |s, cx| s.attach_quick(paths.paths().to_vec(), None, window, cx));
                        }
                    }))
                    .on_click(c.cx.listener(|v, _: &ClickEvent, window, cx| v.open_quick(window, cx))),
            );
        }
        for s in Self::quick_needs(c.app, c.now) {
            let key = s.key.clone();
            let mut label = format!("{}, {}", s.word(c.now), s.title);
            if !sb_core::board::hide_computers(&c.app.snap) {
                label.push_str(&format!(", {}", s.machine_label));
            }
            panel = panel.child(
                ui::line_btn(&t, SharedString::from(format!("quick-{key}")), 36.)
                    .aria_label(label.clone())
                    .child(ui::line(label))
                    .on_click(c.cx.listener(move |v, _: &ClickEvent, _, cx| v.open_terminal(key.clone(), false, cx))),
            );
        }
        div()
            .id("quick-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .p(px(24.))
            .child(div().flex_1())
            .child(panel.flex_none())
            .child(div().flex_1())
            .into_any_element()
    }

    pub fn harbor_screen(&self, c: &Ctx, bar: AnyElement) -> AnyElement {
        let t = c.t;
        let view = self.pier.view.as_ref().map(|(v, _)| v.clone());
        let none = view.as_ref().is_some_and(|v| v.read(c.cx).model.ships.is_empty() && v.read(c.cx).made > 0.);
        let ask = match &self.pier.quick {
            Some((q, _)) => q.clone().into_any_element(),
            None => ui::focusable(div().id("harbor-ask"), &t)
                .role(Role::Button)
                .aria_label("New chat")
                .w_full()
                .h(crate::ui::font(48.))
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_SHEET))
                .bg(t.panel)
                .border_1()
                .border_color(t.line2)
                .shadow(t.lift())
                .cursor_text()
                .child(ui::icon("plus", 14., t.dim))
                .child(ui::line(QUICK_ASK).text_size(crate::ui::font(14.)).text_color(t.dim))
                .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.open_quick(window, cx)))
                .into_any_element(),
        };
        let measure = view.clone();
        let foot = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(18.))
            .px(px(16.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .when(none, |d| {
                d.child(
                    ui::wrap("No chats yet. Start a chat to see it here.")
                        .px(px(12.))
                        .py(px(6.))
                        .rounded(px(ui::R_CARD))
                        .bg(gpui::rgb(PILL))
                        .text_color(gpui::rgb(PILL_INK))
                        .text_size(crate::ui::font(13.)),
                )
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(px(620.))
                    .occlude()
                    .child(
                        canvas(
                            move |b, window, cx| {
                                if let Some(v) = measure {
                                    v.update(cx, |v, _| v.free_to(b.origin.y, window));
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(ask),
            );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .child(
                div()
                    .when_some(self.pier.area.as_ref(), |d, a| d.track_focus(a))
                    // (a click never gives it the keys itself)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .children(view)
                    .child(foot),
            )
            .into_any_element()
    }
}

/// How the harbor starts in a test, and the way to tell it what the scene would.
#[cfg(test)]
#[derive(Default)]
struct Pretend {
    off: bool,
    dir: Option<std::path::PathBuf>,
    news: std::rc::Rc<std::cell::RefCell<Option<smol::channel::Sender<News>>>>,
}

#[cfg(test)]
impl gpui::Global for Pretend {}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};

    fn board(cx: &mut TestAppContext) -> WindowHandle<BoardView> {
        let app = cx.update(crate::state::init_for_test);
        cx.update(|cx| {
            crate::view::bind_keys(cx);
            let raw = include_str!("../../sb-core/tests/fixtures/api_sessions.json");
            let snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), AppState::now());
            app.update(cx, |s, _| s.snap = snap);
        });
        cx.add_window(|window, cx| BoardView::new(None, window, cx))
    }

    fn shows(w: WindowHandle<BoardView>, cx: &mut TestAppContext) -> bool {
        cx.run_until_parked();
        w.update(cx, |v, _, _| v.pier.view.is_some()).unwrap()
    }

    #[gpui::test]
    fn quick_needs_follows_the_board_sub_chat_setting(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let now = AppState::now();
        let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
        "sessions": [
            {"sid":"p", "title":"Parent", "kind":"background", "status":"idle", "active":now},
            {"sid":"c", "title":"Child", "kind":"background", "stale":true, "status":"waiting", "activity":"needs",
                "active":now, "parent":{"machine":"studio","sid":"p"}}
        ]}]});
        app.update(cx, |s, _| {
            s.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), now);
            assert_eq!(BoardView::quick_needs(s, now).count(), 0);
            s.snap.sub_notify = true;
            assert_eq!(BoardView::quick_needs(s, now).count(), 1);
        });
    }

    #[gpui::test]
    fn it_is_there_only_while_it_shows_and_the_choice_is_kept(cx: &mut TestAppContext) {
        let w = board(cx);
        assert!(!shows(w, cx), "the board is what you get");
        cx.simulate_keystrokes(w.into(), "secondary-shift-h");
        assert!(shows(w, cx));
        let kept = |cx: &mut TestAppContext| w.update(cx, |v, _, cx| v.app.read(cx).settings.harbor).unwrap();
        assert!(kept(cx));
        // History takes its place, and the first tab brings it back.
        w.update(cx, |v, _, cx| v.view_history(cx)).unwrap();
        assert!(!shows(w, cx));
        cx.simulate_keystrokes(w.into(), "secondary-1");
        assert!(shows(w, cx));
        cx.simulate_keystrokes(w.into(), "secondary-shift-h");
        assert!(!shows(w, cx) && !kept(cx));
    }

    /// Opens the harbor on the real board as `p` says, and `then` is what the scene said, if it got that far.
    /// It ends on the board with one line: gives that, and whether it has the button.
    fn lost(p: Pretend, then: Option<Why>, cx: &mut TestAppContext) -> (WindowHandle<BoardView>, String, bool) {
        let news = p.news.clone();
        cx.update(|cx| cx.set_global(p));
        let w = board(cx);
        w.update(cx, |v, window, cx| v.show_harbor(true, window, cx)).unwrap();
        if let Some(why) = then {
            assert!(shows(w, cx), "nothing is wrong yet");
            news.borrow().as_ref().unwrap().try_send(News::Still(why)).unwrap();
        }
        assert!(!shows(w, cx));
        let (title, again) = w
            .update(cx, |v, _, cx| {
                let s = v.app.read(cx);
                assert!(!s.settings.harbor, "the next start is on the board");
                assert_eq!(s.toasts.len(), 1);
                (s.toasts[0].title.clone(), matches!(s.toasts[0].act, Some(NoticeAct::Harbor)))
            })
            .unwrap();
        assert!(title.ends_with("Switchboard opened the board instead."), "{title}");
        (w, title, again)
    }

    #[gpui::test]
    fn turned_off_it_is_the_board(cx: &mut TestAppContext) {
        let (_, title, again) = lost(Pretend { off: true, ..Default::default() }, None, cx);
        assert!(title.contains("can't display") && !again);
    }

    #[gpui::test]
    fn without_a_graphics_chip_it_is_the_board(cx: &mut TestAppContext) {
        let (_, title, again) = lost(Pretend::default(), Some(Why::NoChip("none".into())), cx);
        assert!(title.contains("can't display") && !again);
    }

    #[gpui::test]
    fn too_slow_it_is_the_board_and_try_again(cx: &mut TestAppContext) {
        let (w, title, again) = lost(Pretend::default(), Some(Why::Slow), cx);
        assert!(title.contains("running slowly") && again);
        // Closed with its X it goes to the notices, without the button: an older app couldn't read that one.
        w.update(cx, |v, _, cx| {
            v.app.update(cx, |s, cx| {
                s.drop_toast(s.toasts[0].id, cx);
                assert!(s.settings.notices[0].act.is_none());
            })
        })
        .unwrap();
        assert!(!shows(w, cx));
    }

    #[gpui::test]
    fn the_board_gets_the_keys_the_harbor_had_but_not_a_dialogs(cx: &mut TestAppContext) {
        for from in ["ship", "box", "dialog"] {
            let p = Pretend::default();
            let news = p.news.clone();
            cx.update(|cx| cx.set_global(p));
            let w = board(cx);
            w.update(cx, |v, window, cx| v.show_harbor(true, window, cx)).unwrap();
            assert!(shows(w, cx));
            match from {
                "ship" => cx.simulate_keystrokes(w.into(), "tab"),
                "box" => w.update(cx, |v, window, cx| v.open_quick(window, cx)).unwrap(),
                _ => w.update(cx, |v, window, cx| v.open_new(None, window, cx)).unwrap(),
            }
            cx.run_until_parked();
            let on_board = |cx: &mut TestAppContext| w.update(cx, |v, window, _| v.focus.is_focused(window)).unwrap();
            assert!(!on_board(cx), "{from}");
            news.borrow().as_ref().unwrap().try_send(News::Still(Why::Slow)).unwrap();
            assert!(!shows(w, cx));
            assert_eq!(on_board(cx), from != "dialog", "{from}");
            if from != "dialog" {
                cx.simulate_keystrokes(w.into(), "secondary-shift-h");
                assert!(shows(w, cx), "{from}: the shortcut works");
            }
            w.update(cx, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn after_two_starts_without_a_picture_it_is_the_board_and_try_again(cx: &mut TestAppContext) {
        let dir = crate::testdir::path("sb-harbor-lost");
        for _ in 0..2 {
            std::mem::forget(setupscene::harbor_mark(&dir).expect("it may start"));
        }
        let (w, title, again) = lost(Pretend { dir: Some(dir.clone()), ..Default::default() }, None, cx);
        assert!(title.contains("failed to open twice") && again);
        // The shortcut opens it too, and takes the line away.
        std::mem::forget(setupscene::harbor_mark(&dir).expect("one more try"));
        cx.simulate_keystrokes(w.into(), "secondary-shift-h");
        assert!(!shows(w, cx), "that was the second in a row again");
        w.update(cx, |v, _, cx| assert_eq!(v.app.read(cx).toasts.len(), 1)).unwrap();
        w.update(cx, |v, _, cx| v.app.update(cx, |s, cx| s.toast_act(s.toasts[0].id, cx))).unwrap();
        assert!(shows(w, cx), "Try again opens it");
        w.update(cx, |v, window, cx| {
            v.app.update(cx, |s, cx| s.toast_with("Gone", None, false, Some(NoticeAct::Harbor), cx));
            v.show_harbor(true, window, cx);
            assert!(v.app.read(cx).toasts.is_empty(), "nothing says the board is here");
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn tab_reaches_the_ships_and_letters_type_in_the_box(cx: &mut TestAppContext) {
        let w = board(cx);
        w.update(cx, |v, window, cx| v.show_harbor(true, window, cx)).unwrap();
        assert!(shows(w, cx));
        let on_ship = |cx: &mut TestAppContext| {
            w.update(cx, |v, window, cx| {
                let v = v.pier.view.as_ref().unwrap().0.read(cx);
                v.keys.iter().any(|(k, f)| matches!(k, What::Chat(_)) && f.is_focused(window))
            })
            .unwrap()
        };
        cx.run_until_parked();
        cx.simulate_keystrokes(w.into(), "tab");
        assert!(on_ship(cx), "the first Tab is on a ship");
        cx.simulate_keystrokes(w.into(), "shift-left shift-right shift-up shift-down 0");
        assert!(on_ship(cx), "moving the camera leaves the ship focused");
        w.update(cx, |v, window, cx| v.open_quick(window, cx)).unwrap();
        cx.run_until_parked();
        cx.simulate_input(w.into(), "n and h");
        cx.run_until_parked();
        w.update(cx, |v, window, cx| {
            assert!(v.overlay.is_none(), "n is a letter here, not New chat");
            let q = v.pier.quick.as_ref().unwrap().0.clone();
            assert!(q.read(cx).message_focused(window, cx));
            // New chat with something in the box: the same message, in the whole sheet.
            v.open_new(None, window, cx);
            assert!(v.pier.quick.is_none());
            assert!(matches!(&v.overlay, crate::view::Overlay::New(s) if *s == q));
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_keys_work_on_when_what_had_them_goes_away(cx: &mut TestAppContext) {
        let w = board(cx);
        w.update(cx, |v, window, cx| v.show_harbor(true, window, cx)).unwrap();
        assert!(shows(w, cx));
        let harbor = w.update(cx, |v, _, _| v.pier.view.as_ref().unwrap().0.clone()).unwrap();
        let ship = harbor.read_with(cx, |h, _| What::Chat(h.model.ships[0].key.clone()));
        let mut inside = 0;
        for stops in 1..40 {
            harbor.update(cx, |h, cx| h.show(Some(ship.clone()), cx));
            cx.run_until_parked();
            w.update(cx, |v, window, cx| {
                window.focus(&v.focus, cx);
                (0..stops).for_each(|_| window.focus_next(cx));
            })
            .unwrap();
            cx.run_until_parked();
            harbor.update(cx, |h, cx| h.show(None, cx));
            cx.run_until_parked();
            let on = w.update(cx, |v, window, cx| (window.focused(cx).is_some(), v.focus.is_focused(window))).unwrap();
            assert!(on.0, "{stops} stops on");
            inside += on.1 as usize;
        }
        assert!(inside > 0, "some of the stops were on the card");
        // The focused ship's chat ends.
        w.update(cx, |v, window, cx| window.focus(&v.focus, cx)).unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(w.into(), "tab");
        w.update(cx, |v, window, cx| {
            assert!(!v.focus.is_focused(window));
            v.app.update(cx, |s, cx| {
                s.snap = sb_core::model::normalize(&serde_json::from_str("{}").unwrap(), AppState::now());
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(w.into(), "secondary-shift-h");
        assert!(!shows(w, cx));
    }

    #[test]
    fn the_scene_hears_what_the_board_says() {
        let raw = include_str!("../../sb-core/tests/fixtures/api_sessions.json");
        let snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), 0.);
        let now = snap.sessions().iter().map(|s| s.active).fold(0., f64::max);
        let h = Harbor::build(&snap, now, &Default::default(), true);
        let s = for_scene(&h, None, true, 11);
        assert_eq!((s.chats.len(), s.computers.len()), (h.ships.len(), h.towers.len()));
        assert_eq!((s.hour, s.season), (1., Season::Winter));
        let needs = s.chats.iter().filter(|c| c.doing == Doing::NeedsYou).count();
        assert_eq!(needs, h.count(Berth::Needs));
        assert!(s.chats.iter().all(|c| c.under.is_none()));
        assert!(s.chats.iter().all(|c| s.computers.iter().any(|m| m.id == c.computer)));
    }

    #[gpui::test]
    fn a_hundred_sub_chats_are_three_boats_and_the_last_one_shows_the_list(cx: &mut TestAppContext) {
        let w = board(cx);
        let now = AppState::now();
        let chat = |i: usize| {
            let up = (i > 0).then(|| serde_json::json!({"machine": "studio", "sid": "c0"}));
            serde_json::json!({"sid": format!("c{i}"), "title": format!("c{i}"), "status": "busy", "activity": "working", "mtime": now,
                "active": now, "parent": up, "agent": (["claude", "codex", "antigravity"][i % 3])})
        };
        let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
            "sessions": (0..=100).map(chat).collect::<Vec<_>>()}]});
        let snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), now);
        w.update(cx, |v, window, cx| {
            v.app.update(cx, |s, _| (s.snap, s.live) = (snap, true));
            v.show_harbor(true, window, cx)
        })
        .unwrap();
        cx.run_until_parked();
        let harbor = w.update(cx, |v, _, _| v.pier.view.as_ref().unwrap().0.clone()).unwrap();
        harbor.update(cx, |h, cx| {
            let seen = in_picture(&h.model);
            assert_eq!(seen.len(), 4, "the ship and three boats, for the keyboard too");
            assert_eq!(seen[3].1, "98 more sub-chats of c0, 98 working.");
            let s = for_scene(&h.model, None, false, 6);
            assert_eq!(s.chats.iter().filter(|c| c.under.is_some()).count(), sb_scene::harbor::BOATS);
            assert_eq!(s.chats.iter().filter(|c| c.named).map(|c| c.title.as_str()).collect::<Vec<_>>(), ["98 more"]);
            let boss = Some(What::Chat("studio:c0".into()));
            h.press_on(&seen[3].0, cx);
            assert_eq!(h.pick, boss);
            // Its name is there to click, above whatever is behind it.
            h.show(None, cx);
            h.tags = vec![scene::Tag { what: seen[3].0.clone(), x: 10., y: 10., w: 80., h: 24. }];
            let on = h.tag_at([20., 20.]).cloned();
            assert!(h.tag_at([20., 40.]).is_none());
            h.click(on, 1, cx);
            assert_eq!(h.pick, boss);
            let hidden = h.model.ships.iter().find(|s| !s.drawn).unwrap().key.clone();
            assert_eq!(for_scene(&h.model, Some(What::Chat(hidden)), false, 6).hot, boss);
        });
    }

    #[gpui::test]
    fn keyboard_opened_lighthouse_card_gets_focus_and_ended_ship_says_so(cx: &mut TestAppContext) {
        let w = board(cx);
        w.update(cx, |v, window, cx| v.show_harbor(true, window, cx)).unwrap();
        cx.run_until_parked();
        let harbor = w.update(cx, |v, _, _| v.pier.view.as_ref().unwrap().0.clone()).unwrap();
        let tower = harbor.read_with(cx, |h, _| What::Computer(h.model.towers[0].machine.clone()));
        harbor.update(cx, |h, cx| h.press_on(&tower, cx));
        cx.run_until_parked();
        let card_focused = w.update(cx, |_, window, cx| harbor.read(cx).card.is_focused(window)).unwrap();
        assert!(card_focused, "lighthouse card opened with keyboard must get focus");

        // Opening a ship whose chat just ended shows a message instead of doing nothing.
        harbor.update(cx, |_, cx| cx.emit(HarborEvent::Open("studio:gone-sid".into())));
        cx.run_until_parked();
        let toast = w.update(cx, |v, _, cx| v.app.read(cx).toasts.last().map(|t| t.title.clone())).unwrap();
        assert_eq!(toast.as_deref(), Some("That chat has ended."));
    }
}
