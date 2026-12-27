//! Where the picture is seen from. Six springs, so the camera can be sent somewhere else in the middle of a move.

use std::time::Instant;

use crate::hand::{Base, Grab};
use crate::harbor::Hand;
use crate::look;
use crate::math::{M4, V3, v3};
use crate::spring::Spring;
use crate::state::{Link, Setup, Step, View};

const FOV: f32 = 24.;
const NEAR: f32 = 1.;

/// What the camera should show.
pub struct Aim {
    pub look: [f32; 3],
    /// Around and up, in radians.
    pub az: f32,
    pub el: f32,
    /// How much of the scene has to fit, across and up.
    pub fit: [f32; 2],
    /// How quickly it goes there.
    pub stiff: f32,
}

fn aim(s: &Setup, small: bool) -> Aim {
    let a = |look, az, el, fit| Aim { look, az, el, fit, stiff: 13. };
    let [computers, boats] = s.fleet();
    let many = computers > 1 || boats > 2;
    // Both home computers in one picture.
    let both = |wide| a([-7.2, 1.9, -0.5], 0.04, 0.15, [wide, 5.6]);
    match s.step {
        Step::Disk => a([-9., 0., 11.17], 0., 1.3, [6.6, 4.1]),
        Step::Install => a([-2., 2., 0.], -0.16, 0.12, [6.2, 5.2]),
        Step::Open => a([1.9, 2.05, 0.], -0.1, 0.12, [11.4, 5.6]),
        _ if s.failed() => a([-1.05, 0.74, 1.2], -0.1, 0.14, [3.2, 1.6]),
        Step::Home if s.joining() => both(15.6),
        Step::Home => a([if small { -1.2 } else { -0.2 }, 2.05, 0.], -0.12, 0.12, [7., 5.5]),
        Step::Options(_) if small => {
            // Two flags at a time: the ones around the setting that's being looked at.
            let far = s.hot.and_then(|h| s.slot(h)).is_some_and(|i| i % 4 > 1);
            a([if far { 3.51 } else { -3.51 }, 2.12, 0.1], 0., 0.085, [7.4, 3.9])
        }
        Step::Options(_) => a([0., 2.12, 0.1], 0., 0.085, [14.7, 3.9]),
        Step::Account => a([-4.75, 0.74, 0.9], -0.05, 0.13, [if small { 5.4 } else { 6. }, 1.65]),
        Step::Phone if boats > 2 => a([4.2, 1.75, 0.8], -0.05, 0.15, [14.2, 5.1]),
        Step::Phone => a([2.3, 1.75, 0.8], -0.05, 0.15, [9.6, 5.1]),
        Step::Computers if computers > 1 => a([1.2, 2.15, -0.6], 0.03, 0.14, [16.5, 5.6]),
        Step::Computers => a([1.8, 2.1, -0.4], 0.04, 0.14, [9.6, 5.5]),
        Step::Chat => a([-2.3, 1.75, 0.6], 0.03, 0.14, [11., 5.1]),
        Step::Done if s.host == Link::On => both(16.),
        Step::Done if small => a([0.6, 2.15, 0.], 0.03, 0.135, [9.6, 6.1]),
        Step::Done if many => a([1., 2.15, 0.], 0.03, 0.135, [18.6, 6.1]),
        Step::Done => a([-0.4, 2.15, 0.], 0.03, 0.135, [14., 6.1]),
    }
}

/// What a frame needs to know of the camera.
#[derive(Debug, Clone, Copy)]
pub struct Shot {
    pub eye: V3,
    pub proj_view: M4,
    /// The camera's right and up, for things that always face it.
    pub right: V3,
    pub up: V3,
    /// How far it is to what it looks at.
    pub far: f32,
    /// The middle of the free part, 0 to 1 from the top left.
    pub mid: [f32; 2],
    /// The top left corner of the picture one step ahead of the eye (right and up), and how wide and high it is there.
    pub rays: [f32; 4],
}

pub struct Camera {
    /// Look x, y, z, around, up, distance, and the middle of the picture. That one is in heights of the window, so
    /// that every number here is about as fine as the others.
    s: [Spring; 8],
    size: [f32; 2],
    /// How wide the scene is that has to fit.
    fit: f32,
    pub hand: Grab,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { s: [Spring::new(0., 13., 1.); 8], size: [0.; 2], fit: 1., hand: Grab::default() }
    }
}

