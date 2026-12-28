//! Ways over the water: straight lines joined by arcs, and whether two hulls touch. Only numbers, no drawing.
//!
//! x is right and z is toward the viewer. A heading `f` points along (cos f, sin f), so a ship's turn in the scene is -f.

use std::f64::consts::PI;

/// How tight a corner may be: the radius it wants, and the least.
const TURN: [f64; 2] = [1.6, 0.75];

/// Where a hull is, and which way it points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place {
    pub x: f64,
    pub z: f64,
    pub f: f64,
}

#[derive(Debug, Clone, Copy)]
struct Piece {
    from: Place,
    /// How much it bends: one over the radius, and 0 for a straight line.
    bend: f64,
    len: f64,
    /// How far along the route it starts.
    at: f64,
}

#[derive(Debug, Clone)]
pub struct Route {
    pieces: Vec<Piece>,
    pub len: f64,
}

pub fn wrap(a: f64) -> f64 {
    a.sin().atan2(a.cos())
}

impl Route {
    /// Through these corners, x and z. None if one would be too tight.
    pub fn new(p: &[[f64; 2]]) -> Option<Route> {
        let sides: Vec<(f64, f64)> = p
            .windows(2)
            .map(|w| {
                let (dx, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
                (dx.hypot(dz), dz.atan2(dx))
            })
            .collect();
        if sides.is_empty() || sides.iter().any(|s| !s.0.is_finite() || s.0 < 1e-6) {
            return None;
        }
        // How much each corner turns, and how much of its sides it would like to have.
        let mut bends = vec![(0., 0.)];
        for w in sides.windows(2) {
            let a = wrap(w[1].1 - w[0].1);
            if a.abs() > 2.4 {
                return None;
            }
            bends.push((a, TURN[0] * (a.abs() / 2.).tan()));
        }
        bends.push((0., 0.));
        // Corners next to each other share a short side by what they need.
        let mut cut = vec![0.; p.len()];
        for i in 1..p.len() - 1 {
            let (a, like) = bends[i];
            let share = |side: f64, other: f64| 0.98 * side / (like + other + 1e-9);
            cut[i] = like * share(sides[i - 1].0, bends[i - 1].1).min(share(sides[i].0, bends[i + 1].1)).min(1.);
            if a.abs() > 0.08 && cut[i] * TURN[0] / like < TURN[1] {
                return None;
            }
        }
        let mut r = Route { pieces: vec![], len: 0. };
        for (i, &(len, f)) in sides.iter().enumerate() {
            let (s, c) = f.sin_cos();
            let on = |q: [f64; 2], d: f64| Place { x: q[0] + c * d, z: q[1] + s * d, f };
            r.put(on(p[i], cut[i]), 0., len - cut[i] - cut[i + 1]);
            let (a, k) = (bends[i + 1].0, cut[i + 1]);
            if a.abs() > 1e-6 {
                let round = k / (a.abs() / 2.).tan();
                r.put(on(p[i + 1], -k), a.signum() / round, round * a.abs());
            }
        }
        (!r.pieces.is_empty() && r.len.is_finite()).then_some(r)
    }

    fn put(&mut self, from: Place, bend: f64, len: f64) {
        if len > 1e-9 {
            self.pieces.push(Piece { from, bend, len, at: self.len });
            self.len += len;
        }
    }

    /// Where it is after `s`.
    pub fn at(&self, s: f64) -> Place {
        let i = self.pieces.iter().position(|p| s <= p.at + p.len).unwrap_or(self.pieces.len() - 1);
        let Piece { from, bend, at, .. } = self.pieces[i];
        let (d, f) = (s - at, from.f + bend * (s - at));
        if bend == 0. {
            Place { x: from.x + f.cos() * d, z: from.z + f.sin() * d, f }
        } else {
            let (x, z) = ((f.sin() - from.f.sin()) / bend, (f.cos() - from.f.cos()) / bend);
            Place { x: from.x + x, z: from.z - z, f }
        }
    }
}

/// Whether two boxes touch. Each has half its length and half its width.
pub fn touch(a: Place, [al, aw]: [f64; 2], b: Place, [bl, bw]: [f64; 2]) -> bool {
    let (dx, dz) = (b.x - a.x, b.z - a.z);
    let far = al.hypot(aw) + bl.hypot(bw);
    if dx * dx + dz * dz > far * far {
        return false;
    }
    let ((sa, ca), (sb, cb)) = (a.f.sin_cos(), b.f.sin_cos());
    let (c, s) = ((ca * cb + sa * sb).abs(), (ca * sb - sa * cb).abs());
    (dx * ca + dz * sa).abs() < al + bl * c + bw * s
        && (dz * ca - dx * sa).abs() < aw + bl * s + bw * c
        && (dx * cb + dz * sb).abs() < bl + al * c + aw * s
        && (dz * cb - dx * sb).abs() < bw + al * s + aw * c
}

/// The setup's own water. One boat moves at a time, always on its own line: in from the front, along the fairway to
/// beside its berth, and then its rope hauls it in sideways. The ship has the water on the left. So nothing can meet,
/// whatever order things are connected in.
pub mod berths {
    use super::*;

