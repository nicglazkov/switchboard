//! The harbor that setup happens in. Every part stands for one thing. A lighthouse is a computer, with a building of its
//! own for each kind; only the home computer has a keeper's house and the big beam. The beam swings to a new device, and
//! that's when the device connects. A sailboat is a phone or a tablet, and its sail is the screen. A ship is a chat, a
//! house on the quay is an account, and a signal flag is an optional setting.
//!
//! There's one scene for all of setup. A step only gives the parts, the light and the camera new targets, so every change
//! starts from where things are, and any of them can be changed again halfway. The evening comes as setup goes on, so the
//! light has more and more to do.
//!
//! The numbers are the preview's (design-lab/setup/js/ideas/islands.js). +x is right, +y is up and +z is toward the
//! camera. Sea level is y = 0.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::camera::Camera;
use crate::flags::{self, BIG as CLOTH_BIG, HALF, POLE};
use crate::harbor::Season;
use crate::look;
use crate::math::{M4, V3, hex, v3};
use crate::model::{self, Drawn, Model, Node, Paint, stand};
use crate::parts::{self, Batch, CUTS, Chance, HUT_DEEP, Stuff, Stuff::*, Tower, ball, bar, boxed, plain, ring, tube};
use crate::routes::{Place, berths};
use crate::scene::{Air, Post, Ray, Scene};
use crate::season::Look;
use crate::shapes::{Mesh, beam, plate, rock, rod, slab, turned};
use crate::spring::Spring;
use crate::stage::Play;
use crate::state::{Account, Device, Kind, Link, Names, Setup, Sign, Spot, Step, View};
use crate::stills::{self, Still};

/// Everything that sways repeats after this many seconds.
const LOOP: f32 = 5.;
/// How long the wind goes on after a change, at least, and while it snows.
const WIND: [f32; 2] = [3.5, 21.];
/// The pier: one page of flags every `PAGE`, how far it is from the islands, and how far apart the flags are.
const PAGE: f32 = 16.;
const FAR: f32 = 7.;
/// Where the pier starts.
const PIER: f32 = 8.6 + FAR;
const GAP: f32 = 3.51;
const PER_PAGE: usize = 4;
/// The first pole on a page, seen from the middle of the picture.
const FIRST: f32 = -1.5 * GAP - 1.1;
const DECK: f32 = 0.57;

const HOME: [f32; 2] = [-1.4, 0.];
const STUDIO: [f32; 2] = [-13.2, -1.6];
const DISK: [f32; 2] = [berths::DISK[0] as f32, berths::DISK[1] as f32];
const TOWER: V3 = v3(-1.6, 0.66, -0.1);
const BIG: f32 = 1.08;
/// Room for four more computers: x, z, radius.
const ISLETS: [[f32; 3]; 4] = [[4.7, -2.3, 1.3], [-6.3, -4.4, 1.25], [8.7, -4.9, 1.3], [1.5, -6.6, 1.2]];
const JETTY: f32 = 1.86;
/// How far ice reaches: the boats and the ship keep clear of it.
const ICE: f32 = 0.95;
/// What the beam points at when there's nothing to point at.
const SEAWARD: V3 = v3(9.5, 1.2, 1.2);
/// The gull on the roof, the socket, and where the gull stands with the plug.
const PERCH: V3 = v3(0.42, 1.36, 0.3);
const SOCKET: V3 = v3(-0.92, 0.26, 1.32);
const STAND: V3 = v3(-1.62, 0.27, 1.42);
const LAMPS: [V3; 5] =
    [v3(0.3, 0.33, 1.72), v3(3.95, 0.33, 1.72), v3(7.6, 0.33, 1.72), v3(-5.65, 0.33, 1.68), v3(-8.1, 0.33, 1.68)];

fn hut_x(i: usize) -> f32 {
    -3.52 - i as f32 * 0.86
}

pub(crate) fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(crate) fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(crate) fn yes(v: bool) -> f32 {
    if v { 1. } else { 0. }
}

/// A lamp: a bulb that starts to shine, and the bloom around it.
pub(crate) struct Led {
    bulb: usize,
    halo: usize,
    warm: [f32; 3],
    shine: [f32; 3],
    pub on: Spring,
}

struct Glow {
    shine: u32,
    gain: f32,
    halo: u32,
    size: f32,
    speed: f32,
    damp: f32,
    warm: u32,
}

const LANTERN: Glow =
    Glow { warm: 0xffdca0, shine: 0xffa83c, gain: 1.5, halo: 0xffc27a, size: 15., speed: 30., damp: 1. };
const BULB: Glow = Glow { warm: 0xffe2a6, shine: 0xffab2e, gain: 1.7, halo: 0xffcf8a, size: 12., speed: 18., damp: 1. };
const SMALL: Glow =
    Glow { warm: 0xffb45a, shine: 0xff8c00, gain: 0.85, halo: 0xffb04d, size: 9., speed: 160., damp: 0.7 };
const UNLIT: u32 = 0xe9e6dc;

/// Gives springs new targets, and remembers if any of them is news.
pub(crate) struct Go {
    pub now: bool,
    pub new: bool,
}

impl Go {
    pub fn to(&mut self, s: &mut Spring, v: f32, wait: f32) {
        self.new |= s.target() != v;
        if self.now { s.jump(v) } else { s.go(v, wait) }
    }
}

/// A round line through moving points, made of short bars.
struct Rope {
    pieces: Vec<Node>,
    r: f32,
}

impl Rope {
    fn show(&self, m: &mut Model, on: bool) {
        self.pieces.iter().for_each(|p| m.show(*p, on));
    }

    fn set(&self, m: &mut Model, at: impl Fn(f32) -> V3) {
        let n = self.pieces.len() as f32;
        for (i, node) in self.pieces.iter().enumerate() {
            let (a, b) = (at(i as f32 / n), at((i + 1) as f32 / n));
            let along = b - a;
            m.show(*node, along.len() > 1e-5);
            let x = along.cross(v3(0.3, 0.2, 1.)).unit();
            let z = x.cross(along).unit();
            m.set(*node, M4::cols(x * self.r, along, z * self.r, (a + b) * 0.5));
        }
    }
}

/// The shapes that many parts share.
#[derive(Clone, Copy)]
pub(crate) struct Basics {
    pub quad: usize,
    pub pool: usize,
    /// A ball that reaches one from its middle.
    pub bulb: usize,
    sticks: [usize; 2],
}

impl Basics {
    pub fn new(m: &mut Model) -> Basics {
        let square = |flat: bool| {
            let q = crate::shapes::flat(&plate(1., 1., 0., 1));
            if flat { q.turn_x(-FRAC_PI_2) } else { q }
        };
        let (quad, pool, bulb) = (m.mesh(square(false)), m.mesh(square(true)), m.mesh(ball(1., 16)));
        Basics { quad, pool, bulb, sticks: [Stuff::Rope, Navy].map(|s| m.mesh(bar(1., 1.02, 7).of(s as u8))) }
    }

    /// Starts on a model that has no parts yet.
    pub fn make(self, mut m: Model) -> Make {
        let world = m.joint(0, M4::ONE);
        let stuff = m.paint(Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Stuff, 1.));
        let Basics { quad, pool, bulb, sticks } = self;
        Make { m, stuff, quad, bulb, pool, sticks, world }
    }
}

/// Builds the model.
pub(crate) struct Make {
    pub m: Model,
    /// The paint of everything made of `Stuff`.
    pub stuff: usize,
    quad: usize,
    bulb: usize,
    pool: usize,
    sticks: [usize; 2],
    pub world: Node,
}

impl Make {
    pub fn put(&mut self, up: Node, b: Batch) -> Node {
        let mesh = self.m.mesh(b.0);
        self.m.put(up, mesh, self.stuff, V3::ZERO)
    }

    fn led(&mut self, up: Node, at: V3, r: f32, shape: Option<usize>, g: &Glow) -> Led {
        let m = &mut self.m;
        let paint = Paint::new(UNLIT, 0.3, 1., 0.);
        let bulb = m.paint(paint);
        let node = m.put(up, shape.unwrap_or(self.bulb), bulb, at);
        if shape.is_none() {
            m.set(node, stand(at, M4::ONE, r));
        }
        let halo = m.paint(Paint::new(g.halo, 1., 0., 0.).kind(model::Kind::Halo, 0.));
        let node = m.put_light(up, self.quad, halo, at);
        m.set(node, stand(at + v3(0., 0., r * 0.6), M4::ONE, r * g.size));
        let shine = hex(g.shine).map(|c| c * g.gain);
        Led { bulb, halo, warm: hex(g.warm), shine, on: Spring::new(0., g.speed, g.damp) }
    }

    /// A pane that lights up.
    pub fn pane(&mut self, up: Node, mesh: usize, at: V3, turn: f32) -> Pane {
        let paint = self.m.paint(Paint::new(0x4a5c84, 0.15, 1., 0.));
        let node = self.m.put_light(up, mesh, paint, at);
        self.m.set(node, stand(at, M4::turn_y(turn), 1.));
        Pane { paint, on: Spring::new(0., 46., 1.) }
    }

    /// A soft patch of light on the ground under a lamp.
    fn pool(&mut self, up: Node, at: V3, r: f32) -> Pool {
        let paint = self.m.paint(Paint::new(0xff9d45, 1., 0., 0.).kind(model::Kind::Pool, 0.));
        let node = self.m.put_light(up, self.pool, paint, at);
        self.m.set(node, stand(at, M4::ONE, r * 2.));
        Pool { paint, on: Spring::new(0., 40., 1.) }
    }

    fn rope(&mut self, n: usize, r: f32, navy: bool) -> Rope {
        let (stick, w, stuff) = (self.sticks[usize::from(navy)], self.world, self.stuff);
        Rope { pieces: (1..n).map(|_| self.m.put(w, stick, stuff, V3::ZERO)).collect(), r }
    }
}

pub(crate) struct Pane {
    paint: usize,
    pub on: Spring,
}

struct Pool {
    paint: usize,
    on: Spring,
}

pub(crate) struct Light {
    parts: Vec<Node>,
    pub node: Node,
    pub at: V3,
    pub turn: f32,
    pub size: f32,
    pub panes: Vec<Pane>,
    pub bulb: Led,
    glass: usize,
    pub lamp: Spring,
    /// How far the folding one is open, and its hinge.
    pub hinge: Option<(Node, V3, Spring)>,
    /// How high its lamp is, before it's sized.
    pub lamp_y: f32,
}

impl Led {
    pub fn pose(&self, m: &mut Model) {
        let (v, off) = (self.on.v.max(0.), hex(UNLIT));
        let p = &mut m.paints[self.bulb];
        p.color = [0, 1, 2].map(|i| mix(off[i], self.warm[i], v.min(1.)));
        p.glow = self.shine.map(|c| c * v);
        m.paints[self.halo].alpha = v * 0.4;
    }
}

impl Pane {
    pub fn pose(&self, m: &mut Model, look: &Look) {
        let (v, dark, bright) = (self.on.v.clamp(0., 1.), hex(0x4a5c84), hex(0xffc983));
        let p = &mut m.paints[self.paint];
        p.color = [0, 1, 2].map(|i| mix(dark[i], bright[i], v));
        p.glow = hex(0xff9a35).map(|c| c * v * (0.75 + 0.55 * look.lamps));
    }
}

impl Light {
    /// The glass round the lamp.
    pub fn shine(&self, m: &mut Model) {
        let v = self.lamp.v.clamp(0., 1.);
        m.paints[self.glass].glow = hex(0xffb75e).map(|c| c * v * 0.7);
        m.paints[self.glass].alpha = 0.22 + v * 0.14;
    }
}

/// Shapes that are drawn in several places.
pub(crate) struct Built {
    parts: Vec<usize>,
    panes: Vec<(usize, usize, V3, f32)>,
    lens: usize,
    glass: usize,
    from: Tower,
}

