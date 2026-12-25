//! A picture of each step, for when there's no moving one. They're drawn by the design preview (design-lab/setup/stills,
//! "Still pictures" in its NATIVE.md), twice the normal size (the
//! installer's are the normal size) and without names in them.

use crate::state::{Account, Link, Setup, Sign, Step};

/// The color behind and around the picture.
pub const BACK: u32 = 0xb4d0f5;

/// One still picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Still {
    /// 2240 by 1376, or 800 by 568 for the installer.
    pub jpeg: &'static [u8],
    /// Where each of `Spot::ALL` is, like `Frame::spots`.
    pub spots: [[f32; 2]; 7],
    /// How it was drawn, for painting it where the scene has the same things: the step the camera was at, whether that was
    /// with a home computer, and how much of the height (688) was free above the strip.
    pub drawn: (Step, bool, f32),
}

/// The size the stills were drawn at, in points.
pub const SIZE: [f32; 2] = [1120., 688.];

/// Not in the picture.
const NOT: [f32; 2] = [-9., -9.];

/// The installer's picture. On its own, so that a program that needs no other doesn't carry them.
pub fn installer_still(copied: f32) -> Still {
    let jpeg: &[u8] = if copied >= 1. {
        include_bytes!("../stills/win-on.jpg")
    } else if copied > 0. {
        include_bytes!("../stills/win.jpg")
    } else {
        include_bytes!("../stills/win-start.jpg")
    };
    Still { jpeg, spots: [NOT; 7], drawn: (Step::Install, false, 688.) }
}

/// If this stretch of pier has the same flags as its still picture, which has all there can be. True where there's no
/// pier.
pub fn same_flags(s: &Setup) -> bool {
    let Step::Options(p) = s.step else { return true };
    let all = Sign::ALL.chunks(4).nth(p.min(2) as usize).unwrap_or_default();
    s.flags.iter().filter(|f| f.page == p).map(|f| f.sign).eq(all.iter().copied())
}

