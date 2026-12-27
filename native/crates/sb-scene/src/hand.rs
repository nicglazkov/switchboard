//! The camera by hand, in setup and in the live harbor: around, sideways and nearer. What the hand does comes on top of
//! where the camera is anyway, so the scene can still send it somewhere. Only numbers, no drawing.
//!
//! The numbers are the preview's (design-lab/setup/js/harbor/grab.js).

use std::time::{Duration, Instant};

use crate::harbor::Hand;
use crate::spring::Spring;

/// How quickly it follows the hand, and how slowly it glides on after a throw.
const FOLLOW: f32 = 260.;
const GLIDE: f32 = 26.;
/// How many seconds of its speed a throw is worth, and the most of it. Sideways is counted in other units.
const THROW: f32 = 0.12;
const MOST: f32 = 0.5;
const ASIDE: f32 = 6.;
/// A hand that has rested this long lets go without a throw.
const REST: Duration = Duration::from_millis(80);
/// How far past a limit the hand can pull it, and how hard that is. Sideways goes `FARTHER`.
const SLACK: f32 = 0.14;
const PULL: [f32; 2] = [1.6, 0.3];
const FARTHER: f32 = 4.;
/// Radians for each pixel, around and up.
const TURN: [f32; 2] = [0.0052, 0.0052 * 0.8];
/// How far around it may go, how low and high, and how near and far (as a part of its distance).
const AROUND: f32 = 3.;
const UP: [f32; 2] = [0.07, 1.25];
const ZOOM: [f32; 2] = [0.3, 1.35];
const NEAREST: f32 = 4.5;
/// How far sideways and back, as a part of the width that has to fit.
const SLIDE: [f32; 2] = [0.6, 0.45];
/// The camera's least height over the water, and how softly it goes over something that's in its way.
const HEIGHT: f32 = 0.55;
const CLEAR: f32 = 1.1;

/// Around, up, zoom (a logarithm), sideways and back.
pub const TURNS: usize = 5;
const ZOOMS: usize = 2;
const SIDE: usize = 3;

/// The camera without the hand.
#[derive(Debug, Clone, Copy)]
pub struct Base {
    pub az: f32,
    pub el: f32,
    /// How far it is now.
    pub far: f32,
    /// Where it's going to: how high and how far.
    pub to_el: f32,
    pub to_far: f32,
    /// How wide the scene is that has to fit.
    pub fit: f32,
    /// How much of the scene one logical pixel is, one step ahead of the eye.
    pub pixel: f32,
    /// The middle of the free part, in logical pixels.
    pub mid: [f32; 2],
}

pub struct Grab {
    /// Where the hand wants it, also past a limit.
    raw: [f32; TURNS],
    speed: [f32; TURNS],
    s: [Spring; TURNS],
    held: bool,
    last: Option<Instant>,
    /// What the camera stays above: x, z, radius and top. None: it can't be moved by hand.
    pub solids: Option<Vec<[f32; 4]>>,
}

impl Default for Grab {
    fn default() -> Self {
        let s = [Spring::new(0., FOLLOW, 1.); TURNS];
        Grab { raw: [0.; TURNS], speed: [0.; TURNS], s, held: false, last: None, solids: None }
    }
}

impl Base {
    fn span(&self, i: usize) -> [f32; 2] {
        match i {
            0 => [-AROUND, AROUND],
            1 => [(UP[0] - self.to_el).min(0.), (UP[1] - self.to_el).max(0.)],
            ZOOMS => [ZOOM[0].max(NEAREST / self.to_far).ln().min(0.), ZOOM[1].ln()],
            _ => [-self.fit * SLIDE[i - SIDE], self.fit * SLIDE[i - SIDE]],
        }
    }

    fn within(&self, i: usize, v: f32) -> f32 {
        let [a, b] = self.span(i);
        v.clamp(a, b)
    }
}

