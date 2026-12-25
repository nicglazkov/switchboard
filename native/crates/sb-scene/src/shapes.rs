//! Shapes, made from numbers: outlines with rounded corners, slabs cut from them, and turned profiles. No model files.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};

use crate::math::{M4, V3, v3};

pub type P2 = [f32; 2];

/// Triangles with a normal at every corner.
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub verts: Vec<(V3, V3)>,
    pub index: Vec<u32>,
}

/// An outline that runs counterclockwise, and holes that run clockwise.
#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub outer: Vec<P2>,
    pub holes: Vec<Vec<P2>>,
}

fn area(p: &[P2]) -> f32 {
    (0..p.len()).map(|i| (p[i], p[(i + 1) % p.len()])).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f32>() / 2.
}

/// Drops points that sit on the one before.
fn tidy(mut p: Vec<P2>, ccw: bool) -> Vec<P2> {
    let same = |a: P2, b: P2| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1e-5;
    p.dedup_by(|a, b| same(*a, *b));
    while p.len() > 1 && same(p[0], p[p.len() - 1]) {
        p.pop();
    }
    if (area(&p) > 0.) != ccw {
        p.reverse();
    }
    p
}

impl Shape {
    pub fn new(p: Vec<P2>) -> Shape {
        Shape { outer: tidy(p, true), holes: vec![] }
    }

    pub fn hole(mut self, p: Vec<P2>) -> Shape {
        self.holes.push(tidy(p, false));
        self
    }
}

/// `n` points of a cubic curve after its start.
pub fn curve(out: &mut Vec<P2>, a: P2, b: P2, c: P2, d: P2, n: usize) {
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let u = 1. - t;
        let (k0, k1, k2, k3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
        out.push([0, 1].map(|i| k0 * a[i] + k1 * b[i] + k2 * c[i] + k3 * d[i]));
    }
}

pub fn arc(out: &mut Vec<P2>, x: f32, y: f32, r: f32, from: f32, to: f32, n: usize) {
    for i in 0..=n {
        let a = from + (to - from) * i as f32 / n as f32;
        out.push([x + a.cos() * r, y + a.sin() * r]);
    }
}

pub fn circle(x: f32, y: f32, r: f32) -> Vec<P2> {
    let mut p = vec![];
    arc(&mut p, x, y, r, 0., TAU, 28);
    p
}

/// A closed outline with each corner rounded by its own radius: [x, y, r].
pub fn outline(pts: &[[f32; 3]]) -> Shape {
    let n = pts.len();
    let mut out = vec![];
    for i in 0..n {
        let ([x, y, r], p, q) = (pts[i], pts[(i + n - 1) % n], pts[(i + 1) % n]);
        let (l1, l2) = ((p[0] - x).hypot(p[1] - y), (q[0] - x).hypot(q[1] - y));
        let (u, w) = ([(p[0] - x) / l1, (p[1] - y) / l1], [(q[0] - x) / l2, (q[1] - y) / l2]);
        let half = (u[0] * w[0] + u[1] * w[1]).clamp(-1., 1.).acos() / 2.;
        let t = (r / half.tan()).min(l1 * 0.49).min(l2 * 0.49);
        let at = |d: P2, k: f32| [x + d[0] * k, y + d[1] * k];
        out.push(at(u, t));
        if t > 1e-4 {
            let k = t * (1. - 0.5523);
            curve(&mut out, at(u, t), at(u, k), at(w, k), at(w, t), 8);
        }
    }
    Shape::new(out)
}

/// A rounded rectangle around x, y.
pub fn rect(w: f32, h: f32, r: f32, x: f32, y: f32) -> Shape {
    let (a, b) = (w / 2., h / 2.);
    outline(&[[x - a, y - b, r], [x + a, y - b, r], [x + a, y + b, r], [x - a, y + b, r]])
}

