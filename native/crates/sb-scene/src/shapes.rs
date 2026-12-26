//! Shapes, made from numbers: outlines with rounded corners, slabs cut from them, and turned profiles. No model files.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};

use crate::math::{M4, V3, v3};

pub type P2 = [f32; 2];

/// Triangles with a normal at every corner, and what it's made of there: a number in the model's list of stuff, or 0 for
/// whatever the part is painted with.
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub verts: Vec<(V3, V3, u8)>,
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
    rounded(pts, 8)
}

/// The same with `steps` steps in each corner.
pub fn rounded(pts: &[[f32; 3]], steps: usize) -> Shape {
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
            curve(&mut out, at(u, t), at(u, k), at(w, k), at(w, t), steps);
        }
    }
    Shape::new(out)
}

/// A rounded rectangle around x, y.
pub fn rect(w: f32, h: f32, r: f32, x: f32, y: f32) -> Shape {
    let (a, b) = (w / 2., h / 2.);
    outline(&[[x - a, y - b, r], [x + a, y - b, r], [x + a, y + b, r], [x - a, y + b, r]])
}

/// A rounded rectangle around the middle, with `steps` steps in each corner.
pub fn plate(w: f32, h: f32, r: f32, steps: usize) -> Shape {
    let (a, b) = (w / 2., h / 2.);
    rounded(&[[-a, -b, r], [a, -b, r], [a, b, r], [-a, b, r]], steps)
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
pub fn crease(soup: &[[V3; 3]], deg: f32) -> Mesh {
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
                m.verts.push((*p, n, 0));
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

/// The same; parts of the profile that meet at less than `deg` share a normal, and so do the sides when there are enough.
pub fn turned(pts: &[P2], seg: usize, deg: f32) -> Mesh {
    let mut p = pts.to_vec();
    // Which way round the profile runs decides which side is out.
    if p.windows(2).map(|w| (w[0][0] + w[1][0]) * (w[1][1] - w[0][1])).sum::<f32>() < 0. {
        p.reverse();
    }
    p.dedup_by(|a, b| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1e-6);
    let lim = deg.to_radians().cos();
    // Which way each stretch faces, and how much it counts.
    let faces: Vec<(P2, f32)> = p
        .windows(2)
        .map(|w| {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let l = d[0].hypot(d[1]).max(1e-9);
            ([d[1] / l, -d[0] / l], l * (w[0][0] + w[1][0]))
        })
        .collect();
    let round = 360. / seg as f32 <= deg;
    let mut m = Mesh::default();
    // A ring of corners: with one normal for both sides of a corner, or one for each.
    let mut ring = |r: f32, y: f32, n: P2| {
        let first = m.verts.len() as u32;
        for j in 0..seg {
            let at = |k: f32| (k / seg as f32 * TAU).sin_cos();
            let sides = if round { &[0.][..] } else { &[-0.5, 0.5] };
            for side in sides {
                let ((s, c), (ns, nc)) = (at(j as f32), at(j as f32 + side));
                m.verts.push((v3(r * s, y, r * c), v3(n[0] * ns, n[1], n[0] * nc).unit(), 0));
            }
        }
        first
    };
    let mut last: Option<(u32, P2)> = None;
    let mut quads = vec![];
    for (i, (f, size)) in faces.iter().enumerate() {
        let near = |o: Option<&(P2, f32)>| match o {
            Some((n, l)) if n[0] * f[0] + n[1] * f[1] > lim => {
                let v = [f[0] * size + n[0] * l, f[1] * size + n[1] * l];
                let k = v[0].hypot(v[1]).max(1e-9);
                [v[0] / k, v[1] / k]
            }
            _ => *f,
        };
        let (na, nb) = (near(i.checked_sub(1).and_then(|i| faces.get(i))), near(faces.get(i + 1)));
        let a = match last {
            Some((at, n)) if n == na => at,
            _ => ring(p[i][0], p[i][1], na),
        };
        let b = ring(p[i + 1][0], p[i + 1][1], nb);
        last = Some((b, nb));
        quads.push((a, b, p[i][0] > 1e-6, p[i + 1][0] > 1e-6));
    }
    let n = seg as u32;
    for (a, b, lo, hi) in quads {
        for j in 0..n {
            let k = (j + 1) % n;
            // The corners of this side: its left ones face its own way too when the sides are flat.
            let (l, r) = if round { (j, k) } else { (j * 2 + 1, k * 2) };
            if lo {
                m.index.extend([a + l, a + r, b + r]);
            }
            if hi {
                m.index.extend([a + l, b + r, b + l]);
            }
        }
    }
    m
}

/// A flat shape that faces +Z.
pub fn flat(shape: &Shape) -> Mesh {
    let n = v3(0., 0., 1.);
    let verts = shape.outer.iter().chain(shape.holes.iter().flatten()).map(|p| (v3(p[0], p[1], 0.), n, 0)).collect();
    Mesh { verts, index: triangles(shape).iter().flatten().map(|i| *i as u32).collect() }
}

/// A cone of light along +X, open at both ends, wide at the far one.
pub fn beam(near: f32, far: f32, from: f32, len: f32) -> Mesh {
    let n = 64;
    let mut m = Mesh::default();
    for i in 0..n {
        let (s, c) = (i as f32 / n as f32 * TAU).sin_cos();
        for (x, r) in [(from, near), (from + len, far)] {
            m.verts.push((v3(x, s * r, c * r), v3((near - far) / len, s, c).unit(), 0));
        }
        let (a, b) = (i * 2, (i + 1) % n * 2);
        m.index.extend([a, a + 1, b, b, a + 1, b + 1]);
    }
    m
}

impl Mesh {
    pub fn at(self, x: f32, y: f32, z: f32) -> Mesh {
        self.moved(M4::move_to(v3(x, y, z)))
    }

    /// The same mesh moved, turned, stretched or mirrored.
    pub fn moved(mut self, m: M4) -> Mesh {
        let c = |i: usize| v3(m.0[i][0], m.0[i][1], m.0[i][2]);
        let (x, y, z) = (c(0), c(1), c(2));
        // A normal goes with the faces, not with the points.
        let (a, b, d) = (y.cross(z), z.cross(x), x.cross(y));
        let mirrored = x.dot(a) < 0.;
        for (p, n, _) in &mut self.verts {
            let to = (a * n.x + b * n.y + d * n.z).unit();
            (*p, *n) = (m.point(*p), if mirrored { -to } else { to });
        }
        if mirrored {
            self.index.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(1, 2));
        }
        self
    }

    pub fn turn_x(self, a: f32) -> Mesh {
        self.moved(M4::turn_x(a))
    }

    pub fn turn_y(self, a: f32) -> Mesh {
        self.moved(M4::turn_y(a))
    }

    pub fn turn_z(self, a: f32) -> Mesh {
        self.moved(M4::turn_z(a))
    }

    pub fn sized(self, x: f32, y: f32, z: f32) -> Mesh {
        self.moved(M4::scale(v3(x, y, z)))
    }

    /// All of it made of one stuff.
    pub fn of(mut self, stuff: u8) -> Mesh {
        self.verts.iter_mut().for_each(|v| v.2 = stuff);
        self
    }

    /// Adds another one.
    pub fn join(&mut self, m: Mesh) {
        let base = self.verts.len() as u32;
        self.verts.extend(m.verts);
        self.index.extend(m.index.iter().map(|i| i + base));
    }
}

/// A round bar around Y with its middle at zero, from `r` at the foot to `top`.
pub fn rod(r: f32, h: f32, n: usize, top: f32) -> Mesh {
    turned(&[[0., -h / 2.], [r, -h / 2.], [top, h / 2.], [0., h / 2.]], n, 75.)
}

/// The part of a ball from its top down to the angle `to`, with `n` sides and `rows` rows.
pub fn dome(n: usize, rows: usize, to: f32) -> Mesh {
    let at = |i: usize| {
        let (s, c) = (i as f32 / rows as f32 * to).sin_cos();
        [if i == 0 || s < 1e-6 { 0. } else { s }, c]
    };
    turned(&(0..=rows).rev().map(at).collect::<Vec<_>>(), n, 180.)
}

/// A ring that lies flat, `t` thick.
pub fn hoop(r: f32, t: f32, n: usize, sides: usize) -> Mesh {
    let mut m = Mesh::default();
    for i in 0..n {
        let (s, c) = (i as f32 / n as f32 * TAU).sin_cos();
        for j in 0..sides {
            let (u, v) = (j as f32 / sides as f32 * TAU).sin_cos();
            m.verts.push((v3(s * (r + v * t), u * t, c * (r + v * t)), v3(s * v, u, c * v), 0));
        }
    }
    mesh_rows(&mut m, n, sides, true);
    m
}

/// Joins `n` rounds of `sides` corners each.
fn mesh_rows(m: &mut Mesh, n: usize, sides: usize, closed: bool) {
    let at = |i: usize, j: usize| (i % n * sides + j % sides) as u32;
    for i in 0..if closed { n } else { n - 1 } {
        for j in 0..sides {
            let (a, b, c, d) = (at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j));
            m.index.extend([a, d, c, a, c, b]);
        }
    }
}