impl Built {
    pub fn new(m: &mut Model, mut t: Tower) -> Built {
        let parts = std::mem::take(&mut t.parts).into_iter().map(|b| m.mesh(b.0)).collect();
        let panes =
            std::mem::take(&mut t.windows).into_iter().map(|w| (w.part, m.mesh(w.mesh), w.at, w.turn)).collect();
        let [_, r, h] = t.lamp;
        let lens = m.mesh(parts::lens(r, h));
        let [r, h, _] = t.glass;
        let glass = m.mesh(turned(&[[r, -h / 2.], [r, h / 2.]], 40, 60.));
        Built { parts, panes, lens, glass, from: t }
    }

    pub fn put(&self, k: &mut Make, at: V3, turn: f32, size: f32, halo: f32) -> Light {
        let node = k.m.joint(k.world, stand(at, M4::turn_y(turn), size));
        let hinge = self.from.hinge.map(|h| (k.m.joint(node, M4::move_to(h)), h, Spring::new(0., 30., 0.8)));
        let last = self.parts.len() - 1;
        let mut parts = vec![];
        for (i, mesh) in self.parts.iter().enumerate() {
            let up = match &hinge {
                Some((h, ..)) if i == last => *h,
                _ => node,
            };
            let part = k.m.joint(up, M4::ONE);
            k.m.put(part, *mesh, k.stuff, V3::ZERO);
            parts.push(part);
        }
        let panes = self.panes.iter().map(|(p, mesh, at, turn)| k.pane(parts[*p], *mesh, *at, *turn)).collect();
        let [y, r, _] = self.from.lamp;
        let glow = Glow { size: halo, ..BULB };
        let bulb = k.led(parts[last], v3(0., y, 0.), r, Some(self.lens), &glow);
        let glass = k.m.paint(Paint::new(0xdcebff, 0.06, 1., 0.).kind(model::Kind::Glass, 0.22));
        k.m.put_light(parts[last], self.glass, glass, v3(0., self.from.glass[2], 0.));
        let (lamp, lamp_y) = (Spring::new(0., 22., 1.), y);
        Light { parts, node, at, turn, size, panes, bulb, glass, lamp, hinge, lamp_y }
    }
}

struct House {
    panes: Vec<Pane>,
    porch: Led,
    pool: Pool,
}

struct Hut {
    doors: [(Node, V3); 2],
    inside: Pane,
    porch: Led,
    pool: Pool,
    door: Spring,
}

struct Boat {
    node: Node,
    hull: Node,
    wide: bool,
    /// Which berth it's for.
    berth: usize,
    line: Rope,
    face: usize,
    /// How far along its way it should be, and after what wait. `go` follows when it's this boat's turn.
    want: f32,
    wait: f32,
    go: Spring,
    wake: Spring,
    lamp: Led,
}

struct Site {
    at: V3,
    kinds: [(Kind, Light, Spring, f32); 3],
}

struct Buoy {
    node: Node,
    at: V3,
    lamp: Led,
    up: Spring,
}

struct FlagParts {
    sign: Sign,
    pole: Node,
    cloth: Node,
    paint: usize,
    ties: [Node; 3],
    line: Node,
    lamp: Led,
    hoist: Spring,
    roll: Spring,
    lit: Spring,
    hot: Spring,
}

/// Where a device is: its berth or its islet.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Laid {
    id: u64,
    kind: Kind,
    place: usize,
}

/// Computers go to the islets and boats to the berths, in the order they came. Each keeps its place.
fn settle(laid: &mut Vec<Laid>, all: &[Device]) {
    laid.retain(|l| all.iter().any(|d| d.id == l.id && d.kind.boat() == l.kind.boat()));
    for d in all {
        if let Some(l) = laid.iter_mut().find(|l| l.id == d.id) {
            l.kind = d.kind;
            continue;
        }
        let taken = |i: usize| laid.iter().any(|l| l.kind.boat() == d.kind.boat() && l.place == i);
        if let Some(place) = (0..4).find(|i| !taken(*i)) {
            laid.push(Laid { id: d.id, kind: d.kind, place });
        }
    }
}

/// How each kind of lighthouse stands on its islet: its size, its turn and how high it is.
fn stance(k: Kind) -> [f32; 3] {
    match k {
        Kind::Laptop => [1., -0.22, 2.6],
        Kind::Server => [0.98, 0.12, 4.8],
        _ => [1., 0., 3.4],
    }
}

/// The tops of the lighthouses, before they're sized.
fn top_of(k: Kind) -> f32 {
    match k {
        Kind::Laptop => 2.2,
        Kind::Server => 4.34,
        _ => 2.78,
    }
}

/// A spot on the water, and the turn of what's there.
fn afloat(s: Place) -> (V3, f32) {
    (v3(s.x as f32, 0., s.z as f32), -s.f as f32)
}

fn dock(place: usize, wide: bool) -> V3 {
    afloat(berths::boat(place, wide, 1.)).0
}

pub struct Islands {
    model: Model,
    world: Node,
    home: Light,
    studio: Light,
    /// The five sections of the big light, up or not yet.
    rise: [Spring; 5],
    houses: [House; 2],
    sites: Vec<Site>,
    boats: Vec<Boat>,
    ship: Node,
    ship_hull: Node,
    ship_panes: Vec<Pane>,
    mast: Led,
    puffs: Vec<(Node, usize)>,
    sail: Spring,
    gull: Node,
    head: Node,
    wings: [Node; 2],
    cord: Rope,
    plug: Node,
    steal: Spring,
    huts: Vec<Hut>,
    lanterns: Vec<(Led, Pool)>,
    buoys: Vec<Buoy>,
    flags: Vec<FlagParts>,
    pennants: Vec<(Node, Sign, V3, Spring)>,
    rig: Rope,
    string: Spring,
    bank: Node,
    sands: Spring,
    beam: [Node; 2],
    air: usize,
    yaw: Spring,
    pitch: Spring,
    beam_on: Spring,
    spin: Spring,
    hour: Spring,
    spring: Spring,
    autumn: Spring,
    winter: Spring,
    pan: Spring,
    laid: Vec<Laid>,
    accounts: usize,
    /// The wind: how long it still blows, how far it has come, and how hard it blows.
    end: f32,
    time: f32,
    rate: f32,
}

/// Everything that never moves, in pieces that can be left out when they're out of sight.
struct Still0(Vec<Batch>);

impl Still0 {
    fn b(&mut self) -> &mut Batch {
        if self.0.is_empty() {
            self.0.push(Batch::default());
        }
        let n = self.0.len();
        &mut self.0[n - 1]
    }

    fn next(&mut self) {
        self.0.push(Batch::default());
    }
}

pub(crate) fn island(
    b: &mut Batch,
    rnd: &mut Chance,
    [x, z, r, sq]: [f32; 4],
    hill: f32,
    skip: impl Fn(f32, f32, f32) -> bool,
) {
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
    b.add(Sand, turned(&sand, 72, 40.).sized(1., 1., sq), x, 0., z);
    let top = [
        [0., 0.26, 1.],
        [0.2, 0.255, 0.985],
        [0.34, 0.25, 0.9],
        [0.46, 0.24, 0.66],
        [0.55, 0.23, 0.36],
        [0.63, 0.23, 0.12],
    ];
    let mut top: Vec<[f32; 2]> = top.iter().map(|[a, y, h]| [r * a, y + hill * h]).collect();
    top.extend([[r * 0.7, 0.235], [0., 0.2]]);
    b.add(Hill, turned(&top, 72, 40.).sized(1., 1., sq), x, 0., z);
    let n = (r * 11.).round() as usize;
    for i in 0..n {
        let a = i as f32 / n as f32 * TAU + rnd.next() * 0.2;
        let d = r * (0.86 + rnd.next() * 0.16);
        let (px, pz, s) = (x + a.cos() * d, z + a.sin() * d * sq, 0.1 + rnd.next().powi(2) * 0.26);
        if skip(px, pz, a) {
            continue;
        }
        let size = [s * (1. + rnd.next() * 0.5), s * (0.8 + rnd.next() * 0.6), s];
        b.put(Rock, rock((i % 5 + 1) as f32), v3(px, 0.03 + s * 0.2, pz), [0., rnd.next() * 6., 0.], size);
    }
}

fn pile(b: &mut Batch, x: f32, z: f32, y: f32, r: f32) {
    let deep = 0.5;
    b.add(Wood, bar(r, y + deep, 12), x, (y - deep) / 2., z);
    b.add(Slate, bar(r + 0.006, 0.2, 12), x, 0.02, z);
    b.add(Wood, turned(&[[0., 0.], [r, 0.], [r * 0.8, 0.03], [0., 0.04]], 12, 40.), x, y, z);
    parts::cap(b, x, y + 0.02, z, r * 1.12, 0.07);
}

pub(crate) fn planks(b: &mut Batch, x: [f32; 2], y: f32, z: f32, deep: f32) {
    let step = 0.15;
    let n = ((x[1] - x[0] - step / 2.) / step).ceil() as usize;
    for i in 0..n {
        let i7 = i as f32;
        let wood = plain(step - 0.018, 0.045, deep + (i7 * 7.3).sin() * 0.02);
        let at = (x[0] + step / 2. + i7 * step, y + (i7 * 3.1).sin() * 0.004, z + (i7 * 5.7).sin() * 0.008);
        b.add(if i % 3 == 1 { Plank2 } else { Plank }, wood, at.0, at.1, at.2);
    }
}

fn quay(b: &mut Batch, rnd: &mut Chance) {
    let (x0, x1) = (-8.4, -2.95);
    let (w, mid) = (x1 - x0, (x0 + x1) / 2.);
    b.add(Stone, boxed(w, 0.5, 1.42, 0.04, 0.025), mid, 0.06, 1.12);
    for r in 0..2 {
        for i in 0..13 {
            let x = x0 + 0.23 + i as f32 * 0.42 - if r == 1 { 0.1 } else { 0. };
            let stone = boxed(0.405, 0.13, 0.05, 0.012, 0.01);
            b.add(if r == 1 { Stone } else { Pale }, stone, x, 0.1 + r as f32 * 0.145, 1.83);
        }
    }
    b.add(Stone, boxed(w + 0.06, 0.05, 0.16, 0.015, 0.01), mid, 0.325, 1.8);
    let bollard =
        [[0., 0.], [0.055, 0.], [0.05, 0.02], [0.035, 0.05], [0.035, 0.09], [0.06, 0.11], [0.055, 0.14], [0., 0.15]];
    for i in 0..6 {
        let x = hut_x(i) - 0.43;
        b.add(Navy, turned(&bollard, 20, 40.), x, 0.34, 1.72);
        b.add(Stuff::Rope, ring(0.045, 0.013, 18), x, 0.4, 1.72);
    }
    parts::bank(b, rnd, [x0 + 0.1, x1 - 0.1], 0.345, 1.77, [0.07, 0.05, 0.16]);
    parts::bank(b, rnd, [x0 + 0.1, x1 - 0.1], 0.3, 1.5, [0.1, 0.03, 0.3]);
}

fn jetty(b: &mut Batch, rnd: &mut Chance) {
    let (z, end) = (JETTY, 9.75);
    planks(b, [-0.5, end], 0.33, z, 0.5);
    for s in [-1., 1.] {
        parts::bank(b, rnd, [-0.45, end - 0.05], 0.35, z + s * 0.17, [0.085, 0.05, 0.16]);
        b.add(Wood, plain(end + 0.4, 0.06, 0.05), (end - 0.4) / 2., 0.275, z + s * 0.19);
    }
    for i in 0..11 {
        let x = 0.5 + i as f32 * 0.9;
        pile(b, x, z + 0.28, 0.52, 0.058);
        pile(b, x, z - 0.28, 0.42, 0.058);
        for h in [0.4, 0.425, 0.45] {
            b.add(Stuff::Rope, ring(0.063, 0.011, 16), x, h, z + 0.28);
        }
    }
    for x in [2.45, 6.05] {
        for i in 0..4 {
            b.add(Wood, bar(0.011, 0.2, 6).turn_z(FRAC_PI_2), x, 0.28 - i as f32 * 0.1, z + 0.3);
        }
        for s in [-1., 1.] {
            b.add(Wood, bar(0.013, 0.55, 6), x + s * 0.1, 0.16, z + 0.3);
        }
    }
    for (x, y, z, s, r, m) in [
        (2.65, 0.355, 1.76, 0.19, 0.2, Wood),
        (2.86, 0.355, 1.72, 0.15, -0.3, Plank2),
        (2.7, 0.545, 1.75, 0.14, 0.6, Plank),
        (7.65, 0.355, 1.8, 0.2, 0.1, Wood),
    ] {
        parts::crate_(b, m, v3(x, y, z), s, r, [0.01, 0.006], 0.014);
    }
    let barrel = [[0., 0.], [0.066, 0.], [0.082, 0.06], [0.085, 0.1], [0.082, 0.14], [0.066, 0.2], [0., 0.2]];
    for (x, z) in [(4.35, 1.75), (4.53, 1.7)] {
        b.add(Wood, turned(&barrel, 18, 40.), x, 0.355, z);
        for h in [0.045f32, 0.1, 0.155] {
            b.add(Navy, ring(0.083 - (h - 0.1).abs() * 0.16, 0.006, 18), x, 0.355 + h, z);
        }
    }
    for i in 0..3 {
        b.add(Stuff::Rope, ring(0.085 - i as f32 * 0.014, 0.016, 24), 5.9, 0.37 + i as f32 * 0.022, 1.8);
    }
}