/// The outline moved `d` toward its inside. Corners stay corners.
fn inset(p: &[P2], d: f32) -> Vec<P2> {
    let n = p.len();
    let left = |a: P2, b: P2| {
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        [-(b[1] - a[1]) / l, (b[0] - a[0]) / l]
    };
    (0..n)
        .map(|i| {
            let (a, b) = (left(p[(i + n - 1) % n], p[i]), left(p[i], p[(i + 1) % n]));
            let m = [a[0] + b[0], a[1] + b[1]];
            let l = m[0].hypot(m[1]).max(1e-6);
            let m = [m[0] / l, m[1] / l];
            let k = d / (m[0] * a[0] + m[1] * a[1]).max(0.3);
            [p[i][0] + m[0] * k, p[i][1] + m[1] * k]
        })
        .collect()
}

/// Cuts a shape into triangles by clipping ears. The indices count the outer points first, then each hole's.
pub fn triangles(s: &Shape) -> Vec<[usize; 3]> {
    let all: Vec<P2> = s.outer.iter().chain(s.holes.iter().flatten()).copied().collect();
    let mut ring: Vec<usize> = (0..s.outer.len()).collect();
    let mut base = s.outer.len();
    for h in &s.holes {
        // A cut from the hole to the closest point of the outline makes them one line.
        let d = |a: usize, b: usize| (all[a][0] - all[b][0]).hypot(all[a][1] - all[b][1]);
        let mut best = (0, base, f32::MAX);
        for (k, &o) in ring.iter().enumerate() {
            for j in base..base + h.len() {
                if d(o, j) < best.2 {
                    best = (k, j, d(o, j));
                }
            }
        }
        let (at, j, _) = best;
        let round = (0..=h.len()).map(|i| base + (j - base + i) % h.len());
        let cut: Vec<usize> = round.chain([ring[at]]).collect();
        ring.splice(at + 1..at + 1, cut);
        base += h.len();
    }
    let turn = |a: P2, b: P2, c: P2| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut out = vec![];
    while ring.len() > 3 {
        let n = ring.len();
        let ear = |i: usize, strict: bool| {
            let (a, b, c) = (all[ring[(i + n - 1) % n]], all[ring[i]], all[ring[(i + 1) % n]]);
            if turn(a, b, c) <= if strict { 1e-9 } else { -1e-9 } {
                return false;
            }
            ring.iter().all(|&k| {
                let p = all[k];
                p == a || p == b || p == c || turn(a, b, p) < 0. || turn(b, c, p) < 0. || turn(c, a, p) < 0.
            })
        };
        let i = (0..n).find(|&i| ear(i, true)).or_else(|| (0..n).find(|&i| ear(i, false))).unwrap_or(0);
        out.push([ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]]);
        ring.remove(i);
    }
    if ring.len() == 3 {
        out.push([ring[0], ring[1], ring[2]]);
    }
    out
}

/// Joins loose triangles into a mesh. Faces that meet at less than `deg` share a normal, so curves look smooth and
/// edges stay crisp.
fn crease(soup: &[[V3; 3]], deg: f32) -> Mesh {
    let lim = deg.to_radians().cos();
    let key = |p: V3| [p.x, p.y, p.z].map(|v| (v * 2e4).round() as i32);
    let mut faces = vec![];
    let mut at: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for t in soup {
        let f = (t[1] - t[0]).cross(t[2] - t[0]);
        if f.len() < 1e-12 {
            continue;
        }
        for p in t {
            at.entry(key(*p)).or_default().push(faces.len());
        }
        faces.push((*t, f.unit(), f.len()));
    }
    let mut m = Mesh::default();
    let mut seen: HashMap<([i32; 3], [i32; 3]), u32> = HashMap::new();
    for (t, f, _) in &faces {
        for p in t {
            let mut n = V3::ZERO;
            for &o in &at[&key(*p)] {
                if faces[o].1.dot(*f) > lim {
                    n = n + faces[o].1 * faces[o].2;
                }
            }
            let n = if n.len() < 1e-12 { *f } else { n.unit() };
            let i = *seen.entry((key(*p), key(n))).or_insert_with(|| {
                m.verts.push((*p, n));
                m.verts.len() as u32 - 1
            });
            m.index.push(i);
        }
    }
    m
}

