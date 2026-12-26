//! Every model of the harbor: five buildings, boats, a ship and a gull. Each is built from outlines, slabs, turned
//! profiles, boxes and bars, and is one mesh whatever it's made of, so it's drawn in one go.
//!
//! The numbers are the preview's (design-lab/setup/js/harbor/parts.js).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use Stuff::*;

use crate::math::{M4, V3, hex, v3};
use crate::shapes::{
    Mesh, P2, Shape, arc, bend, capsule, crease, dome, hoop, pipe, plate, rod, rounded, slab, strips, strut, through,
    turned,
};

/// What things are made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Stuff {
    Sand = 1,
    Hill,
    Rock,
    Stone,
    Cream,
    Pale,
    Cobalt,
    Enamel,
    Navy,
    Slate,
    Steel,
    SteelBlue,
    Brass,
    Wood,
    Plank,
    Plank2,
    Rope,
    Amber,
    Ink,
    Line,
    Far,
    /// The snow that lies on things. It sinks out of sight in the other seasons.
    Snow,
}

/// One more than there are: the first is a part's own paint.
pub const STUFF: usize = Snow as usize + 1;

/// Color, roughness, coat, how rough that is, how much of a metal.
pub fn stuff(s: usize) -> ([f32; 3], [f32; 4]) {
    let dull = |c, rough| (hex(c), [rough, 0., 0.42, 0.]);
    let satin = |c| (hex(c), [0.5, 0.2, 0.42, 0.]);
    const ALL: [Stuff; STUFF - 1] = [
        Sand, Hill, Rock, Stone, Cream, Pale, Cobalt, Enamel, Navy, Slate, Steel, SteelBlue, Brass, Wood, Plank,
        Plank2, Rope, Amber, Ink, Line, Far, Snow,
    ];
    let Some(s) = s.checked_sub(1).and_then(|i| ALL.get(i)) else { return dull(0xffffff, 1.) };
    match s {
        Sand => dull(0xefe6d2, 0.85),
        Hill => dull(0xbccdb6, 0.85),
        Rock => dull(0x8794ab, 0.9),
        Stone => dull(0xd8d2c5, 0.8),
        Cream => satin(0xf4f0e6),
        Pale => dull(0xdde2ea, 0.7),
        Cobalt => satin(0x123fae),
        Enamel => satin(0x6394d6),
        Navy => satin(0x0f2a66),
        Slate => dull(0x41527e, 0.6),
        Steel => (hex(0xb9c2cf), [0.35, 0.2, 0.42, 0.8]),
        SteelBlue => dull(0x93a6c0, 0.6),
        Brass => (hex(0xd29a3e), [0.32, 0.2, 0.42, 0.85]),
        Wood => dull(0x9a7047, 0.7),
        Plank => dull(0xc6a87f, 0.8),
        Plank2 => dull(0xb8976c, 0.8),
        Rope => dull(0xdcc79c, 0.95),
        Amber => satin(0xf0a43c),
        Ink => dull(0x14223d, 0.5),
        Line => dull(0x9fb8df, 0.8),
        Far => dull(0x8b9bbd, 1.),
        Snow => dull(0xf3f7ff, 0.95),
    }
}

/// Collects shapes into one mesh.
#[derive(Debug, Clone, Default)]
pub struct Batch(pub Mesh);

impl Batch {
    pub fn add(&mut self, s: Stuff, m: Mesh, x: f32, y: f32, z: f32) -> &mut Batch {
        self.0.join(m.at(x, y, z).of(s as u8));
        self
    }

    /// Stretched, turned around Z, then X, then Y, then moved.
    pub fn put(&mut self, s: Stuff, m: Mesh, at: V3, [x, y, z]: [f32; 3], size: [f32; 3]) -> &mut Batch {
        self.0.join(m.moved(set(at, [x, y, z], size)).of(s as u8));
        self
    }

    /// Another batch, with what it's made of.
    pub fn join(&mut self, b: &Batch, at: V3, turn: f32) -> &mut Batch {
        self.0.join(b.0.clone().moved(M4::move_to(at) * M4::turn_y(turn)));
        self
    }
}

const ONE: [f32; 3] = [1.; 3];

fn set(at: V3, [x, y, z]: [f32; 3], [sx, sy, sz]: [f32; 3]) -> M4 {
    M4::move_to(at) * M4::turn_y(y) * M4::turn_x(x) * M4::turn_z(z) * M4::scale(v3(sx, sy, sz))
}

// Edges get one bevel and corners a step or two. At the size they're drawn, more can't be seen and costs ten times the
// triangles.
fn cut(shape: &Shape, d: f32, bevel: f32) -> Mesh {
    slab(shape, d, bevel, 1)
}

pub fn shape(pts: &[[f32; 3]]) -> Shape {
    rounded(pts, 5)
}

fn sheet(w: f32, h: f32, r: f32) -> Shape {
    plate(w, h, r, 5)
}

pub fn boxed(w: f32, h: f32, d: f32, r: f32, bevel: f32) -> Mesh {
    cut(&plate(w, h, r, if r > 0.025 { 2 } else { 1 }), d, bevel).at(0., 0., -d / 2.)
}

/// A box with sharp edges.
pub fn plain(w: f32, h: f32, d: f32) -> Mesh {
    let mut m = Mesh::default();
    for (n, u, v) in [
        ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]),
        ([0., 1., 0.], [0., 0., 1.], [1., 0., 0.]),
        ([0., 0., 1.], [1., 0., 0.], [0., 1., 0.]),
    ] {
        for s in [1., -1.] {
            let at = m.verts.len() as u32;
            for (a, b) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                let p = [0, 1, 2].map(|i| n[i] * s + u[i] * a * s + v[i] * b);
                m.verts.push((v3(p[0] * w / 2., p[1] * h / 2., p[2] * d / 2.), v3(n[0], n[1], n[2]) * s, 0));
            }
            m.index.extend([at, at + 1, at + 2, at, at + 2, at + 3]);
        }
    }
    m
}

pub fn ball(r: f32, n: usize) -> Mesh {
    dome(n, (n as f32 * 0.7).round() as usize, PI).sized(r, r, r)
}

pub fn ring(r: f32, t: f32, n: usize) -> Mesh {
    hoop(r, t, n, 6)
}

pub fn bar(r: f32, h: f32, n: usize) -> Mesh {
    rod(r, h, n, r)
}

/// A round bar through points; each corner is rounded by .05.
pub fn tube(pts: &[[f32; 3]], r: f32, sides: usize) -> Mesh {
    tube_step(pts, r, sides, 0.08)
}

fn tube_step(pts: &[[f32; 3]], r: f32, sides: usize, step: f32) -> Mesh {
    let pts: Vec<[f32; 4]> = pts.iter().map(|p| [p[0], p[1], p[2], 0.05]).collect();
    pipe(&bend(&pts, step), r, sides)
}

fn beam(a: [f32; 3], b: [f32; 3], r: f32, sides: usize) -> Mesh {
    strut(v3(a[0], a[1], a[2]), v3(b[0], b[1], b[2]), r, sides)
}

/// Repeatable numbers from 0 to 1, the same as the preview's.
pub struct Chance(pub u64);

impl Chance {
    pub fn next(&mut self) -> f32 {
        self.0 = self.0 * 16807 % 2_147_483_647;
        (self.0 as f64 / 2_147_483_647.) as f32
    }
}

/// How a bank of snow is laid: how wide, how high, and how far apart its mounds are.
pub type Lay = [f32; 3];

/// A soft bank of snow along X: low mounds that run into each other.
pub fn bank(b: &mut Batch, c: &mut Chance, x: [f32; 2], y: f32, z: f32, [d, h, step]: Lay) {
    let mut at = x[0] + step / 2.;
    while at < x[1] {
        let s = 0.75 + c.next() * 0.55;
        let z = z + (c.next() - 0.5) * d * 0.3;
        b.put(Snow, dome(9, 5, 1.75), v3(at, y - 0.008, z), [0.; 3], [step * 1.15 * s, h * s, d * s]);
        at += step * (0.8 + c.next() * 0.5);
    }
}

pub fn cap(b: &mut Batch, x: f32, y: f32, z: f32, r: f32, h: f32) {
    b.put(Snow, dome(14, 8, 1.75), v3(x, y - 0.006, z), [0.; 3], [r, h, r]);
}

