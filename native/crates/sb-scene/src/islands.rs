//! The scene: islands in a pale blue sea. A lighthouse is a computer: its tower rises while the installer copies, its
//! windows light as setup gets further, and its beam comes out when it's connected. A bridge joins two computers, a
//! flag is an optional setting, a cottage is an account, the boat brings the phone and the kite is a chat.
//!
//! There's one scene for all of setup. A step only gives the parts and the camera new targets, so every change starts
//! from where things are, and any of them can be changed again halfway.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::camera::Camera;
use crate::math::{M4, V3, hex, v3};
use crate::model::{Drawn, Kind, Model, Node, Paint, stand};
use crate::shapes::{Mesh, ball, beam, block, cloth, flat, lathe, merge, outline, rect, slab, tube};
use crate::signs::{Ink, sign_shapes};
use crate::spring::Spring;
use crate::state::{Account, Flag, Link, Setup, Sign, Spot, Step, View};
use crate::stills::{self, Still};

/// Everything that sways repeats after this many seconds.
const LOOP: f32 = 5.;
/// How long the wind goes on after a change, at least.
const WIND: f32 = 3.5;
/// The pier: one page of flags for each `PAGE`, and how far it is from the islands.
const PAGE: f32 = 12.;
const FAR: f32 = 4.6;
const PER_PAGE: usize = 4;
/// The first pole on a page, seen from the middle of the picture, and how far apart they are.
const POLES: [f32; 2] = [-4.45, 2.38];

const HERE: [f32; 2] = [-1.4, 0.];
const ADDED: [f32; 2] = [4.1, -1.7];
const HOST: [f32; 2] = [-10.4, -3.4];
/// The boat out at sea, and moored.
const AWAY: V3 = v3(3.5, 0.06, 2.3);
const DOCK: V3 = v3(1.05, 0.06, 1.95);
/// The kite behind the lighthouse and in the air, and where its line is tied.
const LOW: V3 = v3(-1.62, 0.95, -1.);
const HIGH: V3 = v3(1.35, 3.5, 0.5);
const HAND: V3 = v3(-0.98, 0.3, 1.2);
/// The line for the pennants.
const TOP: V3 = v3(-2.1, 3.12, 0.2);
const FOOT: V3 = v3(-3.36, 0.24, 0.28);

/// What the water needs to know: the islands (x, z, radius, how flat) and the towers (x, y, z, size).
pub const ISLES: [[f32; 4]; 3] =
    [[HERE[0], HERE[1], 2.1, 0.8], [ADDED[0], ADDED[1], 1.45, 0.8], [HOST[0], HOST[1], 1.3, 0.8]];
pub const TOWERS: [[f32; 4]; 3] = [[-1.6, 0.66, -0.1, 1.08], [3.9, 0.5, -1.8, 0.74], [-10.5, 0.48, -3.5, 0.66]];