/// A round skin over a line of points, open at its ends.
pub fn pipe(line: &[V3], r: f32, sides: usize) -> Mesh {
    let n = line.len();
    let mut m = Mesh::default();
    let mut side = v3(0.3, 0.2, 1.);
    for (i, p) in line.iter().enumerate() {
        let along = (line[(i + 1).min(n - 1)] - line[i.saturating_sub(1)]).unit();
        side = side - along * side.dot(along);
        if side.len() < 1e-3 {
            side = v3(along.y, along.z, along.x);
            side = side - along * side.dot(along);
        }
        side = side.unit();
        let other = along.cross(side);
        for j in 0..sides {
            let (s, c) = (j as f32 / sides as f32 * TAU).sin_cos();
            let out = side * c + other * s;
            m.verts.push((*p + out * r, out, 0));
        }
    }
    let first = m.index.len();
    mesh_rows(&mut m, n, sides, false);
    // `side`, `other` and the way along turn the other way round than a hoop's.
    m.index[first..].as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(1, 2));
    m
}

/// A round bar from one place to another.
pub fn strut(a: V3, b: V3, r: f32, sides: usize) -> Mesh {
    let along = b - a;
    let y = along.unit();
    let side = if y.y.abs() < 0.9 { v3(0., 1., 0.) } else { v3(1., 0., 0.) };
    let x = side.cross(y).unit();
    rod(r, along.len(), sides, r).moved(M4::cols(x, y, x.cross(y), (a + b) * 0.5))
}