/// A door with planks, hinges, a stone arch and steps. Its foot is at the place given, and it faces +Z.
fn door(b: &mut Batch, at: [f32; 3], s: f32, steps: usize) {
    let mut put = |m: Stuff, g: Mesh, x: f32, y: f32, z: f32| {
        b.put(m, g, v3(at[0] + x * s, at[1] + y * s, at[2] + z * s), [0.; 3], [s; 3]);
    };
    let arch = |w: f32, lo: f32, hi: f32, r: f32, q: f32| shape(&[[-w, lo, r], [w, lo, r], [w, hi, q], [-w, hi, q]]);
    put(Stone, cut(&arch(0.2, 0., 0.5, 0.01, 0.19), 0.05, 0.012), 0., 0., -0.03);
    put(Navy, cut(&arch(0.15, 0.02, 0.45, 0.005, 0.14), 0.02, 0.004), 0., 0., 0.02);
    for (i, more) in [0.02, 0.07, 0.09, 0.07, 0.02].into_iter().enumerate() {
        let plank = arch(0.026, 0.03, 0.34 + more, 0.004, 0.006);
        put(Cobalt, cut(&plank, 0.016, 0.004), -0.112 + i as f32 * 0.056, 0., 0.036);
    }
    for h in [0.12, 0.3] {
        put(Brass, plain(0.2, 0.018, 0.008), -0.03, h, 0.056);
    }
    put(Brass, ball(0.017, 10), 0.095, 0.21, 0.068);
    for i in 0..steps {
        let i = i as f32;
        put(Stone, boxed(0.42 + i * 0.1, 0.05, 0.1, 0.012, 0.006), 0., -i * 0.05, 0.07 + i * 0.09);
    }
}

/// A window with a stone frame, a sill and glazing bars, and its pane, which is a part of its own so that it can light up.
fn pane(w: f32, h: f32, r: f32) -> (Batch, Mesh) {
    let mut b = Batch::default();
    b.add(Stone, cut(&sheet(w + 0.07, h + 0.07, r + 0.02), 0.035, 0.009), 0., 0., -0.012);
    b.add(Stone, boxed(w + 0.13, 0.03, 0.06, 0.008, 0.005), 0., -h / 2. - 0.035, 0.02);
    b.add(Navy, plain(0.012, h, 0.012), 0., 0., 0.034);
    b.add(Navy, plain(w, 0.012, 0.012), 0., h * 0.08, 0.034);
    (b, cut(&sheet(w, h, r), 0.012, 0.003).at(0., 0., 0.02))
}

/// A gallery: brackets, a deck, and a railing with posts and three rails.
fn gallery(b: &mut Batch, y: f32, r0: f32, r1: f32) {
    let deck = [
        [0., y],
        [r0, y],
        [r0 + 0.03, y + 0.03],
        [r1 - 0.02, y + 0.045],
        [r1, y + 0.055],
        [r1, y + 0.085],
        [r1 - 0.015, y + 0.095],
        [0., y + 0.095],
    ];
    b.add(Cobalt, turned(&deck, 56, 40.), 0., 0., 0.);
    let long = r1 - r0 + 0.03;
    let arm = shape(&[
        [0., -0.13, 0.005],
        [0.035, -0.1, 0.02],
        [long, -0.005, 0.008],
        [long, 0.02, 0.004],
        [0., 0.02, 0.004],
    ]);
    let arm = cut(&arm, 0.035, 0.006).at(0., 0., -0.0175);
    for i in 0..14 {
        let a = i as f32 / 14. * TAU;
        let at = v3(a.cos() * (r0 - 0.02), y + 0.012, -a.sin() * (r0 - 0.02));
        b.put(Cream, arm.clone(), at, [0., a, 0.], ONE);
    }
    let snow = [
        [r0, y + 0.09],
        [r1 - 0.1, y + 0.09],
        [r1 - 0.085, y + 0.105],
        [r1 - 0.11, y + 0.125],
        [r0 + 0.05, y + 0.135],
        [r0, y + 0.15],
    ];
    let (h, r) = (0.2, r1 - 0.035);
    b.add(Snow, turned(&snow, 48, 60.), 0., 0., 0.);
    b.add(Snow, ring(r, 0.014, 56), 0., y + 0.095 + h + 0.012, 0.);
    for i in 0..18 {
        let (s, c) = ((i as f32 + 0.5) / 18. * TAU).sin_cos();
        let thick = if i % 3 == 0 { 0.011 } else { 0.006 };
        b.add(Cream, bar(thick, h, 6), c * r, y + 0.095 + h / 2., s * r);
        if i % 3 == 0 {
            b.add(Brass, ball(0.017, 10), c * r, y + 0.095 + h + 0.014, s * r);
        }
    }
    for (f, t) in [(1., 0.011), (0.62, 0.006), (0.28, 0.006)] {
        b.add(Cream, ring(r, t, 56), 0., y + 0.095 + h * f, 0.);
    }
}

/// The lantern room: a low wall, glazing bars crossed on the slant, and a roof with ribs, a vent ball and a rod.
fn lantern(b: &mut Batch, y: f32, r: f32, h: f32, sides: usize, high: f32, vane: bool) {
    let wall = [[0., y], [r + 0.03, y], [r + 0.03, y + 0.07], [r + 0.01, y + 0.085], [0., y + 0.085]];
    b.add(Cobalt, turned(&wall, 48, 40.), 0., 0., 0.);
    let (lo, hi) = (y + 0.085, y + 0.085 + h);
    let round = |i: usize| (i as f32 / sides as f32 * TAU).sin_cos();
    let at = |i: usize, y: f32| {
        let (s, c) = round(i);
        [c * r, y, s * r]
    };
    for i in 0..sides {
        b.add(Cream, beam(at(i, lo), at(i, hi), 0.0095, 6), 0., 0., 0.);
        b.add(Cream, beam(at(i, lo), at(i + 1, (lo + hi) / 2.), 0.0055, 5), 0., 0., 0.);
        b.add(Cream, beam(at(i + 1, (lo + hi) / 2.), at(i, hi), 0.0055, 5), 0., 0., 0.);
    }
    b.add(Cream, ring(r, 0.011, 40), 0., (lo + hi) / 2., 0.);
    b.add(Cream, ring(r, 0.013, 40), 0., hi - 0.01, 0.);
    let w = r + 0.12;
    let up = |k: f32| hi + high * k;
    let roof = [
        [0., hi],
        [w, hi],
        [w + 0.012, hi + 0.018],
        [w, hi + 0.04],
        [w - 0.05, hi + 0.055],
        [w * 0.72, up(0.42)],
        [w * 0.4, up(0.74)],
        [w * 0.17, up(0.95)],
        [w * 0.14, up(1.08)],
        [w * 0.2, up(1.12)],
        [0., up(1.12)],
    ];
    b.add(Cobalt, turned(&roof, sides * 4, 40.), 0., 0., 0.);
    let snow = [
        [w * 0.86, hi + 0.1],
        [w * 0.93, hi + 0.1],
        [w * 0.93, hi + 0.14],
        [w * 0.74, up(0.42) + 0.055],
        [w * 0.42, up(0.74) + 0.05],
        [w * 0.2, up(0.95) + 0.035],
        [w * 0.13, up(1.)],
    ];
    b.add(Snow, turned(&snow, sides * 4, 60.), 0., 0., 0.);
    for i in 0..sides {
        let (s, c) = round(i);
        let rib = [[0.93, 0.17], [0.73, 0.43], [0.42, 0.75], [0.17, 0.97]].map(|[f, d]| [c * w * f, up(d), s * w * f]);
        b.add(Cobalt, tube_step(&rib, 0.013, 5, 0.09), 0., 0., 0.);
    }
    b.add(Brass, ball(0.062, 14), 0., up(1.12) + 0.05, 0.);
    b.add(Brass, bar(0.007, 0.34, 6), 0., up(1.12) + 0.25, 0.);
    if vane {
        let head = [[0.1, -0.03, 0.], [0.17, 0., 0.], [0.1, 0.03, 0.]];
        let tail = [[-0.15, -0.035, 0.005], [-0.08, 0., 0.005], [-0.15, 0.035, 0.005], [-0.12, 0., 0.005]];
        for m in [plain(0.26, 0.009, 0.009), cut(&shape(&head), 0.008, 0.002), cut(&shape(&tail), 0.008, 0.002)] {
            b.put(Brass, m, v3(0., up(1.12) + 0.3, 0.), [0., 0.5, 0.], ONE);
        }
    }
}

/// The lens: rings of glass that get thinner away from the middle, like the real ones.
pub fn lens(r: f32, h: f32) -> Mesh {
    let mut p = vec![[0., -h / 2.]];
    let n = 9.;
    for i in 0..9 {
        let i = i as f32;
        let (a, c, m) = ((i / n - 0.5) * h, ((i + 1.) / n - 0.5) * h, (i + 0.5) / n * 2. - 1.);
        let w = r * (1. - m * m * 0.45);
        p.extend([[w * 0.84, a], [w, (a + c) / 2. + m * 0.008], [w * 0.84, c - 0.001]]);
    }
    p.push([0., h / 2.]);
    turned(&p, 32, 20.)
}

