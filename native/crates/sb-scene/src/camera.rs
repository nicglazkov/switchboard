//! Where the picture is seen from. Six springs, so the camera can be sent somewhere else in the middle of a move.

use crate::look;
use crate::math::{M4, V3, v3};
use crate::spring::Spring;
use crate::state::{Link, Setup, Step, View};

const FOV: f32 = 24.;
const NEAR: f32 = 0.5;

struct Aim {
    look: [f32; 3],
    /// Around and up, in radians.
    az: f32,
    el: f32,
    /// How much of the scene has to fit, across and up.
    fit: [f32; 2],
}

fn aim(s: &Setup, small: bool) -> Aim {
    let a = |look, az, el, fit| Aim { look, az, el, fit };
    let hosted = s.host == Link::On;
    match s.step {
        Step::Install => a([-2.3, 1.85, 0.], -0.2, 0.2, [5.6, 5.]),
        Step::Open => a([0.3, 1.68, 0.], -0.2, 0.2, [9., 5.6]),
        Step::Home if s.code.is_some() || hosted => a([-5., 1.6, -1.2], 0.08, 0.28, [12.4, 5.7]),
        Step::Home => a([if small { -1.2 } else { 0.2 }, 1.76, 0.], -0.14, 0.2, [6., 5.5]),
        Step::Options(_) => a([-0.1, 1.62, 0.1], 0., 0.19, [10., 4.5]),
        Step::Account => a([-1.45, 0.95, 0.7], -0.06, 0.24, [5.4, 2.9]),
        Step::Phone => a([0.4, 1.6, 0.5], -0.1, 0.28, [8., 5.7]),
        Step::Computers => a([1.1, 1.62, -0.3], 0.06, 0.28, [9., 5.75]),
        Step::Chat => a([-0.2, 1.95, 0.3], -0.1, 0.2, [7., 5.6]),
        Step::Done if hosted && s.added != Link::On => a([-5., 1.6, -1.2], 0.08, 0.3, [13., 6.]),
        Step::Done => a([1.5, 1.6, -0.3], 0.04, 0.27, [if small { 9.6 } else { 11. }, 5.9]),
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
}

pub struct Camera {
    /// Look x, y, z, around, up, distance, and the middle of the picture. That one is in heights of the window, so
    /// that every number here is about as fine as the others.
    s: [Spring; 8],
    size: [f32; 2],
}

impl Default for Camera {
    fn default() -> Self {
        Camera { s: [Spring::new(0., 13., 1.); 8], size: [0.; 2] }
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

impl Camera {
    /// True if it looks somewhere else than it was going to.
    pub fn aim(&mut self, setup: &Setup, view: &View, now: bool) -> bool {
        let a = aim(setup, view.small());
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
        new || [ow, oh] != self.size
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.s.iter_mut().fold(false, |b, s| s.step(dt) | b)
    }

    pub fn rest(&mut self) {
        self.s.iter_mut().for_each(Spring::rest);
    }

    /// `lens` moves the eye a little sideways while it keeps looking at the same spot, for a soft background; `shift`
    /// moves the picture by parts of a pixel (as a part of the window), for clean edges.
    pub fn shot(&self, lens: [f32; 2], shift: [f32; 2]) -> Shot {
        let v = self.s.map(|s| s.v);
        let aspect = self.size[0] / self.size[1];
        let mid = [v[6] / aspect, v[7]];
        let at = v3(v[0], v[1], v[2]);
        let (sa, ca) = v[3].sin_cos();
        let (se, ce) = v[4].sin_cos();
        let mut eye = at + v3(sa * ce, se, ca * ce) * v[5];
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
        let proj = M4::frustum(l, l + w, t - h, t, NEAR, v[5] + look::HAZE[1] + 5.);
        Shot { eye, proj_view: proj * M4::look(eye, at), right, up, far: v[5], mid }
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
}