/// The closest picture there is. The switches carry which settings are on: every flag is down in these. The installer has
/// its own, `installer_still`.
pub fn still(s: &Setup) -> Still {
    macro_rules! of {
        ($name:literal, $drawn:expr, $spots:expr) => {
            Still { jpeg: include_bytes!(concat!("../stills/", $name, ".jpg")), drawn: $drawn, spots: $spots }
        };
    }
    let signed = s.claude == Account::On || s.codex == Account::On;
    match s.step {
        Step::Install | Step::Open => {
            of!("open", (Step::Open, false, 544.), [[0.376, 0.730], NOT, [0.705, 0.590], NOT, NOT, [0.865, 0.711], NOT])
        }
        Step::Home if s.host == Link::On => {
            of!("joined", (Step::Home, true, 545.), [[0.821, 0.744], [0.108, 0.538], NOT, NOT, NOT, NOT, NOT])
        }
        Step::Home if s.host == Link::Failed => {
            of!("offline", (Step::Home, true, 545.), [[0.821, 0.744], [0.108, 0.538], NOT, NOT, NOT, NOT, NOT])
        }
        Step::Home if s.code.is_some() || s.host != Link::Off => {
            of!("join", (Step::Home, true, 510.), [[0.819, 0.698], [0.111, 0.513], NOT, NOT, NOT, NOT, NOT])
        }
        // Nothing runs here yet, or not any more: the light is out.
        Step::Home if matches!(s.here, Link::Off | Link::Failed) => {
            of!("failed", (Step::Home, false, 520.), [[0.377, 0.709], NOT, [0.713, 0.583], NOT, NOT, NOT, NOT])
        }
        Step::Home if s.here == Link::On => {
            of!("home-on", (Step::Home, false, 502.), [[0.381, 0.683], NOT, [0.706, 0.564], NOT, NOT, NOT, NOT])
        }
        Step::Home if s.here.part() > 0. => {
            of!("slow", (Step::Home, false, 502.), [[0.381, 0.683], NOT, [0.706, 0.564], NOT, NOT, NOT, NOT])
        }
        Step::Home => of!("home", (Step::Home, false, 512.), [[0.379, 0.698], NOT, [0.711, 0.574], NOT, NOT, NOT, NOT]),
        // The server on this computer stopped answering: its light is out, whatever the step is about.
        Step::Phone | Step::Computers | Step::Chat | Step::Done if s.here == Link::Failed => {
            of!("failed", (Step::Home, false, 520.), [[0.377, 0.709], NOT, [0.713, 0.583], NOT, NOT, NOT, NOT])
        }
        Step::Options(_) if !same_flags(s) && s.here == Link::Failed => {
            of!("failed", (Step::Home, false, 520.), [NOT, NOT, NOT, NOT, NOT, NOT, NOT])
        }
        // Which settings there are isn't known, or they aren't the ones in the picture: no flags, instead of wrong ones.
        Step::Options(_) if !same_flags(s) => {
            of!("home-on", (Step::Home, false, 502.), [NOT, NOT, NOT, NOT, NOT, NOT, NOT])
        }
        Step::Options(0) => of!("options0", (Step::Options(0), false, 374.), [NOT, NOT, NOT, NOT, NOT, NOT, NOT]),
        Step::Options(1) => of!("options1", (Step::Options(1), false, 352.), [NOT, NOT, NOT, NOT, NOT, NOT, NOT]),
        Step::Options(_) => of!("options2", (Step::Options(2), false, 374.), [NOT, NOT, NOT, NOT, NOT, NOT, NOT]),
        Step::Account if signed => {
            of!("account-on", (Step::Account, false, 512.), [NOT, NOT, NOT, [0.290, 0.680], [0.721, 0.664], NOT, NOT])
        }
        Step::Account => {
            of!("account", (Step::Account, false, 512.), [NOT, NOT, NOT, [0.290, 0.680], [0.721, 0.664], NOT, NOT])
        }
        Step::Phone if s.phone => of!(
            "phone-on",
            (Step::Phone, false, 568.),
            [[0.343, 0.724], NOT, [0.795, 0.577], NOT, NOT, [0.591, 0.727], NOT]
        ),
        Step::Phone => of!(
            "phone",
            (Step::Phone, false, 520.),
            [[0.357, 0.661], NOT, [0.685, 0.529], NOT, NOT, [0.803, 0.670], NOT]
        ),
        Step::Computers if s.added == Link::On => {
            of!(
                "computer-on",
                (Step::Computers, false, 568.),
                [[0.243, 0.754], NOT, [0.761, 0.644], NOT, NOT, NOT, NOT]
            )
        }
        Step::Computers => {
            of!("computer", (Step::Computers, false, 535.), [[0.260, 0.708], NOT, [0.746, 0.606], NOT, NOT, NOT, NOT])
        }
        Step::Chat if s.chat => {
            of!("chat-on", (Step::Chat, false, 569.), [[0.398, 0.779], NOT, NOT, NOT, NOT, NOT, [0.680, 0.163]])
        }
        Step::Chat => of!("chat", (Step::Chat, false, 509.), [[0.410, 0.695], NOT, NOT, NOT, NOT, NOT, NOT]),
        Step::Done if s.phone && s.chat && s.added == Link::On => {
            of!("done", (Step::Done, false, 447.), [[0.281, 0.578], NOT, [0.673, 0.497], NOT, NOT, [0.466, 0.596], NOT])
        }
        Step::Done if s.host == Link::On => {
            of!("joined", (Step::Home, true, 545.), [[0.821, 0.744], [0.108, 0.538], NOT, NOT, NOT, NOT, NOT])
        }
        Step::Done => {
            of!("home-on", (Step::Home, false, 502.), [[0.381, 0.683], NOT, [0.706, 0.564], NOT, NOT, NOT, NOT])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_has_a_real_picture() {
        use Step::*;
        let steps = [Install, Open, Home, Options(0), Options(1), Options(9), Account, Phone, Computers, Chat, Done];
        for step in steps {
            for link in [Link::Off, Link::Working(0.5), Link::Stalled(0.5), Link::Failed, Link::On] {
                let s = Setup { step, here: link, host: link, added: link, ..Default::default() };
                assert!(still(&s).jpeg.starts_with(&[0xff, 0xd8]), "{s:?}");
            }
        }
    }

    #[test]
    fn a_picture_never_shows_more_than_is_true() {
        let done = Setup { step: Step::Done, here: Link::On, ..Default::default() };
        let all = Setup { phone: true, chat: true, added: Link::On, ..done.clone() };
        assert_ne!(still(&done), still(&all));
        let home = Setup { step: Step::Home, here: Link::Working(0.), ..Default::default() };
        let failed = Setup { here: Link::Failed, ..home.clone() };
        assert_ne!(still(&home), still(&failed));
        assert_ne!(still(&home), still(&Setup { here: Link::On, ..home.clone() }));
        // Before setup has begun the light is out, like in the scene.
        assert_eq!(still(&Setup { here: Link::Off, ..home.clone() }), still(&failed));
        // With the server down no step shows this computer lit.
        for step in [Step::Options(0), Step::Phone, Step::Computers, Step::Chat, Step::Done] {
            assert_eq!(still(&Setup { step, ..failed.clone() }).jpeg, still(&failed).jpeg, "{step:?}");
        }
    }

    #[test]
    fn the_pier_only_has_flags_that_are_there() {
        use crate::state::Flag;
        let flag = |i: usize| Flag { sign: Sign::ALL[i], page: i as u8 / 4, on: false };
        let at = |p, flags: &[usize]| Setup {
            step: Step::Options(p),
            here: Link::On,
            flags: flags.iter().map(|i| flag(*i)).collect(),
            ..Default::default()
        };
        let all: Vec<usize> = (0..Sign::ALL.len()).collect();
        for p in 0..3 {
            assert_eq!(still(&at(p, &all)).drawn.0, Step::Options(p), "{p}");
        }
        assert_eq!(still(&at(0, &[1, 2])).drawn.0, Step::Home, "two of the four");
        assert_eq!(still(&at(0, &[])).drawn.0, Step::Home, "not known yet");
        assert_eq!(still(&at(1, &[1, 4, 5, 6, 7])).drawn.0, Step::Options(1), "other pages don't count");
    }
}