/// A pane that can light up: which part of the building it's on, its shape, where, and which way it faces.
pub struct Window {
    pub part: usize,
    pub mesh: Mesh,
    pub at: V3,
    pub turn: f32,
}

impl Window {
    fn new(part: usize, mesh: Mesh, at: V3, turn: f32) -> Window {
        Window { part, mesh, at, turn }
    }
}

/// One of the lighthouses. Its lantern is on its last part.
pub struct Tower {
    pub parts: Vec<Batch>,
    pub windows: Vec<Window>,
    /// The lens: how high, how wide and how tall.
    pub lamp: [f32; 3],
    /// The glass round it: how wide, how tall and how high its middle is.
    pub glass: [f32; 3],
    /// Where the last part turns, for the one that folds.
    pub hinge: Option<V3>,
}

/// Where the home light's five sections meet, and how wide it is there.
pub const CUTS: [f32; 6] = [0., 0.62, 1.02, 1.5, 1.9, 2.3];

fn wide(y: f32) -> f32 {
    0.5 - (y - 0.2) / 2.1 * 0.16
}

/// Home: the tall banded light with stone courses, stairs of windows, a gallery and a great lens.
pub fn home() -> Tower {
    let mut parts = vec![Batch::default(); 6];
    let mut windows = vec![];
    for i in 0..5 {
        let (a, c) = (CUTS[i], CUTS[i + 1]);
        let p = &mut parts[i];
        let foot = if i > 0 { a } else { 0.17 };
        let mut side: Vec<P2> = if i > 0 {
            vec![[0., a], [wide(a) - 0.004, a], [wide(a), a + 0.012]]
        } else {
            vec![[0., 0.], [0.6, 0.], [0.6, 0.05], [0.56, 0.1], [0.53, 0.17]]
        };
        let n = ((c - foot) / 0.13).round() as usize;
        // The joints between the courses.
        for j in 1..n {
            let y = foot + (c - foot) * j as f32 / n as f32;
            side.extend([[wide(y), y - 0.008], [wide(y) - 0.009, y], [wide(y), y + 0.008]]);
        }
        side.extend([[wide(c) + 0.003, c - 0.01], [wide(c) - 0.008, c], [0., c]]);
        p.add(if i % 2 == 1 { Cobalt } else { Cream }, turned(&side, 56, 60.), 0., 0., 0.);
        if i % 2 == 1 {
            p.add(Cream, ring(wide(a) + 0.004, 0.011, 56), 0., a + 0.006, 0.);
        }
        // An iron ladder up the side.
        let (s, k) = 1.18f32.sin_cos();
        let mut y = a + 0.06;
        while y < c - 0.02 {
            let r = wide(y) + 0.045;
            p.put(Navy, bar(0.0065, 0.13, 5).turn_x(FRAC_PI_2), v3(r * s, y, r * k), [0., 1.18 + FRAC_PI_2, 0.], ONE);
            y += 0.105;
        }
        for d in [-0.062, 0.062] {
            let at = |y: f32| [(wide(y) + 0.045) * s + d * k, y, (wide(y) + 0.045) * k - d * s];
            p.add(Navy, beam(at(a), at(c), 0.009, 6), 0., 0., 0.);
        }
    }
    for i in 0..22 {
        let a = i as f32 / 22. * TAU;
        if (a - FRAC_PI_2).abs() >= 0.42 {
            let stone = boxed(0.165, 0.125 + (i % 3) as f32 * 0.012, 0.11, 0.02, 0.012);
            parts[0].put(Stone, stone, v3(a.cos() * 0.6, 0.055, a.sin() * 0.6), [0., FRAC_PI_2 - a, 0.], ONE);
        }
    }
    door(&mut parts[0], [0., 0.1, 0.515], 1., 3);
    parts[0].add(Brass, tube(&[[0., 0.7, 0.49], [0., 0.76, 0.56], [0., 0.72, 0.6]], 0.008, 6), 0., 0., 0.);
    for (i, y, a) in [(1, 0.83, -0.42f32), (2, 1.27, 0.3), (3, 1.7, -0.12), (4, 2.1, 0.42)] {
        let (frame, glass) = pane(0.13, 0.2, 0.055);
        let r = wide(y) - 0.012;
        let at = v3(a.sin() * r, y, a.cos() * r);
        parts[i].join(&frame, at, a);
        windows.push(Window::new(i, glass, at, a));
    }
    let t = &mut parts[5];
    gallery(t, 2.3, 0.33, 0.56);
    lantern(t, 2.395, 0.29, 0.46, 10, 0.34, true);
    let stand = [[0., 2.42], [0.1, 2.42], [0.1, 2.47], [0.05, 2.5], [0.05, 2.55], [0., 2.55]];
    t.add(Cobalt, turned(&stand, 24, 40.), 0., 0., 0.);
    Tower { parts, windows, lamp: [2.715, 0.165, 0.33], glass: [0.283, 0.46, 2.71], hinge: None }
}

/// Desktop: a sturdy square light of big stone blocks with blue corners, one round window and a broad balcony.
pub fn desktop() -> Tower {
    let mut p = Batch::default();
    let corners = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
    p.add(Stone, boxed(1.24, 0.14, 1.24, 0.04, 0.02), 0., 0.07, 0.);
    p.add(Stone, boxed(1.14, 0.1, 1.14, 0.04, 0.02), 0., 0.18, 0.);
    for i in 0..7 {
        let y = 0.23 + i as f32 * 0.2;
        let s = 1.04 - (y + 0.1) / 1.62 * 0.2;
        p.add(Cream, boxed(s, 0.192, s, 0.03, 0.012), 0., y + 0.1, 0.);
        let (w, d, x_in, z_in) = if i % 2 == 1 { (0.17, 0.25, 0.07, 0.11) } else { (0.25, 0.17, 0.11, 0.07) };
        for [x, z] in corners {
            let at = (x * (s / 2. - x_in), z * (s / 2. - z_in));
            p.add(Cobalt, boxed(w, 0.186, d, 0.022, 0.012), at.0, y + 0.1, at.1);
        }
    }
    door(&mut p, [0., 0.23, 0.53], 0.92, 3);
    let frame = [[0.16, 0.], [0.225, 0.], [0.235, 0.02], [0.225, 0.04], [0.16, 0.045]];
    p.add(Stone, turned(&frame, 40, 40.).turn_x(FRAC_PI_2), 0., 1.2, 0.445);
    p.add(Navy, plain(0.32, 0.014, 0.014), 0., 1.2, 0.479);
    p.add(Navy, plain(0.014, 0.32, 0.014), 0., 1.2, 0.479);
    let glass = turned(&[[0., 0.], [0.163, 0.], [0.163, 0.02], [0., 0.02]], 32, 40.).turn_x(FRAC_PI_2);
    let windows = vec![Window::new(0, glass, v3(0., 1.2, 0.455), 0.)];
    let y = 1.63;
    p.add(Cobalt, boxed(1.16, 0.07, 1.16, 0.04, 0.015), 0., y + 0.035, 0.);
    for j in 0..4 {
        let at = (j as f32 - 1.5) * 0.25;
        let tooth = boxed(0.07, 0.1, 0.1, 0.012, 0.008);
        p.add(Cream, tooth.clone(), at, y - 0.045, 0.47);
        for x in [-0.47, 0.47] {
            p.put(Cream, tooth.clone(), v3(x, y - 0.045, at), [0., FRAC_PI_2, 0.], ONE);
        }
    }
    let e = 0.53;
    for i in 0..4 {
        let a = i as f32 * FRAC_PI_2;
        let (s, c) = a.sin_cos();
        let at = |x: f32, z: f32| (x * c + z * s, -x * s + z * c);
        for j in 0..6 {
            let (x, z) = at(-e + j as f32 / 6. * e * 2., e);
            p.add(Cream, bar(if j > 0 { 0.008 } else { 0.02 }, 0.2, 8), x, y + 0.17, z);
            if j == 0 {
                p.add(Brass, ball(0.032, 12), x, y + 0.29, z);
            }
        }
        for h in [0.27, 0.17] {
            let (x, z) = at(0., e);
            p.put(Cream, plain(e * 2., 0.02, 0.02), v3(x, y + h, z), [0., a, 0.], ONE);
        }
    }
    let foot = [[0., y + 0.07], [0.33, y + 0.07], [0.31, y + 0.16], [0., y + 0.16]];
    p.add(Stone, turned(&foot, 8, 20.), 0., 0., 0.);
    lantern(&mut p, y + 0.16, 0.26, 0.36, 8, 0.27, false);
    let (lamp, glass) = ([y + 0.43, 0.14, 0.25], [0.253, 0.36, y + 0.425]);
    Tower { parts: vec![p], windows, lamp, glass, hinge: None }
}

