//! The ten signal flags, one for each optional setting. On: hoisted, open to the wind and lit by a lamp at its foot. Off:
//! rolled round its pole and tied, low down. Each cloth has its own pattern, and a cream round with the setting's sign.
//!
//! The cloth is kept flat and the graphics chip folds it (`Kind::Cloth`), so it costs nothing to let it wave.

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::math::{V3, hex, v3};
use crate::parts::{Batch, Stuff::*, ball, bar, boxed, ring, tube};
use crate::shapes::{Mesh, P2, Shape, arc, outline, rod, spread, strips, turned};
use crate::signs::{Ink, sign_shapes};
use crate::state::Sign;

pub const LONG: f32 = 1.62;
/// Half as high as the cloth is.
pub const HALF: f32 = 0.52;
/// How high the pole is, and how much bigger than its drawing the cloth is.
pub const POLE: f32 = 3.05;
pub const BIG: f32 = 1.35;
/// The round with the sign: where, how wide, and how big the sign is in it.
const MID: f32 = 0.8;
const ROUND: f32 = 0.385;
const SIGN: f32 = 0.5;

const COBALT: u32 = 0x123fae;
const ENAMEL: u32 = 0x6f9fe0;
const NAVY: u32 = 0x0f2a66;
const CREAM: u32 = 0xf6f1e4;
const AMBER: u32 = 0xf0a43c;
const THREAD: u32 = 0xfbf4df;

fn poly(p: &[P2]) -> Shape {
    outline(&p.iter().map(|p| [p[0], p[1], 0.]).collect::<Vec<_>>())
}

fn disc(r: f32) -> Shape {
    let mut p = vec![];
    arc(&mut p, MID, 0., r, 0., TAU, 48);
    p.pop();
    Shape::new(p)
}

/// The cloth's shape, its color, the pieces sewn on it and the color of the ring.
type Design = (Shape, u32, Vec<(Shape, u32)>, u32);

