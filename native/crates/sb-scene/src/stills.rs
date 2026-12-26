//! A picture of each step, for when there's no moving one. They're drawn from the scene itself by `examples/steps.rs`,
//! with more harbor at both sides than the step is about, for wide windows, and without names in them.

use crate::state::{Account, Device, Flag, Kind, Link, Setup, Sign, Step, View};

/// The color behind and around the picture.
pub const BACK: u32 = 0xb4d0f5;

/// One still picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Still {
    pub name: &'static str,
    /// 2560 by 1048, or 800 by 568 for the installer.
    pub jpeg: &'static [u8],
    /// What it was drawn with.
    pub drawn: Setup,
    /// How much of the height (688) was free above the strip.
    pub free: f32,
}

/// The size the stills were drawn at, in points.
pub const SIZE: [f32; 2] = [1680., 688.];
/// How much of the width, in the middle, the step is about.
const MIDDLE: f32 = 1120.;
/// The same for the installer's.
pub const INSTALLER: [f32; 2] = [800., 568.];

/// The installer's picture. On its own, so that a program that needs no other doesn't carry them.
pub fn installer_still(copied: f32) -> Still {
    let (name, jpeg, copied): (_, &[u8], _) = if copied >= 1. {
        ("win-on", include_bytes!("../stills/win-on.jpg"), 1.)
    } else if copied > 0. {
        ("win", include_bytes!("../stills/win.jpg"), 0.5)
    } else {
        ("win-start", include_bytes!("../stills/win-start.jpg"), 0.)
    };
    Still { name, jpeg, drawn: Setup { step: Step::Install, copied, ..Default::default() }, free: INSTALLER[1] }
}

impl Still {
    /// How it was drawn.
    pub fn view(&self, scale: f32) -> View {
        let [w, h] = SIZE;
        View { free: [(w - MIDDLE) / 2., 0., MIDDLE, self.free], ..View::full(w, h, scale) }
    }
}

/// The flags of one stretch of pier, or of all of them, and none is on.
fn flags() -> Vec<Flag> {
    Sign::ALL.into_iter().zip(0..).map(|(sign, i)| Flag { sign, page: i / 4, on: false }).collect()
}

/// If this stretch of pier has the same flags as its still picture, which has all there can be. True where there's no
/// pier.
pub fn same_flags(s: &Setup) -> bool {
    let Step::Options(p) = s.step else { return true };
    let on = |all: &[Flag]| all.iter().filter(|f| f.page == p).map(|f| f.sign).collect::<Vec<_>>();
    !on(&s.flags).is_empty() && on(&s.flags) == on(&flags())
}

const PHONE: Device = Device { id: 1, kind: Kind::Phone };
const DESKTOP: Device = Device { id: 2, kind: Kind::Desktop };