/// Server: a tall plain tower with no balcony and a great many small windows, one row for each shelf of a rack.
pub fn server() -> Tower {
    let mut p = Batch::default();
    let (w, h) = (0.66, 3.2);
    p.add(Stone, boxed(0.9, 0.14, 0.9, 0.03, 0.015), 0., 0.07, 0.);
    p.add(Pale, boxed(w, h, w, 0.03, 0.012), 0., 0.14 + h / 2., 0.);
    let row = |i: usize| 0.72 + i as f32 * 0.235;
    for i in 0..11 {
        for a in [0., FRAC_PI_2, -FRAC_PI_2] {
            let at = v3(a.sin() * w / 2., row(i) - 0.117, a.cos() * w / 2.);
            p.put(Slate, plain(w + 0.012, 0.012, 0.02), at, [0., a, 0.], ONE);
        }
        p.add(Navy, plain(w - 0.1, 0.115, 0.012), 0., row(i), w / 2. + 0.002);
        if i < 10 {
            p.put(Navy, plain(w - 0.14, 0.115, 0.012), v3(w / 2. + 0.002, row(i), 0.), [0., FRAC_PI_2, 0.], ONE);
        }
    }
    let mut windows = vec![];
    for g in 0..4 {
        let mut lit = Mesh::default();
        for (i, j) in (0..11).flat_map(|i| (0..5).map(move |j| (i, j))) {
            if (i * 7 + j * 3 + i * j) % 4 == g {
                let one = plain(0.072, 0.062, 0.012);
                lit.join(one.clone().at(-0.22 + j as f32 * 0.11, row(i), w / 2. + 0.01));
                if i < 10 {
                    lit.join(one.turn_y(FRAC_PI_2).at(w / 2. + 0.01, row(i), -0.2 + j as f32 * 0.1));
                }
            }
        }
        windows.push(Window::new(0, lit, V3::ZERO, 0.));
    }
    door(&mut p, [0., 0.14, w / 2. + 0.01], 0.82, 2);
    let y = 0.14 + h;
    p.add(Cobalt, boxed(w + 0.1, 0.08, w + 0.1, 0.025, 0.012), 0., y + 0.04, 0.);
    p.add(Snow, boxed(w + 0.05, 0.05, w + 0.05, 0.05, 0.022), 0., y + 0.095, 0.);
    for (x, z) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        p.add(Cream, bar(0.009, 0.16, 6), x * 0.34, y + 0.16, z * 0.34);
    }
    for a in 0..4 {
        let a = a as f32 * FRAC_PI_2;
        let at = v3(a.sin() * 0.34, y + 0.235, a.cos() * 0.34);
        p.put(Cream, plain(0.68, 0.014, 0.014), at, [0., a, 0.], ONE);
    }
    p.add(Steel, rod(0.012, 0.95, 8, 0.007), -0.22, y + 0.55, -0.2);
    for h in [0.5, 0.68, 0.84] {
        p.add(Steel, plain(0.2 - h * 0.1, 0.01, 0.01), -0.22, y + h, -0.2);
    }
    let dish = [[0., 0.], [0.07, 0.012], [0.13, 0.05], [0.15, 0.085], [0.14, 0.085], [0.07, 0.03], [0., 0.02]];
    p.add(Cream, turned(&dish, 28, 40.).turn_x(1.1), 0.2, y + 0.3, -0.16);
    p.add(Steel, bar(0.014, 0.24, 8), 0.2, y + 0.18, -0.2);
    p.add(Cobalt, turned(&[[0., y + 0.08], [0.15, y + 0.08], [0.13, y + 0.14], [0., y + 0.14]], 24, 40.), 0., 0., 0.);
    lantern(&mut p, y + 0.12, 0.115, 0.2, 6, 0.13, false);
    let (lamp, glass) = ([y + 0.3, 0.07, 0.15], [0.11, 0.2, y + 0.3]);
    Tower { parts: vec![p], windows, lamp, glass, hinge: None }
}

/// Laptop: a small folding light. The lid is hinged to the base, it has a carrying handle, and it lies flat until it's
/// opened.
pub fn laptop() -> Tower {
    let (mut base, mut lid, mut windows) = (Batch::default(), Batch::default(), vec![]);
    let (w, d) = (1.24, 0.84);
    base.add(Cream, cut(&sheet(w, d, 0.09), 0.1, 0.03).turn_x(-FRAC_PI_2), 0., 0.1, 0.);
    base.add(Cobalt, cut(&sheet(w + 0.02, d + 0.02, 0.09), 0.025, 0.008).turn_x(-FRAC_PI_2), 0., 0.135, 0.);
    for (x, z) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        base.add(Navy, bar(0.05, 0.1, 14), x * 0.5, 0.05, z * 0.3);
    }
    // Rows of deck lights where the keys would be.
    for (r, c) in (0..3).flat_map(|r| (0..9).map(move |c| (r as f32, c as f32))) {
        base.add(Navy, boxed(0.088, 0.03, 0.075, 0.012, 0.006), -0.44 + c * 0.11, 0.208, -0.13 + r * 0.1);
    }
    base.add(Navy, boxed(0.34, 0.012, 0.16, 0.02, 0.004), 0., 0.202, 0.27);
    for s in [-1., 1.] {
        base.add(Brass, bar(0.042, 0.2, 16).turn_z(FRAC_PI_2), s * 0.38, 0.225, -d / 2. + 0.02);
        let (a, b) = (s * w / 2., s * (w / 2. + 0.11));
        base.add(
            Rope,
            tube(&[[a, 0.15, -0.12], [b, 0.1, -0.06], [b, 0.1, 0.1], [a, 0.15, 0.16]], 0.017, 7),
            0.,
            0.,
            0.,
        );
    }
    // The lid, from the hinge up: a slim panel with a screen of small panes, and the lamp in a frame on top.
    lid.add(Cobalt, cut(&sheet(1.12, 1.2, 0.1), 0.1, 0.03), 0., 0.62, -0.05);
    lid.add(Cream, cut(&sheet(1., 1.06, 0.06), 0.02, 0.006), 0., 0.62, 0.045);
    for x in [-0.3, 0.3] {
        lid.add(Cream, cut(&sheet(0.05, 0.8, 0.02), 0.02, 0.006), x, 0.62, -0.068);
    }
    for r in 0..3 {
        let mut lit = Mesh::default();
        for c in 0..4 {
            let (x, y) = (-0.345 + c as f32 * 0.23, 0.29 + r as f32 * 0.32);
            lid.add(Navy, cut(&sheet(0.19, 0.26, 0.03), 0.012, 0.003), x, y, 0.062);
            lit.join(cut(&sheet(0.155, 0.225, 0.02), 0.01, 0.003).at(x, y, 0.07));
        }
        windows.push(Window::new(1, lit, V3::ZERO, 0.));
    }
    let y = 1.23;
    let foot = [[0., y], [0.24, y], [0.24, y + 0.035], [0.16, y + 0.07], [0., y + 0.07]];
    lid.add(Cobalt, turned(&foot, 36, 40.), 0., 0., 0.);
    lantern(&mut lid, y + 0.05, 0.15, 0.24, 8, 0.16, false);
    let handle = [[-0.17, y + 0.74, 0.], [-0.05, y + 0.78, 0.], [0.05, y + 0.78, 0.], [0.17, y + 0.74, 0.]];
    lid.add(Wood, tube(&handle, 0.028, 8), 0., 0., 0.);
    for s in [-1., 1.] {
        let arm = [[s * 0.24, y + 0.34, 0.], [s * 0.27, y + 0.52, 0.], [s * 0.17, y + 0.74, 0.]];
        lid.add(Steel, tube(&arm, 0.011, 6), 0., 0., 0.);
    }
    lid.add(Steel, plain(0.5, 0.018, 0.018), 0., y + 0.345, 0.);
    lid.add(Snow, boxed(1.04, 0.045, 0.09, 0.03, 0.02), 0., 1.24, 0.);
    base.add(Snow, boxed(1.14, 0.03, 0.1, 0.02, 0.014), 0., 0.215, 0.37);
    let hinge = Some(v3(0., 0.22, -d / 2. + 0.02));
    let (lamp, glass) = ([y + 0.27, 0.085, 0.17], [0.146, 0.24, y + 0.255]);
    Tower { parts: vec![base, lid], windows, lamp, glass, hinge }
}