fn post(b: &mut Batch, V3 { x, y, z }: V3) {
    b.add(Navy, rod(0.02, 1., 10, 0.015), x, y + 0.5, z);
    b.add(Navy, turned(&[[0., 0.], [0.06, 0.], [0.045, 0.04], [0.02, 0.08], [0., 0.08]], 16, 40.), x, y, z);
    let arm = [[0., 0.96, 0.], [0., 1.1, 0.], [0.16, 1.1, 0.], [0.16, 1.03, 0.]];
    b.add(Navy, tube(&arm, 0.011, 7), x, y, z);
    b.add(Navy, turned(&[[0.03, 0.13], [0.075, 0.07], [0.075, 0.06], [0.02, 0.11]], 16, 40.), x + 0.16, y + 0.9, z);
    parts::cap(b, x + 0.16, y + 0.985, z, 0.07, 0.055);
}

fn pier(still: &mut Still0, rnd: &mut Chance) {
    let (start, end, z) = (PIER, PIER + 45., -0.1);
    // In pieces, because only some of it can be seen at a time.
    const PIECES: usize = 5;
    let long = (end - start) / PIECES as f32;
    for p in 0..PIECES {
        still.next();
        let b = still.b();
        let (x0, x1) = (start + p as f32 * long, start + (p + 1) as f32 * long);
        let from = ((x0 - start) / 0.19).ceil() as usize;
        for i in (from..).take_while(|i| start + (*i as f32) * 0.19 < x1) {
            let n = i as f32;
            let wood = plain(0.168, 0.06, 1.5 + (n * 7.3).sin() * 0.03);
            let at = (start + n * 0.19, DECK - 0.03 + (n * 3.1).sin() * 0.004, z + (n * 5.7).sin() * 0.01);
            b.add(if i % 4 == 1 { Plank2 } else { Plank }, wood, at.0, at.1, at.2);
        }
        for s in [-0.6, 0.6] {
            b.add(Wood, plain(long, 0.1, 0.08), (x0 + x1) / 2., DECK - 0.11, z + s);
        }
        for i in 0..19 {
            let x = start + 0.4 + i as f32 * 2.38;
            if !(x0..x1).contains(&x) {
                continue;
            }
            for s in [-1., 1.] {
                pile(b, x, z + s * 0.74, if s > 0. { 0.72 } else { 0.74 }, 0.085);
                for h in [0.6, 0.63] {
                    b.add(Stuff::Rope, ring(0.09, 0.013, 18), x, h, z + s * 0.74);
                }
            }
            let at = |j: usize| {
                let t = j as f32 / 6.;
                [x + t * 2.38, 0.7 - (t * PI).sin() * 0.13, -0.84]
            };
            b.add(Stuff::Rope, tube(&std::array::from_fn::<_, 7, _>(at), 0.013, 6), 0., 0., 0.);
        }
        for s in [-0.62, 0.55] {
            parts::bank(b, rnd, [x0, x1], DECK, z + s, [0.12, 0.06, 0.42]);
        }
    }
}

pub(crate) fn sea() -> Paint {
    Paint::new(0xffffff, 0.26, 0.4, 0.28).kind(model::Kind::Water, 1.)
}

/// The land across the bay.
pub(crate) fn land(b: &mut Batch) {
    for (x, z, a, high, c) in [(-26., -52., 34., 4.6, 1.), (22., -56., 44., 6.2, 2.), (2., -60., 30., 3.4, 3.)] {
        let mut p = vec![[-a / 2., -1., 0.]];
        for i in 0..=14 {
            let t = i as f32 / 14.;
            let y: f32 = (t * PI).sin() * high * (0.62 + 0.38 * (t * 9. + c * 2.).sin()) * 0.62;
            p.push([(t - 0.5) * a, y.max(-0.5), 0.8]);
        }
        p.push([a / 2., -1., 0.]);
        p.reverse();
        b.add(Far, slab(&parts::shape(&p), 0.5, 0.1, 1), x, 0., z);
    }
}

/// How high the ground of the home island is.
fn ground(x: f32, z: f32) -> f32 {
    let d = (x - HOME[0]).hypot((z - HOME[1]) / 0.82) / 2.15;
    let at = |list: &[[f32; 2]]| {
        let w = list.windows(2).find(|w| d <= w[1][0]);
        w.map_or(0., |w| mix(w[0][1], w[1][1], (d - w[0][0]) / (w[1][0] - w[0][0])))
    };
    let sand = at(&[[0., 0.26], [0.66, 0.255], [0.8, 0.225], [0.9, 0.165], [1., 0.]]);
    let hill =
        [[0., 0.68], [0.2, 0.67], [0.34, 0.628], [0.46, 0.517], [0.55, 0.38], [0.63, 0.28], [0.7, 0.235], [0.71, 0.]];
    sand.max(at(&hill))
}

/// The line for the pennants, from the home light down to the shore.
fn hang(t: f32) -> V3 {
    v3(-1.92, 3.2, 0.28).lerp(v3(-3.3, 0.4, 0.7), t) - v3(0., (t * PI).sin() * 0.24, 0.)
}

/// All the flakes in one shape. Every one has a twin half a box above it.
pub(crate) fn flakes() -> Mesh {
    let (mut m, mut c) = (Mesh::default(), Chance(7));
    for _ in 0..700 {
        let (x, y, z) = ((c.next() - 0.5) * 26., c.next() * 4.5, -7. + c.next() * 16.);
        let kind = c.next();
        let phase = c.next();
        let size = match kind {
            k if k < 0.78 => 0.45 + c.next() * 0.5,
            k if k < 0.95 => 1.3 + c.next() * 0.6,
            _ => 3. + c.next() * 1.6,
        };
        for y in [y, y + 4.5] {
            let i = m.verts.len() as u32;
            for (a, b) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                m.verts.push((v3(x, y, z), v3(a, b, phase), (size / 5. * 127.) as u8));
            }
            m.index.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
        }
    }
    m
}

impl Default for Islands {
    fn default() -> Self {
        Self::new()
    }
}

impl Islands {
    pub fn new() -> Islands {
        let mut m = Model::new();
        let basics = Basics::new(&mut m);
        let mut k = basics.make(m);
        let (world, stuff, bulb) = (k.world, k.stuff, basics.bulb);

        // The sea, and everything on it that never moves.
        let sea = k.m.paint(sea());
        let water = k.m.mesh(crate::shapes::flat(&plate(260., 200., 0., 1)).turn_x(-FRAC_PI_2));
        k.m.put_light(0, water, sea, v3(0., 0., -40.));
        let (mut still, mut rnd) = (Still0(vec![]), Chance(11));
        let front = |x: f32, z: f32, _: f32| z > 0.55 && x > -3.3 && x < 1.2;
        island(still.b(), &mut rnd, [HOME[0], HOME[1], 2.15, 0.82], 0.42, front);
        let b = still.b();
        b.add(Wood, boxed(0.13, 0.46, 0.13, 0.015, 0.01), SOCKET.x, SOCKET.y + 0.1, SOCKET.z);
        b.add(Brass, boxed(0.03, 0.13, 0.11, 0.015, 0.006), SOCKET.x - 0.072, SOCKET.y + 0.22, SOCKET.z);
        b.add(Navy, boxed(0.16, 0.025, 0.16, 0.01, 0.006), SOCKET.x, SOCKET.y + 0.34, SOCKET.z);
        still.next();
        island(still.b(), &mut rnd, [STUDIO[0], STUDIO[1], 2.15, 0.82], 0.42, |_, z, _| z > -0.9);
        for [x, z, r] in ISLETS {
            still.next();
            island(still.b(), &mut rnd, [x, z, r, 0.8], 0.2, |_, _, a| (0.55..0.8).contains(&a.sin()));
            let foot = [[0., 0.38], [0.78, 0.38], [0.8, 0.36], [0.82, 0.2], [0., 0.2]];
            still.b().add(Stone, turned(&foot, 10, 20.), x, 0.08, z - 0.1);
        }
        still.next();
        quay(still.b(), &mut rnd);
        LAMPS[3..].iter().for_each(|p| post(still.b(), *p));
        still.next();
        jetty(still.b(), &mut rnd);
        LAMPS[..3].iter().for_each(|p| post(still.b(), *p));
        pier(&mut still, &mut rnd);
        still.0.into_iter().for_each(|b| {
            k.put(world, b);
        });
        let mut far = Batch::default();
        land(&mut far);
        let far = k.m.mesh(far.0);
        k.m.put_light(world, far, stuff, V3::ZERO);

        // The sand banks of the disk image.
        let bank = k.m.joint(world, M4::ONE);
        let mut b = Batch::default();
        let sand = [[0., 0.018], [1., 0.017], [1.08, 0.006], [1.12, -0.01], [0., -0.01]];
        for s in [-1.6, 1.6] {
            b.add(Sand, turned(&sand, 72, 40.), DISK[0] + s, 0., DISK[1]);
        }
        let arrow = parts::shape(&[
            [-0.05, -0.11, 0.02],
            [0.01, -0.11, 0.02],
            [0.09, 0., 0.02],
            [0.01, 0.11, 0.02],
            [-0.05, 0.11, 0.02],
            [0.03, 0., 0.01],
        ]);
        for i in 0..3 {
            let x = DISK[0] - 0.19 + i as f32 * 0.18;
            b.add(Cobalt, slab(&arrow, 0.05, 0.014, 1).turn_x(-FRAC_PI_2), x, 0., DISK[1]);
        }
        k.put(bank, b);

        // The lighthouses. Under the rock of each islet, one of every kind waits.
        let homes = Built::new(&mut k.m, parts::home());
        let home = homes.put(&mut k, TOWER, 0., BIG, BULB.size);
        let studio = homes.put(&mut k, v3(STUDIO[0] - 0.2, TOWER.y, STUDIO[1] - 0.1), 0., BIG, BULB.size);
        let (body, panes) = parts::keeper(&mut rnd);
        let body = k.m.mesh(body.0);
        let panes: Vec<(usize, V3, f32)> = panes.into_iter().map(|w| (k.m.mesh(w.mesh), w.at, w.turn)).collect();
        let houses = [v3(0.32, 0.235, 0.42), v3(STUDIO[0] + 1.72, 0.235, STUDIO[1] + 0.42)].map(|at| {
            let node = k.m.joint(world, stand(at, M4::turn_y(-0.2), 0.98));
            k.m.put(node, body, stuff, V3::ZERO);
            let panes = panes.iter().map(|(mesh, at, turn)| k.pane(node, *mesh, *at, *turn)).collect();
            let porch = k.led(node, v3(0.2, 0.56, 0.44), 0.03, None, &Glow { size: 13., halo: 0xffb04d, ..LANTERN });
            House { panes, porch, pool: k.pool(node, v3(0.05, 0.02, 0.75), 0.75) }
        });
        let built =
            [(Kind::Laptop, parts::laptop()), (Kind::Desktop, parts::desktop()), (Kind::Server, parts::server())]
                .map(|(kind, t)| (kind, Built::new(&mut k.m, t)));
        let sites = ISLETS
            .iter()
            .map(|[x, z, _]| {
                let kinds = [0, 1, 2].map(|i| {
                    let (kind, b) = &built[i];
                    let [size, turn, high] = stance(*kind);
                    (*kind, b.put(&mut k, v3(*x, 0.44, z - 0.1), turn, size, 15.), Spring::new(0., 20., 0.86), high)
                });
                Site { at: v3(*x, 0.44, *z), kinds }
            })
            .collect();

        // The big beam and the air it shines through.
        let shaft = k.m.mesh(beam(0.13, 1.32, 0.1, 9.));
        let air = k.m.paint(Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Beam, 0.));
        let beam = [(); 2].map(|_| k.m.put_light(world, shaft, air, V3::ZERO));