/// A path through corners [x, y, z, r], each rounded by its radius, as points about `step` apart.
pub fn bend(pts: &[[f32; 4]], step: f32) -> Vec<V3> {
    let at = |i: usize| v3(pts[i][0], pts[i][1], pts[i][2]);
    let n = pts.len();
    let mut out = vec![at(0)];
    for (i, corner) in pts.iter().enumerate().take(n - 1).skip(1) {
        let (a, b) = (at(i - 1) - at(i), at(i + 1) - at(i));
        let (la, lb) = (a.len(), b.len());
        let (a, b) = (a.unit(), b.unit());
        let half = a.dot(b).clamp(-1., 1.).acos() / 2.;
        let t = (corner[3] / half.tan()).min(la * 0.49).min(lb * 0.49);
        if half > 1.56 || t < 1e-3 {
            out.push(at(i));
            continue;
        }
        let k = t * (1. - 0.5523);
        let c = [at(i) + a * t, at(i) + a * k, at(i) + b * k, at(i) + b * t];
        for j in 0..=10 {
            let t = j as f32 / 10.;
            let u = 1. - t;
            out.push(c[0] * (u * u * u) + c[1] * (3. * u * u * t) + c[2] * (3. * u * t * t) + c[3] * (t * t * t));
        }
    }
    out.push(at(n - 1));
    let len: f32 = out.windows(2).map(|w| (w[1] - w[0]).len()).sum();
    let many = ((len / step).round() as usize + 1).max(2);
    spread(&out, many)
}