/// A roof of overlapping boards.
fn roof(s: Stuff, w: f32, d: f32, rise: f32, over: f32, c: &mut Chance) -> Batch {
    let mut b = Batch::default();
    let rows = 6;
    let half = d / 2. + over;
    let (long, a) = (half.hypot(rise), rise.atan2(half));
    for side in [-1., 1.] {
        for i in 0..rows {
            let t = (i as f32 + 0.5) / rows as f32;
            let board = boxed(w + over * 2. - i as f32 * 0.004, 0.022, long / rows as f32 + 0.035, 0.006, 0.005);
            let at = v3(0., rise * t + 0.016 + (i % 2) as f32 * 0.001, side * half * (1. - t));
            b.put(s, board, at, [side * (a + 0.05), 0., 0.], ONE);
        }
    }
    b.add(s, bar(0.026, w + over * 2. + 0.02, 10).turn_z(FRAC_PI_2), 0., rise + 0.022, 0.);
    let w = w + over * 2. - 0.02;
    for side in [-1., 1.] {
        let sheet = boxed(w, 0.055, long - 0.03, 0.027, 0.02);
        b.put(Snow, sheet, v3(0., rise * 0.52 + 0.045, side * half * 0.48), [side * a, 0., 0.], ONE);
        let mut x = -w / 2. + 0.06;
        while x < w / 2. - 0.03 {
            let q = 0.8 + c.next() * 0.5;
            let at = v3(x, 0.028 + rise * 0.04, side * half * 0.965);
            b.put(Snow, dome(7, 5, PI), at, [0.; 3], [0.075 * q, 0.036 * q, 0.045 * q]);
            x += 0.115;
        }
    }
    b.add(Snow, capsule(0.045, w - 0.09, 5, 10).turn_z(FRAC_PI_2), 0., rise + 0.045, 0.);
    b
}

fn gable(w: f32, h: f32, rise: f32, d: f32) -> Mesh {
    let side = shape(&[
        [-d / 2., 0., 0.008],
        [d / 2., 0., 0.008],
        [d / 2., h, 0.004],
        [0., h + rise, 0.004],
        [-d / 2., h, 0.004],
    ]);
    cut(&side, w, 0.01).turn_y(FRAC_PI_2).at(-w / 2., 0., 0.)
}

/// The keeper's house, which only the home computer has: this is where everything is kept.
pub fn keeper(c: &mut Chance) -> (Batch, Vec<Window>) {
    let (mut b, mut windows) = (Batch::default(), vec![]);
    b.add(Stone, boxed(1.16, 0.12, 0.78, 0.02, 0.012), 0., 0.04, 0.);
    b.add(Cream, gable(1.08, 0.52, 0.4, 0.7), 0., 0.08, 0.);
    b.join(&roof(Slate, 1.08, 0.7, 0.4, 0.08, c), v3(0., 0.6, 0.), 0.);
    b.add(Stone, boxed(0.17, 0.42, 0.17, 0.015, 0.01), 0.34, 0.98, -0.1);
    b.add(Stone, boxed(0.21, 0.04, 0.21, 0.012, 0.008), 0.34, 1.2, -0.1);
    b.add(Cobalt, rod(0.045, 0.09, 12, 0.038), 0.34, 1.26, -0.1);
    cap(&mut b, 0.34, 1.22, -0.1, 0.11, 0.045);
    for x in [[-0.76, -0.3], [0.3, 0.76]] {
        bank(&mut b, c, x, 0.2, 0.74, [0.025, 0.025, 0.1]);
    }
    door(&mut b, [0., 0.09, 0.355], 0.8, 2);
    for x in [-0.34, 0.34] {
        let (frame, glass) = pane(0.19, 0.2, 0.012);
        b.join(&frame, v3(x, 0.38, 0.352), 0.);
        for s in [-1., 1.] {
            b.add(Cobalt, boxed(0.075, 0.24, 0.02, 0.008, 0.004), x + s * 0.175, 0.38, 0.365);
        }
        b.add(Wood, boxed(0.25, 0.05, 0.06, 0.01, 0.006), x, 0.225, 0.39);
        for i in 0..6 {
            let at = (x - 0.1 + i as f32 * 0.04, 0.262 + (i % 3) as f32 * 0.008, 0.39 + (i % 2) as f32 * 0.012);
            b.add(if i % 2 == 1 { Cream } else { Enamel }, ball(0.022, 8), at.0, at.1, at.2);
        }
        windows.push(Window::new(0, glass, v3(x, 0.38, 0.352), 0.));
    }
    let (frame, glass) = pane(0.16, 0.18, 0.012);
    b.join(&frame, v3(0.542, 0.42, 0.), FRAC_PI_2);
    windows.push(Window::new(0, glass, v3(0.542, 0.42, 0.), FRAC_PI_2));
    let post = shape(&[
        [-0.018, 0., 0.002],
        [0.018, 0., 0.002],
        [0.018, 0.17, 0.002],
        [0., 0.2, 0.002],
        [-0.018, 0.17, 0.002],
    ]);
    let post = cut(&post, 0.012, 0.003);
    for i in (0..15).filter(|i| (i - 7i32).abs() >= 2) {
        b.add(Cream, post.clone(), -0.77 + i as f32 * 0.11, 0., 0.74);
    }
    for (x, h) in [(-0.5, 0.06), (-0.5, 0.13), (0.5, 0.06), (0.5, 0.13)] {
        b.add(Cream, plain(0.5, 0.014, 0.01), x, h, 0.735);
    }
    (b, windows)
}

/// How deep a quay house is.
pub const HUT_DEEP: f32 = 0.62;

/// A quay house, one for each account, and one leaf of its doors. They're all built the same: only the name on it says
/// whose it is.
pub fn quay_house(c: &mut Chance) -> (Batch, Batch) {
    let (mut b, mut leaf) = (Batch::default(), Batch::default());
    let (w, d) = (0.74, HUT_DEEP);
    let front = d / 2.;
    b.add(Stone, boxed(w + 0.06, 0.08, d + 0.06, 0.015, 0.01), 0., 0.03, 0.);
    b.add(Cream, gable(d, 0.56, 0.36, w).turn_y(FRAC_PI_2), 0., 0.06, 0.);
    b.join(&roof(Cobalt, d, w, 0.36, 0.07, c), v3(0., 0.62, 0.), FRAC_PI_2);
    b.add(Stone, cut(&sheet(0.46, 0.5, 0.02), 0.02, 0.006), 0., 0.33, front + 0.002);
    // The opening.
    b.add(Navy, cut(&sheet(0.38, 0.44, 0.01), 0.012, 0.002), 0., 0.3, front + 0.012);
    b.add(Wood, boxed(0.52, 0.13, 0.03, 0.012, 0.006), 0., 0.68, front + 0.025);
    for x in [-0.21, 0.21] {
        b.add(Brass, ball(0.012, 8), x, 0.68, front + 0.045);
    }
    let hook = [[0., 0.84, front], [0., 0.87, front + 0.09], [0., 0.83, front + 0.13]];
    b.add(Navy, tube(&hook, 0.008, 6), 0., 0., 0.);
    b.add(Stone, boxed(0.1, 0.3, 0.1, 0.01, 0.008), 0.2, 0.98, -0.12);
    b.add(Stone, boxed(0.13, 0.03, 0.13, 0.008, 0.005), 0.2, 1.13, -0.12);
    cap(&mut b, 0.2, 1.143, -0.12, 0.075, 0.05);
    for x in [-0.31, 0.31] {
        b.add(Wood, boxed(0.13, 0.11, 0.1, 0.01, 0.006), x, 0.13, front + 0.09);
        b.add(Rope, ring(0.045, 0.014, 18), x, 0.195, front + 0.09);
    }
    for i in 0..4 {
        leaf.add(Enamel, boxed(0.043, 0.43, 0.02, 0.004, 0.003), 0.024 + i as f32 * 0.046, 0., 0.);
    }
    for h in [-0.13, 0.13] {
        leaf.add(Navy, plain(0.17, 0.02, 0.008), 0.09, h, 0.014);
    }
    leaf.add(Brass, ball(0.012, 8), 0.165, -0.01, 0.02);
    (b, leaf)
}

/// The skin of a boat with `n` planks on each side, each lapped over the one below.
struct Hull {
    long: f32,
    broad: f32,
    deep: f32,
    n: usize,
    stern: f32,
    sheer: f32,
}

impl Hull {
    /// A place on the side `s`: `t` from the stern to the bow, `u` from the keel to the rim, and how far out from it.
    fn at(&self, t: f32, u: f32, s: f32, out: f32) -> V3 {
        let bow = if t > 0.5 { ((t - 0.5) / 0.5).powf(2.3) } else { 0. };
        let f = self.stern + (1. - self.stern) * ((t / 0.5).min(1.) * FRAC_PI_2).sin() - bow;
        let w = f.max(0.) * self.broad / 2.;
        let rim = self.deep + self.sheer * (2. * t - 1.).powi(2) + self.sheer * 0.7 * t * t;
        let keel = self.deep * 0.55 * ((t - 0.72) / 0.28).max(0.).powf(2.2)
            + self.deep * 0.12 * ((0.2 - t) / 0.2).max(0.).powi(2);
        let up = (1. - (u.min(1.) * FRAC_PI_2).cos()).max(0.).powf(0.9);
        let side = (u * FRAC_PI_2).sin().max(0.).powf(0.62);
        let y = keel + (rim - keel) * up;
        v3((t - 0.5) * self.long + 0.07 * self.long * u * t * t, y - out * 0.3, s * (w * side + out))
    }