        // The quay's houses.
        let (body, leaf) = parts::quay_house(&mut rnd);
        let (body, leaf) = (k.m.mesh(body.0), k.m.mesh(leaf.0));
        let glass = k.m.mesh(slab(&plate(0.36, 0.42, 0.01, 1), 0.006, 0.001, 1));
        let front = HUT_DEEP / 2.;
        let huts = (0..6)
            .map(|i| {
                let node = k.m.joint(world, M4::move_to(v3(hut_x(i), 0.31, 1.02)));
                k.m.put(node, body, stuff, V3::ZERO);
                let doors = [-1f32, 1.].map(|s| {
                    let at = v3(s * 0.19, 0.3, front + 0.03);
                    let hinge = k.m.joint(node, M4::move_to(at));
                    let l = k.m.put(hinge, leaf, stuff, V3::ZERO);
                    if s > 0. {
                        k.m.set(l, stand(v3(0., 0., 0.02), M4::turn_y(PI), 1.));
                    }
                    (hinge, at)
                });
                let inside = k.pane(node, glass, v3(0., 0.3, front + 0.022), 0.);
                let porch = Glow { halo: 0xffb04d, ..LANTERN };
                let porch = k.led(node, v3(0., 0.8, front + 0.13), 0.022, None, &porch);
                let pool = k.pool(node, v3(0., 0.04, front + 0.3), 0.5);
                Hut { doors, inside, porch, pool, door: Spring::new(0., 40., 0.85) }
            })
            .collect();
        let lanterns = LAMPS
            .iter()
            .map(|p| {
                let led = k.led(world, *p + v3(0.16, 0.95, 0.), 0.035, None, &Glow { gain: 1.7, ..LANTERN });
                (led, k.pool(world, *p + v3(0.16, 0.045, 0.), 0.62))
            })
            .collect();

        // A phone and a tablet for each berth.
        let kinds = [false, true].map(|wide| {
            let b = parts::sailboat(wide);
            (wide, k.m.mesh(b.hull.0), k.m.mesh(b.sail.0), k.m.mesh(b.face), b.lantern)
        });
        let boats = (0..4)
            .flat_map(|berth| kinds.map(|b| (berth, b)))
            .map(|(berth, (wide, body, sail, screen, lantern))| {
                let node = k.m.joint(world, M4::ONE);
                let hull = k.m.joint(node, M4::ONE);
                k.m.put(hull, body, stuff, V3::ZERO);
                k.m.put_light(hull, sail, stuff, V3::ZERO);
                let face = k.m.paint(Paint::new(0xf6f3ea, 0.8, 0., 0.));
                k.m.put(hull, screen, face, V3::ZERO);
                Boat {
                    node,
                    hull,
                    wide,
                    berth,
                    line: k.rope(18, 0.009, false),
                    face,
                    want: 0.,
                    wait: 0.,
                    go: Spring::new(0., 3., 1.),
                    wake: Spring::new(0., 24., 1.),
                    lamp: k.led(hull, lantern, 0.026, None, &Glow { halo: 0xffb04d, ..LANTERN }),
                }
            })
            .collect();

        // The ship, with smoke.
        let (body, panes) = parts::ship();
        let ship = k.m.joint(world, M4::ONE);
        let ship_hull = k.m.joint(ship, M4::ONE);
        k.put(ship_hull, body);
        let ship_panes = panes
            .into_iter()
            .map(|w| {
                let mesh = k.m.mesh(w.mesh);
                k.pane(ship_hull, mesh, w.at, w.turn)
            })
            .collect();
        let glow = Glow { size: 16., gain: 1.6, halo: 0xffb04d, speed: 160., damp: 0.7, ..LANTERN };
        let mast = k.led(ship_hull, v3(0.12, 1.36, 0.05), 0.024, None, &glow);
        let puffs = (0..5)
            .map(|_| {
                let paint = k.m.paint(Paint::new(0xeef1f6, 1., 0., 0.).kind(model::Kind::Glass, 0.));
                (k.m.put_light(ship, bulb, paint, V3::ZERO), paint)
            })
            .collect();

        // The gull, the plug and its cord.
        let cord = k.rope(44, 0.02, true);
        let mut b = Batch::default();
        let side =
            [[0., -0.15], [0.02, -0.15], [0.03, -0.08], [0.055, -0.05], [0.058, 0.02], [0.05, 0.035], [0., 0.035]];
        b.add(Cream, turned(&side, 20, 40.).turn_z(-FRAC_PI_2), 0., 0., 0.);
        for s in [-0.024, 0.024] {
            b.add(Brass, bar(0.009, 0.075, 8).turn_z(FRAC_PI_2), 0.07, 0., s);
        }
        let plug = k.put(world, b);
        let [body, skull, wing] = parts::gull();
        let gull = k.m.joint(world, M4::ONE);
        k.put(gull, body);
        let head = k.m.joint(gull, M4::ONE);
        k.put(head, skull);
        let wings = [-1., 1.].map(|s| {
            let node = k.m.joint(gull, M4::ONE);
            k.put(node, Batch(wing.0.clone().sized(s, 1., 1.)));
            node
        });

        // A buoy for each character of a code from the home computer.
        let body = [0, 1].map(|i| {
            let mut b = Batch::default();
            let float = [[0., -0.14], [0.12, -0.14], [0.19, -0.04], [0.19, 0.03], [0.14, 0.11], [0., 0.12]];
            b.add(if i == 1 { Cream } else { Cobalt }, turned(&float, 28, 40.), 0., 0., 0.);
            for j in 0..4 {
                let (s, c) = (j as f32 * FRAC_PI_2 + 0.78).sin_cos();
                let (a, z) = (v3(c * 0.11, 0.1, s * 0.11), v3(c * 0.035, 0.34, s * 0.035));
                b.add(Navy, crate::shapes::strut(a, z, 0.009, 6), 0., 0., 0.);
            }
            b.add(Brass, ring(0.045, 0.01, 16), 0., 0.34, 0.).add(Navy, ring(0.085, 0.007, 18), 0., 0.2, 0.);
            k.m.mesh(b.0)
        });
        let buoys = (0..8)
            .map(|i| {
                let at = afloat(berths::buoy(i)).0;
                let node = k.m.joint(world, M4::ONE);
                k.m.put(node, body[i % 2], stuff, V3::ZERO);
                Buoy {
                    node,
                    at,
                    lamp: k.led(node, v3(0., 0.38, 0.), 0.045, None, &SMALL),
                    up: Spring::new(0., 46., 0.8),
                }
            })
            .collect();

        // The flags, and the same settings as small pennants on a line from the home light.
        let pole = k.m.mesh(flags::pole().0);
        let [tie, knot] = flags::ties().map(|t| k.m.mesh(t));
        let line = k.m.mesh(bar(0.0055, 1., 6).of(Stuff::Rope as u8));
        let flags = Sign::ALL.map(|sign| {
            let node = k.m.joint(world, M4::ONE);
            k.m.put(node, pole, stuff, V3::ZERO);
            let cloth = k.m.joint(node, M4::ONE);
            let paint = k.m.paint(Paint::new(0xffffff, 0.82, 0., 0.).kind(model::Kind::Cloth, 1.));
            let mesh = k.m.mesh(flags::cloth(sign));
            k.m.put(cloth, mesh, paint, V3::ZERO);
            let at = [(tie, v3(0.075, -0.3, 0.)), (tie, v3(0.075, 0.3, 0.)), (knot, v3(0.075, -0.3, 0.1))];
            let lamp =
                Glow { warm: 0xffe0a0, shine: 0xffb040, gain: 1.6, halo: 0xffcf8a, size: 13., speed: 60., damp: 1. };
            FlagParts {
                sign,
                pole: node,
                cloth,
                paint,
                ties: at.map(|(mesh, at)| k.m.put(cloth, mesh, stuff, at)),
                line: k.m.put(node, line, stuff, V3::ZERO),
                lamp: k.led(node, v3(0.4, 0.15, 0.215), 0.038, None, &lamp),
                hoist: Spring::new(0., 34., 0.9),
                roll: Spring::new(0., 26., 0.92),
                lit: Spring::new(0., 40., 1.),
                hot: Spring::new(0., 120., 1.),
            }
        });
        let cut = parts::shape(&[[-0.12, 0., 0.008], [0., -0.3, 0.015], [0.12, 0., 0.008]]);
        let cut = [Cobalt, Amber, Enamel, Cream].map(|s| k.m.mesh(slab(&cut, 0.012, 0.004, 1).of(s as u8)));
        let pennants = Sign::ALL
            .into_iter()
            .enumerate()
            .map(|(i, sign)| {
                let at = hang(0.06 + i as f32 * 0.088);
                (k.m.put(world, cut[i % 4], stuff, at), sign, at, Spring::new(0., 60., 0.8))
            })
            .collect();
        let rig = k.rope(30, 0.008, false);

