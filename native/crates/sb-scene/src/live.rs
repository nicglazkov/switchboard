//! The live harbor as a scene: what `harbor::Harbor` says, built and moved. The same lighthouses, ship, water and seasons
//! as in setup, seen from further away. `traffic` says where every ship is, so no two ever touch.
//!
//! The numbers are the preview's (design-lab/setup/js/ideas/live.js). +x is right, +y is up and +z is toward the camera.
//! Sea level is y = 0.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::camera::{Aim, Camera, Shot};
use crate::harbor::{Agent, BOATS, Chat, Computer, Doing, Harbor, Kind, Mark, Season, What};
use crate::islands::{Basics, Built, Go, Light, flakes, island, land, mix, planks, sea, smooth, yes};
use crate::look;
use crate::math::{M4, V3, hex, v3};
use crate::model::{self, Drawn, Model, Node, Paint, stand};
use crate::parts::{self, Batch, Chance, Stuff::*, bar, plain, ring};
use crate::scene::{Air, ISLES, Post, Ray, Scene};
use crate::season::Look;
use crate::shapes::{Mesh, beam, flat, hoop, plate, slab};
use crate::spring::Spring;
use crate::stage::Play;
use crate::state::View;
use crate::traffic::{Does, GAP, HITCH, JETTY, SEA, Seen, Traffic, island_z};

/// Everything that sways repeats after this many seconds.
const LOOP: f32 = 5.;
/// How big a ship is, next to the one in setup. How many are drawn.
const SIZE: f32 = 0.72;
const MANY: usize = 96;
/// After this many seconds without anyone there, the ships come to rest.
const QUIET: f32 = 120.;
/// An island: its radius, and how flat it is.
const SHORE: f32 = 1.9;
const FLAT: f32 = 0.82;
/// Where a lighthouse stands on its island.
const STAND: f32 = -0.1;
const DECK: f32 = 0.33;
const ICE: f32 = 0.28;
/// The signal light: how far up the mast it goes, how far it's hoisted there, and how many of them the water mirrors.
const MAST: f32 = 0.12;
const SIGNAL: f32 = 1.98;
const HOIST: f32 = 0.75;
const GLINTS: usize = 6;
/// A boat's length, and where each place is behind the ship's stern and to the side: one, and two behind it, with clear
/// water between them. `traffic` keeps the water for them free behind every ship.
const BOAT: f32 = 0.34;
const PLACES: [[f32; 2]; BOATS] = [[0.39, 0.], [0.69, 0.225], [0.69, -0.225]];
/// How far a boat's lantern goes up its mast when it needs you.
const RAISED: f32 = 0.3;
const PUFFS: usize = 4;
/// How far the bloom of a lighthouse goes, next to its lamp.
const BLOOM: f32 = 13.;
/// Room between the top of something and its name.
const OVER: f32 = 0.12;

/// What's drawn differently for each kind of computer.
struct Shape {
    size: f32,
    foot: f32,
    color: u32,
}

fn shape(k: Kind) -> Shape {
    let [size, foot] = match k {
        Kind::Home => [1., 0.66],
        Kind::Desktop => [1.1, 0.44],
        Kind::Server => [1.05, 0.44],
        Kind::Laptop => [1.15, 0.44],
    };
    let color = match k {
        Kind::Home => 0xc9d2e6,
        Kind::Desktop => 0xd9dbe0,
        Kind::Server => 0xcfd6e2,
        Kind::Laptop => 0x5f86cf,
    };
    Shape { size, foot, color }
}

const KINDS: [Kind; 4] = [Kind::Home, Kind::Desktop, Kind::Server, Kind::Laptop];
const AGENTS: [Agent; 3] = [Agent::Claude, Agent::Codex, Agent::Other];

/// Every shape there may be. The chip gets them once, before it's known how many computers there are.
struct Shapes {
    basics: Basics,
    towers: [Built; 4],
    keeper: usize,
    keeper_panes: Vec<(usize, V3, f32)>,
    /// The home island is higher. Three ways the rocks can lie.
    islands: [[usize; 3]; 2],
    jetty: usize,
    water: usize,
    land: usize,
    shaft: usize,
    hull: usize,
    panes: usize,
    cage: usize,
    pennants: [usize; 3],
    boat: usize,
    /// A line to a boat, 1 long, and the mast its lantern goes up on, 1 high.
    line: usize,
    pole: usize,
    wake: usize,
    flakes: usize,
}

impl Shapes {
    fn new(m: &mut Model) -> Shapes {
        let mut rnd = Chance(23);
        // What's see-through is drawn in this order: the foam on the water is under everything else.
        let wake = m.mesh(flat(&plate(3.4, 1.5, 0., 1)).turn_x(-FRAC_PI_2).at(-1.05, 0., 0.));
        let basics = Basics::new(m);
        let towers = [parts::home(), parts::desktop(), parts::server(), parts::laptop()].map(|t| Built::new(m, t));
        let (keeper, panes) = parts::keeper(&mut rnd);
        let (hull, windows) = parts::ship();
        let mut lit = Mesh::default();
        windows.into_iter().for_each(|w| lit.join(w.mesh.moved(M4::move_to(w.at) * M4::turn_y(w.turn))));
        let islands = [0.42, 0.2].map(|hill| {
            [(); 3].map(|_| {
                let mut b = Batch::default();
                let front = |_: f32, z: f32, a: f32| z > 0.5 && a.cos().abs() < 0.75;
                island(&mut b, &mut rnd, [0., 0., SHORE, FLAT], hill, front);
                m.mesh(b.0)
            })
        });
        let mut far = Batch::default();
        land(&mut far);
        let mut cage = Batch::default();
        for turn in [0., FRAC_PI_2] {
            cage.add(Navy, hoop(0.19, 0.012, 24, 5).turn_x(FRAC_PI_2).turn_y(turn), 0., 0., 0.);
        }
        cage.add(Navy, hoop(0.19, 0.012, 24, 5), 0., 0., 0.).add(Navy, bar(0.05, 0.05, 10), 0., 0.2, 0.);
        cage.add(Wood, bar(0.016, 0.75, 8), 0., -0.42, 0.);
        // They fly aft, from just under the top of the mast.
        let cut = parts::shape(&[[0., 0.1, 0.008], [-0.42, 0.01, 0.01], [0., -0.08, 0.008]]);
        let pennants = [Amber, Cobalt, Cream].map(|s| m.mesh(slab(&cut, 0.014, 0.004, 1).at(0.1, 1.3, 0.).of(s as u8)));
        Shapes {
            basics,
            towers,
            keeper: m.mesh(keeper.0),
            keeper_panes: panes.into_iter().map(|w| (m.mesh(w.mesh), w.at, w.turn)).collect(),
            islands,
            jetty: m.mesh(jetty(&mut rnd).0),
            water: m.mesh(flat(&plate(420., 420., 0., 1)).turn_x(-FRAC_PI_2)),
            land: m.mesh(far.0),
            shaft: m.mesh(beam(0.13, 1.32, 0.1, 9.)),
            hull: m.mesh(hull.0),
            panes: m.mesh(lit),
            cage: m.mesh(cage.0),
            pennants,
            boat: m.mesh(parts::boat().0),
            line: m.mesh({
                let mut b = Batch::default();
                let slack = [0., 0.25, 0.5, 0.75, 1.].map(|x: f32| [x, -0.32 * x * (1. - x), 0.]);
                b.add(Rope, parts::tube(&slack, 0.012, 6), 0., 0., 0.);
                b.0
            }),
            pole: m.mesh({
                let mut b = Batch::default();
                b.add(Wood, bar(0.022, 1., 8), 0., 0.5, 0.);
                b.0
            }),
            wake,
            // Last, so that it falls in front of the rest.
            flakes: m.mesh(flakes()),
        }
    }
}

