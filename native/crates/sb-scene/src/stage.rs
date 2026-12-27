//! The thread that draws. It waits for news from the app and does nothing at all in between: no timer and no polling.
//! While something moves it draws 60 pictures a second. When it's all still it spends a few more on a clean picture,
//! then it waits again.

use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::camera::Camera;
use crate::harbor::{Hand, Map};
use crate::islands::Islands;
use crate::scene::Scene;
use crate::state::{Names, View};

/// How many soft samples make the settled picture.
pub const SOFT: u32 = 64;
const TICK: Duration = Duration::from_nanos(16_666_667);
/// The longest step in one go. After a hold-up the picture goes on from where it was instead of skipping ahead.
const LEAP: f32 = 0.05;
/// How many moving pictures are timed together, and how long one may take before the picture gets less sharp, or, when
/// it can't, before the still pictures take over.
const TIMED: usize = 20;
const LATE: Duration = Duration::from_millis(15);
const SLOW: Duration = Duration::from_millis(24);
/// The same for the pictures at rest: when this many take this long, the still pictures are better.
const CRAWL: (u32, Duration) = (8, Duration::from_millis(800));
/// The most time the picture at rest may take. After that it's good enough.
const ENOUGH: Duration = Duration::from_secs(2);
/// How many soft samples are drawn in one go with less motion, where nothing is seen until they're done.
const CALM_STEP: u32 = 8;
/// How long `Stage::close` waits.
const CLOSE: Duration = Duration::from_secs(5);

/// A finished picture: blue, green, red, alpha, row by row.
#[derive(Clone, PartialEq)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    pub names: Names,
    pub map: Map,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.w, self.h)
    }
}

/// Why the still pictures are shown instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// No graphics chip that can do it.
    NoChip(String),
    /// It stopped working.
    Failed(String),
    /// It works, but not fast enough to look good.
    Slow,
}

impl Why {
    pub fn lost() -> Why {
        Why::Failed("the graphics chip stopped answering".into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pass {
    /// One picture of something that moves.
    Moving,
    /// `many` more soft samples after `from` others, with the settled picture showing as much as `mixed` says.
    Soft { from: u32, many: u32, mixed: f32 },
}

/// What draws. The real one is `gpu::Gpu`; tests use their own.
pub trait Draw {
    /// Starts on a picture, and returns the one before it, if that hasn't been returned yet.
    fn draw(&mut self, scene: &dyn Scene, cam: &Camera, view: &View, pass: Pass) -> Result<Option<Frame>, Why>;
    /// Waits for the picture that was started last.
    fn last(&mut self) -> Result<Option<Frame>, Why>;
    /// Makes the moving picture less sharp. False if it can't get any lower.
    fn slower(&mut self) -> bool;
    /// Waits, not for long, until the chip has nothing left to do. True if it's safe to drop the renderer.
    fn end(&mut self) -> bool;
}

/// A scene that a stage can play: the app tells it what's true, and it moves there.
pub trait Play: Scene + Default + 'static {
    type State: Clone + PartialEq + Send + 'static;

    /// Goes there, at once with `now`. True if that changes anything in the picture.
    fn apply(&mut self, s: &Self::State, now: bool) -> bool;
    /// The same for the camera.
    fn aim(&self, s: &Self::State, view: &View, cam: &mut Camera, now: bool) -> bool;
    /// Moves everything on by `dt` seconds. False once it's all still.
    fn step(&mut self, dt: f32) -> bool;
    /// Someone is there. True if it starts to move again because of that.
    fn awake(&mut self) -> bool {
        false
    }
    /// It moves by itself, also when nothing changes.
    fn runs(&self) -> bool {
        false
    }
}

/// What the stage tells the app. It's called on the drawing thread, so it should only wake the app up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// There's a picture to `take`.
    Frame,
    /// There won't be any more. Show the still pictures.
    Still(Why),
}

enum Msg<S> {
    State(S),
    View(View),
    /// When it was done, too: how fast the hand is counts.
    Hand(Hand, Instant),
    Awake,
    Seen(bool),
    Calm(bool),
    Quit,
}

#[derive(Default)]
struct Slot {
    frame: Option<Frame>,
    drawn: u64,
    missed: u64,
}

fn open(m: &Mutex<Slot>) -> MutexGuard<'_, Slot> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Plays setup's harbor, or another scene.
pub struct Stage<P: Play = Islands> {
    tx: Sender<Msg<P::State>>,
    slot: Arc<Mutex<Slot>>,
    /// Closes when the thread is done with everything. Nothing is ever sent.
    gone: Receiver<()>,
    /// Whether it was closed. Starting the chip takes long, and nobody reads the messages until then.
    closed: Arc<AtomicBool>,
}

/// Runs something of the renderer's. wgpu panics when the chip is lost, and that must not get out of the thread.
fn guard<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

impl Stage {
    /// Starts the thread. It makes the renderer there too, so the app never waits for it.
    pub fn open(tell: impl Fn(News) + Send + 'static) -> Stage {
        Stage::start(tell)
    }
}

impl<P: Play> Stage<P> {
    pub fn start(tell: impl Fn(News) + Send + 'static) -> Stage<P> {
        // A chip that was lost once isn't tried again until the app starts again: what it held can't be given back.
        static LOST: AtomicBool = AtomicBool::new(false);
        let make = |scene: &P, closed: &AtomicBool| {
            if LOST.load(Relaxed) {
                return Err(Why::Failed("it stopped working earlier".into()));
            }
            crate::gpu::Gpu::start(scene, false, &|| closed.load(Relaxed))
        };
        Stage::with(make, move |n| {
            if matches!(n, News::Still(Why::Failed(_))) {
                LOST.store(true, Relaxed);
            }
            tell(n);
        })
    }