        // Last, so that it falls in front of the rest.
        let snow = k.m.paint(Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Flake, 1.));
        let falling = k.m.mesh(flakes());
        k.m.put_light(0, falling, snow, V3::ZERO);

        let one = |stiff: f32| Spring::new(0., stiff, 1.);
        let mut s = Islands {
            model: k.m,
            world,
            home,
            studio,
            rise: [Spring::new(1., 60., 0.95); 5],
            houses,
            sites,
            boats,
            ship,
            ship_hull,
            ship_panes,
            mast,
            puffs,
            sail: one(4.2),
            gull,
            head,
            wings,
            cord,
            plug,
            steal: one(3.2),
            huts,
            lanterns,
            buoys,
            flags: flags.into(),
            pennants,
            rig,
            string: one(80.),
            bank,
            sands: one(9.),
            beam,
            air,
            yaw: Spring::new(-0.12, 9., 1.),
            pitch: Spring::new(-0.06, 11., 1.),
            beam_on: one(16.),
            spin: one(4.5),
            hour: one(2.6),
            spring: one(5.),
            autumn: one(5.),
            winter: one(5.),
            pan: one(15.),
            laid: vec![],
            accounts: 0,
            end: 0.,
            time: 0.,
            rate: 0.,
        };
        s.pose();
        s
    }

    /// Moves everything to match the state: at once with `now`, or by springs that keep the speed they have. True if
    /// anything goes somewhere new.
    pub fn apply(&mut self, s: &Setup, now: bool) -> bool {
        let g = &mut Go { now, new: false };
        let failed = s.failed();
        let install = s.step == Step::Install;
        let here = if install { yes(s.copied >= 1.) } else { yes(!matches!(s.here, Link::Off | Link::Failed)) };
        // Only the home computer has the beam.
        let beams = yes(s.here == Link::On && !s.joining());
        let other = yes(s.code.is_some() || s.host == Link::On);
        let hour = match s.step {
            Step::Disk | Step::Install => 0.,
            Step::Open => 0.08,
            Step::Home => 0.3,
            Step::Options(_) => 0.48,
            Step::Account => 0.66,
            Step::Phone => 0.8,
            Step::Computers => 0.9,
            Step::Chat | Step::Done => 1.,
        };
        g.to(&mut self.hour, hour, 0.);
        g.to(&mut self.spring, yes(s.season == Season::Spring), 0.);
        g.to(&mut self.autumn, yes(s.season == Season::Autumn), 0.);
        g.to(&mut self.winter, yes(s.season == Season::Winter), 0.);
        let copied = if s.copied.is_finite() { s.copied.clamp(0., 1.) } else { 0. };
        for (i, r) in self.rise.iter_mut().enumerate() {
            g.to(r, if install { (copied * 5. - i as f32).clamp(0., 1.) } else { 1. }, 0.);
        }
        let lit = if install { copied } else { s.here.part() };
        for (i, p) in self.home.panes.iter_mut().enumerate() {
            g.to(&mut p.on, yes(lit >= (i + 1) as f32 / 4.), 0.);
        }
        g.to(&mut self.home.lamp, here, 0.);
        g.to(&mut self.home.bulb.on, here, 0.);
        for p in &mut self.studio.panes {
            g.to(&mut p.on, other, 0.);
        }
        g.to(&mut self.studio.lamp, other, 0.);
        g.to(&mut self.studio.bulb.on, other, 0.);
        for (h, on, wait) in [(0, beams, 0.2), (1, other, 0.)] {
            let h = &mut self.houses[h];
            for (i, p) in h.panes.iter_mut().enumerate() {
                g.to(&mut p.on, on, wait + i as f32 * 0.1);
            }
            g.to(&mut h.porch.on, on, wait);
            g.to(&mut h.pool.on, on, wait);
        }
        g.to(&mut self.beam_on, if beams > 0. { 1. } else { here * 0.5 }, here * 0.2);
        g.to(&mut self.spin, here, here * 0.25);

        // What's connected. The newest comes when the beam has turned to it.
        settle(&mut self.laid, &s.devices);
        let fresh = |id: u64| !now && s.newest == Some(id);
        for (i, site) in self.sites.iter_mut().enumerate() {
            let d = self.laid.iter().find(|l| !l.kind.boat() && l.place == i);
            for (kind, l, up, _) in &mut site.kinds {
                let here = d.is_some_and(|d| d.kind == *kind);
                let (on, wait) = (yes(here), if d.is_some_and(|d| here && fresh(d.id)) { 0.9 } else { 0. });
                g.to(up, on, wait);
                g.to(&mut l.lamp, on, wait + on);
                g.to(&mut l.bulb.on, on, wait + on);
                if let Some((_, _, hinge)) = &mut l.hinge {
                    g.to(hinge, on, wait + on * 0.45);
                }
                for (j, p) in l.panes.iter_mut().enumerate() {
                    g.to(&mut p.on, on, if here { wait + 0.9 + j as f32 * 0.12 } else { 0. });
                }
            }
        }
        let boats = self.laid.iter().any(|l| l.kind.boat());
        let waits = !boats && matches!(s.step, Step::Open | Step::Home | Step::Phone);
        for b in &mut self.boats {
            let d =
                self.laid.iter().find(|l| l.kind.boat() && l.place == b.berth && (l.kind == Kind::Tablet) == b.wide);
            let on = yes(d.is_some());
            let waits = waits && b.berth == 0 && !b.wide;
            let want = if waits { berths::WAIT as f32 } else { on };
            g.new |= want != b.want;
            (b.want, b.wait) = (want, if d.is_some_and(|d| fresh(d.id)) { 0.4 } else { 0. });
            g.to(&mut b.wake, on, on * 2.2);
            g.to(&mut b.lamp.on, on, on * 2.2);
        }
        if now {
            self.boats.iter_mut().for_each(|b| b.go.jump(b.want));
        } else {
            self.next_boat();
        }
        self.accounts = s.accounts.len().min(6);
        for (i, (led, pool)) in self.lanterns.iter_mut().enumerate() {
            let on = if i > 2 { yes(beams > 0. || !s.accounts.is_empty()) } else { beams };
            g.to(&mut led.on, on, i as f32 * 0.12);
            g.to(&mut pool.on, on, i as f32 * 0.12);
        }
        let typed = s.code.filter(|_| s.step == Step::Home);
        for (i, b) in self.buoys.iter_mut().enumerate() {
            g.to(&mut b.up, yes(typed.is_some()), i as f32 * 0.04);
            g.to(&mut b.lamp.on, yes(typed.is_some_and(|n| n as usize > i)), 0.);
        }
        for (i, h) in self.huts.iter_mut().enumerate() {
            let a = s.accounts.get(i);
            let on = yes(a == Some(&Account::On));
            let part = |some: f32| {
                if on > 0. {
                    1.
                } else if a.is_some() {
                    some
                } else {
                    0.
                }
            };
            g.to(&mut h.door, part(0.35), 0.);
            g.to(&mut h.inside.on, part(0.3), on * 0.15);
            g.to(&mut h.porch.on, on, on * 0.3);
            g.to(&mut h.pool.on, on, on * 0.3);
        }
        g.to(&mut self.sands, yes(s.step == Step::Disk), if s.step == Step::Disk { 0. } else { 0.5 });
        let chat = yes(s.chat);
        g.to(&mut self.sail, chat, chat * 0.4);
        for (i, p) in self.ship_panes.iter_mut().enumerate() {
            g.to(&mut p.on, chat, i as f32 * 0.07);
        }
        g.to(&mut self.mast.on, chat, 0.3);
        g.to(&mut self.steal, yes(failed), 0.);

        let pier = matches!(s.step, Step::Options(_));
        for f in &mut self.flags {
            let slot = s.slot(f.sign);
            // Flags only move to another place while they're out of sight.
            let x = slot.map(pole_x);
            self.model.show(f.pole, x.is_some());
            if let Some(x) = x {
                self.model.set(f.pole, M4::move_to(v3(x, DECK, 0.1)));
            }
            let on = yes(s.flags.iter().any(|o| o.sign == f.sign && o.on));
            g.to(&mut f.hoist, on, if on > 0. { 0.12 } else { 0.3 });
            g.to(&mut f.roll, on, on * 0.28);
            g.to(&mut f.lit, on, on * 0.25);
            g.to(&mut f.lamp.on, on, 0.);
            g.to(&mut f.hot, yes(pier && s.hot == Some(f.sign)), 0.);
        }
        let on = |sign: Sign| s.flags.iter().any(|f| f.sign == sign && f.on);
        g.to(&mut self.string, yes(s.flags.iter().any(|f| f.on)), 0.);
        for (_, sign, _, p) in &mut self.pennants {
            let on = yes(on(*sign));
            g.to(p, on, on * 0.3);
        }
        let pan = if let Step::Options(p) = s.step { -PAGE * (p as f32 + 1.) - FAR } else { 0. };
        g.to(&mut self.pan, pan, 0.);

        // Where the beam points.
        let ship = afloat(berths::ship(1.)).0 + v3(0., 0.6, 0.);
        let newest = self.laid.iter().find(|l| Some(l.id) == s.newest);
        let goal = match (s.step, newest) {
            (Step::Chat | Step::Done, _) if s.chat => ship,
            (Step::Phone | Step::Computers, Some(l)) if l.kind.boat() => dock(l.place, false) + v3(0., 0.5, 0.),
            (Step::Phone | Step::Computers, Some(l)) => {
                let [x, z, _] = ISLETS[l.place];
                v3(x, 0.44 + top_of(l.kind) * stance(l.kind)[0] * 0.5, z)
            }
            (Step::Phone, _) => v3(8.2, 0.8, 3.4),
            (Step::Computers, _) => v3(9., 1.6, -1.4),
            (Step::Done, _) => v3(7.5, 0.6, 2.4),
            _ => SEAWARD,
        };
        let d = goal - self.lamp();
        g.to(&mut self.yaw, (-d.z).atan2(d.x), 0.);
        g.to(&mut self.pitch, d.y.atan2(d.x.hypot(d.z)), 0.);

        let new = g.new;
        if now {
            (self.time, self.end, self.rate) = (0., 0., 0.);
        } else if new {
            let wind = WIND[usize::from(s.season == Season::Winter)];
            self.end = self.end.max(((self.time + wind) / LOOP).ceil() * LOOP);
        }
        if now {
            self.pose();
        }
        new
    }

    /// Where the big lamp is.
    fn lamp(&self) -> V3 {
        TOWER + v3(0., self.home.lamp_y * BIG, 0.)
    }

    fn springs(&mut self) -> Vec<&mut Spring> {
        let mut v = vec![
            &mut self.sail,
            &mut self.steal,
            &mut self.string,
            &mut self.sands,
            &mut self.yaw,
            &mut self.pitch,
            &mut self.beam_on,
            &mut self.spin,
            &mut self.hour,
            &mut self.spring,
            &mut self.autumn,
            &mut self.winter,
            &mut self.pan,
            &mut self.mast.on,
        ];
        fn light<'a>(v: &mut Vec<&'a mut Spring>, l: &'a mut Light) {
            v.extend([&mut l.lamp, &mut l.bulb.on]);
            v.extend(l.panes.iter_mut().map(|p| &mut p.on));
            v.extend(l.hinge.iter_mut().map(|h| &mut h.2));
        }
        light(&mut v, &mut self.home);
        light(&mut v, &mut self.studio);
        v.extend(&mut self.rise);
        for h in &mut self.houses {
            v.extend([&mut h.porch.on, &mut h.pool.on]);
            v.extend(h.panes.iter_mut().map(|p| &mut p.on));
        }
        for (_, l, up, _) in self.sites.iter_mut().flat_map(|s| &mut s.kinds) {
            v.push(up);
            light(&mut v, l);
        }
        v.extend(self.boats.iter_mut().flat_map(|b| [&mut b.go, &mut b.wake, &mut b.lamp.on]));
        v.extend(self.ship_panes.iter_mut().map(|p| &mut p.on));
        v.extend(self.huts.iter_mut().flat_map(|h| [&mut h.door, &mut h.inside.on, &mut h.porch.on, &mut h.pool.on]));
        v.extend(self.lanterns.iter_mut().flat_map(|(l, p)| [&mut l.on, &mut p.on]));
        v.extend(self.buoys.iter_mut().flat_map(|b| [&mut b.up, &mut b.lamp.on]));
        fn flag(f: &mut FlagParts) -> [&mut Spring; 5] {
            let FlagParts { lamp, hoist, roll, lit, hot, .. } = f;
            [&mut lamp.on, hoist, roll, lit, hot]
        }
        v.extend(self.flags.iter_mut().flat_map(flag));
        v.extend(self.pennants.iter_mut().map(|p| &mut p.3));
        v
    }

    /// Moves everything on by `dt` seconds. False once it's all still.
    pub fn step(&mut self, dt: f32) -> bool {
        let busy = self.springs().into_iter().fold(false, |b, s| s.step(dt) | b) | self.next_boat();
        let wind = self.blow(dt);
        self.pose();
        busy || wind
    }

    /// One boat moves at a time: those that leave first, then those that come. The rest wait where they are. True if one
    /// sets off.
    fn next_boat(&mut self) -> bool {
        let far = |b: &Boat| (b.go.v - b.go.target()).abs() >= 0.004;
        let next = match self.boats.iter().position(far) {
            // It can still change its mind on the way.
            Some(i) => Some(i).filter(|i| self.boats[*i].want != self.boats[*i].go.target()),
            None => {
                let due = |leaves: bool| {
                    let due = |b: &Boat| b.want != b.go.target() && leaves == (b.want < b.go.target());
                    self.boats.iter().position(due)
                };
                due(true).or_else(|| due(false))
            }
        };
        if let Some(i) = next {
            let b = &mut self.boats[i];
            b.go.go(b.want, b.wait);
        }
        next.is_some()
    }

    /// The wind goes on for a while after anything happens, then it slows to a stop. That's always at the same point of
    /// the sway, so the last moving picture is the still one.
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

    fn look(&self) -> Look {
        Look::at_seasons(self.hour.v, self.spring.v, self.autumn.v, self.winter.v)
    }

    /// How far into the sway it is, as an angle.
    fn sway(&self) -> f32 {
        self.time / LOOP * TAU
    }

    /// Puts every part where its numbers say.
    fn pose(&mut self) {
        let look = self.look();
        let t = self.sway();
        self.pose_lamps(&look);
        self.pose_lights(&look);
        self.pose_boats(t);
        self.pose_ship(t);
        self.pose_gull(t);
        self.pose_flags();
        let m = &mut self.model;
        m.set(self.world, M4::move_to(v3(self.pan.v, 0., 0.)));
        m.set(self.bank, M4::move_to(v3(0., (self.sands.v - 1.) * 0.16, 0.)));
        m.show(self.bank, self.sands.v > 0.01);
        for h in &self.huts {
            for ((node, at), s) in h.doors.iter().zip([-1., 1.]) {
                m.set(*node, stand(*at, M4::turn_y(s * h.door.v * 2.), 1.));
            }
        }
        for (i, b) in self.buoys.iter().enumerate() {
            let i = i as f32;
            let at = b.at + v3(0., mix(-0.62, 0.02, b.up.v) + (t + i * 0.8).sin() * 0.018, 0.);
            m.set(b.node, stand(at, M4::turn_z((t + i).sin() * 0.06), 1.));
            m.show(b.node, b.up.v > 0.004);
        }
        let on = self.string.v;
        self.rig.set(m, |e| hang(e * on.max(0.01)));
        if on <= 0.004 {
            self.rig.show(m, false);
        }
        for (node, _, at, p) in &self.pennants {
            m.show(*node, p.v > 0.004);
            let size = v3((p.v * 1.5).clamp(0.001, 1.), p.v.max(0.001), 1.);
            m.set(*node, M4::move_to(*at) * M4::turn_y(0.3) * M4::scale(size));
        }
    }

    /// Everything that glows.
    fn pose_lamps(&mut self, look: &Look) {
        let m = &mut self.model;
        let lights = self.sites.iter().flat_map(|s| s.kinds.iter().map(|k| &k.1));
        let lights: Vec<&Light> = lights.chain([&self.home, &self.studio]).collect();
        let leds = lights.iter().map(|l| &l.bulb).chain(self.houses.iter().map(|h| &h.porch));
        let leds = leds.chain(self.huts.iter().map(|h| &h.porch)).chain(self.lanterns.iter().map(|l| &l.0));
        let leds = leds.chain(self.boats.iter().map(|b| &b.lamp)).chain(self.buoys.iter().map(|b| &b.lamp));
        for l in leds.chain(self.flags.iter().map(|f| &f.lamp)).chain([&self.mast]) {
            l.pose(m);
        }
        let panes = lights.iter().flat_map(|l| &l.panes).chain(self.houses.iter().flat_map(|h| &h.panes));
        for w in panes.chain(self.huts.iter().map(|h| &h.inside)).chain(&self.ship_panes) {
            w.pose(m, look);
        }
        let pools = self.houses.iter().map(|h| &h.pool).chain(self.huts.iter().map(|h| &h.pool));
        for p in pools.chain(self.lanterns.iter().map(|l| &l.1)) {
            m.paints[p.paint].alpha = p.on.v.clamp(0., 1.) * 0.55 * look.lamps;
        }
        for l in lights {
            l.shine(m);
        }
        for b in &self.boats {
            let v = b.wake.v.clamp(0., 1.) * (0.12 + 0.5 * look.lamps);
            m.paints[b.face].glow = hex(0xffe9c4).map(|c| c * v);
        }
    }

    /// The lighthouses, and the beam.
    fn pose_lights(&mut self, look: &Look) {
        let (from, m) = (self.lamp(), &mut self.model);
        let mut down = 0.;
        for (i, r) in self.rise.iter().enumerate() {
            let gone = 1. - r.v.clamp(0., 1.);
            down += gone * (CUTS[i + 1] - CUTS[i]);
            m.set(self.home.parts[i], M4::move_to(v3(0., -down - gone * 0.012, 0.)));
        }
        m.set(self.home.parts[5], M4::move_to(v3(0., -down, 0.)));
        for (_, l, up, high) in self.sites.iter().flat_map(|s| &s.kinds) {
            m.show(l.node, up.v > 0.002);
            m.set(l.node, stand(l.at - v3(0., (1. - up.v) * (high + 0.4), 0.), M4::turn_y(l.turn), l.size));
            if let Some((node, at, open)) = &l.hinge {
                let back = M4::turn_x(mix(1.52, -0.2, open.v)) * M4::move_to(-*at);
                m.set(*node, M4::move_to(*at) * back);
            }
        }
        let on = self.beam_on.v.clamp(0., 1.);
        let turn = self.yaw.v + smooth(self.spin.v) * TAU;
        let at = M4::move_to(from) * M4::turn_y(turn) * M4::turn_z(self.pitch.v);
        m.set(self.beam[0], at);
        m.set(self.beam[1], at * M4::turn_y(PI) * M4::scale(v3(0.45, 0.8, 0.8)));
        m.paints[self.air].alpha = if on > 0.003 { on * (0.28 + 0.42 * look.beam) } else { 0. };
    }

    fn pose_boats(&mut self, t: f32) {
        let m = &mut self.model;
        for b in &self.boats {
            let ((at, turn), u) = (b.at(), b.go.v.clamp(0., 1.));
            let (i, way) = (b.berth as f32, ((u / berths::HAUL as f32).min(1.) * PI).sin());
            let size = smooth(u * 9.).max(0.001);
            m.set(b.node, stand(at + v3(0., -0.035 + (t + i * 1.7).sin() * 0.02, 0.), M4::turn_y(turn), size));
            m.set(b.hull, M4::turn_x((t + 1. + i).sin() * 0.024) * M4::turn_z((t + 0.7 + i).sin() * 0.02 - way * 0.04));
            m.show(b.node, u > 0.004);
            let tied = smooth((u - 0.9) * 10.);
            let from = v3(at.x + if b.wide { 0.95 } else { 0.6 }, 0.42, at.z - 0.1);
            let to = v3((berths::BERTH[b.berth] as f32 + 1.1).min(9.6), 0.44, JETTY + 0.28);
            if tied > 0.01 {
                b.line.set(m, |e| {
                    let e = e * tied;
                    from.lerp(to, e) - v3(0., (e * PI).sin() * 0.12, 0.)
                });
            } else {
                b.line.show(m, false);
            }
        }
    }

    fn ship_at(&self) -> (V3, f32) {
        afloat(berths::ship(self.sail.v as f64))
    }

    fn pose_ship(&mut self, t: f32) {
        let ((at, turn), m) = (self.ship_at(), &mut self.model);
        let u = self.sail.v.clamp(0., 1.);
        m.show(self.ship, u > 0.002);
        m.set(self.ship, stand(at + v3(0., -0.06 + (t + 0.4).sin() * 0.018, 0.), M4::turn_y(turn), 1.));
        let roll = (t + 1.2).sin() * 0.012 + (u * PI).sin() * 0.02;
        m.set(self.ship_hull, M4::turn_x(t.sin() * 0.016) * M4::turn_z(roll));
        for (i, (node, paint)) in self.puffs.iter().enumerate() {
            let a = (t / TAU + i as f32 / 5.).fract();
            let alpha = smooth(u * 2.) * 0.38 * (a * PI).sin();
            m.paints[*paint].alpha = alpha;
            m.show(*node, alpha > 0.004);
            m.set(*node, stand(v3(-0.86 - a * 1.05, 1.18 + a * 0.62, a * -0.12), M4::ONE, 0.045 + a * 0.15));
        }
    }

    /// The gull takes the plug when the server doesn't start.
    fn pose_gull(&mut self, t: f32) {
        let m = &mut self.model;
        let u = self.steal.v.clamp(0., 1.);
        let fly = ((u / 0.7).min(1.) * PI).sin();
        let there = smooth((u - 0.55) / 0.3);
        let tug = smooth((u - 0.72) / 0.28);
        let at = PERCH.lerp(STAND, smooth(u / 0.7)) + v3(0., fly * 0.75, 0.);
        let gull = stand(at, M4::turn_x(fly * 0.2) * M4::turn_y(mix(0.5, 0.28, there)), 1.45);
        m.set(self.gull, gull);
        let open = (fly * 1.6).clamp(0., 1.);
        for (node, s) in self.wings.iter().zip([-1., 1.]) {
            let flap = open * s * (0.25 + (u * 34.).sin() * 0.75) - (1. - open) * s * 0.42;
            let turn = M4::turn_y((1. - open) * s * 1.32) * M4::turn_z(flap);
            m.set(*node, stand(v3(s * 0.062, 0.23, -0.01), turn, mix(0.72, 1., open)));
        }
        let nod = M4::turn_x(mix(0.1, 0.06, tug) + t.sin() * 0.02);
        let head = M4::move_to(v3(0., 0.345, 0.075)) * nod * M4::turn_y(mix(-0.5, 0., there)) * M4::turn_z(0.14 * tug);
        m.set(self.head, head);
        let beak = (gull * head).point(v3(0., -0.028, 0.125)) + v3(0.075, 0., 0.02);
        let p = v3(SOCKET.x - 0.15, SOCKET.y + 0.22, SOCKET.z).lerp(beak, smooth((u - 0.7) / 0.3));
        let turn = M4::turn_y(-0.18 * tug) * M4::turn_z(0.12 * tug);
        m.set(self.plug, stand(p, turn, 1.2));
        let (tail, from) = (turn.point(v3(-0.17, 0., 0.)) + p, v3(-1.36, 0.6, 0.5));
        self.cord.set(m, |e| {
            let lay = (e * PI).sin();
            let mut q = from.lerp(tail, e);
            q.x += (e * TAU).sin() * -0.22 * (1. - tug * 0.4) - tug * lay * 0.3;
            q.z += lay * mix(0.14, 0.42, tug);
            let floor = ground(q.x, q.z) + 0.022;
            q.y = floor.max(mix(q.y, floor, (lay * mix(2.2, 1.35, tug)).min(1.)));
            q
        });
    }

    fn pose_flags(&mut self) {
        let m = &mut self.model;
        for (i, f) in self.flags.iter().enumerate() {
            let (open, y) = (f.roll.v, 0.98 + f.hoist.v * 1.27);
            m.set(f.cloth, stand(v3(0., y, 0.), M4::ONE, CLOTH_BIG));
            let shut = 1. - open * 9.;
            for (tie, at) in f.ties.iter().zip([v3(0.075, -0.3, 0.), v3(0.075, 0.3, 0.), v3(0.075, -0.3, 0.1)]) {
                m.show(*tie, shut > 0.01);
                m.set(*tie, stand(at, M4::ONE, shut.clamp(0.001, 1.)));
            }
            let (lo, hi) = (y + HALF * CLOTH_BIG, POLE - 0.06);
            let long = v3(1., (hi - lo).max(0.01), 1.);
            m.set(f.line, M4::move_to(v3(0.072, (lo + hi) / 2., 0.)) * M4::scale(long));
            let (lit, hot) = (f.lit.v.max(0.), f.hot.v.max(0.));
            let p = &mut m.paints[f.paint];
            p.color = [open, f.hoist.speed(), i as f32];
            p.glow = [lit * (0.8 + 0.5 * hot) + hot * 0.35, 0., 0.];
        }
    }
}