/// Where the line to a boat is tied to its ship.
fn stern(z: f32) -> V3 {
    v3(-(HITCH as f32), 0.33, z * 0.7)
}

/// Out to the front, with a head along which the ships that are done lie side by side.
fn jetty(rnd: &mut Chance) -> Batch {
    let (mut b, head) = (Batch::default(), JETTY as f32);
    let steps = ((head - 1.25) / 0.15).ceil() as usize;
    for j in 0..steps {
        let wood = if j % 3 == 1 { Plank2 } else { Plank };
        b.add(wood, plain(0.42, 0.045, 0.132), 0., DECK, 1.25 + j as f32 * 0.15);
    }
    planks(&mut b, [-1.95, 1.95], DECK, head, 0.46);
    for s in [-1., 1.] {
        b.add(Wood, plain(3.8, 0.06, 0.05), 0., 0.275, head + s * 0.17);
        for j in 0..5 {
            let (x, z) = (-1.8 + j as f32 * 0.9, head + s * 0.25);
            b.add(Wood, bar(0.05, 0.95, 10), x, 0.02, z).add(Rope, ring(0.056, 0.012, 12), x, 0.42, z);
            parts::cap(&mut b, x, 0.5, z, 0.058, 0.045);
        }
    }
    parts::bank(&mut b, rnd, [-1.9, 1.9], 0.35, head, [0.2, 0.05, 0.22]);
    b
}

/// A computer's island with everything on it.
struct Isle {
    id: String,
    kind: Kind,
    online: bool,
    at: [f32; 2],
    /// Where its lamp is, and the top of the building.
    lamp: V3,
    top: f32,
    light: Light,
    hot: Spring,
}

struct Ship {
    /// What `Traffic` calls it.
    id: u32,
    chat: String,
    agent: Agent,
    named: bool,
    hot: Spring,
    glow: Spring,
    sign: Spring,
    boats: Vec<Boat>,
}

/// A sub-chat's boat. It keeps its place behind the ship until it's gone, so no boat ever crosses another.
struct Boat {
    chat: String,
    /// None: all places are taken, one of them by a boat that's just leaving.
    place: Option<usize>,
    gone: bool,
    named: bool,
    /// How much of it is there.
    out: Spring,
    hot: Spring,
    glow: Spring,
    sign: Spring,
}

impl Ship {
    /// Lets go of the boats that have left, and gives their places to those that wait.
    fn moor(&mut self, now: bool) {
        self.boats.retain(|b| !b.gone || b.place.is_some() && !now && b.out.v > 0.02);
        for i in 0..self.boats.len() {
            if self.boats[i].place.is_none() {
                let free = (0..BOATS).find(|p| self.boats.iter().all(|b| b.place != Some(*p)));
                let b = &mut self.boats[i];
                b.place = free;
                if free.is_some() {
                    Go { now, new: false }.to(&mut b.out, 1., 0.);
                }
            }
        }
    }
}

/// A ship as it's drawn: where it is, how much of it has come over the horizon, and how fast it goes ahead.
struct Afloat<'a> {
    ship: &'a Ship,
    at: V3,
    turn: f32,
    /// How its boats turn.
    tow: f32,
    out: f32,
    speed: f32,
}

pub struct Live {
    model: Model,
    shapes: Shapes,
    isles: Vec<Isle>,
    /// The big beam: its node, its paint, and which island it comes from.
    shaft: Node,
    air: usize,
    from: usize,
    traffic: Traffic,
    ships: Vec<Ship>,
    /// The last number given to a ship.
    last: u32,
    yaw: Spring,
    pitch: Spring,
    beam_on: Spring,
    hour: Spring,
    spring: Spring,
    autumn: Spring,
    winter: Spring,
    /// The chat the beam points at.
    first: Option<u32>,
    /// The computer a narrow picture shows.
    focus: Option<String>,
    /// Something works, so time goes by.
    works: bool,
    /// How long nobody has been there.
    quiet: f32,
    time: f32,
    rate: f32,
}

impl Default for Live {
    fn default() -> Self {
        let mut model = Model::new();
        let shapes = Shapes::new(&mut model);
        let one = |stiff: f32| Spring::new(0., stiff, 1.);
        let mut l = Live {
            model,
            shapes,
            isles: vec![],
            shaft: 0,
            air: 0,
            from: 0,
            traffic: Traffic::new(0),
            ships: vec![],
            last: 0,
            yaw: Spring::new(-0.3, 7., 1.),
            pitch: Spring::new(-0.1, 9., 1.),
            beam_on: one(14.),
            hour: one(2.6),
            spring: one(5.),
            autumn: one(5.),
            winter: one(5.),
            first: None,
            focus: None,
            works: false,
            quiet: 0.,
            time: 11.,
            rate: 0.,
        };
        l.build(&[]);
        l
    }
}

/// Whether two lists of computers need the same islands.
fn same(isles: &[Isle], to: &[Computer]) -> bool {
    isles.len() == to.len() && isles.iter().zip(to).all(|(a, b)| a.id == b.id && a.kind == b.kind)
}

/// The nearest way round from one angle to another.
fn near(from: f32, to: f32) -> f32 {
    let d = to - from;
    from + d.sin().atan2(d.cos())
}

