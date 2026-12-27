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

const SPRING: Season = Season(
    [
        Raw {
            sky: [0x82bae8, 0xbfe0f5, 0xddf0f2, 0xfff5e4],
            glowing: 0.25,
            stars: 0.,
            sun: 0xfff8ec,
            power: 3.4,
            from: v3(-0.56, 0.58, 0.55),
            up: 0xdff0ff,
            up_power: 1.25,
            room: 0.42,
            sea: [0x4c8ec9, 0x67a7dd, 0xa2d2ea, 0xf2f9fc],
            beam: 0.55,
            lamps: 0.45,
        },
        Raw {
            sky: [0x243b76, 0x7685be, 0xe8b5ba, 0xffb199],
            glowing: 0.75,
            stars: 0.8,
            sun: 0xffb8a4,
            power: 1.45,
            from: v3(-0.7, 0.33, 0.32),
            up: 0x8ea8f2,
            up_power: 0.95,
            room: 0.22,
            sea: [0x1c3a74, 0x355c9e, 0x7696c9, 0xd4dcf4],
            beam: 1.,
            lamps: 1.,
        },
    ],
    [0xf0e8d6, 0xa8c89e, 0x8fa6b5],
    0.,
);

const AUTUMN: Season = Season(
    [
        Raw {
            sky: [0x7c9ec9, 0xc3cee2, 0xe8d9c8, 0xffe4bc],
            glowing: 0.42,
            stars: 0.,
            sun: 0xffe8c6,
            power: 3.1,
            from: v3(-0.62, 0.46, 0.52),
            up: 0xe6e4f2,
            up_power: 1.15,
            room: 0.38,
            sea: [0x4b74a6, 0x668db8, 0x9fb5cb, 0xf3eee6],
            beam: 0.65,
            lamps: 0.65,
        },
        Raw {
            sky: [0x242e5c, 0x7a6588, 0xd98964, 0xff8a4c],
            glowing: 0.95,
            stars: 0.85,
            sun: 0xff8f54,
            power: 1.4,
            from: v3(-0.74, 0.26, 0.28),
            up: 0x9987c2,
            up_power: 0.85,
            room: 0.22,
            sea: [0x1b2e5e, 0x34497e, 0x7879a4, 0xd9c2ba],
            beam: 1.,
            lamps: 1.15,
        },
    ],
    [0xe6d6bc, 0xc69869, 0x968c94],
    0.,
);

impl Look {
    /// At the hour `t`, `winter` of the way from summer to winter.
    pub fn at(t: f32, winter: f32) -> Look {
        Self::at_seasons(t, 0., 0., winter)
    }

    /// At the hour `t`, blending summer with spring, autumn, and winter weights in [0, 1].
    pub fn at_seasons(t: f32, spring: f32, autumn: f32, winter: f32) -> Look {
        let t = t.clamp(0., 1.);
        let (sp, au, wi) = (spring.clamp(0., 1.), autumn.clamp(0., 1.), winter.clamp(0., 1.));
        let total = sp + au + wi;
        let (sp, au, wi, su) =
            if total > 1. { (sp / total, au / total, wi / total, 0.) } else { (sp, au, wi, 1. - total) };
        let c = |h: u32| V3::from(hex(h));
        let seasons: [(&Season, f32); 4] = [(&SUMMER, su), (&SPRING, sp), (&AUTUMN, au), (&WINTER, wi)];
        let num = |f: &dyn Fn(&Raw) -> f32| {
            seasons.iter().map(|(s, w)| (f(&s.0[0]) + (f(&s.0[1]) - f(&s.0[0])) * t) * *w).sum::<f32>()
        };
        let mix = |f: &dyn Fn(&Raw) -> V3| {
            seasons.iter().fold(V3::ZERO, |acc, (s, w)| acc + f(&s.0[0]).lerp(f(&s.0[1]), t) * *w)
        };
        let ground = |i: usize| seasons.iter().fold(V3::ZERO, |acc, (s, w)| acc + c(s.1[i]) * *w);
        let snow: f32 = seasons.iter().map(|(s, w)| s.2 * *w).sum();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_seasons_have_distinct_looks_and_only_winter_has_snow() {
        let su = Look::at_seasons(0., 0., 0., 0.);
        let sp = Look::at_seasons(0., 1., 0., 0.);
        let au = Look::at_seasons(0., 0., 1., 0.);
        let wi = Look::at_seasons(0., 0., 0., 1.);
        assert_eq!(su, Look::at(0., 0.));
        assert_eq!(wi, Look::at(0., 1.));
        assert_ne!(sp.hill, su.hill);
        assert_ne!(au.hill, su.hill);
        assert_ne!(sp.hill, au.hill);
        assert_eq!((su.snow, sp.snow, au.snow, wi.snow), (0., 0., 0., 1.));
    }
}