impl Boat {
    fn at(&self) -> (V3, f32) {
        afloat(berths::boat(self.berth, self.wide, self.go.v as f64))
    }
}

/// Where a flag's pole stands along the pier, before the pier moves.
fn pole_x(slot: usize) -> f32 {
    PAGE * ((slot / PER_PAGE) as f32 + 1.) + FAR + FIRST + (slot % PER_PAGE) as f32 * GAP
}

/// What a camera moved by hand has to stay above: x, z, radius and top. `pan` is how far the pier has moved.
fn solids(s: &Setup, pan: f32) -> Vec<[f32; 4]> {
    let mut all = vec![[HOME[0], HOME[1], 2.15, 0.8], [TOWER.x, TOWER.z, 0.7, 5.2]];
    all.extend([[STUDIO[0], STUDIO[1], 2.15, 0.8], [STUDIO[0] - 0.2, STUDIO[1] - 0.1, 0.7, 5.2]]);
    all.extend(ISLETS.iter().flat_map(|&[x, z, r]| [[x, z, r, 0.6], [x, z, 0.5, 5.]]));
    all.extend((0..6).map(|i| [hut_x(i), 1.02, 0.6, 1.8]));
    all.extend((0..24).map(|i| [PIER + i as f32 * 2., -0.1, 1.1, 0.9]));
    all.extend(s.flags.iter().filter_map(|f| Some([pole_x(s.slot(f.sign)?), 0.1, 0.1, 3.5])));
    all.iter_mut().for_each(|s| s[0] += pan);
    all
}