impl Live {
    /// Puts up the islands. All shapes are there already.
    fn build(&mut self, computers: &[Computer]) {
        let s = &self.shapes;
        self.model.clear();
        let mut k = s.basics.make(std::mem::take(&mut self.model));
        let (world, stuff) = (k.world, k.stuff);
        let water = k.m.paint(sea());
        k.m.put_light(0, s.water, water, V3::ZERO);
        k.m.put_light(world, s.land, stuff, V3::ZERO);
        self.traffic = Traffic::new(computers.len());
        self.isles = computers
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let (x, z) = (self.traffic.x[i] as f32, island_z(i) as f32);
                let (home, Shape { size, foot, .. }) = (c.kind == Kind::Home, shape(c.kind));
                k.m.put(world, s.islands[usize::from(!home)][i % 3], stuff, v3(x, 0., z));
                k.m.put(world, s.jetty, stuff, v3(x, 0., z));
                let built = &s.towers[KINDS.iter().position(|k| *k == c.kind).unwrap_or(1)];
                let mut light = built.put(&mut k, v3(x + STAND, foot, z + STAND), 0., size, BLOOM);
                if let Some((node, at, _)) = &light.hinge {
                    k.m.set(*node, M4::move_to(*at) * M4::turn_x(-0.2) * M4::move_to(-*at));
                }
                if home {
                    let at = stand(v3(x + 1.5, 0.235, z + 0.42), M4::turn_y(-0.2), 0.8);
                    let house = k.m.joint(world, at);
                    k.m.put(house, s.keeper, stuff, V3::ZERO);
                    light.panes.extend(s.keeper_panes.iter().map(|(mesh, at, turn)| k.pane(house, *mesh, *at, *turn)));
                }
                let lamp = light.at + v3(0., light.lamp_y * size, 0.);
                let hot = Spring::new(0., 160., 1.);
                let (id, kind) = (c.id.clone(), c.kind);
                Isle { id, kind, online: c.online, at: [x, z], lamp, top: lamp.y + 0.55, light, hot }
            })
            .collect();
        self.from = computers.iter().position(|c| c.kind == Kind::Home).unwrap_or(0);
        self.air = k.m.paint(Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Beam, 0.));
        self.shaft = k.m.put_light(world, s.shaft, self.air, V3::ZERO);
        let snow = k.m.paint(Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Flake, 1.));
        k.m.put_light(0, s.flakes, snow, V3::ZERO);
        self.model = k.m;
    }

    /// What a chat's ship does. Every one of a computer that's off lies still where the working ones are. `asks`: one of
    /// its boats needs you.
    fn does(&self, computer: usize, doing: Doing, asks: bool) -> Does {
        match doing {
            _ if asks && self.isles[computer].online => Does::Waits,
            Doing::Finished => Does::Done,
            _ if !self.isles[computer].online => Does::Works,
            Doing::Idle => Does::Done,
            Doing::NeedsYou => Does::Waits,
            Doing::Working | Doing::Stopped => Does::Works,
        }
    }

    fn update(&mut self, h: &Harbor, now: bool) -> bool {
        let computers = &h.computers[..h.computers.len().min(ISLES)];
        let built = !same(&self.isles, computers);
        if built {
            self.build(computers);
        }
        let mut g = Go { now, new: built };
        for (l, c) in self.isles.iter_mut().zip(computers) {
            l.online = c.online;
            // A new island is there at once, as it is.
            let mut g2 = Go { now: now || built, new: false };
            let on = yes(c.online);
            g2.to(&mut l.light.lamp, on, 0.);
            g2.to(&mut l.light.bulb.on, on, 0.);
            l.light.panes.iter_mut().for_each(|p| g2.to(&mut p.on, on, 0.));
            g2.to(&mut l.hot, yes(h.hot.as_ref() == Some(&What::Computer(c.id.clone()))), 0.);
            g.new |= g2.new;
        }
        g.to(&mut self.hour, h.hour.clamp(0., 1.), 0.);
        g.to(&mut self.spring, yes(h.season == Season::Spring), 0.);
        g.to(&mut self.autumn, yes(h.season == Season::Autumn), 0.);
        g.to(&mut self.winter, yes(h.season == Season::Winter), 0.);
        g.to(&mut self.beam_on, yes(self.isles.get(self.from).is_some_and(|l| l.online)), 0.);

        let find: HashMap<&str, usize> = computers.iter().enumerate().map(|(i, c)| (c.id.as_str(), i)).collect();
        let ships = h.chats.iter().filter(|c| c.under.is_none());
        let chats: Vec<(&Chat, usize)> = ships.filter_map(|c| Some((c, *find.get(c.computer.as_str())?))).collect();
        let hot = |c: &Chat| h.hot.as_ref() == Some(&What::Chat(c.id.clone()));
        let mut old: HashMap<String, Ship> =
            std::mem::take(&mut self.ships).into_iter().map(|q| (q.chat.clone(), q)).collect();
        let mut all = vec![];
        let worked = self.works;
        (self.first, self.works) = (None, false);
        for (c, on) in &chats {
            let mut q = old.remove(&c.id).unwrap_or_else(|| {
                self.last += 1;
                g.new = true;
                let new = |stiff, damp| Spring::new(0., stiff, damp);
                let (hot, glow, sign) = (new(160., 1.), new(20., 1.), new(22., 0.8));
                Ship { id: self.last, chat: c.id.clone(), agent: c.agent, named: false, hot, glow, sign, boats: vec![] }
            });
            let boats: Vec<&Chat> = h.boats(&c.id).collect();
            let online = self.isles[*on].online;
            let does = self.does(*on, c.doing, boats.iter().any(|b| h.needs(b)));
            let needs = online && c.doing == Doing::NeedsYou;
            let lit = online && !matches!(c.doing, Doing::Finished | Doing::Stopped);
            g.to(&mut q.sign, yes(needs), 0.);
            g.to(&mut q.glow, yes(lit), 0.);
            g.to(&mut q.hot, yes(hot(c)), 0.);
            g.new |= q.agent != c.agent;
            (q.agent, q.named) = (c.agent, needs);
            self.works |= online && c.doing == Doing::Working;
            for b in &boats {
                if !q.boats.iter().any(|x| x.chat == b.id) {
                    g.new = true;
                    let new = |stiff, damp| Spring::new(0., stiff, damp);
                    let (out, hot, glow, sign) = (new(30., 1.), new(160., 1.), new(20., 1.), new(22., 0.8));
                    q.boats.push(Boat {
                        chat: b.id.clone(),
                        place: None,
                        gone: false,
                        named: false,
                        out,
                        hot,
                        glow,
                        sign,
                    });
                }
            }
            for x in &mut q.boats {
                let b = boats.iter().find(|b| b.id == x.chat);
                x.gone = b.is_none();
                let needs = b.is_some_and(|b| h.needs(b));
                // Its lamp says that it needs you. Three names at one ship would hide what they name.
                x.named = b.is_some_and(|b| b.named);
                let there = b.is_some_and(|b| h.computers.iter().all(|m| m.id != b.computer || m.online));
                self.works |= there && b.is_some_and(|b| b.doing == Doing::Working);
                let lit = b.is_some_and(|b| there && !matches!(b.doing, Doing::Finished | Doing::Stopped));
                g.to(&mut x.out, yes(b.is_some() && x.place.is_some()), 0.);
                g.to(&mut x.sign, yes(needs), 0.);
                g.to(&mut x.glow, yes(lit), 0.);
                // The ship and its boats stand out together.
                g.to(&mut x.hot, yes(b.is_some_and(|b| hot(b)) || hot(c)), 0.);
            }
            q.moor(now || built);
            if does == Does::Waits && self.first.is_none() {
                self.first = Some(q.id);
            }
            all.push((q.id, *on, does));
            self.ships.push(q);
        }
        // The ships of chats that are gone sail off, dark.
        for (_, mut q) in old.into_iter().filter(|_| !built) {
            g.to(&mut q.sign, 0., 0.);
            g.to(&mut q.glow, 0., 0.);
            g.to(&mut q.hot, 0., 0.);
            q.named = false;
            for b in &mut q.boats {
                (b.gone, b.named) = (true, false);
                g.to(&mut b.out, 0., 0.);
            }
            self.ships.push(q);
        }
        let off: Vec<bool> = self.isles.iter().map(|l| !l.online).collect();
        g.new |= worked != self.works;
        g.new |= self.traffic.set(&all, &off);
        if now || built {
            self.traffic.settle();
        }
        self.forget();

        self.focus = match &h.hot {
            Some(What::Computer(id)) => Some(id.clone()),
            Some(What::Chat(id)) => {
                let find = |id: &str| h.chats.iter().find(|c| c.id == *id);
                find(id).map(|c| c.under.as_deref().and_then(find).unwrap_or(c).computer.clone())
            }
            None => self.focus.take(),
        }
        .filter(|id| find.contains_key(id.as_str()));
        if self.focus.is_none() {
            let asks = |c: &Chat| c.doing == Doing::NeedsYou || h.boats(&c.id).any(|b| h.needs(b));
            let needs = chats.iter().find(|(c, _)| asks(c)).map(|(_, i)| *i);
            self.focus = self.isles.get(needs.unwrap_or(self.from)).map(|l| l.id.clone());
        }
        if now {
            self.rate = 0.;
        }
        self.point(now || built);
        self.pose();
        g.new
    }

    /// Leaves out the ships that have sailed off for good.
    fn forget(&mut self) {
        // Traffic only removes ships between updates. Most frames have no departures.
        if self.traffic.ids().count() == self.ships.len() {
            return;
        }
        let there: Vec<u32> = self.traffic.ids().collect();
        self.ships.retain(|q| there.contains(&q.id));
    }

    fn runs_now(&self) -> bool {
        self.works && self.quiet < QUIET
    }

    fn springs(&mut self) -> impl Iterator<Item = &mut Spring> {
        let sky = [
            &mut self.yaw,
            &mut self.pitch,
            &mut self.beam_on,
            &mut self.hour,
            &mut self.spring,
            &mut self.autumn,
            &mut self.winter,
        ];
        let isles = self.isles.iter_mut().flat_map(|l| {
            let panes = l.light.panes.iter_mut().map(|p| &mut p.on);
            [&mut l.light.lamp, &mut l.light.bulb.on, &mut l.hot].into_iter().chain(panes)
        });
        let ships = self.ships.iter_mut().flat_map(|q| {
            let boats = q.boats.iter_mut().flat_map(|b| [&mut b.out, &mut b.hot, &mut b.glow, &mut b.sign]);
            [&mut q.hot, &mut q.glow, &mut q.sign].into_iter().chain(boats)
        });
        sky.into_iter().chain(isles).chain(ships)
    }

    /// The home light stays on the chat that has waited longest, also while it comes in.
    fn point(&mut self, now: bool) {
        let Some(from) = self.isles.get(self.from).map(|l| l.lamp) else { return };
        let seen = self.first.and_then(|id| self.traffic.seen().find(|s| s.id == id));
        let to = seen.map_or(v3(from.x + 6., 1.6, -7.), |s| v3(s.at.x as f32, 0., s.at.z as f32)) - from;
        let mut g = Go { now, new: false };
        let yaw = near(self.yaw.v, (-to.z).atan2(to.x));
        g.to(&mut self.yaw, yaw, 0.);
        g.to(&mut self.pitch, to.y.atan2(to.x.hypot(to.z)), 0.);
    }

    fn look(&self) -> Look {
        Look::at_seasons(self.hour.v, self.spring.v, self.autumn.v, self.winter.v)
    }

    /// How strong the big beam is: faint by day, so it doesn't bleach the water and the ships, and full when it's dark.
    fn beam(&self) -> f32 {
        let dark = self.hour.v.clamp(0., 1.);
        self.beam_on.v.clamp(0., 1.) * (0.01 + 0.99 * dark * dark)
    }

    /// Puts everything that isn't a ship where it is now.
    fn pose(&mut self) {
        let (look, beam, m) = (self.look(), self.beam(), &mut self.model);
        for l in &self.isles {
            l.light.bulb.pose(m);
            l.light.panes.iter().for_each(|p| p.pose(m, &look));
            l.light.shine(m);
            m.set(l.light.node, stand(l.light.at, M4::ONE, l.light.size * (1. + l.hot.v * 0.03)));
        }
        let on = self.beam_on.v.clamp(0., 1.);
        if let Some(l) = self.isles.get(self.from) {
            m.set(self.shaft, M4::move_to(l.lamp) * M4::turn_y(self.yaw.v) * M4::turn_z(self.pitch.v));
        }
        m.paints[self.air].alpha = on * 0.25 + beam * 0.45;
    }

    /// The ships that can be seen, in the order they came.
    fn afloat(&self) -> Vec<Afloat<'_>> {
        let find: HashMap<u32, &Ship> = self.ships.iter().map(|q| (q.id, q)).collect();
        let put = |s: Seen| {
            let out = smooth((s.at.z - SEA) as f32 / 5.);
            let at = v3(s.at.x as f32, 0., s.at.z as f32);
            let (turn, tow) = (-s.at.f as f32, -s.tow as f32);
            Some(Afloat { ship: find.get(&s.id)?, at, turn, tow, out, speed: s.speed as f32 })
        };
        self.traffic.seen().filter_map(put).filter(|a| a.out > 0.).take(MANY).collect()
    }

    /// Where a boat is, and how big one of its units is there. None while it waits for a place.
    fn boat_at(&self, a: &Afloat, b: &Boat) -> Option<M4> {
        let [back, z] = PLACES[b.place?];
        let w = self.time * TAU / LOOP + (a.ship.id * 7) as f32 + z * 9.;
        let up = -0.02 + w.sin() * 0.01;
        let hitch = (M4::move_to(a.at) * M4::turn_y(a.turn)).point(v3(-(HITCH as f32) * a.out, 0., 0.));
        let at = (M4::move_to(hitch) * M4::turn_y(a.tow)).point(v3(-back * a.out, up, z * a.out));
        let size = BOAT * a.out * b.out.v.max(0.) * (1. + b.hot.v * 0.1);
        Some(stand(at, M4::turn_y(a.tow) * M4::turn_x((w * 1.3).sin() * 0.03), size))
    }

    /// The ship's boats, each on its line. What it says is what a ship says: lit or dark, and a light up its mast.
    fn draw_boats(&self, a: &Afloat, look: &Look, out: &mut Vec<Drawn>) {
        let s = &self.shapes;
        let stuff = Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Stuff, 1.);
        let mut put = |mesh, at, paint, casts| out.push(Drawn { mesh, at, paint, casts });
        for b in a.ship.boats.iter().filter(|b| b.out.v > 0.01) {
            let (Some(at), Some(place)) = (self.boat_at(a, b), b.place) else { continue };
            put(s.boat, at, stuff, true);
            let ship = M4::move_to(a.at) * M4::turn_y(a.turn) * M4::scale(v3(a.out, a.out, a.out));
            let tied = ship.point(stern(PLACES[place][1]));
            let way = at.point(v3(0.47, 0.27, 0.)) - tied;
            let (flat, long) = (way.x.hypot(way.z), way.len());
            let line = M4::move_to(tied) * M4::turn_y((-way.z).atan2(way.x)) * M4::turn_z(way.y.atan2(flat));
            put(s.line, line * M4::scale(v3(long, a.out, a.out)), stuff, true);
            let [x, y, z] = parts::LANTERN;
            let (glow, sign) = (b.glow.v.clamp(0., 1.), b.sign.v.max(0.));
            // Lit like the ship's windows, and bigger, higher and red when it needs you: it has no name beside it.
            let (dark, warm, call) = (hex(0x31436a), hex(0xffc06a), hex(0xff2f4e));
            let color = [0, 1, 2].map(|i| mix(mix(dark[i], warm[i], glow), call[i], sign.min(1.)));
            let shine = [0, 1, 2].map(|i| mix(warm[i] * 0.7 * glow, call[i] * 1.2, sign.min(1.)));
            let (r, up) = (0.08 + 0.05 * sign, RAISED * sign);
            if sign > 0.01 {
                put(s.pole, at * M4::move_to(v3(x, y, z)) * M4::scale(v3(1., up, 1.)), stuff, true);
            }
            let ball = at * M4::move_to(v3(x, y + up, z)) * M4::scale(v3(r, r, r));
            put(s.basics.bulb, ball, Paint { color, glow: shine, ..Paint::new(0, 0.3, 0., 0.) }, false);
            if sign > 0.01 {
                let size = 0.6 * sign.min(1.) * (0.6 + 0.4 * look.lamps);
                let halo = Paint::new(0xff4a62, 1., 0., 0.).kind(model::Kind::Halo, 0.3 + 0.35 * look.lamps);
                put(s.basics.quad, stand(ball.point(V3::ZERO), M4::ONE, size * a.out), halo, false);
            }
        }
    }

    fn draw_ship(&self, a: &Afloat, look: &Look, out: &mut Vec<Drawn>) {
        let s = &self.shapes;
        // Each one sways in its own way, whatever comes and goes around it.
        let (i, w) = (a.ship.id as f32 % 64., self.time * TAU / LOOP);
        let ahead = (a.speed / 0.8).clamp(0., 1.) * a.out;
        let busy = ahead.max(a.speed.abs().min(1.) * 0.4 * a.out);
        let sway = M4::turn_y(a.turn) * M4::turn_x((w + i).sin() * 0.018) * M4::turn_z((w + i * 1.3).sin() * 0.012);
        let up = v3(0., -0.04 + (w + i * 1.9).sin() * 0.014, 0.);
        let at = stand(a.at + up, sway, SIZE * a.out * (1. + a.ship.hot.v * 0.07));
        let stuff = Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Stuff, 1.);
        let mut put = |mesh, at, paint, casts| out.push(Drawn { mesh, at, paint, casts });
        put(s.hull, at, stuff, true);
        let flag = AGENTS.iter().position(|g| *g == a.ship.agent).unwrap_or(2);
        put(s.pennants[flag], at, stuff, false);

        let (dark, warm, glow) = (hex(0x31436a), hex(0xffc06a), a.ship.glow.v.clamp(0., 1.));
        let color = [0, 1, 2].map(|i| mix(dark[i], warm[i], glow));
        let shine = smooth((color[0] - 0.45) / 0.35) * 0.7;
        put(s.panes, at, Paint { color, glow: color.map(|c| c * shine), ..Paint::new(0, 0.2, 1., 0.) }, false);

        // The signal: a round light hoisted up the mast in a cage. Its height says "needs you" without any color.
        let sign = a.ship.sign.v;
        if sign > 0.01 {
            let top = at * M4::move_to(v3(MAST, SIGNAL - (1. - sign) * HOIST, 0.));
            put(s.cage, top, stuff, true);
            let glow = hex(0xff9a2e).map(|c| c * 1.2);
            let ball = top * M4::scale(v3(0.155, 0.155, 0.155));
            put(s.basics.bulb, ball, Paint { glow, ..Paint::new(0xffd28a, 0.4, 0., 0.) }, false);
            let size = 1.5 * sign.min(1.) * (0.85 + 0.15 * (w * 2.).sin()) * (0.6 + 0.4 * look.lamps);
            let halo = Paint::new(0xffb75e, 1., 0., 0.).kind(model::Kind::Halo, 0.3 + 0.35 * look.lamps);
            put(s.basics.quad, stand(top.point(V3::ZERO), M4::ONE, size * a.out), halo, false);
        }
        if busy > 0.02 {
            let foam = M4::scale(v3(SIZE * (0.5 + ahead * 0.5), 1., SIZE * ahead.max(1e-3)));
            let at = M4::move_to(a.at + v3(0., 0.012, 0.)) * M4::turn_y(a.turn) * foam;
            put(s.wake, at, Paint::new(0xffffff, 1., 0., 0.).kind(model::Kind::Wake, 0.85), false);
            let (sin, cos) = a.turn.sin_cos();
            for j in 0..PUFFS {
                let u = (self.time / LOOP + j as f32 / PUFFS as f32 + i * 0.13).fract();
                let r = 0.1 * (u * PI).sin() * (0.5 + u) * busy;
                let back = (-0.86 - u * 1.1) * SIZE;
                let at = a.at + v3(cos * back, (1.2 + u * 0.6) * SIZE, -sin * back);
                let smoke = Paint::new(0xeef1f6, 1., 0., 0.).kind(model::Kind::Glass, 0.34);
                put(s.basics.bulb, stand(at, M4::ONE, r.max(1e-3)), smoke, false);
            }
        }
    }
}

