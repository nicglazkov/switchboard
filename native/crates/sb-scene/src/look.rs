//! How it's lit: every number that changes the look and not the shapes. Matched to the preview (design-lab/setup).

use crate::math::{V3, hex, v3};
use crate::scene::Optics;

#[derive(Debug, Clone, Copy)]
pub struct Light {
    /// Which way it is from the middle of the scene, and how far.
    pub dir: V3,
    pub far: f32,
    /// How wide it is. Wider makes softer shadows. The sun's comes from the scene's `Optics`.
    pub wide: f32,
    /// The width of its shadow picture.
    pub map: u32,
}

pub const SUN: Light = Light { dir: v3(-0.55, 0.6, 0.55), far: 15., wide: 0.5, map: 2048 };
pub const SKY: Light = Light { dir: v3(0.1, 0.9, 0.42), far: 14., wide: 9.5, map: 1024 };
/// What the lights look at.
pub const LIT_AT: V3 = v3(0., 0.6, 0.);

/// For the harbor in setup, which is close.
pub const NEAR: Optics =
    Optics { haze: [12., 64.], lens: 0.0011, reach: 10., soft: 0.5, cone: [0.98801, 0.99973], edge: 1., dazzle: 1e6 };
/// For the live one, which is seen from further away.
pub const FAR: Optics =
    Optics { haze: [16., 60.], lens: 0.0008, reach: 19., soft: 0.4, cone: [0.98163, 0.99981], edge: 8., dazzle: 0.6 };
/// How far the camera sees behind what it looks at: past all haze.
pub const DEEP: f32 = 69.;
pub const EXPOSURE: f32 = 1.;
pub const VIGNETTE: f32 = 0.1;
/// How far apart the samples of a soft shadow edge are, in steps of the sun's and the sky's shadow pictures.
pub const EDGE: [f32; 2] = [3., 7.];

struct Pane {
    w: f32,
    h: f32,
    at: V3,
    light: f32,
    color: u32,
}

const WALL: u32 = 0xaab6c6;
const FLOOR: u32 = 0xc9ced6;
const PANES: [Pane; 4] = [
    Pane { w: 9., h: 9., at: v3(-9., 7., 5.), light: 5.5, color: 0xfffaf0 },
    Pane { w: 7., h: 3., at: v3(3., 12., 2.), light: 3., color: 0xffffff },
    Pane { w: 2.2, h: 9., at: v3(11., 4., 3.), light: 1.7, color: 0xdfeaff },
    Pane { w: 12., h: 1.2, at: v3(0., 3.4, 13.), light: 1.1, color: 0xffffff },
];

/// The room that everything reflects: soft boxes of light in a plain shell. Seen from the middle, looking along `d`.
struct Room {
    wall: V3,
    floor: V3,
    /// Middle, across, up, facing (each divided by its half size), color.
    panes: Vec<(V3, V3, V3, V3, V3)>,
}

impl Room {
    fn new() -> Room {
        let c = |h: u32| {
            let [r, g, b] = hex(h);
            v3(r, g, b)
        };
        let panes = PANES
            .iter()
            .map(|p| {
                let z = (v3(0., 0.8, 0.) - p.at).unit();
                let x = v3(0., 1., 0.).cross(z).unit();
                let y = z.cross(x);
                (p.at, x * (2. / p.w), y * (2. / p.h), z, c(p.color) * p.light)
            })
            .collect();
        Room { wall: c(WALL), floor: c(FLOOR), panes }
    }

    fn see(&self, d: V3) -> V3 {
        let mut near = f32::MAX;
        let t = ((d.y + 0.25) / 0.55).clamp(0., 1.);
        let t = t * t * (3. - 2. * t);
        let mut out = self.floor + (self.wall - self.floor) * t;
        for (at, x, y, z, color) in &self.panes {
            let k = at.dot(*z) / d.dot(*z);
            let p = d * k - *at;
            if k > 0. && k < near && p.dot(*x).abs() < 1. && p.dot(*y).abs() < 1. {
                (near, out) = (k, *color);
            }
        }
        out
    }
}

/// The room, blurred ahead of time.
pub struct Reflections {
    /// Light arriving from every side, for matte surfaces: nine numbers for each color.
    pub around: [[f32; 4]; 9],
    /// Squares of `SIDE` by `SIDE`, one under the other: how the room looks in a surface of each roughness.
    pub table: Vec<[f32; 4]>,
}