impl Shot {
    /// Where a place in the scene is in the picture, 0 to 1 from the top left.
    pub fn see(&self, p: V3) -> [f32; 2] {
        let m = &self.proj_view;
        let w = m.0[0][3] * p.x + m.0[1][3] * p.y + m.0[2][3] * p.z + m.0[3][3];
        let q = m.point(p);
        [(q.x / w + 1.) / 2., (1. - q.y / w) / 2.]
    }
}

impl Shot {
    /// Whether a ball could be in the picture, with some room to spare for the soft background.
    pub fn sees(&self, p: V3, r: f32) -> bool {
        let d = p - self.eye;
        let far = d.dot(self.up.cross(self.right));
        let (x, y) = (d.dot(self.right), d.dot(self.up));
        let [l, t, w, h] = self.rays;
        // How far a point is outside of a side that leans out by `s`.
        let over = |v: f32, s: f32| (v - s * far) / (1. + s * s).sqrt();
        let r = r * 1.02 + 0.05;
        far > -r && over(x, l + w) < r && over(-x, -l) < r && over(y, t) < r && over(-y, h - t) < r
    }
}

impl Camera {
    /// True if it looks somewhere else than it was going to.
    pub fn aim(&mut self, setup: &Setup, view: &View, now: bool) -> bool {
        self.point(&aim(setup, view.small()), view, now)
    }

    /// Shows that. True if it looks somewhere else than it was going to.
    pub fn point(&mut self, a: &Aim, view: &View, now: bool) -> bool {
        self.fit = a.fit[0];
        self.s.iter_mut().for_each(|s| s.stiff(a.stiff));
        let ([x, y, w, h], [ow, oh]) = (view.free, self.size);
        // With next to no room left it would go so far away that it never gets there.
        let (w, h) = (w.max(view.w * 0.1), h.max(view.h * 0.1));
        if oh > 0. && [ow, oh] != [view.w, view.h] {
            // The window grows around a picture that stays put.
            self.s[5].scale(view.h / oh, 0.);
            self.s[6].scale(oh / view.h, (view.w - ow) / 2. / view.h);
            self.s[7].scale(oh / view.h, (view.h - oh) / 2. / view.h);
        }
        self.size = [view.w, view.h];
        let far = (a.fit[1] * view.h / h).max(a.fit[0] * view.h / w) / (2. * (FOV.to_radians() / 2.).tan());
        let mid = [(x + w / 2.) / view.h, (y + h / 2.) / view.h];
        let to = [a.look[0], a.look[1], a.look[2], a.az, a.el, far, mid[0], mid[1]];
        let new = self.s.iter().zip(to).any(|(s, t)| s.target() != t);
        for (s, t) in self.s.iter_mut().zip(to) {
            if now { s.jump(t) } else { s.go(t, 0.) }
        }
        let clamped = self.hand.again(&self.base(), now);
        new || clamped || [ow, oh] != self.size
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.s.iter_mut().fold(false, |b, s| s.step(dt) | b) | self.hand.step(dt)
    }

    pub fn rest(&mut self) {
        self.s.iter_mut().for_each(Spring::rest);
        self.hand.rest();
    }

    /// Moved by hand, at the time `when`; `now` to be there at once.
    pub fn grab(&mut self, hand: Hand, when: Instant, now: bool) {
        self.hand.act(hand, when, &self.base(), now);
    }

    fn base(&self) -> Base {
        let h = self.size[1];
        Base {
            az: self.s[3].v,
            el: self.s[4].v,
            far: self.s[5].v,
            to_el: self.s[4].target(),
            to_far: self.s[5].target(),
            fit: self.fit,
            pixel: 2. * (FOV.to_radians() / 2.).tan() / h,
            mid: [self.s[6].v * h, self.s[7].v * h],
        }
    }

