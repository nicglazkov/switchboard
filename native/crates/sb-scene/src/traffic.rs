//! Ships that never touch. No drawing in here: numbers in, places out, and the same for every frame rate.
//!
//! The rule: a ship books its whole way, place and time, before it leaves. The way is checked against every way that's
//! already booked, against every ship that stays where it is, and against the land. If it isn't clear, the ship stays
//! where it lies and tries again. A ship at rest is booked "here, for good", so nothing can be planned through it.
//! That's why no two can ever meet.
//!
//! The places: each computer has a round out at sea with 7 places that all move at one speed, 3 anchorages in front,
//! 3 berths at its jetty, and the open sea beyond the horizon, which always has room. Lanes are one way: out of the round
//! at its left, down the channel on the left, in to an anchorage or a berth, up the channel on the right, and back into
//! the round.

use std::collections::HashMap;
use std::f64::consts::PI;

use crate::routes::{Place, Route, touch, wrap};

/// Between two computers.
pub const GAP: f64 = 7.1;
/// Plans are made on whole ticks, seconds.
const TICK: f64 = 0.1;
/// The water that's a ship's own: half its length and half its width, then how far its boats reach behind its stern and
/// to each side. `SAFE` is what no two may ever share, and `ROOM` what a plan keeps free. The hull itself is 0.828 by
/// 0.26. A ship has the room for boats also when it has none, so they can come at any time.
#[cfg(test)]
pub const SAFE: [f64; 4] = [0.90, 0.33, 0.92, 0.33];
const ROOM: [f64; 4] = [0.95, 0.40, 0.96, 0.37];
/// Where the boats' lines are tied, behind the ship's middle.
pub const HITCH: f64 = 0.80;
/// The boats still point where the ship pointed this many seconds ago, and never bend away from it by more than `BEND`.
const LAGS: [f64; 2] = [0.5, 1.1];
const BEND: f64 = 0.4;
/// How fast the round goes, the speeds a ship tries on its way, stern first, and how quickly it gains or loses speed.
const ROUND_SPEED: f64 = 0.5;
const SAIL: [f64; 3] = [1.5, 1.1, 0.8];
const ASTERN: f64 = 0.8;
const PULL: f64 = 0.45;
/// How quickly the round of a computer that goes off comes to rest.
const SLOW: f64 = 0.2;
/// The round: half circles of this radius, straight lines of twice this, and its middle. On the bends the boats swing
/// out, and they have to stay clear of the lanes beside it (`MID`), or a round that lies still shuts them.
const ROUND_X: f64 = 2.35;
const ROUND_HALF: f64 = 1.9;
const ROUND_Z: f64 = -9.9;
const LAP: f64 = 2. * PI * ROUND_X + 4. * ROUND_HALF;
/// The heading at anchor, and where: beside the computer's middle, and z.
const ANCHOR_F: f64 = 0.14;
const ANCHOR: [[f64; 2]; 3] = [[1.2, 8.7], [-0.5, 10.1], [1.2, 12.]];
/// The heading at a berth, where they are, how far in front of the jetty, and the fairway in front of that.
const BERTH_F: f64 = -1.15;
const BERTH_X: [f64; 3] = [-0.7, 0.45, 1.6];
const BERTH_OUT: f64 = 1.36;
const FAIRWAY: f64 = 2.5;
/// The lanes, measured from the computer's middle: at the island, at the round, and at sea. Then where ships cross
/// between the round and the island, and the horizon.
const SIDE: f64 = 3.13;
const MID: f64 = 3.55;
const FAR: f64 = 3.05;
const CROSS: f64 = -4.25;
pub const SEA: f64 = -44.;
/// Where the head of the jetty is, in front of the island's middle.
pub const JETTY: f64 = 2.55;
/// Half the island's width and depth, with rocks and ice.
const SHORE: [f64; 2] = [2.15, 1.8];
/// Where ships slip into the round, as angles, from behind and from the front, and how long one may lie ready for it.
const JOIN: [[f64; 4]; 2] = [[0.2, 0.4, 0.6, 0.8], [1., 1.2, 1.4, 1.6]];
const READY: f64 = 5.;
/// How many ways are tried in one tick.
const TRIES: usize = 6;

const PLACES: usize = 7;
/// How many ships of one computer fit: on the round, in front and at the jetty.
pub const COUNTS: [usize; 3] = [PLACES, ANCHOR.len(), BERTH_X.len()];

pub fn island_z(i: usize) -> f64 {
    if i % 2 == 1 { -0.9 } else { 0.3 }
}

/// What a chat wants of its ship.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Works,
    Waits,
    Done,
}

/// Where a ship can stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Round(usize),
    Anchor(usize),
    Berth(usize),
    Sea,
}

/// The kinds of place, and how many a computer has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Round,
    Anchor,
    Berth,
    Sea,
}

impl At {
    fn sort(self) -> Sort {
        match self {
            At::Round(_) => Sort::Round,
            At::Anchor(_) => Sort::Anchor,
            At::Berth(_) => Sort::Berth,
            At::Sea => Sort::Sea,
        }
    }
}