impl Grab {
    /// What the hand adds.
    pub fn adds(&self) -> [f32; TURNS] {
        self.s.map(|s| s.v)
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.s.iter_mut().fold(false, |b, s| s.step(dt) | b)
    }

    pub fn rest(&mut self) {
        self.s.iter_mut().for_each(Spring::rest);
    }

    /// The lowest the camera may be over a point.
    pub fn floor(&self, x: f32, z: f32) -> f32 {
        let Some(solids) = &self.solids else { return f32::MIN };
        solids.iter().fold(HEIGHT, |y, [a, b, r, top]| {
            let d = (1. - ((x - a).hypot(z - b) - r) / CLEAR).clamp(0., 1.);
            y.max(HEIGHT + top * d * d * (3. - 2. * d))
        })
    }

    /// `when` it was done, and `now` to be there at once.
    pub fn act(&mut self, hand: Hand, when: Instant, b: &Base, now: bool) {
        // (it can always be let go)
        if self.solids.is_none() && !matches!(hand, Hand::Reset | Hand::LetGo) {
            return;
        }
        match hand {
            Hand::Hold => {
                self.held = true;
                self.speed = [0.; TURNS];
                self.last = Some(when);
                for i in 0..TURNS {
                    self.raw[i] = b.within(i, self.s[i].v);
                }
                // A camera that glides stops here.
                self.send(FOLLOW, b, now);
            }
            Hand::Turn(by) => {
                if !by[0].is_finite() || !by[1].is_finite() {
                    return;
                }
                let was = self.raw;
                self.raw[0] -= by[0] * TURN[0];
                self.raw[1] += by[1] * TURN[1];
                self.moved(was, when, b, FOLLOW / 5., now);
            }
            Hand::Pan(by) => {
                if !by[0].is_finite() || !by[1].is_finite() {
                    return;
                }
                let was = self.raw;
                self.push(by, b);
                self.moved(was, when, b, FOLLOW / 3., now);
            }
            Hand::Zoom { by, at } => {
                if !by.is_finite() || by <= 0. || !at[0].is_finite() || !at[1].is_finite() {
                    return;
                }
                let was = b.within(ZOOMS, self.raw[ZOOMS]);
                self.raw[ZOOMS] = b.within(ZOOMS, was - by.ln());
                // What's under the point stays under it: the picture slides by as much as the point would move.
                let k = (was - self.raw[ZOOMS]).exp();
                self.push([0, 1].map(|i| (at[i] - b.mid[i]) * (1. - k)), b);
                self.send(if self.held { FOLLOW } else { FOLLOW / 3. }, b, now);
            }
            Hand::LetGo => {
                let rested = self.last.is_none_or(|t| when.saturating_duration_since(t) > REST);
                if self.held && !rested && !now {
                    for i in 0..TURNS {
                        let k = if i >= SIDE { ASIDE } else { 1. };
                        self.raw[i] += k * (self.speed[i] * THROW / k).clamp(-MOST, MOST);
                    }
                }
                self.held = false;
                self.send(GLIDE, b, now);
            }
            Hand::Reset => {
                (self.raw, self.speed, self.held) = ([0.; TURNS], [0.; TURNS], false);
                self.send(GLIDE, b, now);
            }
        }
    }

    /// The camera itself goes somewhere else, where the limits are others. True when it moved the camera back in range.
    pub fn again(&mut self, b: &Base, now: bool) -> bool {
        if !self.held && (0..TURNS).any(|i| b.within(i, self.raw[i]) != self.raw[i]) {
            self.send(GLIDE, b, now);
            true
        } else {
            false
        }
    }

    fn moved(&mut self, was: [f32; TURNS], when: Instant, b: &Base, stiff: f32, now: bool) {
        if !self.held {
            return self.send(stiff, b, now);
        }
        let dt = self.last.map_or(0.004, |t| when.saturating_duration_since(t).as_secs_f32().max(0.004));
        self.last = Some(when);
        for i in (0..TURNS).filter(|i| *i != ZOOMS) {
            self.speed[i] += ((self.raw[i] - was[i]) / dt - self.speed[i]) * (dt * 18.).min(1.);
        }
        self.send(FOLLOW, b, now);
    }