    fn planks(&self) -> Vec<Mesh> {
        const SEG: usize = 26;
        let one = |j: usize| {
            let mut soup = vec![];
            let u0 = j as f32 / self.n as f32 * 0.94 + if j > 0 { 0.06 } else { 0. };
            let u1 = (j + 1) as f32 / self.n as f32 * 0.94 + 0.06;
            for s in [-1., 1.] {
                for i in 0..SEG {
                    let (a, b) = (i as f32 / SEG as f32, (i + 1) as f32 / SEG as f32);
                    let at = |t: f32, u: f32, out: f32| self.at(t, u, s, out * ((1. - t) * 8.).min(1.));
                    let (lo, hi) = ([at(a, u0, 0.012), at(b, u0, 0.012)], [at(a, u1, 0.), at(b, u1, 0.)]);
                    let under = [at(a, u0, 0.), at(b, u0, 0.)];
                    for [a, c, e, f] in [[lo[0], lo[1], hi[1], hi[0]], [under[0], under[1], lo[1], lo[0]]] {
                        soup.extend(if s > 0. { [[a, c, e], [a, e, f]] } else { [[a, e, c], [a, f, e]] });
                    }
                }
            }
            crease(&soup, 30.)
        };
        (0..self.n).map(one).collect()
    }

    /// The inside, and the flat stern.
    fn inside(&self) -> (Mesh, Mesh) {
        let (mut soup, seg, rows) = (vec![], 26, 6);
        for s in [-1., 1.] {
            for (i, j) in (0..seg).flat_map(|i| (0..rows).map(move |j| (i, j))) {
                let at = |i: usize, j: usize| self.at(i as f32 / seg as f32, j as f32 / rows as f32, s, -0.014);
                let (a, c, e, f) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
                soup.extend(if s > 0. { [[a, e, c], [a, f, e]] } else { [[a, c, e], [a, e, f]] });
            }
        }
        let mut back = vec![];
        for j in 0..8 {
            let (a, c) = (self.at(0., j as f32 / 8., 1., 0.), self.at(0., (j + 1) as f32 / 8., 1., 0.));
            let p = |y: f32, z: f32| v3(-self.long / 2., y, z);
            back.push([p(a.y, -a.z), p(a.y, a.z), p(c.y, c.z)]);
            back.push([p(a.y, -a.z), p(c.y, c.z), p(c.y, -c.z)]);
        }
        (crease(&soup, 60.), crease(&back, 32.))
    }

    /// A bar along the side at the height `u`.
    fn line(&self, u: f32, s: f32, out: f32, r: f32) -> Mesh {
        let at = |i: usize| self.at(i as f32 / 15., u, s, if i < 15 { out } else { 0. });
        pipe(&through(&(0..16).map(at).collect::<Vec<_>>(), 41), r, 7)
    }

    fn stem(&self) -> Mesh {
        let low = (0..6).map(|i| self.at(0.5 + i as f32 / 10., 0., 1., 0.));
        let up = (1..6).map(|i| self.at(1., i as f32 / 5., 1., 0.));
        let line: Vec<V3> = low.chain(up).map(|p| v3(p.x, p.y, 0.)).collect();
        pipe(&through(&line, 31), 0.018, 6)
    }
}

/// A flat shape bent into a sail that holds some wind, `z` in front of it. `belly` is how far it fills.
fn filled(s: &Shape, step: f32, z: f32, [w, h, belly]: [f32; 3]) -> Mesh {
    let bend = |p: P2| {
        let (x, y) = (p[0] / w * 2., p[1] / h * 2.);
        v3(p[0], p[1], z + belly * (1. - x * x) * (1. - y * y * 0.8))
    };
    let soup: Vec<[V3; 3]> = strips(s, step, true).into_iter().map(|t| t.map(bend)).collect();
    crease(&soup, 60.)
}

/// Shown from behind too.
fn both(m: Mesh) -> Mesh {
    let mut back = m.clone();
    back.verts.iter_mut().for_each(|v| v.1 = -v.1);
    back.index.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(1, 2));
    let mut m = m;
    m.join(back);
    m
}

pub struct Sailboat {
    pub hull: Batch,
    pub sail: Batch,
    /// The screen, which lights up.
    pub face: Mesh,
    pub lantern: V3,
}