/// The moving part of the water.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sea {
    /// How far into the sway it is, 0 to 1.
    pub turn: f32,
    pub pan: f32,
    /// How high each tower is, and how bright its lamp.
    pub top: [f32; 3],
    pub lamp: [f32; 3],
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn soft(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn yes(v: bool) -> f32 {
    if v { 1. } else { 0. }
}

#[derive(Clone, Copy)]
struct Paints {
    sand: usize,
    hill: usize,
    cream: usize,
    cobalt: usize,
    enamel: usize,
    navy: usize,
}

/// A small lamp, warm when it's on.
struct Led {
    paint: usize,
    halo: usize,
    warm: [f32; 3],
    shine: [f32; 3],
    on: Spring,
}

struct Glow {
    warm: u32,
    shine: u32,
    gain: f32,
    halo: u32,
    size: f32,
}

const SMALL: Glow = Glow { warm: 0xffb45a, shine: 0xff8c00, gain: 0.85, halo: 0xffb04d, size: 9. };
const WINDOW: Glow = Glow { warm: 0xffc873, shine: 0xff9a1f, gain: 1., halo: 0xffdca6, size: 6. };
const BULB: Glow = Glow { warm: 0xffd37a, shine: 0xffab2e, gain: 1.5, halo: 0xffd795, size: 11. };
const UNLIT: u32 = 0xe9e6dc;

impl Led {
    /// `shape` with its size, and `r` for the size of the glow around it.
    fn new(m: &mut Model, up: Node, at: V3, (shape, size): (usize, V3), r: f32, halo: usize, g: Glow) -> Led {
        let paint = m.paint(Paint::new(UNLIT, 0.3, 1., 0.));
        let bulb = m.put(up, shape, paint, at);
        m.set(bulb, M4::move_to(at) * M4::scale(size));
        let ring = m.paint(Paint::new(g.halo, 1., 0., 0.).kind(Kind::Halo, 0.));
        let node = m.put_light(up, halo, ring, at);
        m.set(node, stand(at + v3(0., 0., r * 0.6), M4::ONE, r * g.size));
        let shine = hex(g.shine).map(|c| c * g.gain);
        Led { paint, halo: ring, warm: hex(g.warm), shine, on: Spring::new(0., 160., 0.7) }
    }

    fn pose(&self, m: &mut Model) {
        let v = self.on.v.max(0.);
        let off = hex(UNLIT);
        let p = &mut m.paints[self.paint];
        p.color = [0, 1, 2].map(|i| mix(off[i], self.warm[i], v.min(1.)));
        p.glow = self.shine.map(|c| c * v);
        m.paints[self.halo].alpha = v * 0.4;
    }
}

/// Where the tower's five sections meet, and how wide it is there.
const CUTS: [f32; 6] = [0., 0.62, 1.02, 1.5, 1.9, 2.3];

fn wide(y: f32) -> f32 {
    0.5 - (y - 0.2) / 2.1 * 0.16
}

struct Tower {
    parts: Vec<Node>,
    top: Node,
    /// How far each section is out, from the bottom up.
    rise: [Spring; 5],
    bulb: Led,
    windows: Vec<Led>,
    pane: usize,
    lamp: Spring,
    /// The beam: held out, and the one turn it makes when the lamp comes on.
    held: Spring,
    once: Spring,
    /// One more turn, brighter, when everything's done.
    party: Spring,
    beam: Node,
    beam_paint: usize,
}

struct Cottage {
    hinge: Node,
    door: Spring,
    windows: Vec<Led>,
}

struct Bridge {
    /// Each piece, how high it belongs, and the slope it has.
    pieces: Vec<(Node, V3, f32, Spring)>,
}

struct Buoy {
    node: Node,
    at: V3,
    up: Spring,
    lamp: Led,
}

struct FlagParts {
    pole: Node,
    cloth: Node,
    linen: usize,
    sign: Node,
    up: Spring,
}

/// A thin line through points: a round piece between each two.
struct Rope {
    pieces: Vec<Node>,
    r: f32,
}

impl Rope {
    fn new(m: &mut Model, up: Node, n: usize, r: f32, stick: usize, paint: usize) -> Rope {
        Rope { pieces: (1..n).map(|_| m.put(up, stick, paint, V3::ZERO)).collect(), r }
    }

    fn set(&self, m: &mut Model, at: impl Fn(f32) -> V3) {
        let n = self.pieces.len() as f32;
        for (i, node) in self.pieces.iter().enumerate() {
            let (a, b) = (at(i as f32 / n), at((i + 1) as f32 / n));
            let along = b - a;
            m.show(*node, along.len() > 1e-5);
            let x = along.cross(v3(0.3, 0.2, 1.)).unit();
            let z = x.cross(along).unit();
            m.set(*node, M4::cols(x * self.r, along, z * self.r, a));
        }
    }
}

pub struct Islands {
    model: Model,
    world: Node,
    /// This computer, the added one, and the home computer when that's another one.
    towers: [Tower; 3],
    bridges: [Bridge; 2],
    cottages: [Cottage; 2],
    buoys: Vec<Buoy>,
    /// What the tower will look like, while it isn't there yet.
    veil: (Node, usize),
    ghost: Spring,
    boat: Node,
    hull: Node,
    sail: Spring,
    screen_paint: usize,
    screen: Spring,
    kite: Node,
    body: Node,
    bows: Vec<Node>,
    tail: Rope,
    line: Rope,
    fly: Spring,
    /// The flags on the pier, one for each sign, and where each stands.
    flags: Vec<FlagParts>,
    spots: [Option<usize>; 10],
    /// The same settings as pennants by the lighthouse, for when the camera is back there.
    pennants: Vec<(Node, V3, Spring)>,
    string: Rope,
    strung: Spring,
    pan: Spring,
    /// The wind: how far into the sway, when it stops, and how hard it blows now.
    time: f32,
    end: f32,
    rate: f32,
}

/// Turns a profile, and puts it in place.
fn island(m: &mut Model, p: &Paints, world: Node, [x, z, r, flat]: [f32; 4], hill: f32) {
    let g = m.joint(world, M4::move_to(v3(x, 0., z)) * M4::scale(v3(1., 1., flat)));
    let sand = [
        [0., 0.26],
        [r * 0.66, 0.255],
        [r * 0.8, 0.225],
        [r * 0.9, 0.165],
        [r * 0.97, 0.08],
        [r, 0.],
        [r * 1.02, -0.1],
        [0., -0.1],
    ];
    let sand = m.mesh(lathe(&sand, 96));
    m.put(g, sand, p.sand, V3::ZERO);
    let top = [
        [0., 0.26 + hill],
        [r * 0.16, 0.255 + hill * 0.985],
        [r * 0.3, 0.25 + hill * 0.9],
        [r * 0.42, 0.24 + hill * 0.68],
        [r * 0.52, 0.23 + hill * 0.4],
        [r * 0.61, 0.23 + hill * 0.14],
        [r * 0.7, 0.235],
        [0., 0.2],
    ];
    let top = m.mesh(lathe(&top, 96));
    m.put(g, top, p.hill, V3::ZERO);
}

/// Shapes that many parts use.
struct Shared {
    ball: usize,
    halo: usize,
    stick: usize,
}

fn tower(m: &mut Model, p: &Paints, k: &Shared, world: Node, [x, y, z, s]: [f32; 4], windows: bool) -> Tower {
    let g = m.joint(world, stand(v3(x, y, z), M4::ONE, s));
    let mut parts = vec![];
    for i in 0..5 {
        let (a, b) = (CUTS[i], CUTS[i + 1]);
        let (ra, rb) = (wide(a), wide(b));
        let profile = if i == 0 {
            vec![
                [0., 0.],
                [0.62, 0.],
                [0.62, 0.12],
                [0.6, 0.155],
                [0.56, 0.17],
                [0.5, 0.2],
                [rb, b - 0.01],
                [rb - 0.008, b],
                [0., b],
            ]
        } else {
            vec![[0., a], [ra - 0.004, a], [ra, a + 0.012], [rb + 0.004, b - 0.012], [rb - 0.008, b], [0., b]]
        };
        let part = m.joint(g, M4::ONE);
        let mesh = m.mesh(lathe(&profile, 72));
        m.put(part, mesh, if i % 2 == 1 { p.cobalt } else { p.cream }, V3::ZERO);
        parts.push(part);
    }
    let door = m.mesh(slab(&rect(0.3, 0.5, 0.15, 0., 0.), 0.04, 0.012, 4));
    m.put(parts[0], door, p.cobalt, v3(0., 0.34, 0.5));
    let knob = m.put(parts[0], k.ball, p.cream, V3::ZERO);
    m.set(knob, stand(v3(0.09, 0.33, 0.55), M4::ONE, 0.022));

    let top = m.joint(g, M4::ONE);
    let deck = [[0., 2.3], [0.4, 2.3], [0.5, 2.33], [0.525, 2.35], [0.525, 2.38], [0.51, 2.395], [0., 2.395]];
    let roof = [
        [0., 3.32],
        [0.03, 3.315],
        [0.05, 3.285],
        [0.035, 3.25],
        [0.07, 3.16],
        [0.2, 3.04],
        [0.4, 2.93],
        [0.43, 2.9],
        [0.42, 2.87],
        [0., 2.87],
    ];
    let cap = m.mesh(merge([lathe(&deck, 72), lathe(&roof, 72)]));
    m.put(top, cap, p.cobalt, V3::ZERO);
    let posts = (0..12).map(|i| {
        let (s, c) = (i as f32 / 12. * TAU).sin_cos();
        tube(0.009, 0.009, 0.17, 8).at(c * 0.48, 2.475, s * 0.48)
    });
    let ring: Vec<[f32; 2]> = (0..=10)
        .map(|i| {
            let (s, c) = (i as f32 / 10. * TAU).sin_cos();
            [0.48 + c * 0.012, 2.56 + s * 0.012]
        })
        .collect();
    let rail = m.mesh(merge(posts.chain([lathe(&ring, 72)])));
    m.put(top, rail, p.cream, V3::ZERO);
    let pane = m.paint(Paint::new(0xdcebff, 0.06, 1., 0.).kind(Kind::Glass, 0.3));
    let glass = m.mesh(lathe(&[[0.28, 2.395], [0.28, 2.875]], 56));
    m.put_light(top, glass, pane, V3::ZERO);
    let bulb = Led::new(m, top, v3(0., 2.62, 0.), (k.ball, v3(0.16, 0.16, 0.16)), 0.16, k.halo, BULB);
    let bulb = Led { on: Spring::new(0., 18., 1.), ..bulb };
    let heights: &[f32] = if windows { &[0.82, 1.26, 1.7, 2.1] } else { &[] };
    let size = v3(0.062, 0.062 * 1.25, 0.062 * 0.45);
    let windows = heights.iter().zip(&parts[1..]);
    let windows = windows.map(|(h, up)| Led::new(m, *up, v3(0., *h, wide(*h)), (k.ball, size), 0.062, k.halo, WINDOW));
    let windows = windows.collect();
    let beam_paint = m.paint(Paint::new(0xffffff, 1., 0., 0.).kind(Kind::Beam, 0.));
    let cone = m.mesh(beam(0.13, 0.95, 0.1, 6.6));
    let beam = m.put_light(top, cone, beam_paint, v3(0., 2.64, 0.));
    Tower {
        parts,
        top,
        rise: [Spring::new(1., 60., 0.95); 5],
        bulb,
        windows,
        pane,
        lamp: Spring::new(0., 22., 1.),
        held: Spring::new(0., 6., 1.),
        once: Spring::new(0., 8., 1.),
        party: Spring::new(0., 5., 1.),
        beam,
        beam_paint,
    }
}

impl Tower {
    fn springs(&mut self) -> impl Iterator<Item = &mut Spring> {
        let own = [&mut self.bulb.on, &mut self.lamp, &mut self.held, &mut self.once, &mut self.party];
        own.into_iter().chain(&mut self.rise).chain(self.windows.iter_mut().map(|w| &mut w.on))
    }

    /// Poses it and says how high it is.
    fn pose(&self, m: &mut Model) -> f32 {
        let mut down = 0.;
        for (i, (part, s)) in self.parts.iter().zip(&self.rise).enumerate() {
            let v = s.v.clamp(0., 1.);
            down += (1. - v) * (CUTS[i + 1] - CUTS[i]);
            m.set(*part, M4::move_to(v3(0., -down - (1. - v) * 0.012, 0.)));
        }
        m.set(self.top, M4::move_to(v3(0., -down, 0.)));
        self.bulb.pose(m);
        self.windows.iter().for_each(|w| w.pose(m));
        let v = self.lamp.v.clamp(0., 1.);
        let pane = &mut m.paints[self.pane];
        pane.glow = hex(0xffc56b).map(|c| c * v * 0.55);
        pane.alpha = 0.3 + v * 0.12;
        let (on, f, end) = (self.held.v, soft(self.once.v), self.party.v.clamp(0., 1.));
        let passing = (f * PI).sin() * (1. - (on * 3.).clamp(0., 1.));
        m.paints[self.beam_paint].alpha = ((on * 1.6).clamp(0., 1.) * (0.42 + 0.5 * end)).max(passing * 0.62);
        let turn = 2.9 - f * TAU - on * 2.35 * (on * 4.).clamp(0., 1.) - soft(end) * TAU;
        m.set(self.beam, stand(v3(0., 2.64, 0.), M4::turn_y(turn), 1.));
        3.3 - down
    }
}

fn cottage(m: &mut Model, p: &Paints, k: &Shared, world: Node, at: V3, turn: f32, roof: usize) -> Cottage {
    let g = m.joint(world, stand(at, M4::turn_y(turn), 0.98));
    let base = m.mesh(block(0.84, 0.1, 0.6, 0.03, 0.01));
    m.put(g, base, p.hill, v3(0., 0.03, 0.));
    let walls = m.mesh(merge([
        block(0.8, 0.54, 0.56, 0.035, 0.014).at(0., 0.3, 0.),
        block(0.12, 0.3, 0.12, 0.02, 0.008).at(0.24, 0.88, -0.1),
    ]));
    m.put(g, walls, p.cream, V3::ZERO);
    let gable = outline(&[[-0.53, 0., 0.035], [0.53, 0., 0.035], [0., 0.43, 0.05]]);
    let top = m.mesh(merge([
        slab(&gable, 0.7, 0.03, 4).at(0., 0.54, -0.35),
        block(0.15, 0.04, 0.15, 0.015, 0.006).at(0.24, 1.04, -0.1),
    ]));
    m.put(g, top, roof, V3::ZERO);
    let hole = m.mesh(slab(&rect(0.2, 0.34, 0.03, 0., 0.), 0.01, 0.003, 4));
    m.put(g, hole, p.navy, v3(0., 0.24, 0.276));
    let hinge = m.joint(g, M4::ONE);
    let door = m.mesh(slab(&rect(0.2, 0.34, 0.03, 0.1, 0.17), 0.02, 0.006, 4));
    m.put(hinge, door, p.enamel, V3::ZERO);
    let frame = m.mesh(slab(&rect(0.17, 0.19, 0.03, 0., 0.), 0.008, 0.003, 4));
    let light = m.mesh(slab(&rect(0.12, 0.14, 0.02, 0., 0.), 0.01, 0.004, 4));
    let windows = [-0.25, 0.25].map(|x| {
        m.put(g, frame, p.enamel, v3(x, 0.37, 0.278));
        Led::new(m, g, v3(x, 0.37, 0.29), (light, v3(1., 1., 1.)), 0.05, k.halo, Glow { size: 5., ..WINDOW })
    });
    Cottage { hinge, door: Spring::new(0., 48., 0.88), windows: windows.into() }
}

/// Pieces that come up out of the water and land one after another.
fn bridge(m: &mut Model, p: &Paints, k: &Shared, world: Node, from: [f32; 2], to: [f32; 2], arch: f32) -> Bridge {
    let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
    let len = dx.hypot(dz);
    let n = (len / 0.42).round() as usize + 2;
    let step = len / n as f32;
    let g = m.joint(world, M4::move_to(v3(from[0], 0., from[1])) * M4::turn_y((-dz).atan2(dx)));
    let high = |t: f32| 0.3 + (t * PI).sin() * arch;
    let ramp = m.mesh(block(0.46, 0.3, 0.74, 0.05, 0.02));
    let ball = ball(0.065);
    let posts = [-0.31, 0.31].into_iter();
    let posts = posts.flat_map(|s| [block(0.1, 0.5, 0.1, 0.025, 0.01).at(0., 0.5, s), ball.clone().at(0., 0.8, s)]);
    let posts = m.mesh(merge(posts));
    for x in [-0.06, len + 0.06] {
        m.put(g, ramp, p.sand, v3(x, 0.17, 0.));
        m.put(g, posts, p.cobalt, v3(x, 0., 0.));
    }
    let pieces = (0..n).map(|i| {
        let (a, b) = (high(i as f32 / n as f32), high((i + 1) as f32 / n as f32));
        let (long, slope) = (step.hypot(b - a), (b - a).atan2(step));
        let at = v3((i as f32 + 0.5) * step, (a + b) / 2., 0.);
        let node = m.joint(g, M4::ONE);
        let mut deck = vec![block(long - 0.012, 0.06, 0.52, 0.014, 0.006)];
        if i % 3 == 1 {
            let h = at.y + 0.3;
            let leg = tube(0.045, 0.05, h, 20).at(0., -h / 2., 0.).moved(M4::turn_z(-slope));
            deck.extend([-0.19, 0.19].map(|s| leg.clone().at(0., 0., s)));
        }
        let deck = m.mesh(merge(deck));
        m.put(node, deck, p.cobalt, V3::ZERO);
        let rail = m.mesh(block(long + 0.012, 0.036, 0.036, 0.012, 0.005));
        for s in [-0.235, 0.235] {
            m.put(node, rail, p.cream, v3(0., 0.3, s));
            let post = m.put(node, k.stick, p.cream, V3::ZERO);
            m.set(post, M4::move_to(v3(0., 0.02, s)) * M4::scale(v3(0.015, 0.28, 0.015)));
        }
        (node, at, slope, Spring::new(0., 58., 0.84))
    });
    Bridge { pieces: pieces.collect() }
}

impl Bridge {
    /// Has as many pieces up as there's real progress. The last one lands when the computer is on.
    fn go(&mut self, link: Link) {
        let all = self.pieces.len();
        let n = if link == Link::On { all } else { (link.part() * (all - 1) as f32) as usize };
        for (i, (.., s)) in self.pieces.iter_mut().enumerate() {
            let on = i < n;
            s.go(yes(on), if on { i as f32 * 0.5 / all as f32 } else { (all - 1 - i) as f32 * 0.3 / all as f32 });
        }
    }

    fn pose(&self, m: &mut Model) {
        for (node, at, slope, s) in &self.pieces {
            let y = mix(-0.62, at.y, s.v);
            m.set(*node, M4::move_to(v3(at.x, y, 0.)) * M4::turn_z(*slope));
        }
    }
}

impl FlagParts {
    fn new(m: &mut Model, p: &Paints, world: Node, sign: Sign, shared: &[usize; 4]) -> FlagParts {
        let pole = m.joint(world, M4::ONE);
        m.put(pole, shared[0], p.cobalt, V3::ZERO);
        m.put(pole, shared[1], p.cream, V3::ZERO);
        m.put(pole, shared[2], p.cream, v3(0., 3., 0.));
        let node = m.joint(pole, M4::ONE);
        let linen = m.paint(Paint::new(0xf8f4ea, 0.85, 0., 0.).kind(Kind::Cloth, 1.));
        m.put(node, shared[3], linen, V3::ZERO);
        let mark = m.joint(node, M4::ONE);
        for (shape, ink, z) in sign_shapes(sign) {
            let paint = match ink {
                Ink::Cobalt => p.cobalt,
                Ink::Enamel => p.enamel,
                Ink::Cream => p.cream,
                Ink::Navy => p.navy,
            };
            let piece = m.mesh(slab(&shape, 0.03, 0.006, 1));
            m.put(mark, piece, paint, v3(0., 0., z));
        }
        FlagParts { pole, cloth: node, linen, sign: mark, up: Spring::new(0., 30., 0.82) }
    }

    /// Hoists the cloth: 0 hangs at the foot, 1 flies at the top. `sway` is the wind, as an angle.
    fn pose(&self, m: &mut Model, i: usize, sway: f32) {
        let v = self.up.v;
        let u = v.clamp(0., 1.);
        let speed = self.up.speed();
        m.set(self.cloth, stand(v3(0.06, 0.92 + v * 1.45, 0.), M4::ONE, mix(0.92, 1., u)));
        let amp = (0.035 + 0.04 * u + 0.1 * (speed.abs() * 0.3).min(1.)) * (0.4 + 0.6 * u);
        // It hangs a little, more on the way up and less on the way down.
        let sag = mix(0.13, 0.02, u) + (speed * 0.3 + 0.5).clamp(0., 1.) * 0.5 - 0.25;
        let phase = (sway * 2. + i as f32) % TAU;
        m.paints[self.linen].glow = [amp, phase, sag];
        let (low, high) = (hex(0xc9d8ee), hex(0xfaf6ec));
        m.paints[self.linen].color = [0, 1, 2].map(|i| mix(low[i], high[i], u));
        // The same wave as in the shader, where the sign is.
        let wave = |x: f32| (x * 4.2 - phase).sin() * amp * (x * 1.5).min(1.);
        let turn = M4::turn_y(-((wave(0.98) - wave(0.58)) / 0.4).atan());
        let at = M4::move_to(v3(0.78, -0.3 - sag * 0.41, wave(0.78) + 0.035));
        m.set(self.sign, at * M4::turn_z(-sag * 1.04) * turn * M4::scale(v3(0.6, 0.6, 0.4)));
    }
}

/// A place on the pennants' line, from the lighthouse down.
fn hang(t: f32) -> V3 {
    let p = TOP + (FOOT - TOP) * t;
    v3(p.x, p.y - (t * PI).sin() * 0.26, p.z)
}

impl Default for Islands {
    fn default() -> Self {
        Islands::new()
    }
}

impl Islands {
    pub fn new() -> Islands {
        let mut model = Model::new();
        let m = &mut model;
        let mut satin = |c, rough, coat| m.paint(Paint::new(c, rough, coat, 0.42));
        let p = Paints {
            sand: satin(0xf3eee3, 0.8, 0.),
            hill: satin(0xd5e2f3, 0.72, 0.),
            cream: satin(0xf4f1ea, 0.5, 0.22),
            cobalt: satin(0x123fae, 0.5, 0.22),
            enamel: satin(0x6394d6, 0.5, 0.22),
            navy: satin(0x0f2a66, 0.5, 0.22),
        };
        let k = Shared {
            ball: m.mesh(ball(1.)),
            halo: m.mesh(flat(&rect(1., 1., 0., 0., 0.))),
            stick: m.mesh(tube(1., 1., 1., 10).at(0., 0.5, 0.)),
        };
        let sea = m.paint(Paint::new(0xffffff, 0.3, 0.35, 0.3).kind(Kind::Water, 1.));
        let plane = m.mesh(flat(&rect(200., 160., 0., 0., 0.)).moved(M4::turn_x(-FRAC_PI_2)));
        m.put_light(0, plane, sea, v3(0., 0., -20.));

        let world = m.joint(0, M4::ONE);
        for (isle, hill) in ISLES.into_iter().zip([0.5, 0.34, 0.3]) {
            island(m, &p, world, isle, hill);
        }
        let towers = [0, 1, 2].map(|i| tower(m, &p, &k, world, TOWERS[i], i == 0));
        let shape = [
            [0.5, 0.2],
            [0.34, 2.3],
            [0.52, 2.34],
            [0.52, 2.4],
            [0.28, 2.42],
            [0.28, 2.87],
            [0.43, 2.9],
            [0.05, 3.28],
            [0., 3.32],
        ];
        let shape = m.mesh(lathe(&shape, 72));
        let [x, y, z, size] = TOWERS[0];
        let air = m.paint(Paint::new(0xeaf2ff, 1., 0., 0.).kind(Kind::Glass, 0.));
        let veil = (m.put_light(world, shape, air, V3::ZERO), air);
        m.set(veil.0, stand(v3(x, y, z), M4::ONE, size * 1.005));
        let cottages = [
            cottage(m, &p, &k, world, v3(-2.72, 0.21, 0.86), 0.22, p.cobalt),
            cottage(m, &p, &k, world, v3(-0.22, 0.21, 0.84), -0.18, p.enamel),
        ];
        let bridges = [
            bridge(m, &p, &k, world, [0.4, -0.42], [2.96, -1.32], 0.34),
            bridge(m, &p, &k, world, [-9.34, -2.95], [-3.0, -0.86], 0.5),
        ];

        // One for each character of a code from the home computer. They wait under the water.
        let float = [
            [0., -0.12],
            [0.1, -0.12],
            [0.15, -0.03],
            [0.15, 0.03],
            [0.11, 0.1],
            [0.05, 0.15],
            [0.035, 0.22],
            [0., 0.22],
        ];
        let float = m.mesh(lathe(&float, 36));
        let buoys = (0..8).map(|i| {
            let t = i as f32 / 7.;
            let node = m.joint(world, M4::ONE);
            m.put(node, float, if i % 2 == 1 { p.cream } else { p.cobalt }, V3::ZERO);
            let at = v3(mix(-8.6, -3.7, t), 0., mix(-1.9, 0.75, t) + 0.35 * (t * PI).sin());
            let lamp = Led::new(m, node, v3(0., 0.25, 0.), (k.ball, v3(0.05, 0.05, 0.05)), 0.05, k.halo, SMALL);
            Buoy { node, at, up: Spring::new(0., 46., 0.8), lamp }
        });
        let buoys = buoys.collect();

        // The boat, with the phone for a sail.
        let boat = m.joint(world, M4::ONE);
        let hull = m.joint(boat, M4::ONE);
        let side = outline(&[[-0.62, 0.3, 0.05], [-0.46, -0.04, 0.14], [0.44, -0.04, 0.16], [0.78, 0.34, 0.05]]);
        let side = m.mesh(slab(&side, 0.42, 0.06, 5));
        m.put(hull, side, p.cobalt, v3(0., 0., -0.21));
        let stripe = outline(&[[-0.615, 0.255, 0.01], [-0.6, 0.215, 0.01], [0.69, 0.215, 0.01], [0.715, 0.255, 0.01]]);
        let trim = m.mesh(merge([
            block(1.1, 0.05, 0.36, 0.02, 0.008).at(0.03, 0.32, 0.),
            slab(&stripe, 0.555, 0.004, 4).at(0., 0., -0.2775),
        ]));
        m.put(hull, trim, p.cream, V3::ZERO);
        let phone = m.joint(hull, stand(v3(0., 0.33, 0.04), M4::ONE, 0.86));
        let shell = m.paint(Paint::new(0x6394d6, 0.42, 0.4, 0.3));
        let case = m.mesh(slab(&rect(0.62, 1.26, 0.1, 0., 0.), 0.07, 0.025, 4).at(0., 0.63, -0.07));
        m.put(phone, case, shell, V3::ZERO);
        let black = m.paint(Paint::new(0x0d1424, 0.1, 1., 0.04));
        let face = m.mesh(flat(&rect(0.58, 1.22, 0.085, 0., 0.)));
        m.put_light(phone, face, black, v3(0., 0.63, 0.002));
        let screen_paint = m.paint(Paint::new(0x0d1424, 0.12, 0.6, 0.05).kind(Kind::Screen, 1.));
        let screen = m.mesh(flat(&rect(0.54, 1.16, 0.07, 0., 0.)));
        m.put_light(phone, screen, screen_paint, v3(0., 0.63, 0.005));

        // The kite, a chat.
        let kite = m.joint(world, M4::ONE);
        let body = m.joint(kite, M4::ONE);
        let pieces = [
            (outline(&[[0., -0.72, 0.02], [0.44, 0.12, 0.02], [0., 0.5, 0.02], [-0.44, 0.12, 0.02]]), 0.025, p.cream),
            (outline(&[[0., -0.7, 0.01], [0.42, 0.12, 0.01], [0., 0.12, 0.01]]), 0.008, p.cobalt),
            (outline(&[[-0.42, 0.12, 0.01], [0., 0.12, 0.01], [0., 0.48, 0.01]]), 0.008, p.enamel),
        ];
        for (shape, d, paint) in pieces {
            let mesh = m.mesh(slab(&shape, d, if d > 0.01 { 0.008 } else { 0.003 }, 3));
            m.put_light(body, mesh, paint, v3(0., 0., if d > 0.01 { 0. } else { 0.03 }));
        }
        let tail = Rope::new(m, world, 40, 0.016, k.stick, p.cobalt);
        let line = Rope::new(m, world, 40, 0.0085, k.stick, p.cream);
        let bow = [
            [[-0.12, -0.06, 0.01], [0., 0., 0.01], [-0.12, 0.06, 0.01]],
            [[0., 0., 0.01], [0.12, -0.06, 0.01], [0.12, 0.06, 0.01]],
        ];
        let bow = m.mesh(merge(bow.map(|b| slab(&outline(&b), 0.016, 0.004, 4))));
        let bows = (0..4).map(|i| m.put(world, bow, if i % 2 == 1 { p.enamel } else { p.cobalt }, V3::ZERO)).collect();
        let peg = m.mesh(lathe(&[[0., 0.3], [0.03, 0.3], [0.035, 0.26], [0.03, 0.], [0., 0.]], 20));
        m.put(world, peg, p.cobalt, HAND - v3(0., 0.24, 0.));

        pier(m, &p, world);
        let pole =
            [[0., 0.], [0.15, 0.], [0.16, 0.02], [0.15, 0.05], [0.06, 0.08], [0.045, 0.12], [0.036, 2.95], [0., 2.95]];
        // The pole and the line the flag goes up on.
        let cord = tube(0.007, 0.007, 2.75, 8).at(0.075, 1.5, 0.02);
        let shared = [m.mesh(lathe(&pole, 32)), m.mesh(cord), m.mesh(ball(0.075)), m.mesh(cloth(1.5, 1.))];
        let flags = Sign::ALL.map(|s| FlagParts::new(m, &p, world, s, &shared)).into();
        let string = Rope::new(m, world, 30, 0.009, k.stick, p.cream);
        let cut = outline(&[[-0.12, 0., 0.008], [0.12, 0., 0.008], [0., -0.32, 0.015]]);
        let cut = m.mesh(slab(&cut, 0.012, 0.004, 4));
        let pennants = (0..10).map(|i| {
            let paint = [p.cobalt, p.cream, p.enamel][i % 3];
            (m.put(world, cut, paint, V3::ZERO), hang(0.06 + i as f32 * 0.088), Spring::new(0., 60., 0.8))
        });
        let pennants = pennants.collect();

        let mut s = Islands {
            model,
            world,
            towers,
            bridges,
            cottages,
            buoys,
            veil,
            ghost: Spring::new(0., 20., 1.),
            boat,
            hull,
            sail: Spring::new(0., 7., 0.96),
            screen_paint,
            screen: Spring::new(0., 60., 1.),
            kite,
            body,
            bows,
            tail,
            line,
            fly: Spring::new(0., 8., 0.86),
            flags,
            spots: [None; 10],
            pennants,
            string,
            strung: Spring::new(0., 80., 1.),
            pan: Spring::new(0., 15., 1.),
            time: 0.,
            end: 0.,
            rate: 0.,
        };
        s.pose();
        s
    }

    /// New targets for everything. `now` puts it all there at once.
    /// True if anything in the picture is different from what it was going to be.
    pub fn apply(&mut self, s: &Setup, now: bool) -> bool {
        let before: Vec<f32> = self.springs().iter().map(|s| s.target()).collect();
        let spots = self.spots;
        let copied = if s.step == Step::Install { Link::Working(s.copied).part() } else { 1. };
        let lamp = s.step != Step::Install && !matches!(s.here, Link::Off | Link::Failed);
        let lit = (s.here.part() * 4. + 0.001).floor() as usize;
        let here = &mut self.towers[0];
        for (i, r) in here.rise.iter_mut().enumerate() {
            r.go((copied * 5. - i as f32).clamp(0., 1.), 0.);
        }
        for (i, w) in here.windows.iter_mut().enumerate() {
            w.on.go(yes(lit > i), 0.);
        }
        here.lamp.go(yes(lamp), 0.);
        here.bulb.on.go(yes(lamp), 0.);
        here.once.go(yes(lamp), if lamp { 0.4 } else { 0. });
        let beam = s.here == Link::On;
        here.held.go(yes(beam), if beam { 0.35 } else { 0. });
        here.party.go(yes(s.step == Step::Done), 0.35);
        self.ghost.go(yes(s.step == Step::Install && copied < 1.), 0.);
        for (i, link) in [s.added, s.host].into_iter().enumerate() {
            let on = link == Link::On;
            self.bridges[i].go(link);
            let t = &mut self.towers[i + 1];
            t.lamp.go(yes(on), if on { 0.75 } else { 0. });
            t.bulb.on.go(yes(on), if on { 0.75 } else { 0. });
            t.held.go(yes(on), if on { 1.1 } else { 0. });
            t.party.go(yes(s.step == Step::Done), 0.5);
        }
        let code = s.code.filter(|_| s.step == Step::Home);
        for (i, b) in self.buoys.iter_mut().enumerate() {
            b.up.go(yes(code.is_some()), i as f32 * 0.04);
            b.lamp.on.go(yes(code.is_some_and(|n| n as usize > i)), 0.);
        }
        for (c, v) in self.cottages.iter_mut().zip([s.claude, s.codex]) {
            c.door.go(yes(v == Account::Waiting), 0.);
            for (i, w) in c.windows.iter_mut().enumerate() {
                let on = v == Account::On;
                w.on.go(yes(on), if on { 0.15 + i as f32 * 0.12 } else { 0. });
            }
        }
        self.sail.go(yes(s.phone), 0.);
        self.screen.go(yes(s.phone), if s.phone { 0.9 } else { 0. });
        self.fly.go(yes(s.chat), 0.);
        for (sign, i) in Sign::ALL.into_iter().zip(0..) {
            let flag = s.flags.iter().find(|f| f.sign == sign);
            self.spots[i] = flag.map(|f| spot(&s.flags, f));
            let on = flag.is_some_and(|f| f.on);
            self.flags[i].up.go(yes(on), 0.);
            self.pennants[i].2.go(yes(on), if on { 0.3 } else { 0. });
        }
        self.strung.go(yes(s.flags.iter().any(|f| f.on)), 0.);
        self.pan.go(if let Step::Options(p) = s.step { -PAGE * (p as f32 + 1.) - FAR } else { 0. }, 0.);
        let moved = self.springs().iter().zip(before).any(|(s, b)| s.target() != b);
        if now {
            self.springs().into_iter().for_each(Spring::rest);
            (self.time, self.end, self.rate) = (0., 0., 0.);
        } else if moved {
            // The water and the wind keep going for a while, and always stop at the same point of their loop, so that
            // the last moving picture is the settled one.
            self.end = self.end.max(((self.time + WIND) / LOOP).ceil() * LOOP);
        }
        self.pose();
        moved || self.spots != spots
    }

    fn springs(&mut self) -> Vec<&mut Spring> {
        let mut v =
            vec![&mut self.sail, &mut self.ghost, &mut self.screen, &mut self.fly, &mut self.strung, &mut self.pan];
        v.extend(self.towers.iter_mut().flat_map(Tower::springs));
        v.extend(self.bridges.iter_mut().flat_map(|b| &mut b.pieces).map(|p| &mut p.3));
        for c in &mut self.cottages {
            v.push(&mut c.door);
            v.extend(c.windows.iter_mut().map(|w| &mut w.on));
        }
        v.extend(self.buoys.iter_mut().flat_map(|b| [&mut b.up, &mut b.lamp.on]));
        v.extend(self.flags.iter_mut().map(|f| &mut f.up));
        v.extend(self.pennants.iter_mut().map(|p| &mut p.2));
        v
    }

    /// Moves everything on by `dt` seconds. False once it's all still.
    pub fn step(&mut self, dt: f32) -> bool {
        let busy = self.springs().into_iter().fold(false, |b, s| s.step(dt) | b);
        let wind = self.blow(dt);
        self.pose();
        busy || wind
    }

    fn blow(&mut self, dt: f32) -> bool {
        let hard = ((self.end - self.time).max(0.) / 1.4).sqrt().min(1.);
        self.rate += (hard - self.rate) * (dt * 4.).min(1.);
        self.time += self.rate * dt;
        if self.end - self.time > 4e-3 {
            return true;
        }
        (self.time, self.end, self.rate) = (0., 0., 0.);
        false
    }

    /// Puts every part where its numbers say.
    fn pose(&mut self) {
        let (boat, way, p) = (self.boat_at(), self.way(), self.kite_at());
        let m = &mut self.model;
        let sway = self.time / LOOP * TAU;
        m.set(self.world, M4::move_to(v3(self.pan.v, 0., 0.)));
        for t in &self.towers {
            t.pose(m);
        }
        self.bridges.iter().for_each(|b| b.pose(m));
        for c in &self.cottages {
            m.set(c.hinge, M4::move_to(v3(-0.1, 0.07, 0.29)) * M4::turn_y(-c.door.v * 1.75));
            c.windows.iter().for_each(|w| w.pose(m));
        }
        for (i, b) in self.buoys.iter().enumerate() {
            let i = i as f32;
            let y = mix(-0.42, 0.02, b.up.v) + (sway + i * 0.8).sin() * 0.018;
            m.set(b.node, M4::move_to(v3(b.at.x, y, b.at.z)) * M4::turn_z((sway + i).sin() * 0.06));
            b.lamp.pose(m);
        }
        m.set(self.boat, stand(boat, M4::turn_y(mix(-0.19, -0.3, self.sail.v) - way * 0.12), 1.));
        let roll = (sway + 0.7).sin() * 0.02 - way * 0.05;
        m.set(self.hull, M4::turn_x((sway + 1.).sin() * 0.022) * M4::turn_z(roll));
        let v = self.ghost.v.clamp(0., 1.);
        m.show(self.veil.0, v > 0.01);
        m.paints[self.veil.1].alpha = v * 0.3;
        m.paints[self.screen_paint].glow = [self.screen.v.max(0.) * 0.82; 3];

        let v = self.fly.v;
        let u = v.clamp(0., 1.);
        // Its line and tail come out as it leaves the lighthouse.
        let loose = (v * 3.).clamp(0., 1.);
        m.set(self.kite, M4::move_to(p));
        let turn = M4::turn_x(-0.12 * v)
            * M4::turn_y(-0.3 * v + (sway + 0.4).sin() * 0.05 * u)
            * M4::turn_z(-0.32 * v - (u * PI).sin() * 0.35 + (sway + 0.6).sin() * 0.05 * u);
        let size = mix(0.55, 1., (v * 2.2).clamp(0., 1.));
        let turn = turn * M4::scale(v3(size, size, size));
        m.set(self.body, turn);
        let foot = turn.point(v3(0., -0.72, 0.)) + p;
        let tail = |a: f32| {
            let x = foot.x - a * 0.35 * u + (a * 7. - sway).sin() * 0.1 * a * u;
            v3(x, foot.y - a * mix(0.3, 1.15, loose), foot.z + a * 0.1 * u)
        };
        self.tail.set(m, tail);
        for (i, b) in self.bows.iter().enumerate() {
            let at = tail((9 + i * 9) as f32 / 39.);
            m.set(*b, stand(at, M4::turn_z(0.3 + i as f32 * 0.5), loose.max(0.01)));
        }
        let tie = turn.point(v3(0., 0.05, 0.)) + p;
        self.line.set(m, |a| {
            let q = tie + (HAND - tie) * ((1. - a) * loose);
            v3(q.x, q.y - (a * PI).sin() * mix(0.5, 0.16, u) * loose, q.z)
        });

        for (i, (f, spot)) in self.flags.iter().zip(self.spots).enumerate() {
            m.show(f.pole, spot.is_some());
            if let Some(n) = spot {
                let x = PAGE * ((n / PER_PAGE) as f32 + 1.) + FAR + POLES[0] + (n % PER_PAGE) as f32 * POLES[1];
                m.set(f.pole, M4::move_to(v3(x, 0.57, 0.1)));
                f.pose(m, i, sway);
            }
        }
        let long = self.strung.v.max(0.);
        self.string.set(m, |t| hang(t * long));
        for (node, at, s) in &self.pennants {
            m.show(*node, s.v > 0.004);
            let size = v3((s.v * 1.5).clamp(0.001, 1.), s.v.max(0.001), 1.);
            m.set(*node, M4::move_to(*at) * M4::turn_y(0.35) * M4::scale(size));
        }
    }

    /// How much the boat is under way, 0 to 1.
    fn way(&self) -> f32 {
        (self.sail.v.clamp(0., 1.) * PI).sin()
    }

    fn boat_at(&self) -> V3 {
        let p = AWAY + (DOCK - AWAY) * self.sail.v;
        v3(p.x, 0.05 + (self.time / LOOP * TAU).sin() * 0.022, p.z + self.way() * 0.35)
    }

    fn kite_at(&self) -> V3 {
        let (v, sway) = (self.fly.v, self.time / LOOP * TAU);
        let u = v.clamp(0., 1.);
        let p = LOW + (HIGH - LOW) * v;
        v3(p.x + (u * PI).sin() * 0.7 + sway.sin() * 0.07 * u, p.y + (sway + 1.).sin() * 0.05 * u, p.z)
    }

    /// Where a name goes, in the scene.
    pub fn place(&self, s: Spot) -> V3 {
        by(s, self.sail.target() != 0., self.boat_at(), self.kite_at()) + v3(self.pan.v, 0., 0.)
    }

    pub fn sea(&self) -> Sea {
        let tops = |t: &Tower| {
            let v = t.rise.map(|s| 1. - s.v.clamp(0., 1.));
            3.3 - (0..5).map(|i| v[i] * (CUTS[i + 1] - CUTS[i])).sum::<f32>()
        };
        let t = &self.towers;
        Sea {
            turn: self.time / LOOP,
            pan: self.pan.v,
            top: [tops(&t[0]), tops(&t[1]), tops(&t[2])],
            lamp: [0, 1, 2].map(|i| t[i].lamp.v.clamp(0., 1.)),
        }
    }

    pub fn meshes(&self) -> &[Mesh] {
        &self.model.meshes
    }

    pub fn drawn(&self) -> Vec<Drawn> {
        self.model.drawn()
    }
}

fn pier(m: &mut Model, p: &Paints, world: Node) {
    let (len, start) = (33., 5.2 + FAR);
    let deck = m.mesh(block(len, 0.14, 1.5, 0.04, 0.016));
    m.put(world, deck, p.cream, v3(start + len / 2., 0.5, -0.1));
    let gap = m.paint(Paint::new(0xd9d3c4, 0.9, 0., 0.));
    let line = flat(&rect(0.018, 1.44, 0., 0., 0.)).moved(M4::turn_x(-FRAC_PI_2));
    let lines = m.mesh(merge((1..60).map(|i| line.clone().at(start + 0.55 * i as f32, 0.5715, -0.1))));
    m.put_light(world, lines, gap, V3::ZERO);
    let post = lathe(&[[0., 0.72], [0.08, 0.72], [0.1, 0.7], [0.1, -0.2], [0., -0.2]], 28);
    let posts = (0..32).map(|i| {
        let z = if i % 2 == 1 { 0.62 } else { -0.82 };
        post.clone().at(start + 0.5 + (i / 2) as f32 * 2., 0., z)
    });
    let posts = m.mesh(merge(posts));
    m.put(world, posts, p.cobalt, V3::ZERO);
}

/// The place on the pier for a flag: its page, then its turn on that page.
/// Where each of the four flags of a page is, once the camera has come to rest there: from and to, 0 to 1 across the
/// window. For clicks on them.
pub fn flags_at(view: &View) -> [[f32; 2]; PER_PAGE] {
    let mut cam = Camera::default();
    cam.aim(&Setup { step: Step::Options(0), ..Default::default() }, view, true);
    let shot = cam.shot([0.; 2], [0.; 2]);
    // From a bit before a pole to the same place before the next one.
    let edge = |n: usize| shot.see(v3(POLES[0] - 0.35 + n as f32 * POLES[1], 1.6, 0.1))[0];
    std::array::from_fn(|n| [edge(n), edge(n + 1)])
}

/// Where a name goes, with the boat and the kite where they are now.
fn by(s: Spot, phone: bool, boat: V3, kite: V3) -> V3 {
    let shore = |i: usize| v3(ISLES[i][0], 0., ISLES[i][1] + ISLES[i][2] * 0.8 + 0.3);
    match s {
        Spot::Here => shore(0),
        // Out of the boat's way while the phone isn't here yet.
        Spot::Added if !phone => shore(1) + v3(-1.15, 0., -0.1),
        Spot::Added => shore(1),
        Spot::Host => shore(2),
        Spot::Claude => v3(-2.72, 0.1, 1.72),
        Spot::Codex => v3(-0.22, 0.1, 1.72),
        Spot::Phone => boat + v3(0.1, 0., 0.45),
        Spot::Chat => kite + v3(0.42, 0.1, 0.),
    }
}

/// `Frame::spots` of the scene at rest, without drawing it: the names can be there before the first picture is. Not for
/// the optional settings, which have no names.
pub fn spots_at(s: &Setup, view: &View) -> [[f32; 2]; 7] {
    let mut cam = Camera::default();
    cam.aim(s, view, true);
    let shot = cam.shot([0.; 2], [0.; 2]);
    let boat = if s.phone { DOCK } else { AWAY };
    let kite = if s.chat { HIGH + v3(0., 1f32.sin() * 0.05, 0.) } else { LOW };
    Spot::ALL.map(|n| shot.see(by(n, s.phone, v3(boat.x, 0.05, boat.z), kite)))
}

/// Where to paint a still so that what's in it is where the scene has it: x, y, width and height in the view's points. The
/// scene is seen from a little further or nearer in windows of another shape, so it's the best match and not exact.
pub fn line_up(s: &Setup, still: &Still, view: &View) -> [f32; 4] {
    let (step, hosted, free) = still.drawn;
    let mut was = Setup { step, ..Default::default() };
    if hosted {
        was.host = Link::On;
    }
    let [w, h] = stills::SIZE;
    let from = View { free: [0., 0., w, free], ..View::full(w, h, 1.) };
    // The big lighthouse and its island, and the other one there is. On the pier: the first and the last pole.
    let far = if hosted { 2 } else { 1 };
    let at: Vec<V3> = match step {
        Step::Options(_) => {
            [0., 3.].into_iter().flat_map(|n| [0.57, 3.5].map(|y| v3(POLES[0] + n * POLES[1], y, 0.1))).collect()
        }
        _ => [0, if step == Step::Account { 0 } else { far }]
            .into_iter()
            .flat_map(|i| {
                let ([x, z, r, flat], [tx, ty, tz, size]) = (ISLES[i], TOWERS[i]);
                [v3(x - r, 0., z), v3(x + r, 0., z), v3(x, 0., z + r * flat), v3(tx, ty + 3.4 * size, tz)]
            })
            .collect(),
    };
    let see = |s: &Setup, v: &View| -> Vec<[f32; 2]> {
        let mut cam = Camera::default();
        cam.aim(s, v, true);
        let shot = cam.shot([0.; 2], [0.; 2]);
        at.iter().map(|p| shot.see(*p)).map(|[x, y]| [x * v.w, y * v.h]).collect()
    };
    // Islands that stand in for the pier are looked at as islands.
    let pier = |s: Step| matches!(s, Step::Options(_));
    let (a, b) = (see(&was, &from), see(if pier(s.step) == pier(step) { s } else { &was }, view));
    let mid = |v: &[[f32; 2]]| [0, 1].map(|i| v.iter().map(|p| p[i]).sum::<f32>() / v.len() as f32);
    let (ma, mb) = (mid(&a), mid(&b));
    let (mut up, mut down) = (0., 0.);
    for (p, q) in a.iter().zip(&b) {
        for i in 0..2 {
            up += (p[i] - ma[i]) * (q[i] - mb[i]);
            down += (p[i] - ma[i]).powi(2);
        }
    }
    let k = up / down;
    [mb[0] - k * ma[0], mb[1] - k * ma[1], w * k, h * k]
}

fn spot(all: &[Flag], f: &Flag) -> usize {
    let n = all.iter().take_while(|o| o.sign != f.sign).filter(|o| o.page == f.page).count();
    f.page as usize * PER_PAGE + n.min(PER_PAGE - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1. / 60.;

    #[test]
    fn a_still_is_painted_where_the_scene_is() {
        let on = Setup { host: Link::On, here: Link::On, ..Default::default() };
        let steps = [Step::Open, Step::Home, Step::Account, Step::Phone, Step::Computers, Step::Chat, Step::Done];
        let no_flags = Setup { flags: vec![], ..setup(Step::Options(0)) };
        let all = steps.map(setup).into_iter().chain([Setup { step: Step::Home, ..on }, no_flags]);
        for s in all.chain((0..3).map(|n| setup(Step::Options(n)))) {
            for (w, h, free) in [(1120., 728., 450.), (1120., 728., 225.), (1440., 868., 590.), (900., 1000., 700.)] {
                let view = View { free: [0., 0., w, free], ..View::full(w, h, 1.) };
                let still = stills::still(&s);
                let [x, y, sw, sh] = line_up(&s, &still, &view);
                let is = spots_at(&s, &view);
                // The names on the shore. In the stills with a home computer they were put a little higher.
                let shore = if still.drawn.1 { vec![1] } else { vec![0, 3, 4] };
                for n in shore.into_iter().filter(|n| still.drawn.0 == s.step && still.spots[*n][0] > 0.) {
                    let [fx, fy] = still.spots[n];
                    let off = [x + fx * sw - is[n][0] * w, y + fy * sh - is[n][1] * h];
                    assert!(off.iter().all(|v| v.abs() < 12.), "{:?} {w}x{h} {free}: {n} {off:?}", s.step);
                }
                assert!((sw / sh - 1120. / 688.).abs() < 1e-3 && sw > 0.3 * w, "{s:?} {sw} {sh}");
            }
        }
    }

    #[test]
    fn names_are_where_the_scene_will_have_them() {
        let mut scene = Islands::new();
        let view = View { free: [0., 0., 1120., 430.], ..View::full(1120., 728., 1.) };
        for step in [Step::Open, Step::Home, Step::Account, Step::Phone, Step::Computers, Step::Chat, Step::Done] {
            for on in [false, true] {
                let host = if on { Link::On } else { Link::Off };
                let s = Setup { phone: on, chat: on, host, ..setup(step) };
                scene.apply(&s, true);
                let mut cam = Camera::default();
                cam.aim(&s, &view, true);
                let shot = cam.shot([0.; 2], [0.; 2]);
                for (is, n) in spots_at(&s, &view).into_iter().zip(Spot::ALL) {
                    let to = shot.see(scene.place(n));
                    assert!((is[0] - to[0]).abs() < 1e-3 && (is[1] - to[1]).abs() < 1e-3, "{s:?} {n:?} {is:?} {to:?}");
                }
            }
        }
    }

    fn setup(step: Step) -> Setup {
        let flags = Sign::ALL.into_iter().zip(0..).map(|(sign, i)| Flag { sign, page: i / 4, on: false }).collect();
        Setup { step, flags, here: Link::On, ..Default::default() }
    }

    /// Runs until it's still, and says how long that took.
    fn run(s: &mut Islands) -> f32 {
        let n = (0..3000).take_while(|_| s.step(DT)).count();
        assert!(n < 3000, "it never stops");
        n as f32 * DT
    }

    fn landed(b: &Bridge) -> usize {
        b.pieces.iter().filter(|p| p.3.v == 1.).count()
    }

    #[test]
    fn a_click_lands_on_the_flag_that_is_drawn_there() {
        // A low picture and a high one: the camera is at another distance.
        for free in [260., 420.] {
            let view = View { free: [0., 0., 1120., free], ..View::full(1120., 720., 1.) };
            let mut s = Islands::new();
            let mut cam = Camera::default();
            for page in 0..2 {
                let st = setup(Step::Options(page));
                s.apply(&st, true);
                s.pose();
                cam.aim(&st, &view, true);
                let shot = cam.shot([0.; 2], [0.; 2]);
                for (n, [from, to]) in flags_at(&view).into_iter().enumerate() {
                    let pole = s.flags[page as usize * PER_PAGE + n].pole;
                    let at = |x| shot.see(s.model.place(pole) + v3(x, 1., 0.))[0];
                    // The pole and the whole cloth.
                    assert!(from < at(0.) && at(1.45) < to, "{free} {n}: {from} {} {} {to}", at(0.), at(1.45));
                }
            }
        }
    }

    #[test]
    fn the_scene_follows_the_state() {
        let mut s = Islands::new();
        let mut st = setup(Step::Options(1));
        st.flags[4].on = true;
        s.apply(&st, true);
        assert_eq!((s.towers[0].lamp.v, s.towers[0].held.v, s.towers[1].lamp.v), (1., 1., 0.));
        assert_eq!((landed(&s.bridges[0]), s.pan.v), (0, -PAGE * 2. - FAR));
        assert_eq!((s.flags[4].up.v, s.flags[5].up.v, s.pennants[4].2.v), (1., 0., 1.));
        st = Setup { step: Step::Done, added: Link::On, phone: true, chat: true, claude: Account::On, ..st };
        s.apply(&st, true);
        assert_eq!((landed(&s.bridges[0]), landed(&s.bridges[1]), s.pan.v), (s.bridges[0].pieces.len(), 0, 0.));
        assert_eq!((s.sail.v, s.fly.v, s.cottages[0].door.v), (1., 1., 0.));
        assert_eq!((s.cottages[0].windows[1].on.v, s.cottages[1].windows[1].on.v), (1., 0.));
        // Joining another home computer: a light for each character.
        st = Setup { step: Step::Home, code: Some(3), here: Link::Working(0.), ..Default::default() };
        s.apply(&st, true);
        let lights: Vec<f32> = s.buoys.iter().map(|b| b.lamp.on.v).collect();
        assert_eq!(lights, [1., 1., 1., 0., 0., 0., 0., 0.]);
        assert!(s.buoys.iter().all(|b| b.up.v == 1.));
        // The installer: half of the tower.
        s.apply(&Setup { step: Step::Install, copied: 0.5, ..Default::default() }, true);
        assert_eq!(s.towers[0].rise.map(|r| r.v), [1., 1., 0.5, 0., 0.]);
        assert_eq!(s.towers[0].lamp.v, 0.);
    }

    #[test]
    fn progress_is_the_real_number_and_holds_when_it_stalls() {
        let lit = |s: &Islands| s.towers[0].windows.iter().filter(|w| w.on.v == 1.).count();
        let mut s = Islands::new();
        let mut st =
            Setup { step: Step::Home, here: Link::Working(0.6), added: Link::Working(0.5), ..setup(Step::Home) };
        s.apply(&st, false);
        run(&mut s);
        assert_eq!((lit(&s), landed(&s.bridges[0]), s.towers[0].held.v), (2, 3, 0.));
        // Nothing new: nothing moves on by itself.
        (st.here, st.added) = (Link::Stalled(0.6), Link::Stalled(0.5));
        s.apply(&st, false);
        assert!(!s.step(DT));
        assert_eq!((lit(&s), landed(&s.bridges[0])), (2, 3));
        (st.here, st.added) = (Link::Failed, Link::Failed);
        s.apply(&st, false);
        run(&mut s);
        assert_eq!((lit(&s), landed(&s.bridges[0]), s.towers[0].lamp.v), (0, 0, 0.));
        for (odd, is) in [(f32::NAN, 0.), (-3., 0.), (7., 1.)] {
            assert_eq!(Link::Working(odd).part(), is);
        }
    }

    #[test]
    fn changing_course_halfway_never_jumps() {
        let mut s = Islands::new();
        s.apply(&setup(Step::Open), true);
        let parts = |s: &Islands| {
            let mut v = vec![s.boat, s.kite, s.towers[0].top, s.flags[1].cloth, s.buoys[3].node];
            v.extend(s.bridges[0].pieces.iter().map(|p| p.0));
            v.into_iter().map(|n| s.model.place(n)).collect::<Vec<_>>()
        };
        let steps = [Step::Options(0), Step::Phone, Step::Options(2), Step::Done, Step::Chat, Step::Open];
        for (i, step) in steps.into_iter().enumerate() {
            let on = i % 2 == 0;
            let mut st = Setup { phone: on, chat: on, added: if on { Link::On } else { Link::Off }, ..setup(step) };
            st.flags[1].on = on;
            let mut last = parts(&s);
            s.apply(&st, false);
            assert_eq!(parts(&s), last, "a new target moves nothing by itself");
            for _ in 0..14 {
                assert!(s.step(DT));
                let at = parts(&s);
                for (a, b) in at.iter().zip(&last) {
                    // The camera's walk along the pier is the fastest thing there is.
                    assert!((*a - *b).len() < 1.4, "{:?}", *a - *b);
                }
                last = at;
            }
        }
        run(&mut s);
    }

    #[test]
    fn it_comes_to_rest_and_the_last_frame_is_the_settled_one() {
        for to in [Step::Open, Step::Options(0), Step::Phone, Step::Computers, Step::Done] {
            let st = Setup { phone: true, chat: true, added: Link::On, ..setup(to) };
            let mut s = Islands::new();
            s.apply(&setup(Step::Options(2)), true);
            s.apply(&st, false);
            let t = run(&mut s);
            assert!((4. ..11.).contains(&t), "{to:?} took {t}");
            let mut there = Islands::new();
            there.apply(&st, true);
            let far = |a: M4, b: M4| (0..16).map(|i| (a.0[i / 4][i % 4] - b.0[i / 4][i % 4]).abs()).fold(0., f32::max);
            let (a, b) = (s.drawn(), there.drawn());
            assert_eq!(a.len(), b.len());
            assert!(a.iter().zip(&b).all(|(a, b)| far(a.at, b.at) < 1e-3 && a.paint == b.paint), "{to:?}");
            assert_eq!(s.sea(), there.sea());
        }
    }
}