/// A slab from an outline in XY, `d` thick from z = 0 up, with a rounded edge.
pub fn slab(shape: &Shape, d: f32, bevel: f32, seg: usize) -> Mesh {
    let loops: Vec<&Vec<P2>> = std::iter::once(&shape.outer).chain(&shape.holes).collect();
    let mut levels = vec![];
    for k in 0..=seg {
        let (s, c) = (k as f32 / seg as f32 * FRAC_PI_2).sin_cos();
        levels.push((bevel * (1. - c), bevel * (1. - s)));
    }
    let top = d.max(bevel * 2. + 1e-4);
    levels.extend(levels.clone().iter().rev().map(|(z, i)| (top - z, *i)));
    let rings: Vec<Vec<Vec<V3>>> = levels
        .iter()
        .map(|(z, i)| loops.iter().map(|l| inset(l, *i).iter().map(|p| v3(p[0], p[1], *z)).collect()).collect())
        .collect();
    let mut soup = vec![];
    for w in rings.windows(2) {
        for (lo, hi) in w[0].iter().zip(&w[1]) {
            for i in 0..lo.len() {
                let j = (i + 1) % lo.len();
                soup.push([lo[i], lo[j], hi[j]]);
                soup.push([lo[i], hi[j], hi[i]]);
            }
        }
    }
    let flat = |r: &Vec<Vec<V3>>| r.iter().flatten().copied().collect::<Vec<V3>>();
    let (lo, hi) = (flat(&rings[0]), flat(&rings[rings.len() - 1]));
    for [a, b, c] in triangles(shape) {
        soup.push([lo[a], lo[c], lo[b]]);
        soup.push([hi[a], hi[b], hi[c]]);
    }
    crease(&soup, 32.)
}

/// A box around the middle, with rounded edges.
pub fn block(w: f32, h: f32, d: f32, r: f32, bevel: f32) -> Mesh {
    slab(&rect(w, h, r, 0., 0.), d, bevel, 3).moved(M4::move_to(v3(0., 0., -d / 2.)))
}

/// Turns a profile of [radius, height] around Y.
pub fn lathe(pts: &[P2], seg: usize) -> Mesh {
    let mut p = pts.to_vec();
    // Which way round the profile runs decides which side is out.
    if p.windows(2).map(|w| (w[0][0] + w[1][0]) * (w[1][1] - w[0][1])).sum::<f32>() < 0. {
        p.reverse();
    }
    let at = |q: P2, j: usize| {
        let (s, c) = ((j % seg) as f32 / seg as f32 * TAU).sin_cos();
        v3(q[0] * s, q[1], q[0] * c)
    };
    let mut soup = vec![];
    for w in p.windows(2) {
        for j in 0..seg {
            let (a, b, c, d) = (at(w[0], j), at(w[0], j + 1), at(w[1], j + 1), at(w[1], j));
            soup.push([a, b, c]);
            soup.push([a, c, d]);
        }
    }
    crease(&soup, 40.)
}

/// A flat shape that faces +Z.
pub fn flat(shape: &Shape) -> Mesh {
    let n = v3(0., 0., 1.);
    let verts = shape.outer.iter().chain(shape.holes.iter().flatten()).map(|p| (v3(p[0], p[1], 0.), n)).collect();
    Mesh { verts, index: triangles(shape).iter().flatten().map(|i| *i as u32).collect() }
}

pub fn ball(r: f32) -> Mesh {
    let n = 14;
    let p: Vec<P2> = (0..=n)
        .map(|i| {
            let a = -FRAC_PI_2 + i as f32 / n as f32 * FRAC_PI_2 * 2.;
            [if i == 0 || i == n { 0. } else { a.cos() * r }, a.sin() * r]
        })
        .collect();
    lathe(&p, 24)
}

/// Round, from the bottom to the top around Y, `h` long, with its ends closed.
pub fn tube(top: f32, bottom: f32, h: f32, seg: usize) -> Mesh {
    lathe(&[[0., -h / 2.], [bottom, -h / 2.], [top, h / 2.], [0., h / 2.]], seg)
}