macro_rules! stills {
    ($($id:ident $name:literal $free:literal $make:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Is { $($id),* }

        fn take(is: Is) -> Still {
            match is {
                $(Is::$id => Still {
                    name: $name,
                    jpeg: include_bytes!(concat!("../stills/", $name, ".jpg")),
                    drawn: $make,
                    free: $free,
                }),*
            }
        }

        /// Every still but the installer's.
        pub fn all_stills() -> Vec<Still> {
            [$(Is::$id),*].map(take).into()
        }
    };
}

fn at(step: Step, here: Link) -> Setup {
    Setup { step, here, ..Default::default() }
}

fn with(step: Step, devices: &[Device], chat: bool) -> Setup {
    Setup { devices: devices.to_vec(), chat, ..at(step, Link::On) }
}

fn account(first: Account) -> Setup {
    let mut accounts = vec![Account::Off; 6];
    accounts[0] = first;
    Setup { accounts, ..at(Step::Account, Link::On) }
}

stills! {
    Open "open" 544. at(Step::Open, Link::Off);
    Home "home" 512. at(Step::Home, Link::Working(0.));
    Slow "slow" 502. at(Step::Home, Link::Working(0.5));
    HomeOn "home-on" 502. at(Step::Home, Link::On);
    Failed "failed" 520. at(Step::Home, Link::Failed);
    Join "join" 510. Setup { code: Some(0), ..at(Step::Home, Link::Working(0.)) };
    Joined "joined" 545. Setup { host: Link::On, ..at(Step::Home, Link::On) };
    Offline "offline" 545. Setup { host: Link::Failed, ..at(Step::Home, Link::Working(0.)) };
    Options0 "options0" 374. Setup { flags: flags(), ..at(Step::Options(0), Link::On) };
    Options1 "options1" 374. Setup { flags: flags(), ..at(Step::Options(1), Link::On) };
    Options2 "options2" 374. Setup { flags: flags(), ..at(Step::Options(2), Link::On) };
    Account "account" 480. account(Account::Off);
    AccountOn "account-on" 480. account(Account::On);
    Phone "phone" 520. with(Step::Phone, &[], false);
    PhoneOn "phone-on" 540. with(Step::Phone, &[PHONE], false);
    Computer "computer" 520. with(Step::Computers, &[], false);
    ComputerOn "computer-on" 540. with(Step::Computers, &[DESKTOP], false);
    Chat "chat" 509. with(Step::Chat, &[], false);
    ChatOn "chat-on" 540. with(Step::Chat, &[], true);
    Done "done" 470. with(Step::Done, &[], false);
    DonePhone "done-phone" 470. with(Step::Done, &[PHONE], true);
    DoneAll "done-all" 470. with(Step::Done, &[PHONE, DESKTOP], true);
}

/// The closest picture there is that shows nothing that isn't there. The switches carry which settings are on: every flag
/// is down in these. The installer has its own, `installer_still`.
pub fn still(s: &Setup) -> Still {
    let has = |k: Kind| s.devices.iter().any(|d| d.kind == k);
    let dark = matches!(s.here, Link::Off | Link::Failed);
    take(match s.step {
        Step::Disk | Step::Install | Step::Open => Is::Open,
        Step::Home if s.host == Link::On => Is::Joined,
        Step::Home if s.host == Link::Failed => Is::Offline,
        Step::Home if s.joining() => Is::Join,
        // The server didn't start, or it stopped: nothing is lit, whatever the step is about.
        Step::Home if s.here == Link::Failed => Is::Failed,
        Step::Home if s.here == Link::Off => Is::Open,
        Step::Home if s.here == Link::On => Is::HomeOn,
        Step::Home if s.here.part() >= 0.5 => Is::Slow,
        Step::Home => Is::Home,
        _ if s.host == Link::On && s.step == Step::Done => Is::Joined,
        _ if dark => Is::Open,
        // It isn't on yet, so nothing that comes after it is there.
        _ if s.here != Link::On => {
            if s.here.part() >= 0.5 {
                Is::Slow
            } else {
                Is::Home
            }
        }
        // Which settings there are isn't known, or they aren't the ones in the picture: no flags, instead of wrong ones.
        Step::Options(_) if !same_flags(s) => Is::HomeOn,
        Step::Options(0) => Is::Options0,
        Step::Options(1) => Is::Options1,
        Step::Options(_) => Is::Options2,
        Step::Account if s.accounts.first() == Some(&Account::On) => Is::AccountOn,
        Step::Account => Is::Account,
        Step::Phone if has(Kind::Phone) => Is::PhoneOn,
        Step::Phone => Is::Phone,
        Step::Computers if has(Kind::Desktop) => Is::ComputerOn,
        Step::Computers => Is::Computer,
        Step::Chat if s.chat => Is::ChatOn,
        Step::Chat => Is::Chat,
        Step::Done if s.chat && has(Kind::Phone) && has(Kind::Desktop) => Is::DoneAll,
        Step::Done if s.chat && has(Kind::Phone) => Is::DonePhone,
        Step::Done => Is::Done,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_still_is_a_picture_and_is_found() {
        for s in all_stills() {
            assert!(s.jpeg.starts_with(&[0xff, 0xd8]), "{}", s.name);
            assert_eq!(still(&s.drawn).name, s.name);
        }
        assert_eq!([0., 0.3, 1.].map(|c| installer_still(c).name), ["win-start", "win", "win-on"]);
        assert_eq!(installer_still(f32::NAN).name, "win-start");
    }

    #[test]
    fn a_still_never_shows_more_than_is_true() {
        let links = [Link::Off, Link::Working(0.), Link::Working(0.7), Link::Stalled(0.5), Link::Failed, Link::On];
        let steps = all_stills().into_iter().map(|s| s.drawn.step).chain([Step::Options(9), Step::Install]);
        for step in steps {
            for (here, host) in links.into_iter().flat_map(|a| links.map(|b| (a, b))) {
                for n in 0..8 {
                    let devices = [PHONE, DESKTOP].into_iter().enumerate().filter(|(i, _)| n >> i & 1 == 1);
                    let devices: Vec<_> = devices.map(|d| d.1).collect();
                    let s = Setup { host, devices, chat: n > 3, flags: flags(), ..at(step, here) };
                    let is = still(&s).drawn;
                    assert!(is.here.part() <= here.part() || is.host == Link::On, "{s:?}");
                    assert!(is.host != Link::On || host == Link::On, "{s:?}");
                    assert!(is.devices.iter().all(|d| s.devices.contains(d)), "{s:?}");
                    assert!(!is.chat || s.chat, "{s:?}");
                }
            }
        }
        let first = |a| still(&Setup { accounts: vec![Account::Waiting, a], ..at(Step::Account, Link::On) }).name;
        assert_eq!(first(Account::On), "account", "it's another house that's lit in the picture");
    }

    #[test]
    fn the_pier_only_has_flags_that_are_there() {
        let at = |p, n: &[usize]| {
            let flags = n.iter().map(|i| flags()[*i]).collect();
            still(&Setup { flags, ..at(Step::Options(p), Link::On) }).name
        };
        let all: Vec<usize> = (0..Sign::ALL.len()).collect();
        assert_eq!([0, 1, 2].map(|p| at(p, &all)), ["options0", "options1", "options2"]);
        assert_eq!(at(0, &[1, 2]), "home-on", "two of the four");
        assert_eq!(at(0, &[]), "home-on", "not known yet");
        assert_eq!(at(1, &[1, 4, 5, 6, 7]), "options1", "other pages don't count");
    }
}