/// What a camera has to stay above: x, z, radius and top.
fn solids(isles: &[Isle]) -> Vec<[f32; 4]> {
    let two = |l: &Isle| [[l.at[0], l.at[1], SHORE, 0.7], [l.lamp.x, l.lamp.z, 0.5, l.top + 0.3]];
    isles.iter().flat_map(two).collect()
}

impl Play for Live {
    type State = Harbor;

    fn apply(&mut self, h: &Harbor, now: bool) -> bool {
        self.update(h, now)
    }

    fn aim(&self, _: &Harbor, view: &View, cam: &mut Camera, now: bool) -> bool {
        cam.hand.solids = Some(solids(&self.isles));
        let n = self.isles.len().max(1) as f32;
        // A narrow picture shows one computer.
        let shown = self.isles.iter().find(|l| view.small() && self.focus.as_ref() == Some(&l.id));
        let aim = match shown {
            Some(l) => Aim { look: [l.at[0], 0.4, 1.7], az: 0., el: 0.32, fit: [7.6, 12.2], stiff: 9. },
            None => Aim { look: [0., 0.75, 0.5], az: 0., el: 0.27, fit: [(n - 0.2) * GAP as f32, 12.4], stiff: 9. },
        };
        cam.point(&aim, view, now)
    }

    /// Time runs while something works, and slows to a stop when it may not. A ship that's on its way always gets there
    /// first.
    fn step(&mut self, dt: f32) -> bool {
        self.quiet += dt;
        self.ships.iter_mut().for_each(|q| q.moor(false));
        let moves = self.springs().fold(false, |b, s| s.step(dt) | b);
        let on = self.runs_now() || self.traffic.busy();
        self.rate += (yes(on) - self.rate) * (dt * 2.2).min(1.);
        if !on && self.rate < 0.01 {
            self.rate = 0.;
        }
        self.time = (self.time + dt * self.rate).rem_euclid(LOOP * 100.);
        self.traffic.step((dt * self.rate) as f64);
        self.forget();
        self.point(false);
        self.pose();
        moves || on || self.rate > 0.
    }

