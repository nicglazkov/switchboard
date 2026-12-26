//! The little vector math the scene needs. Matrices are column-major and work on column vectors.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub const ZERO: V3 = v3(0., 0., 0.);

    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: V3) -> V3 {
        v3(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }

    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// Length 1; a zero vector stays zero.
    pub fn unit(self) -> V3 {
        let l = self.len();
        if l > 0. { self * (1. / l) } else { self }
    }

    pub fn lerp(self, to: V3, t: f32) -> V3 {
        self + (to - self) * t
    }

    pub fn arr(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

impl From<[f32; 3]> for V3 {
    fn from([x, y, z]: [f32; 3]) -> V3 {
        v3(x, y, z)
    }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Mul<f32> for V3 {
    type Output = V3;
    fn mul(self, k: f32) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
}

impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        self * -1.
    }
}

/// Column-major 4 by 4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M4(pub [[f32; 4]; 4]);

impl M4 {
    pub const ONE: M4 = M4([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]]);

    pub fn cols(x: V3, y: V3, z: V3, at: V3) -> M4 {
        M4([[x.x, x.y, x.z, 0.], [y.x, y.y, y.z, 0.], [z.x, z.y, z.z, 0.], [at.x, at.y, at.z, 1.]])
    }

    pub fn move_to(at: V3) -> M4 {
        M4::cols(v3(1., 0., 0.), v3(0., 1., 0.), v3(0., 0., 1.), at)
    }

    pub fn scale(s: V3) -> M4 {
        M4::cols(v3(s.x, 0., 0.), v3(0., s.y, 0.), v3(0., 0., s.z), V3::ZERO)
    }

    pub fn turn_x(a: f32) -> M4 {
        let (s, c) = a.sin_cos();
        M4::cols(v3(1., 0., 0.), v3(0., c, s), v3(0., -s, c), V3::ZERO)
    }

    pub fn turn_y(a: f32) -> M4 {
        let (s, c) = a.sin_cos();
        M4::cols(v3(c, 0., -s), v3(0., 1., 0.), v3(s, 0., c), V3::ZERO)
    }

    pub fn turn_z(a: f32) -> M4 {
        let (s, c) = a.sin_cos();
        M4::cols(v3(c, s, 0.), v3(-s, c, 0.), v3(0., 0., 1.), V3::ZERO)
    }

    /// The view of something at `eye` that looks at `at`, with +Y up.
    pub fn look(eye: V3, at: V3) -> M4 {
        let z = (eye - at).unit();
        let x = v3(0., 1., 0.).cross(z).unit();
        let y = z.cross(x);
        M4([[x.x, y.x, z.x, 0.], [x.y, y.y, z.y, 0.], [x.z, y.z, z.z, 0.], [-x.dot(eye), -y.dot(eye), -z.dot(eye), 1.]])
    }

    /// A perspective window with depth 0 (near) to 1 (far); the edges are given on the near plane.
    pub fn frustum(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> M4 {
        M4([
            [2. * n / (r - l), 0., 0., 0.],
            [0., 2. * n / (t - b), 0., 0.],
            [(r + l) / (r - l), (t + b) / (t - b), f / (n - f), -1.],
            [0., 0., n * f / (n - f), 0.],
        ])
    }

    /// A square box of half width `r`, depth 0 to 1.
    pub fn ortho(r: f32, n: f32, f: f32) -> M4 {
        M4([[1. / r, 0., 0., 0.], [0., 1. / r, 0., 0.], [0., 0., 1. / (n - f), 0.], [0., 0., n / (n - f), 1.]])
    }

    /// How much it stretches things at most.
    pub fn most(&self) -> f32 {
        self.0[..3].iter().map(|c| c[0].hypot(c[1]).hypot(c[2])).fold(0., f32::max)
    }

    pub fn point(&self, p: V3) -> V3 {
        let m = &self.0;
        v3(
            m[0][0] * p.x + m[1][0] * p.y + m[2][0] * p.z + m[3][0],
            m[0][1] * p.x + m[1][1] * p.y + m[2][1] * p.z + m[3][1],
            m[0][2] * p.x + m[1][2] * p.y + m[2][2] * p.z + m[3][2],
        )
    }
}

impl Mul for M4 {
    type Output = M4;
    fn mul(self, o: M4) -> M4 {
        let mut out = [[0.; 4]; 4];
        for (c, col) in out.iter_mut().enumerate() {
            for (r, v) in col.iter_mut().enumerate() {
                *v = (0..4).map(|k| self.0[k][r] * o.0[c][k]).sum();
            }
        }
        M4(out)
    }
}

/// 0xRRGGBB as linear light.
pub fn hex(c: u32) -> [f32; 3] {
    let f = |v: u32| {
        let s = (v & 255) as f32 / 255.;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    [f(c >> 16), f(c >> 8), f(c)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: V3, b: V3) -> bool {
        (a - b).len() < 1e-4
    }

    #[test]
    fn turns_go_the_right_way_and_multiply_in_order() {
        let up = std::f32::consts::FRAC_PI_2;
        assert!(near(M4::turn_y(up).point(v3(0., 0., 1.)), v3(1., 0., 0.)));
        assert!(near(M4::turn_x(up).point(v3(0., 1., 0.)), v3(0., 0., 1.)));
        assert!(near(M4::turn_z(up).point(v3(1., 0., 0.)), v3(0., 1., 0.)));
        let m = M4::move_to(v3(1., 2., 3.)) * M4::scale(v3(2., 2., 2.));
        assert!(near(m.point(v3(1., 0., 0.)), v3(3., 2., 3.)));
    }

    #[test]
    fn the_view_looks_down_its_own_minus_z() {
        let m = M4::look(v3(0., 0., 5.), V3::ZERO);
        assert!(near(m.point(V3::ZERO), v3(0., 0., -5.)));
        assert!(near(m.point(v3(1., 1., 0.)), v3(1., 1., -5.)));
    }
}