/// The same line as `n` points an equal distance apart.
pub fn spread(p: &[V3], n: usize) -> Vec<V3> {
    let mut d = vec![0.];
    for w in p.windows(2) {
        d.push(d[d.len() - 1] + (w[1] - w[0]).len());
    }
    let len = d[d.len() - 1];
    let mut j = 0;
    let at = |i: usize| {
        let s = len * i as f32 / (n - 1) as f32;
        while j + 2 < d.len() && d[j + 1] < s {
            j += 1;
        }
        let w = d[j + 1] - d[j];
        p[j] + (p[j + 1] - p[j]) * if w > 0. { ((s - d[j]) / w).min(1.) } else { 0. }
    };
    (0..n).map(at).collect()
}

/// A smooth line through points, as `n` points.
pub fn through(p: &[V3], n: usize) -> Vec<V3> {
    let last = p.len() - 1;
    let fine: Vec<V3> = (0..=n * 2)
        .map(|i| {
            let t = i as f32 / (n * 2) as f32 * last as f32;
            let k = (t as usize).min(last - 1);
            let t = t - k as f32;
            let (b, c) = (p[k], p[k + 1]);
            let a = if k > 0 { p[k - 1] } else { b * 2. - c };
            let d = if k + 2 <= last { p[k + 2] } else { c * 2. - b };
            let (u, v) = ((c - a) * 0.5, (d - b) * 0.5);
            let (t2, t3) = (t * t, t * t * t);
            b * (2. * t3 - 3. * t2 + 1.) + u * (t3 - 2. * t2 + t) + c * (3. * t2 - 2. * t3) + v * (t3 - t2)
        })
        .collect();
    spread(&fine, n)
}

/// A bar with round ends along Y.
pub fn capsule(r: f32, len: f32, rows: usize, sides: usize) -> Mesh {
    let end = |i: usize| (i as f32 / rows as f32 * FRAC_PI_2).sin_cos();
    let low = (0..=rows).map(end).map(|(s, c)| [s * r, -len / 2. - c * r]);
    let high = (0..=rows).rev().map(end).map(|(s, c)| [s * r, len / 2. + c * r]);
    turned(&low.chain(high).map(|p| [if p[0] < 1e-6 { 0. } else { p[0] }, p[1]]).collect::<Vec<_>>(), sides, 180.)
}

/// Small repeatable noise, the same as the preview's.
pub fn noise(x: f32, y: f32) -> f32 {
    let hash = |x: f64, y: f64| {
        let low = |v: f64| v as i64 as i32;
        let h = low(x * 374_761_393. + y * 668_265_263.);
        let h = low((h ^ (h as u32 >> 13) as i32) as f64 * 1_274_126_177.);
        ((h ^ (h as u32 >> 16) as i32) as u32) as f32 / u32::MAX as f32
    };
    let (xi, yi) = (x.floor(), y.floor());
    let (f, g) = (x - xi, y - yi);
    let (u, v) = (f * f * (3. - 2. * f), g * g * (3. - 2. * g));
    let at = |i: f32, j: f32| hash((xi + i) as f64, (yi + j) as f64);
    let (a, b, c, d) = (at(0., 0.), at(1., 0.), at(0., 1.), at(1., 1.));
    a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v
}

