//! Every number that moves is a spring. A new target starts from where the number is and how fast it's going, so a
//! movement can be changed halfway without a jump. The motion is solved exactly, so it's the same at any frame rate.

#[derive(Debug, Clone, Copy)]
pub struct Spring {
    pub v: f32,
    vel: f32,
    to: f32,
    /// The target after `wait` seconds.
    next: f32,
    wait: f32,
    /// How quickly it answers (radians a second), and how much it swings: 1 not at all.
    w: f32,
    z: f32,
}

impl Spring {
    /// `stiff` and `damp` as in the preview.
    pub fn new(v: f32, stiff: f32, damp: f32) -> Spring {
        Spring { v, vel: 0., to: v, next: v, wait: 0., w: stiff.sqrt(), z: damp }
    }

    /// From now on it answers as quickly as this.
    pub fn stiff(&mut self, stiff: f32) {
        self.w = stiff.sqrt();
    }

    pub fn target(&self) -> f32 {
        self.next
    }

    pub fn speed(&self) -> f32 {
        self.vel
    }

    /// Goes to `v`, after `wait` seconds.
    pub fn go(&mut self, v: f32, wait: f32) {
        if v != self.next {
            (self.next, self.wait) = (v, wait);
            if wait <= 0. {
                self.to = v;
            }
        }
    }

    /// Counts in another unit from now on: where it is and where it's going stay the same place.
    pub fn scale(&mut self, k: f32, off: f32) {
        self.v = self.v * k + off;
        self.vel *= k;
        (self.to, self.next) = (self.to * k + off, self.next * k + off);
    }

    pub fn jump(&mut self, v: f32) {
        (self.v, self.vel, self.to, self.next, self.wait) = (v, 0., v, v, 0.);
    }

    /// Straight to where it was going.
    pub fn rest(&mut self) {
        self.jump(self.next);
    }

    /// Moves on by `dt` seconds. False once it's there and still.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.wait > 0. {
            self.wait -= dt;
            if self.wait <= 0. {
                self.to = self.next;
            }
        }
        let (x, a) = (self.v - self.to, self.w * self.z.min(1.));
        let e = (-a * dt).exp();
        if self.z < 1. {
            let d = self.w * (1. - self.z * self.z).sqrt();
            let (s, c) = (d * dt).sin_cos();
            let b = (self.vel + a * x) / d;
            self.v = self.to + e * (x * c + b * s);
            self.vel = e * ((b * d - a * x) * c - (x * d + a * b) * s);
        } else {
            let b = self.vel + a * x;
            self.v = self.to + e * (x + b * dt);
            self.vel = e * (self.vel - a * b * dt);
        }
        if (self.to - self.v).abs() < 2e-4 && self.vel.abs() < 2e-3 {
            (self.v, self.vel) = (self.to, 0.);
            return self.wait > 0.;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gets_there_and_stops() {
        for z in [0.6, 1.] {
            let mut s = Spring::new(0., 40., z);
            s.go(1., 0.);
            let n = (0..2000).take_while(|_| s.step(1. / 60.)).count();
            assert!((20..300).contains(&n), "{n}");
            assert_eq!(s.v, 1.);
            assert!(!s.step(1. / 60.));
        }
    }

    #[test]
    fn a_new_target_keeps_the_place_and_the_speed() {
        let mut s = Spring::new(0., 40., 0.8);
        s.go(1., 0.);
        (0..8).for_each(|_| {
            s.step(1. / 60.);
        });
        let (v, vel) = (s.v, s.vel);
        assert!(vel > 1.);
        s.go(0., 0.);
        assert_eq!((s.v, s.vel), (v, vel));
        s.step(1. / 600.);
        // It still moves the old way for a moment and has gone no further than its speed takes it.
        assert!(s.v > v && s.v - v < vel / 500.);
    }

    #[test]
    fn the_frame_rate_does_not_change_the_motion() {
        for z in [0.6, 1.] {
            let run = |n: usize| {
                let mut s = Spring::new(0., 40., z);
                s.go(1., 0.);
                (0..n).for_each(|_| {
                    s.step(0.3 / n as f32);
                });
                s.v
            };
            assert!((run(9) - run(36)).abs() < 1e-4);
        }
    }

    #[test]
    fn a_wait_holds_the_old_target() {
        let mut s = Spring::new(0., 90., 1.);
        s.go(1., 0.1);
        assert!(s.step(0.05));
        assert_eq!(s.v, 0.);
        s.step(0.06);
        s.step(0.05);
        assert!(s.v > 0.);
    }
}