impl Sort {
    fn all(self) -> Vec<At> {
        match self {
            Sort::Round => (0..PLACES).map(At::Round).collect(),
            Sort::Anchor => (0..ANCHOR.len()).map(At::Anchor).collect(),
            Sort::Berth => (0..BERTH_X.len()).map(At::Berth).collect(),
            Sort::Sea => vec![At::Sea],
        }
    }
}

/// One stretch of a way: from speed `v0` to `v1`, and never faster than `v`.
#[derive(Debug, Clone)]
struct Leg {
    route: Route,
    /// Stern first, from the route's end to its start.
    back: bool,
    v0: f64,
    v1: f64,
    v: f64,
    /// How long it speeds up, holds its speed, and takes in all.
    up: f64,
    hold: f64,
    time: f64,
}

impl Leg {
    fn new(route: Route, v0: f64, v1: f64, top: f64, back: bool) -> Leg {
        let len = route.len;
        let mut v = top.max(v0).max(v1);
        if (2. * v * v - v0 * v0 - v1 * v1) / (2. * PULL) > len {
            v = ((2. * PULL * len + v0 * v0 + v1 * v1) / 2.).max(0.).sqrt().max(v0).max(v1);
        }
        let (up, down) = ((v - v0) / PULL, (v - v1) / PULL);
        let hold = (len - (v + v0) / 2. * up - (v + v1) / 2. * down).max(0.) / v;
        Leg { route, back, v0, v1, v, up, hold, time: up + hold + down }
    }

    fn at(&self, t: f64) -> (Place, f64) {
        let len = self.route.len;
        let (s, v) = if t < self.up {
            (self.v0 * t + PULL * t * t / 2., self.v0 + PULL * t)
        } else if t < self.up + self.hold {
            ((self.v + self.v0) / 2. * self.up + self.v * (t - self.up), self.v)
        } else {
            let left = (self.time - t).max(0.);
            (len - self.v1 * left - PULL * left * left / 2., self.v1 + PULL * left)
        };
        let s = s.clamp(0., len);
        if self.back { (self.route.at(len - s), -v) } else { (self.route.at(s), v) }
    }
}

#[derive(Debug, Clone)]
struct Trip {
    legs: Vec<Leg>,
    leaves: f64,
    time: f64,
    to: At,
}

impl Trip {
    fn new(legs: Vec<Leg>, leaves: f64, to: At) -> Trip {
        let time = legs.iter().map(|l| l.time).sum();
        Trip { legs, leaves, time, to }
    }

    fn ends(&self) -> f64 {
        self.leaves + self.time
    }
}

#[derive(Debug, Clone)]
struct Ship {
    id: u32,
    computer: usize,
    does: Does,
    place: At,
    trip: Option<Trip>,
    /// The way that brought it here.
    came: Option<Trip>,
    /// The tick of its last try, and its place in the order in which ships got something new to do.
    tried: i64,
    since: u32,
    /// Its chat isn't there any more: it sails off.
    gone: bool,
}

impl Ship {
    /// Where it is, or will be.
    fn end(&self) -> At {
        self.trip.as_ref().map_or(self.place, |t| t.to)
    }
}

/// How far a round has turned: from `turned` at the time `from`, at speed `v` that becomes `goal`.
#[derive(Debug, Clone, Copy)]
struct Round {
    from: f64,
    turned: f64,
    v: f64,
    goal: f64,
    /// It goes at full speed, so ships may leave and join.
    open: bool,
}

impl Round {
    fn turned(&self, t: f64) -> f64 {
        let (d, a) = (t - self.from, if self.goal > self.v { SLOW } else { -SLOW });
        if d < 0. {
            return self.turned + self.v * d;
        }
        let u = d.min((self.goal - self.v).abs() / SLOW);
        self.turned + self.v * u + a * u * u / 2. + self.goal * (d - u)
    }

    fn speed(&self, t: f64) -> f64 {
        let u = (t - self.from).min((self.goal - self.v).abs() / SLOW);
        self.v + if self.goal > self.v { SLOW } else { -SLOW } * u
    }
}

/// Where a ship is at a moment: its place, which way its boats point, and its speed ahead (less than 0 is stern first).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    pub id: u32,
    pub at: Place,
    pub tow: f64,
    pub speed: f64,
}

pub struct Traffic {
    /// The middle of each computer.
    pub x: Vec<f64>,
    now: f64,
    tick: i64,
    ships: Vec<Ship>,
    rounds: Vec<Round>,
    off: Vec<bool>,
    serial: u32,
    /// Everyone's place at a tick, until something new is booked.
    booked: HashMap<i64, Vec<(u32, Tow)>>,
}

/// A ship's place, and which way its boats point.
type Tow = (Place, f64);

/// The boxes around a ship and around its boats, for `touch`.
fn around((p, tow): Tow, [long, wide, far, broad]: [f64; 4]) -> [(Place, [f64; 2]); 2] {
    let ((s, c), (ts, tc)) = (p.f.sin_cos(), tow.sin_cos());
    let mid = Place { x: p.x - c * HITCH - tc * far / 2., z: p.z - s * HITCH - ts * far / 2., f: tow };
    [(p, [long, wide]), (mid, [far / 2., broad])]
}

