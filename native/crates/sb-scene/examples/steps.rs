//! Draws every step to a picture: `cargo run --release --example steps -- <folder> [width height scale panel]`.
//! `panel` is how much of the height the words cover at the bottom. The size to compare with the design's still pictures
//! is `1120 688 1 258`.

use sb_scene::camera::Camera;
use sb_scene::gpu::Gpu;
use sb_scene::islands::Islands;
use sb_scene::stage::{Draw, Pass, SOFT};
use sb_scene::{Account, Flag, Link, Setup, Sign, Step, View};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().cloned().unwrap_or_else(|| "steps".into());
    let num = |i: usize, d: f32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, h) = (num(1, 1120.), num(2, 688.));
    let view = View { free: [0., 0., w, h - num(4, 0.)], ..View::full(w, h, num(3, 1.)) };
    std::fs::create_dir_all(&dir).expect("the folder");
    let mut scene = Islands::new();
    let mut gpu = Gpu::new(&scene, false).expect("a graphics chip");
    println!("{}", gpu.name);

    let flags = |on: &[usize]| -> Vec<Flag> {
        let all = Sign::ALL.into_iter().enumerate();
        all.map(|(i, sign)| Flag { sign, page: (i / 4) as u8, on: on.contains(&i) }).collect()
    };
    let lit = Setup { here: Link::On, flags: flags(&[]), ..Default::default() };
    let signed = Setup { claude: Account::On, codex: Account::On, ..lit.clone() };
    let phoned = Setup { phone: true, ..signed.clone() };
    let two = Setup { added: Link::On, ..phoned.clone() };
    let half = Link::Working(0.5);
    let some = flags(&[0, 2, 5, 8]);
    let shots = [
        ("install", Setup { step: Step::Install, copied: 0.7, ..Default::default() }),
        ("open", Setup { step: Step::Open, ..Default::default() }),
        ("home", Setup { step: Step::Home, here: half, ..Default::default() }),
        ("home-on", Setup { step: Step::Home, ..lit.clone() }),
        ("join", Setup { step: Step::Home, here: Link::Working(0.), code: Some(4), ..Default::default() }),
        ("joined", Setup { step: Step::Home, host: Link::On, ..lit.clone() }),
        ("options0", Setup { step: Step::Options(0), flags: some.clone(), ..lit.clone() }),
        ("options1", Setup { step: Step::Options(1), flags: some.clone(), ..lit.clone() }),
        ("options2", Setup { step: Step::Options(2), flags: some, ..lit.clone() }),
        ("account", Setup { step: Step::Account, claude: Account::On, codex: Account::Waiting, ..lit }),
        ("phone", Setup { step: Step::Phone, ..signed }),
        ("phone-on", Setup { step: Step::Phone, ..phoned.clone() }),
        ("computer", Setup { step: Step::Computers, added: half, ..phoned }),
        ("computer-on", Setup { step: Step::Computers, ..two.clone() }),
        ("chat", Setup { step: Step::Chat, chat: true, ..two.clone() }),
        ("done", Setup { step: Step::Done, chat: true, flags: flags(&[0, 2, 8]), ..two }),
    ];
    for (name, setup) in shots {
        scene.apply(&setup, true);
        let mut cam = Camera::default();
        cam.aim(&setup, &view, true);
        gpu.draw(&scene, &cam, &view, Pass::Soft { from: 0, many: SOFT, mixed: 1. }).expect("a picture");
        let f = gpu.last().expect("a picture").expect("it was started");
        let rgb: Vec<u8> = f.bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        let img = image::RgbImage::from_raw(f.w, f.h, rgb).expect("the right size");
        img.save(format!("{dir}/{name}.png")).expect("a file");
    }
}