/// A phone is a small sailing dinghy, and its sail is the screen: tall, round at the corners, dark at the edge, with a
/// chat on every line. A tablet is a broader boat with two masts and a wide sail.
pub fn sailboat(wide: bool) -> Sailboat {
    let h = if wide {
        Hull { long: 2.25, broad: 0.95, deep: 0.36, stern: 0.78, n: 6, sheer: 0.1 }
    } else {
        Hull { long: 1.5, broad: 0.62, deep: 0.3, stern: 0.66, n: 5, sheer: 0.1 }
    };
    let (mut b, mut sail) = (Batch::default(), Batch::default());
    let (w, high) = if wide { (1.42, 1.) } else { (0.66, 1.2) };
    let y0 = if wide { 0.7 } else { 0.62 };
    let (cy, belly) = (y0 + high / 2., if wide { 0.13 } else { 0.08 });
    let pick = |wide_: f32, narrow: f32| if wide { wide_ } else { narrow };
    for (i, p) in h.planks().into_iter().enumerate() {
        b.add([Cobalt, Enamel, Cream][(i + 3).saturating_sub(h.n)], p, 0., 0., 0.);
    }
    let (inner, back) = h.inside();
    b.add(Wood, inner, 0., 0., 0.).add(Cobalt, back, 0., 0., 0.).add(Wood, h.stem(), 0., 0., 0.);
    for s in [-1., 1.] {
        b.add(Snow, h.line(1., s, 0., 0.021), 0., 0.019, 0.);
        b.add(Wood, h.line(1., s, 0.006, 0.019), 0., 0., 0.);
        b.add(Rope, h.line(0.86, s, 0.022, 0.014), 0., 0., 0.);
    }
    for t in if wide { [0.16, 0.4, 0.66] } else { [0.18, 0.5, 0.76] } {
        let p = h.at(t, 0.8, 1., 0.);
        b.add(Plank, boxed(0.13, 0.024, p.z * 2. - 0.02, 0.008, 0.005), p.x, p.y, 0.);
    }
    for i in 0..if wide { 13 } else { 9 } {
        let t = 0.1 + i as f32 * pick(0.062, 0.085);
        let rib = |j: i32| h.at(t, (j - 4).abs() as f32 / 4. * 0.96 + 0.01, if j < 4 { -1. } else { 1. }, -0.02);
        b.add(Plank, pipe(&through(&(0..9).map(rib).collect::<Vec<_>>(), 15), 0.009, 5), 0., 0., 0.);
    }
    b.add(Plank, boxed(h.long * 0.6, 0.015, h.broad * 0.4, 0.01, 0.004), -0.04, 0.075, 0.);
    // Rope in a coil, oars and fenders.
    let coil = h.at(0.86, 0.7, 1., 0.);
    for i in 0..3 {
        let i = i as f32;
        b.add(Rope, ring(0.062 - i * 0.006, 0.012, 20), coil.x - 0.03, coil.y - 0.03 + i * 0.02, 0.);
    }
    for s in [-1., 1.] {
        let z = s * h.broad * 0.3;
        b.add(Wood, bar(0.0095, h.long * 0.66, 7).turn_z(FRAC_PI_2 - 0.05), -0.05, h.at(0.4, 1., 1., 0.).y + 0.015, z);
        b.add(Wood, boxed(0.2, 0.012, 0.07, 0.02, 0.004), -h.long * 0.36, h.at(0.1, 1., 1., 0.).y + 0.025, z);
    }
    for t in if wide { &[0.22, 0.45, 0.68][..] } else { &[0.3, 0.62] } {
        let p = h.at(*t, 0.78, 1., 0.05);
        b.add(Cream, capsule(0.038, 0.07, 4, 12), p.x, p.y - 0.04, p.z);
        b.add(Rope, beam([p.x, p.y + 0.03, p.z], [p.x, p.y + 0.13, p.z - 0.03], 0.006, 5), 0., 0., 0.);
    }
    let first = -w / 2. - pick(0.07, 0.06);
    let last = if wide { w / 2. + 0.07 } else { first };
    let top = y0 + high + 0.2;
    for x in if wide { vec![first, last] } else { vec![first] } {
        b.add(Wood, rod(0.024, top, 10, 0.016), x, top / 2. + 0.05, -0.02);
        b.add(Brass, ball(0.026, 12), x, top + 0.07, -0.02);
        for i in 0..5 {
            b.add(Brass, ring(0.026, 0.006, 14), x, y0 + 0.08 + i as f32 * (high - 0.16) / 4., -0.02);
        }
    }
    let x = pick(0., 0.02);
    b.add(Wood, bar(0.016, w + 0.22, 8).turn_z(FRAC_PI_2), x, y0 - 0.035, -0.005);
    b.add(Wood, bar(0.014, w + 0.2, 8).turn_z(FRAC_PI_2), x, y0 + high + 0.035, -0.005);
    b.add(Snow, capsule(0.021, w + 0.14, 4, 8).turn_z(FRAC_PI_2), x, y0 + high + 0.052, -0.005);
    let (bow, aft, mid) = (h.at(1., 1., 1., 0.), h.at(0.02, 1., 1., 0.), h.at(0.66, 1., 1., 0.));
    for (from, to) in [
        ([last, top, -0.02], [bow.x - 0.02, bow.y, 0.]),
        ([first, top, -0.02], [aft.x, aft.y, 0.]),
        ([w / 2. + 0.1, y0 - 0.03, 0.], [mid.x, mid.y, 0.1]),
    ] {
        b.add(Rope, beam(from, to, 0.005, 5), 0., 0., 0.);
    }
    let pennant = filled(&shape(&[[0., -0.05, 0.], [0.26, 0., 0.], [0., 0.05, 0.]]), 0.05, 0., [1., 1., 0.]);
    b.add(Enamel, both(pennant), first + 0.01, top + 0.01, -0.02);
    // The sail.
    let fill = [w, high, belly];
    let mut lay = |s: Stuff, m: Shape, z: f32, step: f32| {
        sail.add(s, filled(&m, step, z, fill), 0., cy, 0.02);
    };
    let line = |w: f32, h: f32, r: f32, x: f32, y: f32| {
        let mut s = sheet(w, h, r);
        s.outer.iter_mut().for_each(|p| *p = [p[0] + x, p[1] + y]);
        s
    };
    lay(Ink, line(w, high, 0.095, 0., 0.), 0., 0.1);
    let left = -(w - 0.07) / 2.;
    if wide {
        lay(Line, line(0.012, high - 0.2, 0.004, left + 0.47, 0.), 0.012, 0.1);
        for i in 0..4 {
            let y = high / 2. - 0.24 - i as f32 * 0.16;
            lay(if i > 0 { Line } else { Enamel }, line(0.3, 0.042, 0.02, left + 0.225, y), 0.012, 0.1);
        }
    }
    let x0 = left + pick(0.56, 0.075);
    let most = w - 0.07 - pick(0.66, 0.24);
    let n = if wide { 4 } else { 6 };
    for (i, part) in [1., 0.72, 0.9, 0.6, 0.84, 0.7].into_iter().take(n).enumerate() {
        let y = high / 2. - 0.24 - i as f32 * (high - 0.36) / (n as f32 - 0.4);
        let mut dot = vec![];
        arc(&mut dot, x0 + 0.035, y, 0.035, 0., TAU, 20);
        lay(if i > 0 { Enamel } else { Amber }, Shape::new(dot), 0.012, 0.05);
        let long = most * part;
        lay(if i > 0 { Line } else { Cobalt }, line(long, 0.042, 0.02, x0 + 0.1 + long / 2., y), 0.012, 0.1);
    }
    let title = pick(0.3, 0.24);
    lay(Cobalt, line(title, 0.05, 0.024, left + 0.075 + title / 2., high / 2. - 0.115), 0.012, 0.1);
    lay(Ink, line(0.13, 0.034, 0.016, 0., high / 2. - 0.052), 0.012, 0.1);
    let behind = both(std::mem::take(&mut sail.0));
    sail.0 = behind;
    let face = both(filled(&sheet(w - 0.07, high - 0.07, 0.065), 0.08, 0.006, fill)).at(0., cy, 0.02);
    b.add(
        Brass,
        turned(&[[0., 0.], [0.03, 0.], [0.03, 0.012], [0.02, 0.02], [0., 0.02]], 12, 40.),
        first,
        y0 - 0.2,
        0.055,
    );
    b.add(Brass, turned(&[[0., 0.085], [0.03, 0.085], [0.02, 0.11], [0., 0.115]], 12, 40.), first, y0 - 0.2, 0.055);
    Sailboat { hull: b, sail, face, lantern: v3(first, y0 - 0.145, 0.055) }
}

/// A chat is a ship: a small working coaster with a wheelhouse, a funnel and crates on deck. It sails while the chat
/// works.
pub fn ship() -> (Batch, Vec<Window>) {
    let h = Hull { long: 2.3, broad: 0.72, deep: 0.42, n: 7, stern: 0.7, sheer: 0.13 };
    let (mut b, mut windows) = (Batch::default(), vec![]);
    for (i, p) in h.planks().into_iter().enumerate() {
        b.add([Navy, Navy, Cobalt, Cobalt, Cobalt, Cream, Cobalt][i], p, 0., 0., 0.);
    }
    b.add(Cobalt, h.inside().1, 0., 0., 0.).add(Wood, h.stem(), 0., 0., 0.);
    for s in [-1., 1.] {
        b.add(Cream, h.line(1., s, 0.004, 0.018), 0., 0., 0.);
        b.add(Rope, h.line(0.8, s, 0.016, 0.015), 0., 0., 0.);
        b.add(Snow, h.line(1., s, 0., 0.022), 0., 0.018, 0.);
    }
    let edge = |i: usize| h.at(i as f32 / 20., 0.9, 1., 0.);
    let deck = (0..=20).map(|i| [edge(i).x, edge(i).z]).chain((0..=20).rev().map(|i| [edge(i).x, -edge(i).z]));
    // Both sides meet in one point at the bow.
    let mut deck: Vec<P2> = deck.collect();
    deck.dedup_by(|a, b| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1e-3);
    b.add(Plank, cut(&Shape::new(deck), 0.02, 0.002).turn_x(-FRAC_PI_2), 0., 0.37, 0.);
    let x = -0.62;
    b.add(Cream, boxed(0.62, 0.34, 0.46, 0.04, 0.015), x, 0.56, 0.);
    b.add(Cobalt, boxed(0.68, 0.03, 0.52, 0.04, 0.01), x, 0.745, 0.);
    b.add(Cream, boxed(0.4, 0.27, 0.36, 0.04, 0.015), x + 0.06, 0.895, 0.);
    b.add(Cobalt, boxed(0.5, 0.035, 0.46, 0.05, 0.012), x + 0.06, 1.045, 0.);
    b.add(Snow, boxed(0.47, 0.05, 0.43, 0.05, 0.022), x + 0.06, 1.08, 0.);
    for (w, at, turn) in [
        (0.1, v3(x - 0.03, 0.92, 0.185), 0.),
        (0.1, v3(x + 0.13, 0.92, 0.185), 0.),
        (0.12, v3(x + 0.262, 0.92, 0.07), FRAC_PI_2),
        (0.12, v3(x + 0.262, 0.92, -0.07), FRAC_PI_2),
    ] {
        windows.push(Window::new(0, cut(&sheet(w, 0.13, 0.015), 0.01, 0.003), at, turn));
    }
    for i in 0..3 {
        let x = x - 0.19 + i as f32 * 0.19;
        let glass = turned(&[[0., 0.], [0.042, 0.], [0.042, 0.012], [0., 0.012]], 18, 40.).turn_x(FRAC_PI_2);
        windows.push(Window::new(0, glass, v3(x, 0.58, 0.232), 0.));
        let rim = turned(&[[0.04, 0.], [0.056, 0.], [0.056, 0.016], [0.04, 0.018]], 20, 40.);
        b.add(Brass, rim.turn_x(FRAC_PI_2), x, 0.58, 0.23);
    }
    let funnel =
        [[0., 0.], [0.095, 0.], [0.088, 0.34], [0.098, 0.35], [0.098, 0.37], [0.07, 0.37], [0.07, 0.3], [0., 0.3]];
    b.add(Navy, turned(&funnel, 28, 40.), x - 0.24, 0.75, 0.);
    let band = [[0.0925, 0.], [0.096, 0.005], [0.094, 0.08], [0.0905, 0.085]];
    b.add(Cream, turned(&band, 28, 40.), x - 0.24, 0.92, 0.);
    b.add(Wood, rod(0.02, 1.05, 10, 0.012), 0.12, 0.9, 0.);
    b.add(Wood, bar(0.012, 0.72, 8).turn_z(1.05), 0.4, 0.82, 0.);
    for to in [[0.71, 0.99, 0.], [1.1, 0.6, 0.], [x + 0.06, 1.07, 0.]] {
        b.add(Rope, beam([0.12, 1.4, 0.], to, 0.005, 5), 0., 0., 0.);
    }
    b.add(Brass, ball(0.022, 10), 0.12, 1.43, 0.);
    for (cx, cz, s, y, r, m) in [
        (0.38, -0.1, 0.21, 0., 0.1, Wood),
        (0.37, 0.13, 0.19, 0., -0.15, Plank),
        (0.62, 0.02, 0.2, 0., 0.3, Wood),
        (0.4, 0.02, 0.17, 0.205, 0.4, Plank),
    ] {
        crate_(&mut b, m, v3(cx, 0.395 + y, cz), s, r, [0.012, 0.008], 0.018);
    }
    for i in 0..12 {
        for s in [-1., 1.] {
            let p = h.at(0.36 + i as f32 * 0.054, 0.97, s, -0.03);
            b.add(Cream, bar(0.005, 0.13, 5), p.x, p.y + 0.06, p.z);
        }
    }
    for s in [-1., 1.] {
        let rail = (0..9).map(|i| h.at(0.36 + i as f32 * 0.0743, 0.97, s, -0.03) + v3(0., 0.125, 0.));
        b.add(Cream, pipe(&through(&rail.collect::<Vec<_>>(), 25), 0.007, 5), 0., 0., 0.);
    }
    let buoy = [[0.05, -0.018], [0.085, -0.018], [0.092, 0.], [0.085, 0.018], [0.05, 0.018]];
    b.add(Amber, turned(&buoy, 24, 40.).turn_x(FRAC_PI_2), x + 0.24, 0.6, 0.245);
    (b, windows)
}