    fn awake(&mut self) -> bool {
        let slept = self.quiet >= QUIET;
        self.quiet = 0.;
        slept && self.works
    }

    fn runs(&self) -> bool {
        self.runs_now()
    }
}

impl Scene for Live {
    fn meshes(&self) -> &[Mesh] {
        &self.model.meshes
    }

    fn drawn(&self) -> Vec<Drawn> {
        let (mut all, look) = (self.model.drawn(), self.look());
        for a in &self.afloat() {
            self.draw_ship(a, &look, &mut all);
            self.draw_boats(a, &look, &mut all);
        }
        all
    }

    fn air(&self) -> Air {
        let look = self.look();
        let isles = self.isles.iter().map(|l| [l.at[0], l.at[1], SHORE, FLAT]).collect();
        let post = |l: &Isle| {
            let color = hex(shape(l.kind).color);
            Post { at: [l.lamp.x, l.lamp.z], tall: l.lamp.y + 0.3, half: 0.45, color }
        };
        let glint = |l: &Isle| [l.lamp.x, l.lamp.y, l.lamp.z, l.light.lamp.v.clamp(0., 1.) * 0.7 * look.lamps];
        let mut lamps: Vec<[f32; 4]> = self.isles.iter().map(glint).collect();
        let signs = self.afloat();
        let signs = signs.iter().filter(|a| a.ship.sign.v > 0.01).take(GLINTS);
        lamps.extend(signs.map(|a| [a.at.x, 1.1, a.at.z, a.ship.sign.v * a.out * 0.55 * look.lamps]));
        lamps.retain(|l| l[3] > 0.01);
        let (s, c) = self.pitch.v.sin_cos();
        let ray = Ray {
            from: self.isles.get(self.from).map_or(V3::ZERO, |l| l.lamp),
            to: v3(self.yaw.v.cos() * c, s, -self.yaw.v.sin() * c),
            power: self.beam() * 60.,
        };
        let turn = (self.time / LOOP).fract();
        let posts = self.isles.iter().map(post).collect();
        Air { look, turn, pan: 0., ice: ICE, isles, posts, lamps, ray, optics: look::FAR }
    }