    /// `make` may give up with any error once its flag is set: the stage was closed, and nobody hears of it.
    pub fn with<D: Draw>(
        make: impl FnOnce(&P, &AtomicBool) -> Result<D, Why> + Send + 'static,
        tell: impl Fn(News) + Send + 'static,
    ) -> Stage<P> {
        let (tx, rx) = channel();
        let slot = Arc::new(Mutex::new(Slot::default()));
        let theirs = slot.clone();
        let (alive, gone) = channel::<()>();
        let closed = Arc::new(AtomicBool::new(false));
        let off = closed.clone();
        let run = move || {
            let _alive = alive;
            let still = |why: Why| {
                log::info!("no moving picture: {why:?}");
                guard(|| tell(News::Still(why)));
            };
            let broke = || Why::Failed("the renderer broke".into());
            let made = guard(|| {
                let scene = P::default();
                make(&scene, &off).map(|draw| (draw, scene))
            });
            let (draw, scene) = match made {
                Some(Ok(v)) => v,
                Some(Err(_)) if off.load(Relaxed) => return,
                Some(Err(why)) => return still(why),
                None => return still(broke()),
            };
            // Never dropped by itself: a renderer whose chip is gone panics again when it's dropped, which would end the
            // app, and one that hangs would never come back.
            let mut p = ManuallyDrop::new(Player::new(draw, scene, theirs, &tell));
            let why = guard(|| p.run(&rx)).unwrap_or_else(|| Err(broke())).err();
            let well = matches!(why, None | Some(Why::Slow));
            // The app hears of it before anything is cleared away.
            if let Some(why) = why {
                still(why);
            }
            if well && guard(|| p.draw.end()) == Some(true) {
                guard(|| drop(ManuallyDrop::into_inner(p)));
            } else {
                log::warn!("setup scene: the graphics chip doesn't answer, so its memory stays");
            }
        };
        // Without a thread there's no picture, and the app keeps showing the still one it starts with.
        if let Err(e) = std::thread::Builder::new().name("setup-scene".into()).spawn(run) {
            log::warn!("setup scene: {e}");
        }
        Stage { tx, slot, gone, closed }
    }

    pub fn set(&self, s: P::State) {
        let _ = self.tx.send(Msg::State(s));
    }

    /// Moves the camera, for a scene that lets it be moved.
    pub fn hand(&self, h: Hand) {
        let _ = self.tx.send(Msg::Hand(h, Instant::now()));
    }

    /// Someone is there, for a scene that comes to rest after a while.
    pub fn awake(&self) {
        let _ = self.tx.send(Msg::Awake);
    }

    pub fn view(&self, v: View) {
        let _ = self.tx.send(Msg::View(v));
    }

    /// Whether anyone can see it. Nothing is drawn while they can't.
    pub fn seen(&self, on: bool) {
        let _ = self.tx.send(Msg::Seen(on));
    }

    /// Less motion: every change is one new picture, with no movement in between.
    pub fn calm(&self, on: bool) {
        let _ = self.tx.send(Msg::Calm(on));
    }

    /// The newest picture, once.
    pub fn take(&self) -> Option<Frame> {
        open(&self.slot).frame.take()
    }