impl Play for Islands {
    type State = Setup;

    fn apply(&mut self, s: &Setup, now: bool) -> bool {
        self.apply(s, now)
    }

    fn aim(&self, s: &Setup, view: &View, cam: &mut Camera, now: bool) -> bool {
        // The sand banks of the disk image are seen from right above, and stay that way.
        cam.hand.solids = (s.step != Step::Disk).then(|| solids(s, self.pan.target()));
        cam.aim(s, view, now)
    }

    fn step(&mut self, dt: f32) -> bool {
        self.step(dt)
    }
}

impl Scene for Islands {
    fn meshes(&self) -> &[Mesh] {
        &self.model.meshes
    }

    fn drawn(&self) -> Vec<Drawn> {
        self.model.drawn()
    }

    fn air(&self) -> Air {
        let look = self.look();
        let sand = self.sands.v;
        let mut isles = vec![[HOME[0], HOME[1], 2.15, 0.82], [STUDIO[0], STUDIO[1], 2.15, 0.82]];
        isles.extend(ISLETS.map(|[x, z, r]| [x, z, r, 0.8]));
        if sand > 0.01 {
            let r = 1.1 * (0.3 + sand * 0.7).min(1.);
            isles.extend([-1.6, 1.6].map(|x| [DISK[0] + x, DISK[1], r, 1.]));
        }
        let down: f32 = (0..5).map(|i| (1. - self.rise[i].v.clamp(0., 1.)) * (CUTS[i + 1] - CUTS[i])).sum();
        let big = |l: &Light, down: f32| Post {
            at: [l.at.x, l.at.z],
            tall: TOWER.y + (3.4 - down) * BIG,
            half: 0.5,
            color: hex(0xc9d2e6),
        };
        let mut posts = vec![big(&self.home, down), big(&self.studio, 0.)];
        let glint = |l: &Light, down: f32| {
            [l.at.x, l.at.y + (l.lamp_y - down) * l.size, l.at.z, l.lamp.v.clamp(0., 1.) * 0.8 * look.lamps]
        };
        let mut lamps = vec![glint(&self.home, down), glint(&self.studio, 0.)];
        for site in &self.sites {
            for (kind, l, up, high) in &site.kinds {
                if up.v > 0.01 {
                    let color = match kind {
                        Kind::Laptop => 0x5f86cf,
                        Kind::Server => 0xcfd6e2,
                        _ => 0xd9dbe0,
                    };
                    let half = if *kind == Kind::Server { 0.33 } else { 0.5 };
                    let tall = up.v.clamp(0., 1.) * high;
                    posts.push(Post { at: [l.at.x, l.at.z], tall, half, color: hex(color) });
                    let y = if *kind == Kind::Laptop { 1.5 } else { l.lamp_y * l.size };
                    lamps.push([site.at.x, 0.44 + y, site.at.z, l.lamp.v.clamp(0., 1.) * 0.7 * look.lamps]);
                }
            }
        }
        for b in self.boats.iter().filter(|b| b.go.v > 0.004) {
            let (at, _) = b.at();
            lamps.push([at.x, 0.9, at.z + 0.1, b.wake.v.clamp(0., 1.) * 0.32 * look.lamps]);
        }
        for ((l, _), p) in self.lanterns.iter().zip(LAMPS).take(3) {
            lamps.push([p.x + 0.16, 1.28, p.z + 0.2, l.on.v.clamp(0., 1.) * 0.45 * look.lamps]);
        }
        let (ship, _) = self.ship_at();
        lamps.push([ship.x + 0.1, 1.1, ship.z, self.mast.on.v.clamp(0., 1.) * 0.3 * look.lamps]);
        lamps.retain(|l| l[3] > 0.01);
        let turn = self.yaw.v + smooth(self.spin.v) * TAU;
        let (s, c) = self.pitch.v.sin_cos();
        let ray = Ray {
            from: self.lamp() + v3(self.pan.v, 0., 0.),
            to: v3(turn.cos() * c, s, -turn.sin() * c),
            power: self.beam_on.v.clamp(0., 1.) * look.beam * 46.,
        };
        Air { look, turn: self.time / LOOP, pan: self.pan.v, ice: ICE, isles, posts, lamps, ray, optics: look::NEAR }
    }

    fn names(&self) -> Vec<(Spot, V3)> {
        let up = |l: &Laid| {
            let site = &self.sites[l.place];
            site.kinds.iter().find(|k| k.0 == l.kind).map_or(1., |k| k.2.v.clamp(0., 1.))
        };
        let boat = |l: &Laid| {
            let b = self.boats.iter().find(|b| b.berth == l.place && b.wide == (l.kind == Kind::Tablet));
            b.map_or(dock(l.place, false), |b| b.at().0)
        };
        let waiting = &self.boats[0];
        let waiting = (waiting.want == berths::WAIT as f32).then(|| waiting.at().0);
        let mut all = by(&self.laid, self.accounts, waiting, self.ship_at().0, up, boat);
        // The name of a boat waits until the boat is in sight.
        let far = |id: u64| {
            let l = self.laid.iter().find(|l| l.id == id && l.kind.boat());
            l.is_some_and(|l| {
                self.boats.iter().any(|b| b.berth == l.place && b.wide == (l.kind == Kind::Tablet) && b.go.v < 0.4)
            })
        };
        all.retain(|(s, _)| !matches!(s, Spot::Device(id) if far(*id)));
        all.iter_mut().for_each(|(_, p)| p.x += self.pan.v);
        all
    }
}

/// Where the names go.
fn by(
    laid: &[Laid],
    accounts: usize,
    waiting: Option<V3>,
    ship: V3,
    up: impl Fn(&Laid) -> f32,
    boat: impl Fn(&Laid) -> V3,
) -> Vec<(Spot, V3)> {
    let mut all = vec![
        (Spot::Here, v3(HOME[0] - 0.1, 0., 1.95)),
        (Spot::Host, v3(STUDIO[0], 0., STUDIO[1] + 1.95)),
        (Spot::Chat, ship + v3(0.3, 1.72, 0.)),
    ];
    all.extend(waiting.map(|p| (Spot::Waiting, p + v3(0., 0., 0.5))));
    all.extend((0..accounts).map(|i| (Spot::Account(i as u8), v3(hut_x(i), 0.22, 1.86))));
    all.extend(laid.iter().map(|l| {
        let at = if l.kind.boat() {
            boat(l) + v3(0., -0.02, 0.5)
        } else {
            let [x, z, _] = ISLETS[l.place];
            v3(x, 1.1 + top_of(l.kind) * stance(l.kind)[0] * up(l), z)
        };
        (Spot::Device(l.id), at)
    }));
    all
}

/// `Frame::names` of the scene at rest, without drawing it: the names can be there before the first picture is. Not for
/// the optional settings, which have none.
pub fn names_at(s: &Setup, view: &View) -> Names {
    let mut cam = Camera::default();
    cam.aim(s, view, true);
    let shot = cam.shot([0.; 2], [0.; 2]);
    let mut laid = vec![];
    settle(&mut laid, &s.devices);
    let waits = !laid.iter().any(|l| l.kind.boat()) && matches!(s.step, Step::Open | Step::Home | Step::Phone);
    let ship = afloat(berths::ship(if s.chat { 1. } else { 0. })).0;
    let wait = afloat(berths::boat(0, false, berths::WAIT)).0;
    let boat = |l: &Laid| dock(l.place, l.kind == Kind::Tablet);
    let all = by(&laid, s.accounts.len().min(6), waits.then_some(wait), ship, |_| 1., boat);
    all.into_iter().map(|(n, p)| (n, shot.see(p))).collect()
}

/// Where the names go in a still, 0 to 1 across it: only of things that are in it.
pub fn names_in(s: &Setup, still: &Still) -> Names {
    let (mut laid, mut there) = (vec![], vec![]);
    settle(&mut laid, &s.devices);
    settle(&mut there, &still.drawn.devices);
    let mut all = names_at(&still.drawn, &still.view(1.));
    all.retain_mut(|(spot, _)| match spot {
        Spot::Host => still.drawn.joining(),
        Spot::Chat => still.drawn.chat,
        Spot::Account(i) => (*i as usize) < s.accounts.len(),
        Spot::Device(id) => {
            // The device that has the same place.
            let at = there.iter().find(|l| l.id == *id);
            let is = at.and_then(|a| laid.iter().find(|l| (l.kind, l.place) == (a.kind, a.place)));
            is.map(|l| *id = l.id).is_some()
        }
        Spot::Here | Spot::Waiting => true,
    });
    all
}

/// Where each of the four flags of a page is, once the camera has come to rest there: from and to, 0 to 1 across the
/// window. For clicks on them.
pub fn flags_at(s: &Setup, view: &View) -> [[f32; 2]; PER_PAGE] {
    let mut cam = Camera::default();
    cam.aim(&Setup { step: Step::Options(0), ..s.clone() }, view, true);
    let shot = cam.shot([0.; 2], [0.; 2]);
    // From a bit before a pole to the same place before the next one.
    let edge = |n: usize| shot.see(v3(FIRST - 0.55 + n as f32 * GAP, 1.6, 0.1))[0];
    std::array::from_fn(|n| [edge(n), edge(n + 1)])
}