    fn marks(&self, shot: &Shot) -> Vec<Mark> {
        let isle = |l: &Isle| {
            let mid = M4::move_to(v3(l.lamp.x, 0., l.lamp.z));
            let what = What::Computer(l.id.clone());
            mark(shot, what, true, mid, [[-0.55, 0.3, -0.55], [0.55, l.top, 0.55]], v3(0., l.top + OVER, 0.))
        };
        let ship = |a: &Afloat| {
            let top = if a.ship.sign.v > 0.5 { SIGNAL + 0.22 } else { 1.45 };
            let at = stand(a.at, M4::turn_y(a.turn), SIZE);
            let what = What::Chat(a.ship.chat.clone());
            // The name goes over the mast.
            mark(shot, what, a.ship.named, at, [[-1.15, 0., -0.36], [1.15, top, 0.36]], v3(MAST, top + OVER, 0.))
        };
        let boat = |(a, b): (&Afloat, &Boat)| {
            let top = parts::LANTERN[1] + 0.1 + if b.sign.v > 0.5 { RAISED + 0.05 } else { 0. };
            let (at, what) = (self.boat_at(a, b)?, What::Chat(b.chat.clone()));
            mark(shot, what, b.named, at, [[-0.5, 0., -0.23], [0.55, top, 0.23]], v3(0., top + OVER, 0.))
        };
        let ships = self.afloat();
        // One that sails off for good can't be opened any more.
        let there: Vec<&Afloat> = ships.iter().filter(|a| a.out > 0.5 && self.traffic.stays(a.ship.id)).collect();
        let boats =
            there.iter().flat_map(|a| a.ship.boats.iter().filter(|b| !b.gone && b.out.v > 0.5).map(|b| (*a, b)));
        let boats: Vec<Mark> = boats.filter_map(boat).collect();
        self.isles.iter().filter_map(isle).chain(there.iter().filter_map(|a| ship(a))).chain(boats).collect()
    }
}