    /// How many pictures were drawn, and how many were due but came too late.
    pub fn count(&self) -> (u64, u64) {
        let s = open(&self.slot);
        (s.drawn, s.missed)
    }

    /// Stops and waits until everything has been given back, but not for longer than `CLOSE`. For tests and measuring:
    /// the app drops the `Stage`, which doesn't wait at all. False if it gave up.
    pub fn close(self) -> bool {
        self.closed.store(true, Relaxed);
        let _ = self.tx.send(Msg::Quit);
        self.gone.recv_timeout(CLOSE) != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    }
}

/// The closed stages whose threads may still be cleaning up, and until when the end of the program waits for them.
struct Ending {
    all: Mutex<Vec<Receiver<()>>>,
    until: OnceLock<Instant>,
}

static ENDING: Ending = Ending::new();

impl Ending {
    const fn new() -> Ending {
        Ending { all: Mutex::new(vec![]), until: OnceLock::new() }
    }

    fn add(&self, gone: Receiver<()>) {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|g| g.try_recv() == Err(TryRecvError::Empty));
        all.push(gone);
    }

    fn wait(&self, limit: Duration) -> bool {
        let all = std::mem::take(&mut *self.all.lock().unwrap_or_else(PoisonError::into_inner));
        if all.is_empty() {
            return true;
        }
        let until = *self.until.get_or_init(|| Instant::now() + limit);
        let left = || until.saturating_duration_since(Instant::now());
        // The first that isn't done has used up the time, for the others too.
        all.into_iter().all(|g| g.recv_timeout(left()) == Err(RecvTimeoutError::Disconnected))
    }
}

impl<P: Play> Drop for Stage<P> {
    fn drop(&mut self) {
        // The thread cleans up by itself. The app's window doesn't wait for it.
        self.closed.store(true, Relaxed);
        let _ = self.tx.send(Msg::Quit);
        let gone = std::mem::replace(&mut self.gone, channel().1);
        ENDING.add(gone);
    }
}

/// For the end of the program: waits until the closed stages have cleaned up, at most `limit`. A program that ends in the
/// middle of that crashes, because the driver goes away under the thread. The first call that finds one
/// starts the time, and later ones only have what's left of it, so all together take no longer. True if they all have.
pub fn wait_closed(limit: Duration) -> bool {
    ENDING.wait(limit)
}

struct Player<'a, D, P: Play> {
    draw: D,
    scene: P,
    cam: Camera,
    slot: Arc<Mutex<Slot>>,
    tell: &'a dyn Fn(News),
    state: Option<P::State>,
    view: Option<View>,
    seen: bool,
    calm: bool,
    /// Nothing was drawn so far, so whatever comes in is where it starts.
    new: bool,
    /// Something has a place to go.
    moving: bool,
    /// How many soft samples the settled picture has.
    soft: u32,
    /// When the picture on the way is due, while drawing.
    due: Option<Instant>,
    times: Vec<Duration>,
    /// How long the picture at rest has taken so far.
    spent: Duration,
    /// What came in while the picture at rest was being made, with less motion. It comes after that one, or changes that
    /// keep coming would never show one.
    then: (Option<P::State>, Option<View>),
    /// The hand moves the camera, with less motion: a quick picture first, then the clean one.
    quick: bool,
}

impl<'a, D: Draw, P: Play> Player<'a, D, P> {
    fn new(draw: D, scene: P, slot: Arc<Mutex<Slot>>, tell: &'a dyn Fn(News)) -> Self {
        Player {
            draw,
            scene,
            cam: Camera::default(),
            slot,
            tell,
            state: None,
            view: None,
            seen: true,
            calm: false,
            new: true,
            moving: false,
            soft: 0,
            due: None,
            times: vec![],
            spent: Duration::ZERO,
            then: (None, None),
            quick: false,
        }
    }

    fn run(&mut self, rx: &Receiver<Msg<P::State>>) -> Result<(), Why> {
        loop {
            // Nothing to draw: sleep until the app says something.
            if !self.busy() {
                self.due = None;
                let Ok(m) = rx.recv() else { return Ok(()) };
                if !self.hear(m) {
                    return Ok(());
                }
            }
            loop {
                let m = match rx.try_recv() {
                    Ok(m) => m,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                };
                if !self.hear(m) {
                    return Ok(());
                }
            }
            if self.busy() {
                self.frame()?;
            }
        }
    }