/// Where to paint a still so that what's in it is where the scene has it: x, y, width and height in the view's points. The
/// scene is seen from a little further or nearer in windows of another shape, so it's the best match and not exact.
pub fn line_up(s: &Setup, still: &Still, view: &View) -> [f32; 4] {
    let was = &still.drawn;
    let from = still.view(1.);
    let [w, h] = stills::SIZE;
    let tower = |x: f32, z: f32, r: f32| {
        [v3(x - r, 0., z), v3(x + r, 0., z), v3(x, 0., z + r * 0.8), v3(x, 0.66 + 3.4 * BIG, z)]
    };
    let at: Vec<V3> = match was.step {
        Step::Options(_) => {
            [0., 3.].into_iter().flat_map(|n| [0.57, 3.5].map(|y| v3(FIRST + n * GAP, y, 0.1))).collect()
        }
        Step::Account => [0, 3].into_iter().flat_map(|i| [0.3, 1.3].map(|y| v3(hut_x(i), y, 1.4))).collect(),
        _ if was.joining() => [HOME, STUDIO].into_iter().flat_map(|[x, z]| tower(x, z, 2.15)).collect(),
        _ => {
            let [x, z, r] = ISLETS[0];
            tower(HOME[0], HOME[1], 2.15).into_iter().chain(tower(x, z, r)).collect()
        }
    };
    let see = |s: &Setup, v: &View| -> Vec<[f32; 2]> {
        let mut cam = Camera::default();
        cam.aim(s, v, true);
        let shot = cam.shot([0.; 2], [0.; 2]);
        at.iter().map(|p| shot.see(*p)).map(|[x, y]| [x * v.w, y * v.h]).collect()
    };
    // Islands that stand in for the pier are looked at as islands.
    let pier = |s: Step| matches!(s, Step::Options(_));
    let (a, b) = (see(was, &from), see(if pier(s.step) == pier(was.step) { s } else { was }, view));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Flag;

    #[test]
    fn setup_changes_season_without_motion_or_leftover_snow() {
        let mut scene = Islands::default();
        for (season, spring, autumn, winter) in [
            (Season::Winter, 0., 0., 1.),
            (Season::Spring, 1., 0., 0.),
            (Season::Autumn, 0., 1., 0.),
            (Season::Summer, 0., 0., 0.),
        ] {
            scene.apply(&Setup { step: Step::Open, season, ..Default::default() }, true);
            assert_eq!(scene.look(), Look::at_seasons(0.08, spring, autumn, winter));
        }
    }

    #[test]
    fn a_hand_turns_and_nears_the_camera_and_the_steps_look_the_same_without_one() {
        use crate::harbor::Hand;
        let see = |c: &Camera| {
            let e = c.shot([0.; 2], [0.; 2]).eye;
            [e.x, e.y, e.z]
        };
        let steps = STEPS.into_iter().chain([Step::Install, Step::Disk, Step::Options(0), Step::Options(2)]);
        for (step, w) in steps.flat_map(|s| [(s, 1000.), (s, 500.)]) {
            let (mut scene, s) = (Islands::default(), full(step));
            let view = View { free: [0., 0., w, 330.], ..View::full(w, 640., 1.) };
            let (mut cam, mut plain) = (Camera::default(), Camera::default());
            Play::apply(&mut scene, &s, true);
            plain.aim(&s, &view, true);
            Play::aim(&scene, &s, &view, &mut cam, true);
            assert_eq!(see(&cam), see(&plain), "{step:?}: nothing holds the camera up where a step puts it");

            let when = std::time::Instant::now();
            for hand in [Hand::Turn([300., -400.]), Hand::Pan([80., 60.]), Hand::Zoom { by: 3., at: [200., 90.] }] {
                cam.grab(hand, when, true);
                let [x, y, z] = see(&cam);
                assert_eq!([x, y, z] != see(&plain), step != Step::Disk, "{step:?}");
                assert!(y >= cam.hand.floor(x, z), "{step:?}: over the water and what stands in it");
            }
            // The next step may be one where it can't be moved.
            Play::aim(&scene, &Setup { step: Step::Disk, ..s.clone() }, &view, &mut cam, true);
            cam.grab(Hand::Reset, when, true);
            Play::aim(&scene, &s, &view, &mut cam, true);
            assert_eq!(see(&cam), see(&plain));
        }
    }

    const DT: f32 = 1. / 60.;
    const PHONE: Device = Device { id: 7, kind: Kind::Phone };
    const STEPS: [Step; 7] =
        [Step::Open, Step::Home, Step::Account, Step::Phone, Step::Computers, Step::Chat, Step::Done];

    fn setup(step: Step) -> Setup {
        let flags = Sign::ALL.into_iter().zip(0..).map(|(sign, i)| Flag { sign, page: i / 4, on: false }).collect();
        Setup { step, flags, here: Link::On, accounts: vec![Account::Off; 6], ..Default::default() }
    }

    /// Everything there can be.
    fn full(step: Step) -> Setup {
        let kinds = [Kind::Phone, Kind::Laptop, Kind::Server, Kind::Tablet, Kind::Desktop];
        let devices = kinds.into_iter().zip(1..).map(|(kind, id)| Device { id, kind }).collect();
        let mut s = Setup { devices, newest: Some(2), chat: true, ..setup(step) };
        s.flags[1].on = true;
        s.accounts[0] = Account::On;
        s
    }

    /// Runs until it's still, and says how long that took.
    fn run(s: &mut Islands) -> f32 {
        let n = (0..3000).take_while(|_| s.step(DT)).count();
        assert!(n < 3000, "it never stops");
        n as f32 * DT
    }

    #[test]
    fn a_still_is_painted_where_the_scene_is() {
        let no_flags = Setup { flags: vec![], ..setup(Step::Options(0)) };
        let joined = Setup { host: Link::On, ..setup(Step::Home) };
        let all = STEPS.map(setup).into_iter().chain([joined, no_flags]);
        for s in all.chain((0..3).map(|n| setup(Step::Options(n)))) {
            for (w, h, free) in [(1120., 728., 450.), (1120., 728., 225.), (1440., 868., 590.), (900., 1000., 700.)] {
                let view = View { free: [0., 0., w, free], ..View::full(w, h, 1.) };
                let still = stills::still(&s);
                let [x, y, sw, sh] = line_up(&s, &still, &view);
                let is = names_at(&s, &view);
                for (spot, [fx, fy]) in names_in(&s, &still) {
                    let shore = matches!(spot, Spot::Here | Spot::Account(_));
                    let Some((_, at)) = is.iter().find(|n| n.0 == spot && shore && still.drawn.step == s.step) else {
                        continue;
                    };
                    let off = [x + fx * sw - at[0] * w, y + fy * sh - at[1] * h];
                    assert!(off.iter().all(|v| v.abs() < 16.), "{:?} {w}x{h} {free}: {spot:?} {off:?}", s.step);
                }
                assert!((sw / sh - stills::SIZE[0] / stills::SIZE[1]).abs() < 1e-3 && sw > 0.3 * w, "{s:?} {sw} {sh}");
            }
        }
    }

    #[test]
    fn names_are_where_the_scene_will_have_them() {
        let mut scene = Islands::new();
        let view = View { free: [0., 0., 1120., 430.], ..View::full(1120., 728., 1.) };
        for s in STEPS.into_iter().flat_map(|step| [setup(step), full(step)]) {
            scene.apply(&s, true);
            let mut cam = Camera::default();
            cam.aim(&s, &view, true);
            let shot = cam.shot([0.; 2], [0.; 2]);
            let (there, is) = (scene.names(), names_at(&s, &view));
            assert_eq!(there.len(), is.len());
            for ((a, at), (b, p)) in there.into_iter().zip(is) {
                let to = shot.see(at);
                assert!(a == b && (p[0] - to[0]).abs() < 1e-3 && (p[1] - to[1]).abs() < 1e-3, "{a:?} {p:?} {to:?}");
            }
        }
    }

    #[test]
    fn the_names_in_a_still_are_those_of_the_real_devices() {
        let s = Setup { devices: vec![PHONE], ..setup(Step::Phone) };
        let names = names_in(&s, &stills::still(&s));
        assert!(names.iter().any(|n| n.0 == Spot::Device(7)));
        // A tablet isn't in the picture, so its name isn't either.
        let s = Setup { devices: vec![Device { kind: Kind::Tablet, ..PHONE }], ..s };
        assert!(names_in(&s, &stills::still(&s)).iter().all(|n| !matches!(n.0, Spot::Device(_))));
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
                cam.aim(&st, &view, true);
                let shot = cam.shot([0.; 2], [0.; 2]);
                for (n, [from, to]) in flags_at(&st, &view).into_iter().enumerate() {
                    let pole = s.flags[page as usize * PER_PAGE + n].pole;
                    let at = |x| shot.see(s.model.place(pole) + v3(x, 1., 0.))[0];
                    // The pole and the whole cloth.
                    assert!(from < at(0.) && at(2.2) < to, "{free} {n}: {from} {} {} {to}", at(0.), at(2.2));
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
        assert_eq!((s.home.lamp.v, s.beam_on.v, s.studio.lamp.v), (1., 1., 0.));
        assert_eq!((s.steal.v, s.pan.v), (0., -PAGE * 2. - FAR));
        assert_eq!((s.flags[4].hoist.v, s.flags[5].hoist.v, s.pennants[4].3.v), (1., 0., 1.));
        s.apply(&full(Step::Done), true);
        let sites: Vec<Vec<f32>> = s.sites.iter().map(|s| s.kinds.iter().map(|k| k.2.v).collect()).collect();
        // Laptop, desktop, server on each islet, in the order they came.
        assert_eq!(sites, [[1., 0., 0.], [0., 0., 1.], [0., 1., 0.], [0., 0., 0.]]);
        let docked: Vec<(usize, bool)> = s.boats.iter().filter(|b| b.go.v == 1.).map(|b| (b.berth, b.wide)).collect();
        assert_eq!(docked, [(0, false), (1, true)]);
        assert_eq!((s.sail.v, s.huts[0].inside.on.v, s.huts[1].porch.on.v, s.pan.v), (1., 1., 0., 0.));
        // Joining another home computer: a light for each character.
        let code = Setup { step: Step::Home, code: Some(3), here: Link::Working(0.), ..Default::default() };
        s.apply(&code, true);
        let lights: Vec<f32> = s.buoys.iter().map(|b| b.lamp.on.v).collect();
        assert_eq!(lights, [1., 1., 1., 0., 0., 0., 0., 0.]);
        assert!(s.buoys.iter().all(|b| b.up.v == 1.));
        // The installer: half of the tower.
        s.apply(&Setup { step: Step::Install, copied: 0.5, ..Default::default() }, true);
        assert_eq!(s.rise.map(|r| r.v), [1., 1., 0.5, 0., 0.]);
        assert_eq!(s.home.lamp.v, 0.);
    }

    #[test]
    fn a_device_keeps_its_place_and_a_fifth_one_has_none() {
        let mut laid = vec![];
        let all: Vec<Device> = (1..=5).map(|id| Device { id, kind: Kind::Server }).collect();
        settle(&mut laid, &all);
        assert_eq!(laid.iter().map(|l| (l.id, l.place)).collect::<Vec<_>>(), [(1, 0), (2, 1), (3, 2), (4, 3)]);
        settle(&mut laid, &all[1..]);
        assert_eq!(laid.iter().map(|l| (l.id, l.place)).collect::<Vec<_>>(), [(2, 1), (3, 2), (4, 3), (5, 0)]);
    }

    #[test]
    fn progress_is_the_real_number_and_holds_when_it_stalls() {
        let lit = |s: &Islands| s.home.panes.iter().filter(|w| w.on.v == 1.).count();
        let mut s = Islands::new();
        let mut st = Setup { here: Link::Working(0.6), ..setup(Step::Home) };
        s.apply(&st, false);
        run(&mut s);
        assert_eq!((lit(&s), s.beam_on.v), (2, 0.5));
        // Nothing new: nothing moves on by itself.
        st.here = Link::Stalled(0.6);
        s.apply(&st, false);
        assert!(!s.step(DT));
        assert_eq!(lit(&s), 2);
        st.here = Link::Failed;
        s.apply(&st, false);
        run(&mut s);
        assert_eq!((lit(&s), s.home.lamp.v, s.steal.v), (0, 0., 1.));
        for (odd, is) in [(f32::NAN, 0.), (-3., 0.), (7., 1.)] {
            assert_eq!(Link::Working(odd).part(), is);
        }
    }

    #[test]
    fn changing_course_halfway_never_jumps() {
        let mut s = Islands::new();
        s.apply(&setup(Step::Open), true);
        let parts = |s: &Islands| {
            let mut v = vec![s.gull, s.ship, s.plug, s.flags[1].cloth, s.buoys[3].node, s.home.parts[4]];
            v.extend(s.boats.iter().map(|b| b.node));
            v.extend(s.sites.iter().flat_map(|s| s.kinds.iter().map(|k| k.1.node)));
            v.into_iter().map(|n| s.model.place(n)).collect::<Vec<_>>()
        };
        let steps = [Step::Options(0), Step::Phone, Step::Options(2), Step::Done, Step::Chat, Step::Open];
        for (i, step) in steps.into_iter().enumerate() {
            let st = if i % 2 == 0 { full(step) } else { setup(step) };
            let mut last = parts(&s);
            s.apply(&st, false);
            assert_eq!(parts(&s), last, "a new target moves nothing by itself");
            for _ in 0..14 {
                assert!(s.step(DT));
                let at = parts(&s);
                for (a, b) in at.iter().zip(&last) {
                    // The camera's walk along the pier is the fastest thing there is.
                    assert!((*a - *b).len() < 1.6, "{:?}", *a - *b);
                }
                last = at;
            }
        }
        run(&mut s);
    }

    #[test]
    fn it_comes_to_rest_and_the_last_frame_is_the_settled_one() {
        for to in [Step::Open, Step::Options(0), Step::Phone, Step::Computers, Step::Done] {
            let st = full(to);
            let mut s = Islands::new();
            s.apply(&setup(Step::Options(2)), true);
            s.apply(&st, false);
            let t = run(&mut s);
            assert!((4. ..16.).contains(&t), "{to:?} took {t}");
            let mut there = Islands::new();
            there.apply(&st, true);
            let far = |a: M4, b: M4| (0..16).map(|i| (a.0[i / 4][i % 4] - b.0[i / 4][i % 4]).abs()).fold(0., f32::max);
            let (a, b) = (s.drawn(), there.drawn());
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(&b) {
                assert!(far(a.at, b.at) < 2e-3 && a.paint == b.paint, "{to:?} {a:?} {b:?}");
            }
        }
    }
}