/// A boulder: a ball pushed in and out, with flat faces where it broke.
pub fn rock(seed: f32) -> Mesh {
    let t = (1. + 5f32.sqrt()) / 2.;
    let p = [
        [-1., t, 0.],
        [1., t, 0.],
        [-1., -t, 0.],
        [1., -t, 0.],
        [0., -1., t],
        [0., 1., t],
        [0., -1., -t],
        [0., 1., -t],
        [t, 0., -1.],
        [t, 0., 1.],
        [-t, 0., -1.],
        [-t, 0., 1.],
    ];
    #[rustfmt::skip]
    let faces = [
        [0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
        [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1],
    ];
    let push = |v: V3| {
        let v = v.unit();
        let n = noise(v.x * 1.6 + seed * 7.1 + 20., v.y * 1.6 + v.z * 1.3 + 30. + seed) * 0.55
            + noise(v.x * 4. + seed + 40., v.z * 4. + v.y * 3. + 50.) * 0.16;
        let v = v * (0.72 + n);
        v3(v.x, v.y * 0.72, v.z)
    };
    let mut soup = vec![];
    const N: usize = 3;
    for f in faces {
        let [a, b, c] = f.map(|i: usize| v3(p[i][0], p[i][1], p[i][2]));
        let at = |i: usize, j: usize| push(a + (b - a) * (i as f32 / N as f32) + (c - a) * (j as f32 / N as f32));
        for i in 0..N {
            for j in 0..N - i {
                soup.push([at(i, j), at(i + 1, j), at(i, j + 1)]);
                if i + j + 1 < N {
                    soup.push([at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
                }
            }
        }
    }
    crease(&soup, 24.)
}

/// Cuts a flat shape into strips along X (and Y, with `both`), `step` wide, so that it can bend.
pub fn strips(shape: &Shape, step: f32, both: bool) -> Vec<[P2; 3]> {
    let all: Vec<P2> = shape.outer.iter().chain(shape.holes.iter().flatten()).copied().collect();
    let mut polys: Vec<Vec<P2>> = triangles(shape).iter().map(|t| t.map(|i| all[i]).to_vec()).collect();
    let cut = |poly: &[P2], ax: usize, v: f32, keep: f32| {
        let mut out = vec![];
        for (i, a) in poly.iter().enumerate() {
            let b = poly[(i + 1) % poly.len()];
            let (ia, ib) = (keep * (a[ax] - v) >= 0., keep * (b[ax] - v) >= 0.);
            if ia {
                out.push(*a);
            }
            if ia != ib {
                let t = (v - a[ax]) / (b[ax] - a[ax]);
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            }
        }
        out
    };
    for ax in 0..if both { 2 } else { 1 } {
        let mut next = vec![];
        for poly in &polys {
            let (lo, hi) = poly.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[ax]), h.max(p[ax])));
            let (lo, hi) = ((lo / step + 1e-4).floor() as i32, (hi / step - 1e-4).ceil() as i32);
            for k in lo..hi {
                let q = cut(&cut(poly, ax, k as f32 * step, 1.), ax, (k + 1) as f32 * step, -1.);
                if q.len() > 2 {
                    next.push(q);
                }
            }
        }
        polys = next;
    }
    polys.iter().flat_map(|q| (1..q.len() - 1).map(|i| [q[0], q[i], q[i + 1]]).collect::<Vec<_>>()).collect()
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
        assert!((volume(&slab(&rect(1., 2., 0.01, 0., 0.), 0.5, 0.004, 1)) - 1.).abs() < 0.03);
        // The same tube, whichever way round its profile was written.
        let up = [[0., 0.], [1., 0.], [1., 2.], [0., 2.]];
        let down: Vec<P2> = up.iter().rev().copied().collect();
        for p in [&up[..], &down[..]] {
            assert!((volume(&turned(p, 48, 40.)) - std::f32::consts::TAU).abs() < 0.1);
        }
        let ring = Shape::new(circle(0., 0., 0.5)).hole(circle(0., 0., 0.3));
        assert!(volume(&slab(&ring, 0.1, 0.01, 2)) > 0.03);
    }
}