fn design(sign: Sign) -> Design {
    let (w, h) = (LONG, HALF);
    let whole = || poly(&[[0., -h], [w, -h], [w, h], [0., h]]);
    let tail = |d: f32| poly(&[[0., -h], [w, -h], [w - d, 0.], [w, h], [0., h]]);
    let piece = |x0: f32, y0: f32, x1: f32, y1: f32| poly(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
    match sign {
        Sign::Talk => (whole(), COBALT, vec![(piece(0., -h, 0.3, h), ENAMEL)], AMBER),
        Sign::Tag => (whole(), ENAMEL, vec![(piece(0., 0.3, w, h), NAVY), (piece(0., -h, w, -0.3), NAVY)], CREAM),
        Sign::Signpost => {
            let arrow = poly(&[[0., -0.09], [1.36, -0.09], [w - 0.34, 0.], [1.36, 0.09], [0., 0.09]]);
            (tail(0.34), NAVY, vec![(arrow, ENAMEL)], AMBER)
        }
        Sign::Moon => (whole(), NAVY, vec![(poly(&[[0., -h], [w, -h], [w, h]]), COBALT)], ENAMEL),
        Sign::Team => {
            let m = w / 2.;
            (whole(), CREAM, vec![(piece(0., 0., m, h), COBALT), (piece(m, -h, w, 0.), COBALT)], NAVY)
        }
        Sign::Compass => (tail(0.3), ENAMEL, vec![(poly(&[[0., -h], [0.62, 0.], [0., h]]), NAVY)], CREAM),
        Sign::Stack => {
            let (a, b) = (h * 0.725, h * 0.672);
            let band = poly(&[[1.18, -a], [1.4, -b], [1.4, b], [1.18, a]]);
            (poly(&[[0., -h], [w, -h * 0.62], [w, h * 0.62], [0., h]]), COBALT, vec![(band, CREAM)], ENAMEL)
        }
        Sign::Rings => (whole(), COBALT, vec![(piece(w / 2., -h, w, h), ENAMEL)], CREAM),
        Sign::Bell => {
            let up = [[0., -h], [0.17, -h], [w, h - 0.1], [w, h], [w - 0.17, h], [0., -h + 0.1]];
            let mut down = up.map(|[x, y]| [x, -y]);
            down.reverse();
            (whole(), NAVY, vec![(poly(&up), ENAMEL), (poly(&down), ENAMEL)], AMBER)
        }
        Sign::Door => {
            let sewn = vec![(piece(0., -h, 0.34, h), CREAM), (piece(0.12, -h, 0.22, h), NAVY)];
            (tail(0.3), COBALT, sewn, ENAMEL)
        }
    }
}

/// `n` places an equal distance apart along the edge, all the way round.
fn edge(s: &Shape, n: usize) -> (Vec<P2>, f32) {
    let mut p: Vec<V3> = s.outer.iter().map(|p| v3(p[0], p[1], 0.)).collect();
    p.push(p[0]);
    let len: f32 = p.windows(2).map(|w| (w[1] - w[0]).len()).sum();
    let n = if n == 0 { ((len / 0.012).round() as usize).max(8) } else { n };
    (spread(&p, n + 1).iter().map(|p| [p.x, p.y]).collect(), len)
}

/// Short stitches along the edge of a shape: how far in, how far apart, how long and how wide.
fn stitches(s: &Shape, [inset, gap, len, w]: [f32; 4]) -> Vec<[P2; 3]> {
    let (p, _) = edge(s, 0);
    let area: f32 = p.windows(2).map(|w| w[0][0] * w[1][1] - w[1][0] * w[0][1]).sum();
    let side = area.signum();
    let (mut d, mut next, mut out) = (0., gap / 2., vec![]);
    for w2 in p.windows(2) {
        let ([ax, ay], [bx, by]) = (w2[0], w2[1]);
        let l = (bx - ax).hypot(by - ay);
        d += l;
        if l < 1e-5 || d < next {
            continue;
        }
        next += gap;
        let (dx, dy) = ((bx - ax) / l, (by - ay) / l);
        let (x, y) = (bx - dy * inset * side, by + dx * inset * side);
        let q = |s: f32, t: f32| {
            let (s, t) = (s * len / 2., t * w / 2.);
            [x + dx * s - dy * t, y + dy * s + dx * t]
        };
        let [a, b, c, e] = [q(-1., -1.), q(1., -1.), q(1., 1.), q(-1., 1.)];
        out.extend([[a, b, c], [a, c, e]]);
    }
    out
}

const STITCH: [f32; 4] = [0.028, 0.052, 0.03, 0.0075];

/// One flat cloth with everything sewn on, on both sides. Its corners are where they are on the cloth and how far off it,
/// with the root of their color for a normal.
pub fn cloth(sign: Sign) -> Mesh {
    let mut m = Mesh::default();
    let mut lay = |parts: Vec<[P2; 3]>, color: u32, off: f32| {
        let color = V3::from(hex(color).map(f32::sqrt));
        for side in [1., -1.] {
            for t in &parts {
                let i = m.verts.len() as u32;
                m.verts.extend(t.iter().map(|p| (v3(p[0], p[1], off * side), color, 0)));
                m.index.extend(if side > 0. { [i, i + 1, i + 2] } else { [i, i + 2, i + 1] });
            }
        }
    };
    let cut = |s: &Shape| strips(s, 0.045, false);
    let [inset, gap, len, w] = STITCH;
    let (shape, base, sewn, ring) = design(sign);
    lay(cut(&shape), base, 0.001);
    for (i, (s, c)) in sewn.iter().enumerate() {
        lay(cut(s), *c, 0.0035 + i as f32 * 0.0012);
    }
    lay(stitches(&shape, STITCH), THREAD, 0.0062);
    lay(stitches(&shape, [0.052, gap, len, w]), THREAD, 0.0062);
    for (s, _) in &sewn {
        lay(stitches(s, [0.022, 0.07, len, w]), THREAD, 0.0068);
    }
    // The hem that the rope runs through.
    let hem = poly(&[[0., -HALF], [0.055, -HALF], [0.055, HALF], [0., HALF]]);
    lay(cut(&hem), CREAM, 0.0075);
    lay(stitches(&hem, [0.01, gap, len, w]), COBALT, 0.009);
    let (wide, inner) = (disc(ROUND + 0.035), disc(ROUND));
    lay(cut(&wide), ring, 0.0085);
    lay(cut(&inner), CREAM, 0.0105);
    lay(stitches(&wide, [0.01, 0.06, 0.026, w]), THREAD, 0.0112);
    lay(stitches(&inner, [inset - 0.006, 0.05, len, w]), if ring == CREAM { COBALT } else { ring }, 0.012);
    let put = |t: Vec<[P2; 3]>| -> Vec<[P2; 3]> {
        t.into_iter().map(|t| t.map(|p| [p[0] * SIGN + MID, p[1] * SIGN - 0.29])).collect()
    };
    for (s, ink, z) in sign_shapes(sign) {
        let color = match ink {
            Ink::Cobalt => COBALT,
            Ink::Enamel => ENAMEL,
            Ink::Cream => CREAM,
            Ink::Navy => NAVY,
        };
        lay(put(strips(&s, 0.045 / SIGN, false)), color, 0.0125 + z * 0.05);
        if edge(&s, 8).1 > 1.7 {
            let thread = if matches!(ink, Ink::Cream) { ENAMEL } else { THREAD };
            lay(put(stitches(&s, [0.05, 0.1, 0.06, 0.013])), thread, 0.0142 + z * 0.05);
        }
    }
    // A fringe on the free edge.
    let mut last = [-9., 0.];
    let mut fringe = vec![];
    for [x, y] in edge(&shape, 400).0 {
        let free = (x > LONG - 0.36 && (y.abs() - HALF).abs() > 0.012) || x > LONG - 0.001;
        if free && (x - last[0]).hypot(y - last[1]) >= 0.019 {
            last = [x, y];
            fringe.push([[x - 0.002, y - 0.006], [x + 0.058, y - 0.002], [x - 0.002, y + 0.006]]);
        }
    }
    lay(fringe, AMBER, 0.002);
    m
}

/// The pole, with its foot, its ball and pulley, a cleat with a coil of rope, and the lamp that lights the flag.
pub fn pole() -> Batch {
    let mut b = Batch::default();
    let foot = [
        [0., 0.],
        [0.2, 0.],
        [0.2, 0.035],
        [0.17, 0.05],
        [0.1, 0.06],
        [0.075, 0.1],
        [0.075, 0.16],
        [0.05, 0.18],
        [0., 0.18],
    ];
    b.add(Cobalt, turned(&foot, 28, 40.), 0., 0., 0.);
    for i in 0..6 {
        let (s, c) = (i as f32 * TAU / 6.).sin_cos();
        b.add(Brass, bar(0.016, 0.02, 6), c * 0.155, 0.048, s * 0.155);
    }
    b.add(Cream, rod(0.036, POLE - 0.1, 16, 0.026), 0., POLE / 2. + 0.05, 0.);
    for h in [0.5, 1.02] {
        b.add(Brass, ring(0.036, 0.008, 20), 0., h, 0.);
    }
    let knob = [
        [0., 0.],
        [0.05, 0.],
        [0.055, 0.02],
        [0.03, 0.04],
        [0.03, 0.06],
        [0.06, 0.1],
        [0.068, 0.14],
        [0.06, 0.18],
        [0.03, 0.21],
        [0., 0.23],
    ];
    b.add(Brass, turned(&knob, 24, 40.), 0., POLE, 0.);
    b.add(Brass, boxed(0.1, 0.05, 0.024, 0.012, 0.006), 0.055, POLE - 0.06, 0.);
    b.add(Brass, bar(0.028, 0.016, 18).turn_x(FRAC_PI_2), 0.085, POLE - 0.06, 0.);
    b.add(Brass, boxed(0.02, 0.15, 0.02, 0.006, 0.004), 0.05, 0.78, 0.02);
    for s in [-1., 1.] {
        b.add(Brass, bar(0.008, 0.05, 6).turn_x(0.5 * s), 0.062, 0.78 + s * 0.065, 0.02);
    }
    for i in 0..3 {
        b.add(Rope, ring(0.03, 0.0065, 14).turn_x(FRAC_PI_2), 0.066, 0.76 + i as f32 * 0.018, 0.022);
    }
    let lamp = [
        [0., 0.],
        [0.06, 0.],
        [0.06, 0.02],
        [0.045, 0.04],
        [0.05, 0.09],
        [0.075, 0.13],
        [0.062, 0.13],
        [0.045, 0.1],
        [0., 0.1],
    ];
    b.add(Brass, turned(&lamp, 24, 40.).turn_x(0.35).turn_z(-0.5), 0.36, 0.02, 0.2);
    b.add(Navy, tube(&[[0.3, 0.02, 0.2], [0.18, 0.015, 0.15], [0.08, 0.015, 0.1]], 0.008, 7), 0., 0., 0.);
    b
}

/// The two ties of a flag that's rolled up, and their knot.
pub fn ties() -> [Mesh; 2] {
    let mut knot = ball(0.03, 10);
    knot.join(tube(&[[0., 0., 0.], [0.03, -0.07, 0.02], [0.02, -0.16, 0.025]], 0.008, 6));
    knot.join(tube(&[[0., 0., 0.], [-0.03, -0.06, 0.02], [-0.035, -0.13, 0.03]], 0.008, 6));
    [crate::shapes::hoop(0.088, 0.017, 24, 8).of(Amber as u8), knot.of(Amber as u8)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_is_its_own_and_light_enough() {
        let all = Sign::ALL.map(cloth);
        for (i, a) in all.iter().enumerate() {
            let n = a.index.len() / 3;
            assert!((1500..14_000).contains(&n), "{i}: {n}");
            // Nothing sticks out of the cloth but the fringe.
            let out = a.verts.iter().find(|(p, ..)| p.x < -0.02 || p.x > LONG + 0.06 || p.y.abs() > HALF + 0.03);
            assert!(out.is_none(), "{i}: {out:?}");
            assert!(all[..i].iter().all(|b| b.verts.len() != a.verts.len() || b.verts[0].1 != a.verts[0].1), "{i}");
        }
    }
}
