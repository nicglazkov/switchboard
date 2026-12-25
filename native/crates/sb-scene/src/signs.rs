//! A flat sign for each optional setting.

use crate::shapes::{Shape, arc, circle, curve, outline, rect};
use crate::state::Sign;

/// What a part of a sign is made of.
#[derive(Clone, Copy)]
pub enum Ink {
    Cobalt,
    Enamel,
    Cream,
    Navy,
}

/// Outlines, what each is made of, and how far forward it sits.
pub fn sign_shapes(sign: Sign) -> Vec<(Shape, Ink, f32)> {
    use Ink::{Cobalt, Cream, Enamel, Navy};
    let bar = |x, y, w, h: f32| rect(w, h, h / 2., x, y);
    let dot = |x, y, r| Shape::new(circle(x, y, r));
    match sign {
        Sign::Talk => vec![
            (
                outline(&[
                    [-0.62, 0.3, 0.1],
                    [-0.3, 0.3, 0.02],
                    [-0.34, 0., 0.02],
                    [0., 0.3, 0.02],
                    [0.62, 0.3, 0.1],
                    [0.62, 1.08, 0.1],
                    [-0.62, 1.08, 0.1],
                ]),
                Cobalt,
                0.,
            ),
            (bar(-0.06, 0.82, 0.84, 0.1), Cream, 0.04),
            (bar(-0.2, 0.58, 0.56, 0.1), Cream, 0.04),
        ],
        Sign::Tag => vec![
            (
                outline(&[
                    [-0.62, 0.04, 0.06],
                    [0.36, 0.04, 0.06],
                    [0.68, 0.46, 0.06],
                    [0.36, 0.88, 0.06],
                    [-0.62, 0.88, 0.06],
                ])
                .hole(circle(0.4, 0.46, 0.085)),
                Enamel,
                0.,
            ),
            (bar(-0.2, 0.58, 0.58, 0.1), Cream, 0.04),
            (bar(-0.28, 0.34, 0.4, 0.1), Cream, 0.04),
        ],
        Sign::Signpost => {
            let arrow = |y: f32, s: f32| {
                outline(&[
                    [-0.36 * s, y - 0.19, 0.04],
                    [0.42 * s, y - 0.19, 0.04],
                    [0.64 * s, y, 0.03],
                    [0.42 * s, y + 0.19, 0.04],
                    [-0.36 * s, y + 0.19, 0.04],
                ])
            };
            vec![
                (rect(0.09, 1.2, 0.02, 0., 0.6), Navy, 0.),
                (arrow(0.87, 1.), Cobalt, 0.04),
                (arrow(0.41, -1.), Enamel, 0.04),
            ]
        }
        Sign::Moon => {
            let mut p = vec![];
            arc(&mut p, 0., 0.62, 0.5, 1.3, 5.91, 28);
            arc(&mut p, 0.2, 0.72, 0.38, 5.46, 1.75, 28);
            vec![
                (Shape::new(p), Cobalt, 0.),
                (dot(0.42, 0.95, 0.06), Cream, 0.02),
                (dot(0.5, 0.48, 0.045), Cream, 0.02),
                (rect(0.7, 0.1, 0.05, 0., 0.05), Enamel, 0.04),
            ]
        }
        Sign::Team => {
            let mut v = vec![];
            for (x, k, ink, z) in [(-0.06, 1.25, Cobalt, 0.), (-0.42, 0.7, Enamel, 0.08), (0.4, 0.7, Enamel, 0.08)] {
                let body = [
                    [x - 0.24 * k, 0., 0.03],
                    [x + 0.24 * k, 0., 0.03],
                    [x + 0.11 * k, 0.62 * k, 0.05],
                    [x - 0.11 * k, 0.62 * k, 0.05],
                ];
                v.push((outline(&body), ink, z));
                v.push((dot(x, 0.74 * k, 0.19 * k), ink, z));
            }
            v
        }
        Sign::Compass => vec![
            (dot(0., 0.56, 0.54), Enamel, 0.),
            (dot(0., 0.56, 0.42), Cream, 0.04),
            (outline(&[[-0.1, 0.53, 0.02], [0.26, 0.86, 0.01], [0.1, 0.59, 0.02], [-0.26, 0.26, 0.01]]), Cobalt, 0.08),
        ],
        Sign::Stack => (0..5)
            .map(|i| {
                let odd = (i % 2) as f32;
                let ink = if i % 2 == 1 { Enamel } else { Cobalt };
                (rect(1.15 - odd * 0.22, 0.17, 0.04, 0., 0.1 + i as f32 * 0.21), ink, odd * 0.05)
            })
            .collect(),
        Sign::Rings => {
            let ring = |x| Shape::new(circle(x, 0.5, 0.42)).hole(circle(x, 0.5, 0.28));
            vec![(ring(-0.23), Cobalt, 0.), (ring(0.23), Enamel, 0.05)]
        }
        Sign::Bell => {
            let mut p = vec![[-0.5, 0.2]];
            curve(&mut p, [-0.5, 0.2], [-0.34, 0.36], [-0.36, 0.5], [-0.34, 0.68], 10);
            curve(&mut p, [-0.34, 0.68], [-0.3, 0.98], [-0.14, 1.06], [0., 1.06], 10);
            curve(&mut p, [0., 1.06], [0.14, 1.06], [0.3, 0.98], [0.34, 0.68], 10);
            curve(&mut p, [0.34, 0.68], [0.36, 0.5], [0.34, 0.36], [0.5, 0.2], 10);
            vec![
                (Shape::new(p), Cobalt, 0.),
                (dot(0., 0.13, 0.11), Enamel, -0.02),
                (bar(0., 0.32, 0.72, 0.07), Cream, 0.04),
            ]
        }
        Sign::Door => {
            let arch = |w: f32, h: f32, y: f32, r: f32| outline(&[[-w, y, 0.02], [w, y, 0.02], [w, h, r], [-w, h, r]]);
            vec![
                (arch(0.42, 1.12, 0., 0.2), Cobalt, 0.),
                (arch(0.3, 1., 0.03, 0.15), Cream, 0.03),
                (dot(0.18, 0.5, 0.05), Cobalt, 0.06),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sign_is_a_solid_shape() {
        for sign in Sign::ALL {
            assert!(sign_shapes(sign).iter().all(|(s, ..)| s.outer.len() > 2));
        }
    }
}