    fn busy(&self) -> bool {
        self.seen && self.state.is_some() && self.view.is_some() && (self.moving || self.soft < SOFT)
    }

    /// Takes one message in. False to stop.
    fn hear(&mut self, m: Msg<P::State>) -> bool {
        match m {
            Msg::Quit => return false,
            Msg::Seen(on) => self.seen = on,
            Msg::Calm(on) => {
                if self.calm && !on {
                    let (s, v) = std::mem::take(&mut self.then);
                    self.calm = false;
                    s.into_iter().for_each(|s| self.state(s));
                    v.into_iter().for_each(|v| self.view(v));
                }
                self.calm = on;
                if on && self.moving {
                    self.settle();
                } else if !on && self.scene.runs() {
                    self.changed(false);
                }
            }
            Msg::Hand(h, when) => self.hand(h, when),
            Msg::Awake => {
                if self.scene.awake() && !self.calm {
                    self.changed(false);
                }
            }
            Msg::State(s) if self.halfway() => self.then.0 = Some(s),
            Msg::State(s) => self.state(s),
            Msg::View(v) if !v.ok() => {}
            Msg::View(v) if self.halfway() => self.then.1 = Some(v),
            Msg::View(v) => self.view(v),
        }
        true
    }

    /// In the middle of the one picture that shows a change with less motion.
    fn halfway(&self) -> bool {
        self.calm && self.busy() && self.soft > 0
    }

    fn hand(&mut self, h: Hand, when: Instant) {
        // Before the first picture there's nothing to take hold of.
        if self.view.is_none() || self.new {
            return;
        }
        self.cam.grab(h, when, self.calm);
        self.scene.awake();
        self.quick = self.calm;
        self.changed(self.calm);
    }

    fn state(&mut self, s: P::State) {
        self.then.0 = None;
        if self.state.as_ref() == Some(&s) {
            return;
        }
        let first = self.state.is_none();
        let now = self.calm || self.new;
        let mut new = self.scene.apply(&s, now);
        if let Some(v) = &self.view {
            new |= self.scene.aim(&s, v, &mut self.cam, now);
        }
        self.state = Some(s);
        // Most reports of progress change nothing in the picture. Then the one that's there is still right.
        if new || first {
            self.changed(now);
        }
    }

    fn view(&mut self, v: View) {
        self.then.1 = None;
        if self.view == Some(v) {
            return;
        }
        let now = self.calm || self.new;
        if let Some(s) = &self.state {
            self.scene.aim(s, &v, &mut self.cam, now);
        }
        self.view = Some(v);
        self.changed(now);
    }

    fn changed(&mut self, now: bool) {
        self.fresh();
        self.moving |= !now || (!self.calm && self.scene.runs());
    }

    /// The picture at rest starts again.
    fn fresh(&mut self) {
        (self.soft, self.spent) = (0, Duration::ZERO);
    }

    fn settle(&mut self) {
        if let Some(s) = &self.state {
            self.scene.apply(s, true);
        }
        self.cam.rest();
        self.moving = false;
        self.fresh();
    }

    fn frame(&mut self) -> Result<(), Why> {
        let dt = self.tick();
        if self.moving {
            self.moving = self.scene.step(dt) | self.cam.step(dt);
            self.fresh();
        }
        let Some(view) = self.view else { return Ok(()) };
        self.new = false;
        if self.moving {
            let from = Instant::now();
            let f = self.draw.draw(&self.scene, &self.cam, &view, Pass::Moving)?;
            self.timed(from.elapsed())?;
            if let Some(f) = f {
                self.show(f);
            }
            return Ok(());
        }
        if std::mem::take(&mut self.quick) {
            self.draw.draw(&self.scene, &self.cam, &view, Pass::Moving)?;
            if let Some(f) = self.draw.last()? {
                self.show(f);
            }
            return Ok(());
        }
        let many = if self.calm { CALM_STEP } else { 1 }.min(SOFT - self.soft);
        let n = self.soft + many;
        let mixed = if self.calm { 1. } else { ((n as f32 - 6.) / 26.).clamp(0., 1.) };
        let from = Instant::now();
        let f = self.draw.draw(&self.scene, &self.cam, &view, Pass::Soft { from: self.soft, many, mixed })?;
        self.spent += from.elapsed();
        self.soft = n;
        // With less motion only the finished picture shows.
        if let Some(f) = f.filter(|_| !self.calm) {
            self.show(f);
        }
        if n >= CRAWL.0 && self.spent > CRAWL.1 * n / CRAWL.0 {
            return Err(Why::Slow);
        }
        if n == SOFT || (self.spent > ENOUGH && mixed == 1.) {
            self.soft = SOFT;
            if let Some(f) = self.draw.last()? {
                self.show(f);
            }
            let (s, v) = std::mem::take(&mut self.then);
            if let Some(s) = s {
                self.state(s);
            }
            if let Some(v) = v {
                self.view(v);
            }
        }
        Ok(())
    }