/// How a box looks in a picture. None when some of it is behind the camera.
/// `over`: where its name goes.
fn mark(shot: &Shot, what: What, named: bool, at: M4, [a, z]: [[f32; 3]; 2], over: V3) -> Option<Mark> {
    let front = shot.up.cross(shot.right);
    let see = |p: V3| ((p - shot.eye).dot(front) > 1.).then(|| shot.see(p));
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for i in 0..8 {
        let side = |bit: usize| if i >> bit & 1 == 0 { a[bit] } else { z[bit] };
        let p = see(at.point(v3(side(0), side(1), side(2))))?;
        lo = [0, 1].map(|k| lo[k].min(p[k]));
        hi = [0, 1].map(|k| hi[k].max(p[k]));
    }
    let name = see(at.point(over))?;
    let far = (at.point(V3::ZERO) - shot.eye).dot(front);
    let half = [0, 1].map(|k| (hi[k] - lo[k]) / 2.);
    Some(Mark { what, at: [0, 1].map(|k| (hi[k] + lo[k]) / 2.), half, name, far, named })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harbor(chats: &[(&str, &str, Doing)]) -> Harbor {
        let computer = |(id, kind): (&str, Kind)| Computer { id: id.into(), name: id.into(), kind, online: true };
        let chat = |(id, on, doing): &(&str, &str, Doing)| Chat {
            id: (*id).into(),
            title: String::new(),
            agent: Agent::Claude,
            computer: (*on).into(),
            doing: *doing,
            under: None,
            named: false,
        };
        Harbor {
            computers: [("studio", Kind::Home), ("laptop", Kind::Laptop)].map(computer).into(),
            chats: chats.iter().map(chat).collect(),
            ..Default::default()
        }
    }

    fn map(l: &Live, h: &Harbor, view: &View) -> crate::harbor::Map {
        let mut cam = Camera::default();
        l.aim(h, view, &mut cam, true);
        crate::harbor::Map::new(l.marks(&cam.shot([0.; 2], [0.; 2])))
    }

    fn rest(l: &mut Live) -> Option<usize> {
        (0..60 * 400).find(|_| !l.step(1. / 60.))
    }

    #[test]
    fn everything_can_be_pointed_at_and_the_ones_that_need_you_are_named() {
        let all = [
            ("a", "studio", Doing::Working),
            ("b", "studio", Doing::NeedsYou),
            ("c", "laptop", Doing::Idle),
            ("d", "laptop", Doing::Finished),
            ("e", "nowhere", Doing::Working),
        ];
        let (h, mut l, view) = (harbor(&all), Live::default(), View::full(1200., 700., 1.));
        assert!(l.apply(&h, true));
        let m = map(&l, &h, &view);
        let named = |w: &What| m.find(w).map(|m| m.named);
        let chat = |id: &str| named(&What::Chat(id.into()));
        assert_eq!(["a", "b", "c", "d", "e"].map(chat), [Some(false), Some(true), Some(false), Some(false), None]);
        assert_eq!(named(&What::Computer("studio".into())), Some(true));
        for k in &m.marks {
            assert!(k.at.iter().all(|v| (0. ..1.).contains(v)), "{k:?}");
            // The middle of a ship is that ship, unless something is in front of it.
            let hit = m.under([k.at[0] * 1200., k.at[1] * 700.], [1200., 700.]).and_then(|w| m.find(w));
            assert!(hit.is_some_and(|h| h.far <= k.far), "{k:?} {hit:?}");
        }
        assert!(!l.apply(&h, false), "the same again is no news");
    }

    #[test]
    fn only_live_work_keeps_time_running() {
        let mut h = harbor(&[("a", "studio", Doing::Stopped), ("b", "laptop", Doing::Working)]);
        h.chats[1].under = Some("a".into());
        h.computers[1].online = false;
        let mut l = Live::default();
        l.apply(&h, true);
        assert!(!l.runs());
        h.computers[1].online = true;
        assert!(l.apply(&h, false));
        assert!(l.runs());
        h.chats[1].doing = Doing::Idle;
        assert!(l.apply(&h, false));
        assert!(!l.runs());
    }

    #[test]
    fn it_comes_to_rest_when_nothing_works_and_when_nobody_is_there() {
        let (h, mut l) = (harbor(&[("a", "studio", Doing::Working), ("b", "studio", Doing::Idle)]), Live::default());
        l.apply(&h, true);
        assert!(l.runs());
        let n = rest(&mut l).expect("nobody is there");
        assert!((QUIET as usize * 60..(QUIET as usize + 10) * 60).contains(&n), "{n}");
        assert!(l.awake() && !l.awake());
        // The one that finishes sails in first, then nothing moves.
        l.apply(&harbor(&[("a", "studio", Doing::Finished), ("b", "studio", Doing::Idle)]), false);
        assert!(!l.runs());
        let n = rest(&mut l).expect("nothing works");
        assert!((5 * 60..60 * 60).contains(&n), "{n}");
        assert!(!l.awake());
    }

    #[test]
    fn a_computer_that_goes_off_is_dark_and_its_ships_lie_still() {
        let all = [("a", "studio", Doing::Working), ("b", "studio", Doing::NeedsYou), ("c", "laptop", Doing::Working)];
        let (mut h, mut l) = (harbor(&all), Live::default());
        l.apply(&h, true);
        h.computers[0].online = false;
        assert!(l.apply(&h, false));
        for _ in 0..60 * 90 {
            l.step(1. / 60.);
        }
        let lit = |l: &Live, i: usize| (l.isles[i].light.lamp.v, l.isles[i].light.bulb.on.v);
        assert_eq!((lit(&l, 0), lit(&l, 1)), ((0., 0.), (1., 1.)));
        assert_eq!((l.beam_on.v, l.first), (0., None));
        for (i, a) in l.afloat().iter().enumerate() {
            assert_eq!((a.speed.abs() < 1e-3, a.ship.glow.v < 1e-3, a.ship.sign.v), (i < 2, i < 2, 0.));
        }
    }

    #[test]
    fn the_beam_is_faint_by_day_and_strong_when_it_is_dark() {
        let at = |hour: f32, season: Season| {
            let (h, mut l) = (harbor(&[("a", "studio", Doing::NeedsYou)]), Live::default());
            l.apply(&Harbor { hour, season, ..h }, true);
            (l.air().ray.power, l.model.paints[l.air].alpha)
        };
        for season in [Season::Summer, Season::Winter] {
            let [day, half, dark] = [0., 0.5, 1.].map(|h| at(h, season));
            // Far less than the sun, which has 3 to 4: the water mirrors the beam, so more is a white patch.
            assert!(day.0 > 0. && day.0 <= 0.61, "{day:?}");
            assert!(day.0 < half.0 && half.0 < dark.0 && dark.0 >= 59., "{half:?} {dark:?}");
            assert!(day.1 < 0.3 && dark.1 > 0.65, "{day:?} {dark:?}");
        }
    }

    /// The chip has the shapes from the start, so none may come later.
    #[test]
    fn other_computers_need_no_new_shapes() {
        let mut l = Live::default();
        let n = l.model.meshes.len();
        let mut h = harbor(&[("a", "studio", Doing::NeedsYou), ("b", "laptop", Doing::Working)]);
        l.apply(&h, true);
        for (i, kind) in KINDS.into_iter().cycle().take(14).enumerate() {
            h.computers.push(Computer { id: i.to_string(), name: String::new(), kind, online: true });
        }
        assert!(l.apply(&h, false));
        assert_eq!((l.model.meshes.len(), l.isles.len(), l.ships.len()), (n, ISLES, 2));
        assert!(l.drawn().iter().all(|d| d.mesh < n));
        h.computers.clear();
        l.apply(&h, false);
        assert_eq!((l.isles.len(), l.ships.len()), (0, 0));
        assert!(rest(&mut l).is_some());
    }

    #[test]
    fn replacing_one_ship_at_rest_forgets_only_the_departure() {
        let mut l = Live::default();
        l.apply(&harbor(&[("a", "studio", Doing::Idle), ("b", "studio", Doing::Idle)]), true);
        l.apply(&harbor(&[("b", "studio", Doing::Idle), ("c", "studio", Doing::Idle)]), true);
        assert_eq!(l.ships.iter().map(|s| s.chat.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        l.step(1. / 60.);
        assert_eq!(l.afloat().len(), 2);
    }

    #[test]
    fn a_chat_that_is_gone_sails_off_and_can_not_be_clicked() {
        let (mut h, mut l) = (harbor(&[("a", "studio", Doing::Idle), ("b", "studio", Doing::Idle)]), Live::default());
        l.apply(&h, true);
        h.chats.remove(0);
        l.apply(&h, false);
        for _ in 0..60 {
            l.step(1. / 60.);
        }
        let m = map(&l, &h, &View::full(1200., 700., 1.));
        assert_eq!((l.afloat().len(), m.find(&What::Chat("a".into()))), (2, None));
        assert!(rest(&mut l).is_some());
        assert_eq!((l.ships.len(), l.afloat().len()), (1, 1));
    }

    #[test]
    fn a_sub_chat_is_a_boat_behind_its_ship_and_never_in_another_boats_place() {
        let all = [("a", "studio", Doing::Idle), ("z", "studio", Doing::Working)];
        let (mut h, mut l, view) = (harbor(&all), Live::default(), View::full(1200., 700., 1.));
        let sub =
            |id: &str, doing| Chat { under: Some("a".into()), ..harbor(&[(id, "laptop", doing)]).chats[0].clone() };
        h.chats.extend(["s0", "s1", "s2", "s3"].map(|id| sub(id, Doing::Working)));
        l.apply(&h, true);
        assert_eq!(l.ships.len(), 2, "no ships of their own");
        let is = |l: &Live| -> Vec<(String, usize)> {
            let a = l.ships.iter().find(|q| q.chat == "a").unwrap();
            a.boats.iter().filter_map(|b| Some((b.chat.clone(), b.place?))).collect()
        };
        assert_eq!(is(&l), [("s0".into(), 0), ("s1".into(), 1), ("s2".into(), 2)]);
        // One ends: the fourth gets its place, once it's free.
        h.chats.retain(|c| c.id != "s1");
        assert!(l.apply(&h, false));
        assert!(is(&l).iter().all(|b| b.0 != "s3"));
        for _ in 0..60 * 20 {
            l.step(1. / 60.);
            let mut taken: Vec<usize> = is(&l).into_iter().map(|b| b.1).collect();
            taken.sort();
            taken.dedup();
            assert_eq!(taken.len(), is(&l).len());
        }
        assert_eq!(is(&l), [("s0".into(), 0), ("s2".into(), 2), ("s3".into(), 1)]);
        let m = map(&l, &h, &view);
        let mark = |id: &str| m.find(&What::Chat(id.into())).cloned();
        assert!(["s0", "s2", "s3"].iter().all(|id| mark(id).is_some_and(|m| !m.named)) && mark("s1").is_none());
        // One that stands for many has its name up, but no light.
        h.chats.iter_mut().filter(|c| c.id == "s3").for_each(|c| c.named = true);
        l.apply(&h, true);
        assert!(map(&l, &h, &view).find(&What::Chat("s3".into())).is_some_and(|m| m.named));
        assert!(l.ships.iter().flat_map(|q| &q.boats).all(|b| b.sign.v < 0.5));
        // One needs you: the ship brings it to the front, and only the boat has the light. Its name waits until you point at it.
        h.chats.iter_mut().filter(|c| c.id == "s2").for_each(|c| c.doing = Doing::NeedsYou);
        l.apply(&h, true);
        let m = map(&l, &h, &view);
        let named = |id: &str| m.find(&What::Chat(id.into())).map(|m| m.named);
        assert_eq!((named("a"), named("s2"), named("s0")), (Some(false), Some(false), Some(false)));
        assert!(l.ships.iter().flat_map(|q| &q.boats).all(|b| (b.sign.v > 0.5) == (b.chat == "s2")));
        assert_eq!(l.first, l.ships.iter().find(|q| q.chat == "a").map(|q| q.id));
        assert!(l.traffic.seen().any(|s| Some(s.id) == l.first && s.at.z > 5.), "in front");
        // Its ship's chat ends: the boats leave with it.
        h.chats.retain(|c| c.id == "z");
        l.apply(&h, false);
        assert!(map(&l, &h, &view).find(&What::Chat("s2".into())).is_none());
        rest(&mut l);
        assert_eq!(l.ships.len(), 1);
    }

    /// The boats are inside the water that `traffic` keeps free for their ship, with water between them and before it.
    #[test]
    fn the_boats_fit_behind_their_ship() {
        let shape = parts::boat().0;
        let [long, wide] =
            [0, 2].map(|k| shape.verts.iter().map(|v| v.0.arr()[k].abs()).fold(0., f32::max) * BOAT * 1.1);
        let [_, _, far, broad] = crate::traffic::SAFE.map(|v| v as f32);
        for (i, [x, z]) in PLACES.into_iter().enumerate() {
            assert!(x + long < far && z.abs() + wide < broad, "{i} is in its water");
            assert!(x - long > 0.828 - HITCH as f32 + 0.1, "{i} is clear of the ship");
            for [x2, z2] in &PLACES[i + 1..] {
                let water = ((x - x2).abs() - 2. * long).max((z - z2).abs() - 2. * wide);
                assert!(water > 0.03, "{water} between {i} and another");
            }
        }
    }

    /// What's behind a lighthouse doesn't take the pointer from it.
    #[test]
    fn a_boat_behind_a_lighthouse_is_not_what_is_pointed_at() {
        let at =
            |what, x: f32, half: [f32; 2], far| Mark { what, at: [x, 0.5], half, name: [x, 0.4], far, named: false };
        let (boat, tower) = (What::Chat("s".into()), What::Computer("studio".into()));
        let marks = vec![at(boat.clone(), 0.5, [0.01, 0.01], 30.), at(tower.clone(), 0.5, [0.03, 0.15], 20.)];
        let m = crate::harbor::Map::new(marks);
        assert_eq!(m.under([500., 350.], [1000., 700.]), Some(&tower));
    }

    #[test]
    fn a_narrow_picture_shows_the_computer_that_matters() {
        let (mut h, mut l) = (harbor(&[("a", "laptop", Doing::NeedsYou)]), Live::default());
        let mid = |l: &Live, h: &Harbor, id: &str| {
            map(l, h, &View::full(420., 700., 1.)).find(&What::Computer(id.into())).map(|m| m.at[0])
        };
        l.apply(&h, true);
        assert!(mid(&l, &h, "laptop").is_some_and(|x| (x - 0.5).abs() < 0.1));
        h.hot = Some(What::Computer("studio".into()));
        l.apply(&h, true);
        assert!(mid(&l, &h, "studio").is_some_and(|x| (x - 0.5).abs() < 0.1));
        // It stays there when the pointer leaves.
        h.hot = None;
        l.apply(&h, true);
        assert!(mid(&l, &h, "studio").is_some_and(|x| (x - 0.5).abs() < 0.1));
    }
}