    /// `lens` moves the eye a little sideways while it keeps looking at the same spot, for a soft background; `shift`
    /// moves the picture by parts of a pixel (as a part of the window), for clean edges.
    pub fn shot(&self, lens: [f32; 2], shift: [f32; 2]) -> Shot {
        let mut v = self.s.map(|s| s.v);
        let [az, el, zoom, x, z] = self.hand.adds();
        for (i, by) in [(0, x), (2, z), (3, az), (4, el)] {
            v[i] += by;
        }
        v[5] *= zoom.exp();
        let aspect = self.size[0] / self.size[1];
        let mid = [v[6] / aspect, v[7]];
        let at = v3(v[0], v[1], v[2]);
        let (sa, ca) = v[3].sin_cos();
        let (se, ce) = v[4].sin_cos();
        let mut eye = at + v3(sa * ce, se, ca * ce) * v[5];
        eye.y = eye.y.max(self.hand.floor(eye.x, eye.z));
        let axes = |eye: V3| {
            let z = (eye - at).unit();
            let x = v3(0., 1., 0.).cross(z).unit();
            (x, z.cross(x))
        };
        let (x, y) = axes(eye);
        eye = eye + x * (lens[0] * v[5]) + y * (lens[1] * v[5]);
        let (right, up) = axes(eye);
        let top = NEAR * (FOV.to_radians() / 2.).tan();
        let (h, w) = (2. * top, 2. * top * aspect);
        let l = -w / 2. + (0.5 - mid[0] + shift[0]) * w;
        let t = top - (0.5 - mid[1] + shift[1]) * h;
        let proj = M4::frustum(l, l + w, t - h, t, NEAR, v[5] + look::DEEP);
        let rays = [l / NEAR, t / NEAR, w / NEAR, h / NEAR];
        Shot { eye, proj_view: proj * M4::look(eye, at), right, up, far: v[5], mid, rays }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(step: Step) -> Setup {
        Setup { step, ..Default::default() }
    }

    #[test]
    fn what_it_looks_at_lands_in_the_middle_of_the_free_part() {
        let view = View { w: 1000., h: 628., scale: 1., free: [0., 0., 1000., 312.] };
        let mut c = Camera::default();
        for step in [Step::Open, Step::Options(1), Step::Done] {
            c.aim(&setup(step), &view, true);
            let [x, y, z] = aim(&setup(step), false).look;
            for lens in [[0., 0.], [0.002, -0.001]] {
                let [x, y] = c.shot(lens, [0., 0.]).see(v3(x, y, z));
                assert!((x - 0.5).abs() < 1e-3 && (y - 156. / 628.).abs() < 1e-3, "{x} {y}");
            }
        }
    }

    #[test]
    fn a_window_that_grows_keeps_the_picture_where_it_is() {
        let mut c = Camera::default();
        let (small, big) = (View::full(1000., 600., 1.), View::full(1200., 700., 1.));
        c.aim(&setup(Step::Open), &small, true);
        let at = |c: &Camera, v: &View| {
            let [x, y] = c.shot([0.; 2], [0.; 2]).see(v3(1., 2., 0.5));
            [(x - 0.5) * v.w, (y - 0.5) * v.h]
        };
        let was = at(&c, &small);
        c.aim(&setup(Step::Open), &big, false);
        let is = at(&c, &big);
        // The camera steps back a little, so what's nearer moves by less than half a point.
        assert!((was[0] - is[0]).abs() < 0.5 && (was[1] - is[1]).abs() < 0.5, "{was:?} {is:?}");
    }

    #[test]
    fn shrinking_fit_clamps_hand_pan_back_into_range_and_reports_change() {
        let mut c = Camera::default();
        c.hand.solids = Some(vec![[0., 0., 2., 3.]]);
        let view = View::full(1000., 600., 1.);
        let wide = Aim { look: [0., 0.75, 0.5], az: 0., el: 0.27, fit: [30., 12.4], stiff: 9. };
        c.point(&wide, &view, true);
        let now = Instant::now();
        c.grab(Hand::Pan([-1e5, 0.]), now, true);
        assert!(c.hand.adds()[3] > 10., "slid far aside on wide list");
        // Computer list shrinks: fit shrinks to 8., even if target far is kept equal by height constraint.
        let narrow = Aim { fit: [8., 12.4], ..wide };
        assert!(c.point(&narrow, &view, false), "clamping hand must report change so stage wakes up");
        for _ in 0..2000 {
            if !c.step(1. / 60.) {
                break;
            }
        }
        assert!(c.hand.adds()[3] <= 8. * 0.6 + 1e-2, "clamped back into range: {:?}", c.hand.adds());
    }
}