/// Where a boat's lantern hangs, and the top of its mast.
pub const LANTERN: [f32; 3] = [-0.3, 0.62, 0.];

/// A sub-chat is the ship's boat: open, in the ship's colors, with a lantern on a short mast. One long.
pub fn boat() -> Batch {
    let h = Hull { long: 1., broad: 0.46, deep: 0.25, n: 4, stern: 0.72, sheer: 0.08 };
    let mut b = Batch::default();
    for (i, p) in h.planks().into_iter().enumerate() {
        b.add([Navy, Cobalt, Cobalt, Cream][i], p, 0., 0., 0.);
    }
    let (inner, back) = h.inside();
    b.add(Wood, inner, 0., 0., 0.).add(Cobalt, back, 0., 0., 0.).add(Wood, h.stem(), 0., 0., 0.);
    for s in [-1., 1.] {
        b.add(Snow, h.line(1., s, 0., 0.024), 0., 0.016, 0.);
    }
    for t in [0.36, 0.64] {
        let p = h.at(t, 0.8, 1., 0.);
        b.add(Plank, boxed(0.12, 0.03, p.z * 2. - 0.02, 0.008, 0.005), p.x, p.y, 0.);
    }
    let [x, top, _] = LANTERN;
    b.add(Wood, rod(0.022, top - 0.08, 8, 0.018), x, top / 2. - 0.02, 0.);
    crate_(&mut b, Plank, v3(0.02, 0.07, 0.), 0.16, 0.2, [0.012, 0.008], 0.018);
    b
}

/// A crate with two bands around it. Its foot is at the place given.
pub fn crate_(b: &mut Batch, m: Stuff, at: V3, s: f32, turn: f32, [r, bevel]: [f32; 2], band: f32) {
    let mid = at + v3(0., s / 2., 0.);
    b.put(m, boxed(s, s, s, r, bevel), mid, [0., turn, 0.], ONE);
    for e in [-1., 1.] {
        let hoop = boxed(s + 0.007, band, s + 0.007, r, 0.003);
        b.put(Navy, hoop, mid + v3(0., e * s * 0.3, 0.), [0., turn, 0.], ONE);
    }
}

/// The gull's body, head and one wing, in parts so that it can look round, flap and hold something.
pub fn gull() -> [Batch; 3] {
    let (mut body, mut head, mut wing) = (Batch::default(), Batch::default(), Batch::default());
    let side = [[0., -0.2], [0.035, -0.17], [0.085, -0.06], [0.1, 0.03], [0.075, 0.12], [0.04, 0.17], [0., 0.19]];
    body.add(Cream, turned(&side, 22, 40.).turn_x(1.25), 0., 0.17, 0.);
    let tail = [[-0.05, 0., 0.01], [0.05, 0., 0.01], [0.03, 0.17, 0.01], [-0.03, 0.17, 0.01]];
    body.add(SteelBlue, cut(&shape(&tail), 0.014, 0.004).turn_x(-1.9), 0., 0.165, -0.12);
    let foot = shape(&[[-0.03, 0., 0.004], [0.03, 0., 0.004], [0., -0.055, 0.01]]);
    for x in [-0.032, 0.032] {
        body.add(Amber, bar(0.007, 0.1, 6), x, 0.06, 0.01);
        body.put(Amber, cut(&foot, 0.008, 0.002).turn_x(-FRAC_PI_2), v3(x, 0.008, 0.02), [0., PI, 0.], ONE);
    }
    head.add(Cream, ball(0.062, 18), 0., 0., 0.);
    head.put(Cream, rod(0.045, 0.1, 14, 0.036), v3(0., -0.055, -0.02), [0.3, 0., 0.], ONE);
    let beak = shape(&[
        [0., 0.018, 0.003],
        [0.085, 0.006, 0.004],
        [0.095, -0.014, 0.006],
        [0.08, -0.012, 0.003],
        [0., -0.018, 0.003],
    ]);
    head.add(Amber, cut(&beak, 0.024, 0.006).at(0., 0., -0.012).turn_y(-FRAC_PI_2), 0., -0.004, 0.052);
    for s in [-1., 1.] {
        head.add(Ink, ball(0.0105, 10), s * 0.043, 0.016, 0.04);
        head.put(Ink, plain(0.026, 0.005, 0.005), v3(s * 0.043, 0.034, 0.043), [0., 0., -s * 0.35], ONE);
    }
    let feathers =
        shape(&[[0., -0.05, 0.02], [0.16, -0.06, 0.03], [0.32, -0.02, 0.005], [0.17, 0.055, 0.03], [0., 0.05, 0.02]]);
    wing.add(SteelBlue, cut(&feathers, 0.014, 0.004).turn_x(-FRAC_PI_2), 0., 0., 0.);
    let tip = shape(&[[0.24, -0.042, 0.004], [0.33, -0.022, 0.004], [0.25, 0.015, 0.004]]);
    wing.add(Ink, cut(&tip, 0.017, 0.004).turn_x(-FRAC_PI_2), 0., 0., 0.);
    [body, head, wing]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::rock;

    fn all() -> Vec<(&'static str, Mesh)> {
        let c = &mut Chance(5);
        let mut out = vec![];
        for (name, t) in [("home", home()), ("desktop", desktop()), ("server", server()), ("laptop", laptop())] {
            let mut m = Mesh::default();
            t.parts.into_iter().for_each(|p| m.join(p.0));
            t.windows.into_iter().for_each(|w| m.join(w.mesh));
            out.push((name, m));
        }
        out.push(("keeper", keeper(c).0.0));
        let (hut, leaf) = quay_house(c);
        out.extend([("hut", hut.0), ("leaf", leaf.0), ("ship", ship().0.0)]);
        for (name, wide) in [("phone", false), ("tablet", true)] {
            let b = sailboat(wide);
            let mut m = b.hull.0;
            m.join(b.sail.0);
            m.join(b.face);
            out.push((name, m));
        }
        out.extend(gull().map(|b| ("gull", b.0)));
        out.push(("rock", rock(2.)));
        out
    }

    #[test]
    fn every_side_faces_the_way_its_light_says() {
        for (name, m) in all() {
            let mut bad = 0;
            for t in m.index.chunks(3) {
                let [a, b, c] = [0, 1, 2].map(|i| m.verts[t[i] as usize]);
                let face = (b.0 - a.0).cross(c.0 - a.0);
                let ok = |n: V3| (n.len() - 1.).abs() < 1e-2 && (face.len() < 1e-9 || n.dot(face.unit()) > 0.);
                bad += usize::from(!(ok(a.1) && ok(b.1) && ok(c.1)));
            }
            assert!(bad * 200 < m.index.len() / 3, "{name}: {bad} of {}", m.index.len() / 3);
        }
    }

    #[test]
    fn they_stay_light_enough_to_draw() {
        let sizes: Vec<(&str, usize)> = all().iter().map(|(n, m)| (*n, m.index.len() / 3)).collect();
        println!("triangles: {sizes:?}");
        assert!(sizes.iter().all(|(_, n)| *n < 30_000), "{sizes:?}");
    }
}