/// A flat piece of cloth along +X. The shader puts the wave in it.
pub fn cloth(w: f32, h: f32) -> Mesh {
    let n = 36;
    let mut m = Mesh::default();
    for i in 0..=n {
        let x = i as f32 / n as f32 * w;
        m.verts.extend([-h / 2., h / 2.].map(|y| (v3(x, y, 0.), v3(0., 0., 1.))));
    }
    for i in 0..n {
        let a = i * 2;
        m.index.extend([a, a + 2, a + 3, a, a + 3, a + 1]);
    }
    m
}

/// A cone of light along +X, open at both ends, wide at the far one.
pub fn beam(near: f32, far: f32, from: f32, len: f32) -> Mesh {
    let n = 64;
    let mut m = Mesh::default();
    for i in 0..n {
        let (s, c) = (i as f32 / n as f32 * TAU).sin_cos();
        for (x, r) in [(from, near), (from + len, far)] {
            m.verts.push((v3(x, s * r, c * r), v3((near - far) / len, s, c).unit()));
        }
        let (a, b) = (i * 2, (i + 1) % n * 2);
        m.index.extend([a, a + 1, b, b, a + 1, b + 1]);
    }
    m
}

/// Several meshes as one, so they're drawn together.
pub fn merge(all: impl IntoIterator<Item = Mesh>) -> Mesh {
    let mut out = Mesh::default();
    for m in all {
        let base = out.verts.len() as u32;
        out.verts.extend(m.verts);
        out.index.extend(m.index.iter().map(|i| i + base));
    }
    out
}

impl Mesh {
    pub fn at(self, x: f32, y: f32, z: f32) -> Mesh {
        self.moved(M4::move_to(v3(x, y, z)))
    }

    /// The same mesh somewhere else. For moves and turns only, not for scales.
    pub fn moved(mut self, m: M4) -> Mesh {
        let zero = m.point(V3::ZERO);
        for (p, n) in &mut self.verts {
            (*p, *n) = (m.point(*p), m.point(*n) - zero);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(s: &Shape) -> f32 {
        let all: Vec<P2> = s.outer.iter().chain(s.holes.iter().flatten()).copied().collect();
        triangles(s).iter().map(|t| area(&t.map(|i| all[i]))).sum()
    }

    /// The signed volume: right only if the skin is closed and faces out.
    fn volume(m: &Mesh) -> f32 {
        let p = |i: u32| m.verts[i as usize].0;
        m.index.chunks(3).map(|t| p(t[0]).dot(p(t[1]).cross(p(t[2])))).sum::<f32>() / 6.
    }

    #[test]
    fn triangles_cover_the_shape_and_leave_the_hole_open() {
        let s = rect(2., 1., 0.1, 0., 0.);
        assert!((cover(&s) - area(&s.outer)).abs() < 1e-3);
        let hole = circle(0.4, 0., 0.2);
        let cut = area(&hole);
        let s = s.hole(hole);
        assert!((cover(&s) - (area(&s.outer) - cut)).abs() < 1e-3, "{}", cover(&s));
    }

    #[test]
    fn solids_are_closed_and_face_out() {
        assert!((volume(&block(1., 2., 0.5, 0.01, 0.004)) - 1.).abs() < 0.03);
        assert!((volume(&ball(1.)) - 4.19).abs() < 0.15);
        // The same tube, whichever way round its profile was written.
        let up = [[0., 0.], [1., 0.], [1., 2.], [0., 2.]];
        let down: Vec<P2> = up.iter().rev().copied().collect();
        for p in [&up[..], &down[..]] {
            assert!((volume(&lathe(p, 48)) - std::f32::consts::TAU).abs() < 0.1);
        }
        let ring = Shape::new(circle(0., 0., 0.5)).hole(circle(0., 0., 0.3));
        assert!(volume(&slab(&ring, 0.1, 0.01, 2)) > 0.03);
    }
}
