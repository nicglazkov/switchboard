//! The light of the harbor. A season is nothing but values: two looks (day and evening), what lies on things, and what
//! falls. The time of day is one number from 0 (day) to 1 (evening), and so is the change from one season to another, so
//! any mix can be drawn. The numbers are the preview's (design-lab/setup/js/harbor/season.js).

use crate::math::{V3, hex, v3};

/// How things look at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// The sky, from the top down, and where the sun went down.
    pub top: V3,
    pub low: V3,
    pub horizon: V3,
    pub glow: V3,
    pub glowing: f32,
    pub stars: f32,
    pub sun: V3,
    pub power: f32,
    pub from: V3,
    /// The light that comes down from the sky.
    pub sky: V3,
    pub sky_power: f32,
    /// How strong the reflections of the room are.
    pub room: f32,
    /// The water: far out, closer, at the shore, and its foam.
    pub deep: V3,
    pub mid: V3,
    pub pale: V3,
    pub foam: V3,
    /// How much the big beam and the small lamps show.
    pub beam: f32,
    pub lamps: f32,
    pub sand: V3,
    pub hill: V3,
    pub far: V3,
    /// How much snow lies, and how much is falling.
    pub snow: f32,
    pub fall: f32,
}

struct Raw {
    sky: [u32; 4],
    glowing: f32,
    stars: f32,
    sun: u32,
    power: f32,
    from: V3,
    up: u32,
    up_power: f32,
    room: f32,
    sea: [u32; 4],
    beam: f32,
    lamps: f32,
}

/// Day and evening, the ground (sand, hill and the land far away), and the snow.
struct Season([Raw; 2], [u32; 3], f32);

const SUMMER: Season = Season(
    [
        Raw {
            sky: [0x7fb0ee, 0xb9d6f6, 0xd3e4f7, 0xfff3dc],
            glowing: 0.25,
            stars: 0.,
            sun: 0xfff6e8,
            power: 3.7,
            from: v3(-0.55, 0.62, 0.55),
            up: 0xdce9ff,
            up_power: 1.25,
            room: 0.42,
            sea: [0x5b90dc, 0x70a4e8, 0xa9cdf6, 0xf3f8ff],
            beam: 0.55,
            lamps: 0.45,
        },
        Raw {
            sky: [0x1d3474, 0x6d7dbb, 0xeda98a, 0xff9a5c],
            glowing: 0.95,
            stars: 0.8,
            sun: 0xff9f6e,
            power: 1.5,
            from: v3(-0.72, 0.3, 0.3),
            up: 0x7f9ff0,
            up_power: 0.85,
            room: 0.2,
            sea: [0x16306f, 0x2c4f9c, 0x6585c6, 0xc3cff0],
            beam: 1.,
            lamps: 1.,
        },
    ],
    [0xefe6d2, 0xbccdb6, 0x8b9bbd],
    0.,
);

const WINTER: Season = Season(
    [
        Raw {
            sky: [0x9dbbe0, 0xcbdcef, 0xe6edf6, 0xfff1e2],
            glowing: 0.3,
            stars: 0.,
            sun: 0xfff3e6,
            power: 2.9,
            from: v3(-0.6, 0.48, 0.55),
            up: 0xd6e4fb,
            up_power: 1.3,
            room: 0.42,
            sea: [0x4f7fb8, 0x6b9acb, 0xa8c9e6, 0xf6fafe],
            beam: 0.6,
            lamps: 0.7,
        },
        Raw {
            sky: [0x2c4a86, 0x7e9acb, 0xccd6ea, 0xffd9c2],
            glowing: 0.3,
            stars: 0.9,
            sun: 0xe9dcf0,
            power: 1.35,
            from: v3(-0.66, 0.4, 0.4),
            up: 0xa4c2fa,
            up_power: 1.45,
            room: 0.28,
            sea: [0x234678, 0x3c679c, 0x86a9cc, 0xe3ecf8],
            beam: 1.,
            lamps: 1.25,
        },
    ],
    [0xe9e6df, 0xc6d2d4, 0xd3deee],
    1.,
);

impl Look {
    /// At the hour `t`, `winter` of the way from summer to winter.
    pub fn at(t: f32, winter: f32) -> Look {
        let (t, w) = (t.clamp(0., 1.), winter.clamp(0., 1.));
        let c = |h: u32| V3::from(hex(h));
        let (s, n) = (&SUMMER, &WINTER);
        let num = |f: &dyn Fn(&Raw) -> f32| {
            let of = |s: &Season| f(&s.0[0]) + (f(&s.0[1]) - f(&s.0[0])) * t;
            of(s) + (of(n) - of(s)) * w
        };
        let mix = |f: &dyn Fn(&Raw) -> V3| {
            let of = |s: &Season| f(&s.0[0]).lerp(f(&s.0[1]), t);
            of(s).lerp(of(n), w)
        };
        let ground = |i: usize| c(s.1[i]).lerp(c(n.1[i]), w);
        let snow = s.2 + (n.2 - s.2) * w;
        Look {
            top: mix(&|r| c(r.sky[0])),
            low: mix(&|r| c(r.sky[1])),
            horizon: mix(&|r| c(r.sky[2])),
            glow: mix(&|r| c(r.sky[3])),
            glowing: num(&|r| r.glowing),
            stars: num(&|r| r.stars),
            sun: mix(&|r| c(r.sun)),
            power: num(&|r| r.power),
            from: mix(&|r| r.from.unit()).unit(),
            sky: mix(&|r| c(r.up)),
            sky_power: num(&|r| r.up_power),
            room: num(&|r| r.room),
            deep: mix(&|r| c(r.sea[0])),
            mid: mix(&|r| c(r.sea[1])),
            pale: mix(&|r| c(r.sea[2])),
            foam: mix(&|r| c(r.sea[3])),
            beam: num(&|r| r.beam),
            lamps: num(&|r| r.lamps),
            sand: ground(0),
            hill: ground(1),
            far: ground(2),
            snow,
            fall: snow,
        }
    }
}