    /// Waits until the next picture is due and says how much time has gone by for the scene.
    fn tick(&mut self) -> f32 {
        let now = Instant::now();
        let Some(due) = self.due else {
            self.due = Some(now + TICK);
            return TICK.as_secs_f32();
        };
        // A little late is still in time for the screen. Half a picture or more, and the ones that should have been
        // there are left out. Either way the ones after keep to the same beat.
        let late = now.saturating_duration_since(due);
        let lost = ((late + TICK / 2).as_nanos() / TICK.as_nanos()) as u32;
        open(&self.slot).missed += lost as u64;
        let next = due + TICK * lost;
        std::thread::sleep(next.saturating_duration_since(now));
        self.due = Some(next + TICK);
        (TICK.as_secs_f32() * (lost + 1) as f32).min(LEAP)
    }

    /// Keeps an eye on how long the moving pictures take.
    fn timed(&mut self, t: Duration) -> Result<(), Why> {
        self.times.push(t);
        if self.times.len() < TIMED {
            return Ok(());
        }
        // The one in the middle, so that a single hold-up (another app, the first picture) doesn't count.
        self.times.sort();
        let usual = self.times[TIMED / 2];
        self.times.clear();
        if usual > LATE && !self.draw.slower() && usual > SLOW {
            return Err(Why::Slow);
        }
        Ok(())
    }

