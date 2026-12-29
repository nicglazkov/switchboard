//! Draws setup to pictures: `cargo run --release --example steps -- <folder> [width height scale panel]`. `panel` is how
//! much of the height the words cover at the bottom.
//!
//! `-- <folder> stills` draws the still pictures in `stills/` again, and the background of the disk image for the Mac.

use sb_scene::camera::Camera;
use sb_scene::gpu::Gpu;
use sb_scene::harbor::{Hand, Season};
use sb_scene::islands::Islands;
use sb_scene::stage::{Draw, Pass, Play, SOFT};
use sb_scene::{
    Account, Device, Flag, INSTALLER, Kind, Link, SIZE, Setup, Sign, Step, View, all_stills, installer_still,
};

fn view([w, h]: [f32; 2], free: f32, scale: f32) -> View {
    View { free: [0., 0., w, free], ..View::full(w, h, scale) }
}

fn stills() -> Vec<(String, Setup, View)> {
    let mut all: Vec<_> =
        all_stills().into_iter().map(|s| (s.name.into(), s.drawn.clone(), s.view(2560. / SIZE[0]))).collect();
    all.extend([0., 0.5, 1.].map(installer_still).map(|s| (s.name.into(), s.drawn, view(INSTALLER, s.free, 1.))));
    let disk = Setup { step: Step::Disk, ..Default::default() };
    all.extend(
        [("dmg-background", 1.), ("dmg-background@2x", 2.)]
            .map(|(name, scale)| (name.into(), disk.clone(), view([660., 410.], 410., scale))),
    );
    all
}

fn steps(view: View) -> Vec<(String, Setup, View)> {
    let flags = |on: &[usize]| -> Vec<Flag> {
        let all = Sign::ALL.into_iter().enumerate();
        all.map(|(i, sign)| Flag { sign, page: (i / 4) as u8, on: on.contains(&i) }).collect()
    };
    let at = |step, here| Setup { step, here, ..Default::default() };
    let on = |step, n: usize| {
        let kinds = [Kind::Phone, Kind::Desktop, Kind::Laptop, Kind::Server, Kind::Tablet, Kind::Phone, Kind::Laptop];
        let devices: Vec<Device> = kinds.into_iter().zip(1..).map(|(kind, id)| Device { id, kind }).take(n).collect();
        let accounts = [Account::On, Account::Waiting, Account::Off, Account::On, Account::Off, Account::Off];
        Setup { newest: devices.last().map(|d| d.id), devices, accounts: accounts.into(), ..at(step, Link::On) }
    };
    let some = |p| Setup { flags: flags(&[0, 2, 5, 8]), hot: Some(Sign::Talk), ..at(Step::Options(p), Link::On) };
    let shots = [
        ("install", Setup { copied: 0.5, ..at(Step::Install, Link::Off) }),
        ("open", at(Step::Open, Link::Off)),
        ("home", at(Step::Home, Link::Working(0.))),
        ("slow", at(Step::Home, Link::Working(0.5))),
        ("home-on", at(Step::Home, Link::On)),
        ("failed", at(Step::Home, Link::Failed)),
        ("join", Setup { code: Some(4), ..at(Step::Home, Link::Working(0.)) }),
        ("joined", Setup { host: Link::On, ..at(Step::Home, Link::On) }),
        ("options0", some(0)),
        ("options1", some(1)),
        ("options2", some(2)),
        ("account", on(Step::Account, 0)),
        ("phone", on(Step::Phone, 0)),
        ("phone-on", on(Step::Phone, 1)),
        ("computer", on(Step::Computers, 1)),
        ("computer-on", on(Step::Computers, 2)),
        ("computer-4", on(Step::Computers, 7)),
        ("chat", on(Step::Chat, 2)),
        ("chat-on", Setup { chat: true, ..on(Step::Chat, 2) }),
        ("done", Setup { chat: true, flags: flags(&[0, 2, 8]), ..on(Step::Done, 2) }),
        ("done-7", Setup { chat: true, flags: flags(&[0, 2, 8]), ..on(Step::Done, 7) }),
        ("winter", Setup { chat: true, season: Season::Winter, flags: flags(&[0, 2, 8]), ..on(Step::Done, 4) }),
        ("spring-day", Setup { season: Season::Spring, ..at(Step::Open, Link::Off) }),
        ("autumn-day", Setup { season: Season::Autumn, ..at(Step::Open, Link::Off) }),
        ("winter-day", Setup { season: Season::Winter, ..at(Step::Open, Link::Off) }),
    ];
    shots.map(|(name, s)| (name.into(), s, view)).into()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().cloned().unwrap_or_else(|| "steps".into());
    let num = |i: usize, d: f32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let shots = if args.get(1).is_some_and(|a| a == "stills") {
        stills()
    } else {
        let size = [num(1, 1120.), num(2, 688.)];
        steps(view(size, size[1] - num(4, 148.), num(3, 1.)))
    };
    std::fs::create_dir_all(&dir).expect("the folder");
    let mut scene = Islands::new();
    let mut gpu = Gpu::new(&scene, false).expect("a graphics chip");
    println!("{}", gpu.name);
    for (name, setup, view) in shots {
        scene.apply(&setup, true);
        let mut cam = Camera::default();
        Play::aim(&scene, &setup, &view, &mut cam, true);
        // Turned and zoomed by hand.
        let now = std::time::Instant::now();
        cam.grab(Hand::Turn([num(5, 0.), num(6, 0.)]), now, true);
        cam.grab(Hand::Zoom { by: num(7, 1.), at: [view.w / 2., view.free[3] / 2.] }, now, true);
        gpu.draw(&scene, &cam, &view, Pass::Soft { from: 0, many: SOFT, mixed: 1. }).expect("a picture");
        let f = gpu.last().expect("a picture").expect("it was started");
        let rgb: Vec<u8> = f.bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        let img = image::RgbImage::from_raw(f.w, f.h, rgb).expect("the right size");
        img.save(format!("{dir}/{name}.png")).expect("a file");
    }
}