pub const SIDE: usize = 32;
pub const ROUGH: [f32; 6] = [0., 0.15, 0.3, 0.5, 0.75, 1.];

/// A direction from a spot in the square (an octahedron folded open).
fn unfold(u: f32, v: f32) -> V3 {
    let (x, y) = (u * 2. - 1., v * 2. - 1.);
    let z = 1. - x.abs() - y.abs();
    let t = (-z).max(0.);
    v3(x - t.copysign(x), y - t.copysign(y), z).unit()
}

pub fn reflections() -> Reflections {
    let room = Room::new();
    let mut around = [V3::ZERO; 9];
    let n = 6000;
    for i in 0..n {
        let y = 1. - 2. * (i as f32 + 0.5) / n as f32;
        let (r, a) = ((1. - y * y).sqrt(), i as f32 * 2.399_963);
        let d = v3(a.cos() * r, y, a.sin() * r);
        let c = room.see(d) * (4. * std::f32::consts::PI / n as f32);
        for (o, (b, _)) in around.iter_mut().zip(basis(d)) {
            *o = *o + c * b;
        }
    }
    let k = basis(V3::ZERO).map(|(_, k)| k);
    let around = std::array::from_fn(|i| {
        let [r, g, b] = (around[i] * k[i]).arr();
        [r, g, b, 0.]
    });
    let mut table = Vec::with_capacity(SIDE * SIDE * ROUGH.len());
    for rough in ROUGH {
        // Where a rough surface scatters a ray, around +Z.
        let tries = if rough == 0. { 16 } else { 256 };
        let a2 = (rough * rough).max(0.0004).powi(2);
        let spread: Vec<V3> = (0..tries)
            .map(|i| {
                let (u, a) = ((i as f32 + 0.5) / tries as f32, i as f32 * 2.399_963);
                let c = ((1. - u) / (1. + (a2 - 1.) * u)).sqrt();
                let s = (1. - c * c).sqrt();
                let h = v3(a.cos() * s, a.sin() * s, c);
                h * (2. * h.z) - v3(0., 0., 1.)
            })
            .filter(|l| l.z > 0.)
            .collect();
        for y in 0..SIDE {
            for x in 0..SIDE {
                let d = unfold((x as f32 + 0.5) / SIDE as f32, (y as f32 + 0.5) / SIDE as f32);
                let side = if d.y.abs() < 0.9 { v3(0., 1., 0.) } else { v3(1., 0., 0.) };
                let tx = side.cross(d).unit();
                let ty = d.cross(tx);
                let mut sum = V3::ZERO;
                let mut all = 0.;
                for l in &spread {
                    sum = sum + room.see(tx * l.x + ty * l.y + d * l.z) * l.z;
                    all += l.z;
                }
                let [r, g, b] = (sum * (1. / all)).arr();
                table.push([r, g, b, 1.]);
            }
        }
    }
    Reflections { around, table }
}

/// The nine smooth patterns on a sphere, and how much of each a matte surface keeps.
fn basis(d: V3) -> [(f32, f32); 9] {
    let (c1, c2) = (0.488_603 * 2. / 3., 1.092_548 / 4.);
    [
        (0.282_095, 0.282_095),
        (0.488_603 * d.y, c1),
        (0.488_603 * d.z, c1),
        (0.488_603 * d.x, c1),
        (1.092_548 * d.x * d.y, c2),
        (1.092_548 * d.y * d.z, c2),
        (0.315_392 * (3. * d.z * d.z - 1.), 0.315_392 / 4.),
        (1.092_548 * d.x * d.z, c2),
        (0.546_274 * (d.x * d.x - d.y * d.y), 0.546_274 / 4.),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blurred_room_is_as_bright_as_the_room() {
        let r = reflections();
        assert_eq!(r.table.len(), SIDE * SIDE * ROUGH.len());
        assert!(r.table.iter().flatten().all(|v| v.is_finite() && *v >= 0.));
        // Matte light from the side of the big window is brighter than from the other side.
        let at = |d: V3| {
            let p = [1., d.y, d.z, d.x, d.x * d.y, d.y * d.z, 3. * d.z * d.z - 1., d.x * d.z, d.x * d.x - d.y * d.y];
            r.around.iter().zip(p).map(|(c, p)| c[0] * p).sum::<f32>()
        };
        let (sun, away) = (at(v3(-0.6, 0.6, 0.4).unit()), at(v3(0.6, -0.6, -0.4).unit()));
        assert!(sun > away * 1.5 && away > 0.2 && sun < 5., "{sun} {away}");
    }
}