fn meet(a: Tow, b: Tow, room: [f64; 4]) -> bool {
    let b = around(b, room);
    around(a, room).iter().any(|a| b.iter().any(|b| touch(a.0, a.1, b.0, b.1)))
}

/// On a line through `a` with the heading `f`, where it gets to `x`.
fn reach(a: [f64; 2], f: f64, x: f64) -> [f64; 2] {
    [x, a[1] + (x - a[0]) * f.tan()]
}

impl Traffic {
    pub fn new(computers: usize) -> Traffic {
        let round = Round { from: 0., turned: 0., v: ROUND_SPEED, goal: ROUND_SPEED, open: true };
        Traffic {
            x: (0..computers).map(|i| (i as f64 - (computers as f64 - 1.) / 2.) * GAP).collect(),
            now: 0.,
            tick: 0,
            ships: vec![],
            rounds: vec![round; computers],
            off: vec![false; computers],
            serial: 0,
            booked: HashMap::new(),
        }
    }

    /// Down on the right, to the left in front, up on the left, to the right at the back.
    fn on_round(&self, c: usize, i: usize, t: f64) -> Place {
        self.on_track(c, i, self.rounds[c].turned(t))
    }

    fn on_track(&self, c: usize, i: usize, turned: f64) -> Place {
        let (r, h, x) = (ROUND_X, ROUND_HALF, self.x[c]);
        let mut s = (turned + i as f64 * LAP / PLACES as f64).rem_euclid(LAP);
        if s < 2. * h {
            return Place { x: x + r, z: ROUND_Z - h + s, f: PI / 2. };
        }
        s -= 2. * h;
        if s < PI * r {
            let a = s / r;
            return Place { x: x + r * a.cos(), z: ROUND_Z + h + r * a.sin(), f: PI / 2. + a };
        }
        s -= PI * r;
        if s < 2. * h {
            return Place { x: x - r, z: ROUND_Z + h - s, f: PI * 1.5 };
        }
        let a = PI + (s - 2. * h) / r;
        Place { x: x + r * a.cos(), z: ROUND_Z - h + r * a.sin(), f: PI / 2. + a }
    }

    fn at(&self, c: usize, place: At, t: f64) -> Place {
        let x = self.x[c];
        match place {
            At::Round(i) => self.on_round(c, i, t),
            At::Anchor(i) => Place { x: x + ANCHOR[i][0], z: ANCHOR[i][1], f: ANCHOR_F },
            At::Berth(i) => Place { x: x + BERTH_X[i], z: island_z(c) + JETTY + BERTH_OUT, f: BERTH_F },
            At::Sea => Place { x, z: SEA - 9., f: PI / 2. },
        }
    }

    /// Where a ship is on its way, or else the place it's in.
    fn on_way(&self, q: &Ship, trip: Option<&Trip>, t: f64) -> Result<(Place, f64), At> {
        let came = || q.came.as_ref().filter(|m| (m.leaves..m.ends()).contains(&t));
        let Some(trip) = trip.filter(|m| t >= m.leaves).or_else(came) else { return Err(q.place) };
        let mut left = t - trip.leaves;
        for l in &trip.legs {
            if left <= l.time {
                return Ok(l.at(left));
            }
            left -= l.time;
        }
        Err(trip.to)
    }

    /// Where a ship is at any time from now on. None beyond the horizon.
    fn place(&self, q: &Ship, trip: Option<&Trip>, t: f64) -> Option<(Place, f64)> {
        let place = match self.on_way(q, trip, t) {
            Ok(at) => return Some(at),
            Err(place) => place,
        };
        let speed = if let At::Round(_) = place { self.rounds[q.computer].speed(t) } else { 0. };
        (place != At::Sea).then(|| (self.at(q.computer, place, t), speed))
    }

    /// The same with its boats. They follow where it went, so in a bend they swing behind it.
    fn towing(&self, q: &Ship, trip: Option<&Trip>, t: f64) -> Option<(Tow, f64)> {
        let (p, speed) = self.place(q, trip, t)?;
        let c = q.computer;
        let was = |lag: f64| {
            let was = match self.on_way(q, trip, t - lag) {
                // Also on a round that lies still they lie along it.
                Err(At::Round(i)) => self.on_track(c, i, self.rounds[c].turned(t) - ROUND_SPEED * lag),
                _ => self.place(q, trip, t - lag).map_or(p, |o| o.0),
            };
            wrap(was.f - p.f)
        };
        let bend = LAGS.map(was).iter().sum::<f64>() / LAGS.len() as f64;
        Some(((p, p.f + BEND * (bend / BEND).tanh()), speed))
    }