    /// Slides along the water by as much as the hand moved.
    fn push(&mut self, [dx, dy]: [f32; 2], b: &Base) {
        let [az, el, zoom, ..] = self.adds();
        let one = b.pixel * b.far * zoom.exp();
        let (right, front) = (-dx * one, -dy * one / (b.el + el).sin().max(0.35));
        let (s, c) = (b.az + az).sin_cos();
        self.raw[SIDE] += c * right + s * front;
        self.raw[SIDE + 1] += c * front - s * right;
    }

    /// Off to where the hand wants it. Only a hand that holds on can pull it a little past a limit.
    fn send(&mut self, stiff: f32, b: &Base, now: bool) {
        for i in 0..TURNS {
            let end = b.within(i, self.raw[i]);
            if !self.held {
                self.raw[i] = end;
            }
            let aside = usize::from(i >= SIDE);
            let far = SLACK * [1., FARTHER][aside] * ((self.raw[i] - end) * PULL[aside]).tanh();
            self.s[i].stiff(stiff);
            if now { self.s[i].jump(end + far) } else { self.s[i].go(end + far, 0.) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Base =
        Base { az: 0., el: 0.27, far: 30., to_el: 0.27, to_far: 30., fit: 20., pixel: 0.0007, mid: [500., 300.] };

    fn new() -> Grab {
        Grab { solids: Some(vec![[0., 0., 2., 3.]]), ..Default::default() }
    }

    fn run(g: &mut Grab) -> [f32; TURNS] {
        assert!((0..2000).any(|_| !g.step(1. / 60.)), "it comes to rest");
        g.adds()
    }

    /// Drags in steps of 16 ms and returns the time after it.
    fn drag(g: &mut Grab, by: [f32; 2], n: u32) -> Instant {
        let mut t = Instant::now();
        g.act(Hand::Hold, t, &BASE, false);
        for _ in 0..n {
            t += Duration::from_millis(16);
            g.act(Hand::Turn(by), t, &BASE, false);
            g.step(0.016);
        }
        t
    }

    #[test]
    fn a_hand_that_rests_leaves_it_there_and_a_quick_one_throws_it() {
        let mut g = new();
        let t = drag(&mut g, [10., 0.], 10);
        g.act(Hand::LetGo, t + Duration::from_millis(200), &BASE, false);
        let rested = run(&mut g)[0];
        assert!((rested + 100. * TURN[0]).abs() < 1e-3, "{rested}");
        let mut g = new();
        let t = drag(&mut g, [10., 0.], 10);
        g.act(Hand::LetGo, t, &BASE, false);
        let thrown = run(&mut g)[0];
        assert!(thrown < rested - 0.1 && thrown >= rested - MOST - 1e-3, "{thrown}");
        // Taken hold of again in the middle of a throw, it stops.
        let mut g = new();
        let t = drag(&mut g, [10., 0.], 10);
        g.act(Hand::LetGo, t, &BASE, false);
        for _ in 0..6 {
            g.step(0.016);
        }
        let at = g.adds()[0];
        g.act(Hand::Hold, t + Duration::from_millis(100), &BASE, false);
        g.act(Hand::LetGo, t + Duration::from_millis(300), &BASE, false);
        assert!((run(&mut g)[0] - at).abs() < 0.02);
    }

    #[test]
    fn past_a_limit_it_gives_a_little_and_comes_back() {
        let mut g = new();
        let t = drag(&mut g, [-200., 0.], 20);
        for _ in 0..200 {
            g.step(0.016);
        }
        let held = g.adds()[0];
        assert!(held > AROUND + 0.05 && held <= AROUND + SLACK + 1e-3, "{held}");
        g.act(Hand::LetGo, t, &BASE, false);
        assert!((run(&mut g)[0] - AROUND).abs() < 1e-3);
        drag(&mut g, [0., 900.], 20);
        g.act(Hand::LetGo, t, &BASE, false);
        assert!((run(&mut g)[1] + BASE.el - UP[1]).abs() < 1e-3);
        g.act(Hand::Reset, t, &BASE, false);
        assert_eq!(run(&mut g), [0.; TURNS]);
    }

    #[test]
    fn what_ends_a_press_lets_the_camera_go() {
        // The page changes while the button is down.
        for end in [Hand::Reset, Hand::LetGo] {
            let mut g = new();
            let t = Instant::now();
            g.act(Hand::Hold, t, &BASE, false);
            g.act(end, t, &BASE, false);
            for _ in 0..60 {
                g.act(Hand::Turn([-31., 0.]), t, &BASE, false);
            }
            g.act(Hand::Turn([31., 0.]), t, &BASE, false);
            assert!((run(&mut g)[0] - (AROUND - 31. * TURN[0])).abs() < 1e-3, "one press moves it back from the limit");
        }
    }

    #[test]
    fn a_camera_that_goes_nearer_takes_the_limits_along() {
        let mut g = new();
        let t = Instant::now();
        g.act(Hand::Zoom { by: 1e9, at: BASE.mid }, t, &BASE, false);
        g.act(Hand::Pan([-1e6, 0.]), t, &BASE, false);
        run(&mut g);
        let near = Base { far: 10., to_far: 10., fit: 6., ..BASE };
        g.again(&near, false);
        let [.., zoom, x, _] = run(&mut g);
        assert!((zoom.exp() * near.to_far - NEAREST).abs() < 1e-3, "{zoom}");
        assert!((x - near.fit * SLIDE[0]).abs() < 1e-3, "{x}");
    }

    #[test]
    fn a_key_moves_it_without_a_hand_and_with_less_motion_at_once() {
        let mut g = new();
        g.act(Hand::Turn([48., 0.]), Instant::now(), &BASE, false);
        assert_eq!(g.adds()[0], 0.);
        assert!((run(&mut g)[0] + 48. * TURN[0]).abs() < 1e-3);
        g.act(Hand::Turn([48., 0.]), Instant::now(), &BASE, true);
        assert!((g.adds()[0] + 96. * TURN[0]).abs() < 1e-3);
        assert!(!g.step(0.016));
    }

    #[test]
    fn it_never_goes_through_the_water_or_a_lighthouse() {
        let g = new();
        assert_eq!(g.floor(50., 0.), HEIGHT);
        assert_eq!(g.floor(1., 1.), HEIGHT + 3.);
        assert!(Grab::default().floor(0., 0.) < -1e9);
    }

    #[test]
    fn numbers_that_make_no_sense_are_left_out() {
        let mut g = new();
        for by in [0., -1., f32::NAN, f32::INFINITY] {
            g.act(Hand::Zoom { by, at: [0., 0.] }, Instant::now(), &BASE, false);
        }
        for bad in [[f32::NAN, 0.], [0., f32::INFINITY], [f32::NEG_INFINITY, 1.]] {
            g.act(Hand::Turn(bad), Instant::now(), &BASE, false);
            g.act(Hand::Pan(bad), Instant::now(), &BASE, false);
            g.act(Hand::Zoom { by: 2., at: bad }, Instant::now(), &BASE, false);
        }
        assert_eq!(run(&mut g), [0.; TURNS]);
        g.act(Hand::Zoom { by: 1e9, at: [500., 300.] }, Instant::now(), &BASE, false);
        let [.., zoom, x, z] = run(&mut g);
        assert!((zoom - ZOOM[0].ln()).abs() < 1e-3 && x == 0. && z == 0.);
    }
}