    fn show(&mut self, f: Frame) {
        let mut s = open(&self.slot);
        s.drawn += 1;
        s.frame = Some(f);
        drop(s);
        (self.tell)(News::Frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Link, Setup, Step};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

    /// Draws nothing, and counts.
    #[derive(Clone, Default)]
    struct Fake {
        moving: Arc<AtomicU64>,
        soft: Arc<AtomicU64>,
        lower: Arc<AtomicU64>,
        takes: Duration,
        breaks: bool,
        waiting: bool,
        end: End,
        /// Alive now. Goes down when the renderer is dropped.
        _alive: Option<Arc<Alive>>,
    }

    struct Alive(Arc<AtomicUsize>);

    impl Drop for Alive {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }

    /// What the renderer does when it's dropped: what wgpu does when the chip is gone, or hangs.
    #[derive(Clone, Copy, Default, PartialEq)]
    enum End {
        #[default]
        Well,
        Panics,
        Hangs,
    }

    /// Only the one that draws ends badly, not the test's own copies.
    struct Bad(Fake);

    impl Draw for Bad {
        fn draw(&mut self, s: &dyn Scene, c: &Camera, v: &View, p: Pass) -> Result<Option<Frame>, Why> {
            self.0.draw(s, c, v, p)
        }

        fn last(&mut self) -> Result<Option<Frame>, Why> {
            self.0.last()
        }

        fn slower(&mut self) -> bool {
            self.0.slower()
        }

        fn end(&mut self) -> bool {
            self.0.end()
        }
    }

    impl Drop for Bad {
        fn drop(&mut self) {
            match self.0.end {
                End::Well => {}
                End::Panics => panic!("the chip is gone"),
                End::Hangs => std::thread::sleep(Duration::from_secs(60)),
            }
        }
    }

    impl Draw for Fake {
        fn draw(&mut self, _: &dyn Scene, _: &Camera, _: &View, pass: Pass) -> Result<Option<Frame>, Why> {
            assert!(!self.breaks, "a bug in a driver");
            std::thread::sleep(self.takes);
            match pass {
                Pass::Moving => self.moving.fetch_add(1, SeqCst),
                Pass::Soft { .. } => self.soft.fetch_add(1, SeqCst),
            };
            Ok(std::mem::replace(&mut self.waiting, true).then(blank))
        }

        fn last(&mut self) -> Result<Option<Frame>, Why> {
            Ok(std::mem::take(&mut self.waiting).then(blank))
        }

        fn slower(&mut self) -> bool {
            self.lower.fetch_add(1, SeqCst) < 3
        }

        fn end(&mut self) -> bool {
            true
        }
    }

    fn blank() -> Frame {
        Frame { w: 1, h: 1, bgra: vec![0; 4], names: vec![], map: Map::default() }
    }

    fn setup(step: Step) -> Setup {
        Setup { step, here: Link::On, chat: step == Step::Done, ..Default::default() }
    }

    fn start(fake: &Fake) -> (Stage, Receiver<News>) {
        let (tx, rx) = channel();
        let fake = fake.clone();
        let stage = Stage::with(move |_, _| Ok(Bad(fake)), move |n| drop(tx.send(n)));
        stage.view(View::full(800., 500., 1.));
        stage.set(setup(Step::Open));
        (stage, rx)
    }

    /// Waits until no picture has come for a while, and says how many did.
    fn quiet(rx: &Receiver<News>) -> usize {
        std::iter::from_fn(|| rx.recv_timeout(Duration::from_millis(400)).ok()).count()
    }

    /// The same where pictures are on their way: the first may take long to come on a busy computer.
    fn settled(rx: &Receiver<News>) -> usize {
        usize::from(rx.recv_timeout(Duration::from_secs(20)).is_ok()) + quiet(rx)
    }

    #[test]
    fn it_draws_while_it_moves_and_then_not_at_all() {
        let fake = Fake::default();
        let (stage, rx) = start(&fake);
        // The first picture doesn't move in, it's just there, and gets cleaner.
        assert_eq!(settled(&rx), SOFT as usize);
        assert_eq!(fake.moving.load(SeqCst), 0);
        stage.set(setup(Step::Done));
        assert!(settled(&rx) > 40);
        assert!(fake.moving.load(SeqCst) > 30);
        assert!(stage.take().is_some() && stage.take().is_none());
        let before = stage.count().0;
        // The same again is no news.
        stage.set(setup(Step::Done));
        stage.view(View::full(800., 500., 1.));
        assert_eq!(quiet(&rx), 0);
        assert_eq!(stage.count().0, before);
        stage.close();
    }

    #[test]
    fn the_end_of_the_program_waits_for_the_chip() {
        struct Slow(Fake, Arc<AtomicUsize>);
        impl Draw for Slow {
            fn draw(&mut self, s: &dyn Scene, c: &Camera, v: &View, p: Pass) -> Result<Option<Frame>, Why> {
                self.0.draw(s, c, v, p)
            }
            fn last(&mut self) -> Result<Option<Frame>, Why> {
                self.0.last()
            }
            fn slower(&mut self) -> bool {
                false
            }
            fn end(&mut self) -> bool {
                std::thread::sleep(Duration::from_millis(300));
                self.1.store(1, SeqCst);
                true
            }
        }
        let done = Arc::new(AtomicUsize::new(0));
        let theirs = done.clone();
        drop(<Stage>::with(move |_, _| Ok(Slow(Fake::default(), theirs)), |_| {}));
        // Another test's thread may hang on purpose, so only this one counts.
        wait_closed(Duration::from_secs(20));
        assert_eq!(done.load(SeqCst), 1);
    }

    #[test]
    fn closed_while_the_chip_starts_it_stops_there_and_says_nothing() {
        let (tx, rx) = channel();
        let (go, wait) = channel::<()>();
        let steps = Arc::new(AtomicUsize::new(0));
        let theirs = steps.clone();
        let make = move |_: &Islands, closed: &AtomicBool| {
            let _ = wait.recv();
            for _ in 0..100 {
                if closed.load(SeqCst) {
                    return Err(Why::Failed("closed".into()));
                }
                theirs.fetch_add(1, SeqCst);
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(Fake::default())
        };
        let stage = Stage::with(make, move |n| drop(tx.send(n)));
        let closed = stage.closed.clone();
        drop(stage);
        assert!(closed.load(SeqCst));
        drop(go);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_err(), "the app closed it, so it isn't news");
        assert_eq!(steps.load(SeqCst), 0);
    }

    #[test]
    fn waiting_twice_takes_no_longer_than_once() {
        let (end, limit) = (Ending::new(), Duration::from_millis(200));
        let (_one, stuck) = channel();
        end.add(stuck);
        let start = Instant::now();
        assert!(!end.wait(limit), "it gives up on a thread that hangs");
        assert!(start.elapsed() >= limit);
        // Another one that hangs, closed in between.
        let (_two, stuck) = channel();
        end.add(stuck);
        let start = Instant::now();
        assert!(!end.wait(limit));
        assert!(start.elapsed() < limit / 2, "{:?}", start.elapsed());
        assert!(end.wait(limit), "nothing is left to wait for");
    }

    #[test]
    fn what_changes_before_the_first_picture_is_where_it_starts() {
        let fake = Fake::default();
        let theirs = fake.clone();
        let (go, wait) = channel::<()>();
        let (tx, rx) = channel();
        // Setup went on while the chip was being started.
        let make = move |_: &Islands, _: &AtomicBool| {
            let _ = wait.recv();
            Ok(theirs)
        };
        let stage = Stage::with(make, move |n| drop(tx.send(n)));
        stage.set(setup(Step::Open));
        stage.view(View::full(800., 500., 1.));
        stage.set(setup(Step::Done));
        stage.view(View { free: [0., 0., 800., 300.], ..View::full(800., 500., 1.) });
        drop(go);
        assert_eq!(settled(&rx), SOFT as usize);
        assert_eq!(fake.moving.load(SeqCst), 0, "it starts there and doesn't move in");
        stage.close();
    }

    #[test]
    fn covered_harbor_skips_working_ships_until_visible() {
        use crate::harbor::{Chat, Computer, Doing, Harbor};
        let (tx, rx) = channel();
        let stage = Stage::<crate::live::Live>::with(|_, _| Ok(Bad(Fake::default())), move |n| drop(tx.send(n)));
        stage.seen(false);
        stage.view(View::full(800., 500., 1.));
        stage.set(Harbor {
            computers: vec![Computer { id: "a".into(), name: "Home".into(), kind: Default::default(), online: true }],
            chats: vec![Chat {
                id: "b".into(),
                title: "Work".into(),
                agent: Default::default(),
                computer: "a".into(),
                doing: Doing::Working,
                under: None,
                named: false,
            }],
            ..Default::default()
        });
        assert_eq!(quiet(&rx), 0);
        stage.seen(true);
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(News::Frame)));
        stage.seen(false);
        quiet(&rx);
        let drawn = stage.count().0;
        assert_eq!(quiet(&rx), 0);
        assert_eq!(stage.count().0, drawn);
        stage.close();
    }

    #[test]
    fn hidden_means_no_pictures_and_it_goes_on_afterwards() {
        let fake = Fake::default();
        let (stage, rx) = start(&fake);
        settled(&rx);
        stage.seen(false);
        stage.set(setup(Step::Done));
        assert_eq!(quiet(&rx), 0);
        stage.seen(true);
        assert!(settled(&rx) > 40);
        // Hidden in the middle of a move.
        stage.set(setup(Step::Open));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        stage.seen(false);
        quiet(&rx);
        let n = stage.count().0;
        assert_eq!(quiet(&rx), 0);
        assert_eq!(stage.count().0, n);
        stage.close();
    }

    #[test]
    fn less_motion_is_one_picture_for_each_change() {
        let fake = Fake::default();
        let (stage, rx) = start(&fake);
        settled(&rx);
        stage.calm(true);
        for step in [Step::Options(0), Step::Options(1), Step::Done] {
            stage.set(setup(step));
            assert_eq!(settled(&rx), 1);
        }
        assert_eq!(fake.moving.load(SeqCst), 0);
        stage.close();
    }

    #[test]
    fn it_falls_back_when_there_is_no_chip_or_it_breaks() {
        let news = |make: Box<dyn FnOnce() -> Result<Fake, Why> + Send>| {
            let (tx, rx) = channel();
            let stage: Stage = Stage::with(move |_, _| make(), move |n| drop(tx.send(n)));
            stage.view(View::full(800., 500., 1.));
            stage.set(setup(Step::Open));
            let n = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            // Telling it more is harmless, and the thread is gone.
            stage.set(setup(Step::Done));
            stage.close();
            n
        };
        let none = Why::NoChip("none".into());
        let same = none.clone();
        assert_eq!(news(Box::new(move || Err(same))), News::Still(none));
        let broken = || Ok(Fake { breaks: true, ..Default::default() });
        assert!(matches!(news(Box::new(broken)), News::Still(Why::Failed(_))));
    }

    #[test]
    fn it_gets_less_sharp_and_then_gives_up_when_it_is_slow() {
        let fake = Fake { takes: Duration::from_millis(30), ..Default::default() };
        let (stage, rx) = start(&fake);
        let mut last = None;
        for i in 0..40 {
            stage.set(setup(if i % 2 == 0 { Step::Done } else { Step::Open }));
            last = std::iter::from_fn(|| rx.recv_timeout(Duration::from_millis(100)).ok()).last();
            if matches!(last, Some(News::Still(_))) {
                break;
            }
        }
        assert_eq!(last, Some(News::Still(Why::Slow)));
        assert_eq!(fake.lower.load(SeqCst), 4);
        assert!(stage.count().1 > 0, "late pictures are counted");
        stage.close();
    }

    #[test]
    fn a_lost_chip_never_ends_the_app() {
        // It panics in the middle of a picture, and again when it's cleared away: together those end the process.
        let fake = Fake { breaks: true, end: End::Panics, ..Default::default() };
        let (stage, rx) = start(&fake);
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(News::Still(Why::Failed(_)))));
        stage.close();
        // And after an ordinary close.
        let (stage, rx) = start(&Fake { end: End::Panics, ..Default::default() });
        settled(&rx);
        stage.close();
    }

    #[test]
    fn a_chip_that_hangs_holds_nobody_up() {
        let from = Instant::now();
        let (stage, rx) = start(&Fake { breaks: true, end: End::Hangs, ..Default::default() });
        let news = rx.recv_timeout(Duration::from_secs(5));
        assert!(matches!(news, Ok(News::Still(Why::Failed(_)))), "{news:?}");
        stage.close();
        let (stage, rx) = start(&Fake { end: End::Hangs, ..Default::default() });
        settled(&rx);
        stage.close();
        assert!(from.elapsed() < Duration::from_secs(20), "{:?}", from.elapsed());
    }

    #[test]
    fn progress_that_keeps_coming_does_not_keep_it_busy() {
        for calm in [false, true] {
            let fake = Fake { takes: Duration::from_millis(1), ..Default::default() };
            let (stage, rx) = start(&fake);
            stage.calm(calm);
            let on = |part| Setup { here: Link::Working(part), ..setup(Step::Home) };
            stage.set(on(0.02));
            settled(&rx);
            let drawn = stage.count().0;
            // From 2 to 22%: no window lights up on the way.
            for i in 0..20 {
                stage.set(on(0.02 + i as f32 / 100.));
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!((quiet(&rx), stage.count().0), (0, drawn), "less motion {calm}");
            stage.close();
        }
    }

    #[test]
    fn with_less_motion_changes_that_keep_coming_are_still_shown() {
        let fake = Fake { takes: Duration::from_millis(1), ..Default::default() };
        let (stage, rx) = start(&fake);
        stage.calm(true);
        settled(&rx);
        // Every one of these moves something, and each comes before a whole picture could be finished.
        for i in 0..40 {
            stage.set(setup(if i % 2 == 0 { Step::Account } else { Step::Phone }));
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(rx.try_iter().count() >= 2);
        // The last one is what's left on the screen.
        quiet(&rx);
        stage.close();
    }

    #[test]
    fn a_slow_chip_is_noticed_at_rest_too() {
        let (stage, rx) = start(&Fake { takes: Duration::from_millis(200), ..Default::default() });
        let from = Instant::now();
        let last = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(2)).ok()).last();
        assert_eq!(last, Some(News::Still(Why::Slow)));
        assert!(from.elapsed() < Duration::from_secs(5), "{:?}", from.elapsed());
        stage.close();
    }

    #[test]
    fn odd_windows_come_to_rest() {
        let full = View::full(800., 500., 1.);
        let bad = f32::NAN;
        for v in [
            View { free: [bad, 0., 800., 300.], ..full },
            View { free: [0., bad, 800., 300.], ..full },
            View { w: f32::INFINITY, ..full },
            View { h: 5000., free: [0., 0., 800., 1.], ..full },
        ] {
            let (stage, rx) = start(&Fake::default());
            settled(&rx);
            stage.view(v);
            stage.set(setup(Step::Done));
            let from = Instant::now();
            while rx.recv_timeout(Duration::from_millis(400)).is_ok() {
                assert!(from.elapsed() < Duration::from_secs(15), "{v:?}");
            }
            stage.close();
        }
    }

    #[test]
    fn nothing_is_left_after_many_opens_and_closes() {
        let alive = Arc::new(AtomicUsize::new(0));
        for i in 0..50 {
            alive.fetch_add(1, SeqCst);
            let fake = Fake { _alive: Some(Arc::new(Alive(alive.clone()))), ..Default::default() };
            let (stage, rx) = start(&fake);
            drop(fake);
            if i % 2 == 0 {
                rx.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            stage.close();
            assert_eq!(alive.load(SeqCst), 0);
        }
    }
}