    /// Every ship on this side of the horizon.
    pub fn seen(&self) -> impl Iterator<Item = Seen> + '_ {
        self.ships.iter().filter_map(|q| {
            let ((at, tow), speed) = self.towing(q, q.trip.as_ref(), self.now)?;
            Some(Seen { id: q.id, at, tow, speed })
        })
    }

    /// Every ship there still is, also the ones out of sight and the ones that are leaving for good.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.ships.iter().map(|q| q.id)
    }

    /// Whether it's still wanted, and not leaving for good.
    pub fn stays(&self, id: u32) -> bool {
        self.ships.iter().any(|q| q.id == id && !q.gone)
    }

    fn fairway(&self, c: usize) -> f64 {
        island_z(c) + JETTY + BERTH_OUT + FAIRWAY
    }

    /// Where the line of a berth meets the fairway.
    fn berthing(&self, c: usize, i: usize) -> [f64; 2] {
        [self.x[c] + BERTH_X[i] - FAIRWAY / (-BERTH_F).tan(), self.fairway(c)]
    }

    /// The way from where a ship lies to another place: when it leaves and its legs. None when there's none right now.
    fn way(&self, q: &Ship, to: At, top: f64) -> Option<Trip> {
        let (c, now) = (q.computer, self.now);
        let (x, fair, p) = (self.x[c], self.fairway(c), self.at(c, q.place, now));
        let here = [p.x, p.z];
        let mut legs = vec![];
        let mut v0 = 0.;
        let mut way = match q.place {
            At::Round(_) => {
                v0 = ROUND_SPEED;
                let (s, c) = p.f.sin_cos();
                let left = x - SIDE;
                let ahead = |z: f64| p.x + (z - p.z) * c / s;
                if to == At::Sea {
                    // From the left side, on its way back.
                    let e = -15.35;
                    if s > -0.93 || p.x > x || p.z < e + 0.6 {
                        return None;
                    }
                    vec![here, [ahead(e), e], [x - 1.95, -17.55], [x - 1.95, SEA]]
                } else {
                    let out = (c < -0.5 && p.x > left + 0.9).then(|| reach(here, p.f, left));
                    match out.filter(|b| b[1] > -6. && b[1] < -3.6) {
                        Some(b) => vec![here, b],
                        None if s > 0.5 && p.z <= CROSS - 0.8 && ahead(CROSS) >= left + 1. => {
                            vec![here, [ahead(CROSS), CROSS], [left, CROSS]]
                        }
                        None => return None,
                    }
                }
            }
            At::Sea => {
                v0 = top;
                if let At::Round(_) = to {
                    vec![[x - 0.6, SEA]]
                } else {
                    vec![[x - FAR, SEA], [x - FAR, -17.55], [x - MID, -15.35], [x - MID, -4.8], [x - SIDE, -3.2]]
                }
            }
            At::Anchor(_) => vec![here, reach(here, p.f, x + SIDE)],
            At::Berth(i) => {
                let turn = self.berthing(c, i);
                let clear = [turn[0] - 1.35, fair];
                legs.push(Leg::new(Route::new(&[clear, turn, here])?, 0., 0., ASTERN, true));
                vec![clear, [x + SIDE, fair]]
            }
        };
        let home = |p: At| matches!(p, At::Anchor(_) | At::Berth(_));
        if home(q.place) && to == At::Sea {
            way.extend([[x + SIDE, -3.2], [x + MID, -4.8], [x + MID, -15.35], [x + FAR, -17.55], [x + FAR, SEA]]);
        }
        if home(q.place) && home(to) {
            // A lap around the island.
            way.extend([[x + SIDE, CROSS], [x - SIDE, CROSS]]);
        }
        let end = self.at(c, to, now);
        match to {
            At::Anchor(_) => way.extend([reach([end.x, end.z], ANCHOR_F, x - SIDE), [end.x, end.z]]),
            At::Berth(i) => way.extend([[x - SIDE, fair], self.berthing(c, i), [end.x, end.z]]),
            _ => {}
        }
        let At::Round(place) = to else {
            let v1 = if to == At::Sea { top } else { 0. };
            legs.push(Leg::new(Route::new(&way)?, v0, v1, top, false));
            return Some(Trip::new(legs, now, to));
        };
        // Joining the round: there are a few points where a ship can slip in along the track. Its place passes each of
        // them at a known time, and the ship leaves so that it's there then.
        let sea = q.place == At::Sea;
        let (from, lap) = (if sea { x - 0.6 } else { x + SIDE }, LAP / ROUND_SPEED);
        let before: f64 = legs.iter().map(|l| l.time).sum();
        let mut best: Option<(f64, Leg)> = None;
        for u in JOIN[usize::from(!sea)] {
            let arc = if sea { 4. * ROUND_HALF + ROUND_X * (1.5 * PI + u) } else { 2. * ROUND_HALF + ROUND_X * u };
            let gone = self.rounds[c].turned(now) + place as f64 * LAP / PLACES as f64;
            let due = (arc - gone).rem_euclid(LAP) / ROUND_SPEED;
            let on = self.on_round(c, place, now + due);
            let mut way = way.clone();
            way.extend([reach([on.x, on.z], on.f, from), [on.x, on.z]]);
            let Some(route) = Route::new(&way) else { continue };
            let leg = Leg::new(route, v0, ROUND_SPEED, top, false);
            let late = (due - before - leg.time).rem_euclid(lap);
            if late <= READY && best.as_ref().is_none_or(|b| late < b.0) {
                best = Some((late, leg));
            }
        }
        let (late, leg) = best?;
        legs.push(leg);
        Some(Trip::new(legs, now + late, to))
    }

    /// Whether a way is free of every other ship, for as long as anything is booked, and of the land.
    fn clear(&mut self, q: &Ship, trip: &Trip) -> bool {
        let last = self.ships.iter().filter_map(|o| Some(o.trip.as_ref()?.ends())).fold(trip.ends(), f64::max);
        let mut k = (trip.leaves / TICK).ceil() as i64;
        while k as f64 * TICK <= last + TICK {
            let t = k as f64 * TICK;
            match self.towing(q, Some(trip), t) {
                None if t > trip.ends() => break,
                None => {}
                Some((me, _)) => {
                    if t <= trip.ends() && self.aground(me, ROOM) {
                        return false;
                    }
                    let close = |p: &Place| (p.x - me.0.x).powi(2) + (p.z - me.0.z).powi(2) <= 13.;
                    let hit = |(id, p): &(u32, Tow)| *id != q.id && close(&p.0) && meet(me, *p, ROOM);
                    if self.booked(k).iter().any(hit) {
                        return false;
                    }
                }
            }
            k += 1;
        }
        true
    }

    fn booked(&mut self, k: i64) -> &[(u32, Tow)] {
        if !self.booked.contains_key(&k) {
            let at = |q: &Ship| Some((q.id, self.towing(q, q.trip.as_ref(), k as f64 * TICK)?.0));
            let row = self.ships.iter().filter_map(at).collect();
            self.booked.insert(k, row);
        }
        &self.booked[&k]
    }

    /// Whether a ship or its boats touch a jetty or an island.
    fn aground(&self, tow: Tow, room: [f64; 4]) -> bool {
        around(tow, room).into_iter().any(|(p, half)| self.on_land(p, half))
    }

    fn on_land(&self, p: Place, half: [f64; 2]) -> bool {
        let (s, c) = p.f.sin_cos();
        (0..self.x.len()).any(|i| {
            let (x, z) = (self.x[i], island_z(i));
            if (p.x - x).abs() > 4. || (p.z - z).abs() > 4.5 {
                return false;
            }
            let land = |z: f64, h| touch(p, half, Place { x, z, f: 0. }, h);
            // The jetty's head and the way to it.
            land(z + JETTY, [1.98, 0.32])
                || land(z + 1.9, [0.24, 0.7])
                || (-4..=4).any(|a| {
                    let a = a as f64 / 4. * half[0];
                    [-half[1], half[1]].into_iter().any(|b| {
                        let (dx, dz) = (p.x + c * a - s * b - x, p.z + s * a + c * b - z);
                        (dx / SHORE[0]).powi(2) + (dz / SHORE[1]).powi(2) < 1.
                    })
                })
        })
    }

    /// Who's there and what it does, in the order they last changed, and which computers are off.
    /// True if that's any news.
    pub fn set(&mut self, all: &[(u32, usize, Does)], off: &[bool]) -> bool {
        let serial = self.serial;
        let mut new = self.off != off;
        self.booked.clear();
        self.off = off.to_vec();
        for &(id, computer, does) in all {
            let i = self.ships.iter().position(|q| q.id == id).unwrap_or_else(|| {
                let place = At::Sea;
                self.ships.push(Ship {
                    id,
                    computer,
                    does,
                    place,
                    trip: None,
                    came: None,
                    tried: -99,
                    since: 0,
                    gone: false,
                });
                self.ships.len() - 1
            });
            let q = &mut self.ships[i];
            if q.does != does || q.since == 0 {
                self.serial += 1;
                (q.does, q.since) = (does, self.serial);
            }
        }
        for q in &mut self.ships {
            let gone = !all.iter().any(|a| a.0 == q.id);
            new |= gone != q.gone;
            q.gone = gone;
        }
        // A ship whose chat ended while its computer is offline can't sail out on a stopped round; drop it right away
        // so no dark unclickable ship sits frozen in the harbor.
        let before = self.ships.len();
        self.ships.retain(|q| !(q.gone && q.trip.is_none() && self.off.get(q.computer).copied().unwrap_or(false)));
        new |= self.ships.len() != before;
        new || self.serial != serial
    }

    /// The kinds of place a ship should be in, the best first.
    fn wants(&self, q: &Ship) -> &'static [Sort] {
        let before = |does: Does, first: fn(u32, u32) -> bool| {
            let same = |s: &&Ship| s.computer == q.computer && s.does == does && !s.gone && first(s.since, q.since);
            self.ships.iter().filter(same).count()
        };
        match q.does {
            _ if q.gone => &[Sort::Sea],
            // The ones that waited longest have the anchorages. The others stay on the round.
            Does::Waits if q.place.sort() == Sort::Anchor || before(Does::Waits, |a, b| a < b) < ANCHOR.len() => {
                &[Sort::Anchor, Sort::Round, Sort::Sea]
            }
            Does::Works | Does::Waits => &[Sort::Round, Sort::Sea],
            // The ones that finished last have the berths.
            Does::Done if before(Does::Done, |a, b| a > b) < BERTH_X.len() => &[Sort::Berth, Sort::Sea],
            Does::Done => &[Sort::Sea],
        }
    }

    /// The places it may go to now. None if it's where it belongs, or has to wait.
    fn goals(&self, q: &Ship) -> Vec<At> {
        let wants = self.wants(q);
        for sort in wants {
            if *sort == q.place.sort() {
                return vec![];
            }
            if *sort == Sort::Sea {
                // One that's done waits for a berth instead of sailing off.
                let waits = q.does == Does::Done && !q.gone && wants[0] != Sort::Sea;
                return if waits { vec![] } else { vec![At::Sea] };
            }
            let taken = |p: &At| self.ships.iter().any(|s| s.computer == q.computer && s.end() == *p);
            let free: Vec<At> = sort.all().into_iter().filter(|p| !taken(p)).collect();
            if !free.is_empty() {
                return free;
            }
        }
        vec![]
    }

    fn plan(&mut self) {
        let now = self.now;
        for c in 0..self.rounds.len() {
            // The round of a computer that's off comes to rest, once nobody of it is on the way.
            let goal = if self.off[c] { 0. } else { ROUND_SPEED };
            let r = self.rounds[c];
            if goal != r.goal && !self.ships.iter().any(|s| s.computer == c && s.trip.is_some()) {
                self.rounds[c] = Round { from: now, turned: r.turned(now), v: r.speed(now), goal, open: false };
                self.booked.clear();
            }
            let r = &mut self.rounds[c];
            r.open = r.goal == ROUND_SPEED && goal == r.goal && r.speed(now) > ROUND_SPEED - 1e-9;
        }
        // The one that tried longest ago. One that needs you goes ahead.
        let rank = |q: &Ship| q.tried - if q.does == Does::Waits { 6 } else { 0 };
        let mut best: Option<(i64, usize)> = None;
        for (i, q) in self.ships.iter().enumerate() {
            let sooner = best.is_none_or(|b| rank(q) < b.0);
            if sooner && q.trip.is_none() && self.rounds[q.computer].open && !self.goals(q).is_empty() {
                best = Some((rank(q), i));
            }
        }
        let Some((_, i)) = best else { return };
        self.ships[i].tried = self.tick;
        let (q, goals) = (self.ships[i].clone(), self.goals(&self.ships[i]));
        let mut tries = 0;
        for (top, to) in SAIL.into_iter().flat_map(|top| goals.iter().map(move |to| (top, *to))) {
            let Some(trip) = self.way(&q, to, top) else { continue };
            if self.clear(&q, &trip) {
                self.ships[i].trip = Some(trip);
                self.booked.clear();
                return;
            }
            tries += 1;
            if tries >= TRIES {
                return;
            }
        }
    }

    /// Goes on by `dt` seconds. Plans are made on whole ticks, so it doesn't matter how the time is cut up.
    pub fn step(&mut self, dt: f64) {
        let to = self.now + dt;
        while (self.tick + 1) as f64 * TICK <= to + 1e-9 {
            self.tick += 1;
            self.now = self.tick as f64 * TICK;
            self.booked.remove(&(self.tick - 1));
            for q in &mut self.ships {
                if let Some(trip) = q.trip.take_if(|m| self.now >= m.ends()) {
                    q.place = trip.to;
                    q.came = Some(trip);
                }
            }
            self.ships.retain(|q| !q.gone || q.trip.is_some() || (q.place != At::Sea && !self.off[q.computer]));
            self.plan();
        }
        self.now = to;
    }

    /// Puts every ship where it belongs at once: for the first picture and for less motion.
    pub fn settle(&mut self) {
        self.booked.clear();
        let now = self.now;
        for (r, off) in self.rounds.iter_mut().zip(&self.off) {
            let v = if *off { 0. } else { ROUND_SPEED };
            *r = Round { from: now, turned: r.turned(now), v, goal: v, open: !off };
        }
        self.ships.retain(|q| !q.gone);
        for i in 0..self.ships.len() {
            let q = &mut self.ships[i];
            q.came = None;
            if let Some(trip) = q.trip.take() {
                q.place = trip.to;
            }
            if !self.wants(&self.ships[i]).contains(&self.ships[i].place.sort()) {
                self.ships[i].place = At::Sea;
            }
        }
        // Those that need you first, the longest wait first. Then the others, the newest first.
        let mut order: Vec<usize> = (0..self.ships.len()).collect();
        order.sort_by_key(|&i| {
            let q = &self.ships[i];
            let waits = q.does == Does::Waits;
            (!waits, if waits { q.since as i64 } else { -(q.since as i64) })
        });
        for i in order {
            let goals = self.goals(&self.ships[i]);
            if let Some(to) = goals.get(if goals.len() > 3 { goals.len() / 2 } else { 0 }) {
                self.ships[i].place = *to;
            }
        }
    }

    /// Whether anyone is on the way or able to go, or a round is changing its speed.
    pub fn busy(&self) -> bool {
        let slows = |c: usize| (self.rounds[c].speed(self.now) - self.rounds[c].goal).abs() > 1e-9;
        let turns = |c: usize| (self.rounds[c].goal == 0.) != self.off[c];
        (0..self.rounds.len()).any(|c| slows(c) || turns(c))
            || self.ships.iter().any(|q| q.trip.is_some() || self.rounds[q.computer].open && !self.goals(q).is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same made-up numbers every time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 = self.0 * 48271 % 2147483647;
            self.0 as f64 / 2147483647.
        }

        fn below(&mut self, n: usize) -> usize {
            (self.roll() * n as f64) as usize
        }
    }

    const FRAMES: [&str; 3] = ["60", "30", "uneven"];
    /// Longer than this without getting away is stuck, in seconds.
    const STUCK: f64 = 240.;

    /// A harbor where chats start, change and end, and computers go off and on. Every frame is checked. Gives where all of
    /// them are in the end and the longest wait.
    fn run(chats: usize, computers: usize, frames: &str, seed: u64, minutes: f64) -> (Vec<Seen>, f64) {
        let mut dice = Dice(seed * 7919 + chats as u64 * 131 + 1);
        let mut t = Traffic::new(computers);
        let does = [Does::Works, Does::Works, Does::Waits, Does::Done];
        let (mut all, mut serial, mut off) = (vec![], 0, vec![false; computers]);
        let mut add = |all: &mut Vec<_>, dice: &mut Dice| {
            serial += 1;
            all.push((serial, dice.below(computers), does[dice.below(4)]));
        };
        (0..chats).for_each(|_| add(&mut all, &mut dice));
        t.set(&all, &off);
        if dice.roll() < 0.5 {
            t.settle();
        }
        let (mut now, mut next, mut count, mut longest) = (0., 0., 0, 0f64);
        let mut last: HashMap<u32, (Tow, f64)> = HashMap::new();
        let mut since: HashMap<u32, (At, Sort, f64)> = HashMap::new();
        while now < minutes * 60. {
            if now >= next {
                next = now + dice.roll() * 900. / chats.max(8) as f64;
                let r = dice.roll();
                if r < 0.72 && !all.is_empty() {
                    let mut x = all.remove(dice.below(all.len()));
                    x.2 = does[dice.below(4)];
                    all.push(x);
                } else if r < 0.85 && !all.is_empty() {
                    all.remove(dice.below(all.len()));
                } else if all.len() < chats {
                    add(&mut all, &mut dice);
                }
                if dice.roll() < 0.02 {
                    let c = dice.below(computers);
                    off[c] = !off[c];
                }
                while (all.len() as f64) < chats as f64 * 0.7 {
                    add(&mut all, &mut dice);
                }
                t.set(&all, &off);
            }
            let dt = match frames {
                "60" => 1. / 60.,
                "30" => 1. / 30.,
                _ if dice.roll() < 0.02 => 0.1 + dice.roll() * 0.4,
                _ => 1. / 144. + dice.roll() * 0.045,
            };
            t.step(dt);
            now += dt;
            count += 1;
            let all: Vec<Seen> = t.seen().collect();
            for (i, a) in all.iter().enumerate() {
                let at = format!("{chats} chats, {frames}, seed {seed}, {now:.1} s: {a:?}");
                assert!(!t.aground((a.at, a.tow), SAFE), "aground, {at}");
                let was = last.insert(a.id, ((a.at, a.tow), now));
                if let Some(((p, tow), then)) = was.filter(|((p, _), _)| p.z.min(a.at.z) > -40.) {
                    let far = (a.at.x - p.x).hypot(a.at.z - p.z);
                    assert!(now - then > 0.6 || far <= (now - then) * 1.7 + 0.05, "a jump of {far}, {at}");
                    let swing = wrap(a.tow - tow).abs();
                    assert!(now - then > 0.6 || swing <= (now - then) * 3. + 0.02, "the boats jump by {swing}, {at}");
                }
                for b in &all[i + 1..] {
                    assert!(!meet((a.at, a.tow), (b.at, b.tow), SAFE), "touches {b:?}, {at}");
                }
            }
            if count % 30 == 0 {
                for q in &t.ships {
                    let goals = if q.trip.is_none() && t.rounds[q.computer].open { t.goals(q) } else { vec![] };
                    let Some(goal) = goals.first() else {
                        since.remove(&q.id);
                        continue;
                    };
                    let is = (q.place, goal.sort(), now);
                    let was = since.entry(q.id).or_insert(is);
                    if (was.0, was.1) != (is.0, is.1) {
                        *was = is;
                    }
                    longest = longest.max(now - was.2);
                    assert!(now - was.2 < STUCK, "{chats} chats, {frames}, seed {seed}: stuck {q:?} {goals:?}");
                }
            }
        }
        (t.seen().collect(), longest)
    }

    /// `HARBOR_MINUTES` and `HARBOR_SEEDS` make it run longer.
    #[test]
    fn no_ship_touches_another_runs_aground_or_gets_stuck() {
        let more = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        let (minutes, seeds) = (more("HARBOR_MINUTES", 6) as f64, more("HARBOR_SEEDS", 1));
        for seed in 1..=seeds {
            for chats in [1, 5, 20, 60] {
                for frames in FRAMES {
                    let (_, longest) = run(chats, 4, frames, seed, minutes);
                    println!("{chats} chats, {frames}, seed {seed}: the longest wait was {longest:.0} s");
                }
            }
        }
        run(60, 8, "60", 9, minutes);
        run(20, 1, "uneven", 4, minutes);
    }

    #[test]
    fn the_same_things_happening_give_the_same_harbor() {
        assert_eq!(run(20, 4, "uneven", 3, 4.).0, run(20, 4, "uneven", 3, 4.).0);
    }

    /// Every way there is, with every other place in the harbor taken by a ship that never leaves: it has to open within
    /// one lap.
    #[test]
    fn every_way_opens_with_all_other_places_taken() {
        let sorts = [Sort::Round, Sort::Anchor, Sort::Berth, Sort::Sea];
        let ship = |id, computer, place| Ship {
            id,
            computer,
            does: Does::Works,
            place,
            trip: None,
            came: None,
            tried: 0,
            since: 1,
            gone: false,
        };
        let places = || sorts.into_iter().flat_map(Sort::all);
        // Neighbours are alike two by two, and the first and the last have one on one side only.
        for (c, from, to) in (0..4).flat_map(|c| places().flat_map(move |a| places().map(move |b| (c, a, b)))) {
            if from.sort() == to.sort() {
                continue;
            }
            let mut t = Traffic::new(4);
            for (c2, p) in (0..4).flat_map(|c| places().map(move |p| (c, p))) {
                if p != At::Sea && !(c2 == c && (p == from || p == to)) {
                    t.ships.push(ship(t.ships.len() as u32 + 1, c2, p));
                }
            }
            let q = ship(0, c, from);
            t.ships.push(q.clone());
            let opens = (0..420).step_by(2).any(|k| {
                (t.tick, t.now) = (k, k as f64 * TICK);
                t.booked.clear();
                SAIL.into_iter().any(|top| t.way(&q, to, top).is_some_and(|w| t.clear(&q, &w)))
            });
            assert!(opens, "{c}: {from:?} to {to:?}");
        }
    }

    #[test]
    fn a_closed_chat_does_not_stay_after_landing_on_an_offline_computer() {
        let mut t = Traffic::new(1);
        t.set(&[(1, 0, Does::Done)], &[false]);
        t.step(TICK);
        let end = t.ships[0].trip.as_ref().unwrap().ends();
        t.set(&[], &[true]);
        assert!(t.ids().any(|id| id == 1));
        t.step(end);
        assert!(t.ids().next().is_none());
    }

    #[test]
    fn everyone_is_where_the_chat_says() {
        let mut t = Traffic::new(2);
        let all: Vec<_> = (1..=5)
            .map(|i| (i, 0, Does::Waits))
            .chain((6..=10).map(|i| (i, 0, Does::Done)))
            .chain([(11, 1, Does::Works)])
            .collect();
        t.set(&all, &[false, true]);
        t.settle();
        let sort = |t: &Traffic, id: u32| t.ships.iter().find(|q| q.id == id).map(|q| q.end().sort());
        let is = |t: &Traffic, ids: std::ops::RangeInclusive<u32>, s| ids.into_iter().all(|i| sort(t, i) == Some(s));
        assert!(is(&t, 1..=3, Sort::Anchor) && is(&t, 4..=5, Sort::Round), "the first three lie in front");
        assert!(is(&t, 8..=10, Sort::Berth) && is(&t, 6..=7, Sort::Sea), "the last three have a berth");
        assert!(!t.busy());
        // Its computer is off, so it lies still.
        let one = |t: &Traffic| t.seen().find(|s| s.id == 11).unwrap();
        let was = one(&t);
        t.step(3.);
        assert_eq!((one(&t), was.speed), (was, 0.));
        // One is answered: the next one in line comes in. One is closed: it sails off and is gone.
        let mut all = all;
        all.remove(5);
        let mut first = all.remove(0);
        first.2 = Does::Works;
        all.push(first);
        t.set(&all, &[false, true]);
        assert!(t.busy());
        (0..3000).for_each(|_| t.step(0.1));
        assert!(is(&t, 2..=4, Sort::Anchor) && is(&t, 1..=1, Sort::Round) && sort(&t, 6).is_none() && !t.busy());
        // A chat that ends while its computer is offline disappears immediately instead of staying stuck.
        all.retain(|a| a.0 != 11);
        t.set(&all, &[false, true]);
        assert!(sort(&t, 11).is_none(), "ended ship on offline computer must not linger");
    }
}