    /// Where along the jetty each boat lies.
    pub const BERTH: [f64; 4] = [2.05, 4.54, 7.03, 9.52];
    /// The fairway's z.
    const FAIR: f64 = 4.2;
    /// How far along its way hauling starts, and where a phone waits that isn't connected.
    pub const HAUL: f64 = 0.72;
    pub const WAIT: f64 = 0.87;
    /// The angle a boat lies at.
    const REST: f64 = 0.12;
    /// Where the ship comes from and where it sails: x, z and heading.
    const SHIP: [[f64; 3]; 2] = [[-15., 5.2, -0.14], [-4.75, 3.75, 0.1]];
    /// Between the two sandbanks of the disk image.
    pub const DISK: [f64; 2] = [-9., 11.];

    /// A boat on its way from out of sight (0) to its berth (1).
    pub fn boat(berth: usize, wide: bool, u: f64) -> Place {
        let u = u.clamp(0., 1.);
        let [x, z] = [BERTH[berth] + if wide { 0.1 } else { 0. }, if wide { 2.84 } else { 2.72 }];
        let smooth = |t: f64| t.clamp(0., 1.).powi(2) * (3. - 2. * t.clamp(0., 1.));
        let hauled = smooth((u - HAUL) / (1. - HAUL));
        if hauled > 0. {
            return Place { x, z: FAIR + (z - FAIR) * hauled, f: REST * hauled * hauled };
        }
        let way = Route::new(&[[x - 3.6, 8.5], [x - 1.7, FAIR], [x, FAIR]]).expect("a gentle bend");
        let a = u / HAUL;
        way.at(way.len * a * (2. - a))
    }

    /// The ship on its way from out of sight (0) to where it sails (1).
    pub fn ship(u: f64) -> Place {
        let [a, b] = SHIP;
        let to = |i: usize, u: f64| a[i] + (b[i] - a[i]) * u;
        Place { x: to(0, u), z: to(1, u), f: to(2, u.clamp(0., 1.)) }
    }

    /// The buoys for the characters of a code.
    pub fn buoy(i: usize) -> Place {
        let t = i as f64 / 7.;
        Place { x: -11. + 6.7 * t, z: 0.6 + 2.3 * t + 0.3 * (t * PI).sin(), f: 0. }
    }
}

#[cfg(test)]
mod tests {
    use super::berths::*;
    use super::*;

    #[test]
    fn invalid_distances_never_make_a_route() {
        for x in [f64::NAN, f64::INFINITY] {
            assert!(Route::new(&[[0., 0.], [x, 0.]]).is_none());
        }
        assert!(Route::new(&[[-1e308, 0.], [0., 0.], [1e308, 0.]]).is_none());
    }

    #[test]
    fn a_route_has_no_jumps_and_ends_where_it_should() {
        let r = Route::new(&[[0., 0.], [5., 0.], [5., 6.], [9., 9.]]).unwrap();
        let (a, z) = (r.at(0.), r.at(r.len));
        assert!((a.x, a.z, a.f) == (0., 0., 0.) && (z.x - 9.).hypot(z.z - 9.) < 1e-6, "{z:?}");
        for i in 0..1000 {
            let [p, q] = [i, i + 1].map(|i| r.at(r.len * i as f64 / 1000.));
            assert!((q.x - p.x).hypot(q.z - p.z) < r.len / 1000. + 1e-9 && wrap(q.f - p.f).abs() < 0.03);
        }
        assert!(Route::new(&[[0., 0.], [5., 0.], [0., 0.1]]).is_none(), "back the way it came");
        assert!(Route::new(&[[0., 0.], [0.5, 0.], [0.5, 0.5], [0., 0.5]]).is_none(), "too tight");
        assert!(Route::new(&[[1., 1.]]).is_none());
    }

    /// Any boat anywhere on its line, with every other berth taken by either kind, the ship anywhere on its line and all
    /// the buoys up.
    #[test]
    fn nothing_in_the_setup_touches() {
        const TABLET: [f64; 2] = [1.125, 0.475];
        const SHIP: [f64; 2] = [1.15, 0.36];
        let size = |wide: bool| if wide { TABLET } else { [0.75, 0.31] };
        let more = |[l, w]: [f64; 2]| [l + 0.04, w + 0.04];
        let at = |x, z| Place { x, z, f: 0. };
        // The jetty, the quay, the sandbanks and the buoys.
        let mut fixed = vec![(at(4.4, 1.86), [5.4, 0.3]), (at(-5.67, 1.12), [2.75, 0.6])];
        fixed.extend([-1.6, 1.6].map(|x| (at(DISK[0] + x, DISK[1]), [1.1, 1.1])));
        fixed.extend((0..8).map(|i| (buoy(i), [0.19, 0.19])));
        let ships: Vec<Place> = (0..=100).map(|i| ship(i as f64 / 100.)).collect();
        for s in &ships {
            assert!(fixed.iter().all(|(p, h)| !touch(*s, more(SHIP), *p, *h)), "{s:?}");
        }
        for (i, wide) in (0..4).flat_map(|i| [(i, false), (i, true)]) {
            for u in 0..=400 {
                let a = boat(i, wide, u as f64 / 400.);
                let clear = |b: Place, h| !touch(a, more(size(wide)), b, h);
                assert!(fixed.iter().all(|(p, h)| clear(*p, *h)) && ships.iter().all(|s| clear(*s, SHIP)), "{i} {u}");
                for (j, w) in (0..4).filter(|j| *j != i).flat_map(|j| [(j, false), (j, true)]) {
                    assert!(clear(boat(j, w, 1.), size(w)), "{i} {wide} {u}, {j} {w}");
                }
            }
        }
    }
}
