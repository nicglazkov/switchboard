//! Draws the live harbor to pictures: `cargo run --release --example harbor -- <folder> [width height scale]`.
//!
//! Open harbor-preview-20.html in the output folder to explore the four sample fleets.
//!
//! `-- bench` times it instead: how long each picture takes and how evenly they come, with 1, 5, 20 and 60 chats.

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use sb_scene::camera::Camera;
use sb_scene::gpu::Gpu;
use sb_scene::harbor::{self, Agent, Chat, Computer, Doing, Hand, Harbor, Kind, Season, What};
use sb_scene::live::Live;
use sb_scene::scene::Scene;
use sb_scene::stage::{Draw, Pass, Play, SOFT};
use sb_scene::{News, View};

const KINDS: [Kind; 4] = [Kind::Laptop, Kind::Home, Kind::Server, Kind::Desktop];

fn made(computers: usize, chats: usize) -> Harbor {
    use Doing::*;
    let doing = [NeedsYou, Working, Idle, Working, Finished, Working, Stopped, Working, NeedsYou, Idle];
    let agents = [Agent::Claude, Agent::Codex, Agent::Other];
    let id = |i: usize| format!("computer {i}");
    let one = |i: usize| Computer { id: id(i), name: id(i), kind: KINDS[i % 4], online: i != 2 };
    let chat = |i: usize| Chat {
        id: format!("chat {i}"),
        title: format!("Chat {i}"),
        agent: agents[i % 3],
        computer: id((i * 7 + i / 5) % computers),
        doing: doing[i % 10],
        under: None,
        named: false,
    };
    // Every other ship has boats, up to three. The last one of a ship with three needs you now and then.
    let boat = |i: usize, j: usize| Chat {
        id: format!("chat {i}, {j}"),
        under: Some(format!("chat {i}")),
        doing: if j == 2 && i % 4 == 1 { NeedsYou } else { doing[(i + j) % 3 + 1] },
        ..chat(i)
    };
    let boats = (0..chats).step_by(2).flat_map(|i| (0..=i / 2 % 3).map(move |j| (i + 1, j))).filter(|b| b.0 < chats);
    let all = (0..chats).map(chat).chain(boats.map(|(i, j)| boat(i, j))).collect();
    Harbor { computers: (0..computers).map(one).collect(), chats: all, ..Default::default() }
}

// Keep the requested count exact. The other pictures show sub-chats separately.
fn fleet(computers: usize, chats: usize) -> Harbor {
    let mut h = made(computers, chats);
    h.chats.retain(|c| c.under.is_none());
    h
}

#[test]
fn preview_sizes() {
    for (computers, chats) in [(1, 0), (2, 3), (4, 20), (8, 100)] {
        let h = fleet(computers, chats);
        let map = harbor::Map::new(vec![harbor::Mark {
            what: What::Chat("chat 0".into()),
            at: [0.5; 2],
            half: [0.1; 2],
            name: [0.5; 2],
            far: 1.,
            named: true,
        }]);
        let page = preview(&h, &map, "example");
        assert_eq!(page.contains("href='#chat0'"), chats != 0);
        assert_eq!(page.contains("No chats yet"), chats == 0);
        assert_eq!(page.matches("<li id=").count(), chats);
        assert_eq!(h.chats.len(), chats);
        assert_eq!(h.computers.len(), computers);
        assert!(h.chats.iter().all(|c| h.computers.iter().any(|m| m.id == c.computer)));
    }
}

// Only the numbered, made-up fleets above go into these offline pages.
fn preview(h: &Harbor, map: &harbor::Map, name: &str) -> String {
    let mut pins = String::new();
    let mut rows = String::new();
    for (i, c) in h.chats.iter().enumerate() {
        let computer = h.computers.iter().position(|m| m.id == c.computer).unwrap();
        let state = match c.doing {
            Doing::Finished => "Finished",
            _ if !h.computers[computer].online => "Offline",
            Doing::NeedsYou => "Needs you",
            Doing::Working => "Working",
            Doing::Idle => "Ready",
            Doing::Stopped => "Stopped",
        };
        let label = format!("Chat {} · Computer {} · {state}", i + 1, computer + 1);
        if let Some(m) = map.find(&What::Chat(c.id.clone())) {
            let [x, y] = m.at;
            let [w, h] = m.half;
            let rect = format!("left:{}%;top:{}%;width:{}%;height:{}%", x * 100., y * 100., w * 200., h * 200.);
            pins.push_str(&format!("<a href='#chat{i}' style='{rect}' aria-label='{label}' title='{label}'></a>"));
        }
        rows.push_str(&format!("<li id='chat{i}' tabindex='-1'>{label} <a href='#view'>Back to harbor</a></li>"));
    }
    if rows.is_empty() {
        rows.push_str("<li>No chats yet</li>");
    }
    include_str!("harbor-preview.html")
        .replace("@count", &h.chats.len().to_string())
        .replace("@image", name)
        .replace("@pins", &pins)
        .replace("@rows", &rows)
}

/// Three ships at sea, in front and at the jetty, with 1, 3 and 9 sub-chats. One of the 9 needs you.
fn subs() -> Harbor {
    use Doing::*;
    let mut h = made(2, 0);
    let chat = |id: String, doing, under| Chat {
        title: id.clone(),
        id,
        agent: Agent::Claude,
        computer: "computer 1".into(),
        doing,
        under,
        named: false,
    };
    for (n, doing) in [(1usize, Working), (3, Idle), (9, Working)] {
        let ship = format!("ship {n}");
        h.chats.push(chat(ship.clone(), doing, None));
        let does = |i: usize| if n == 9 && i == 0 { NeedsYou } else { [Working, Idle, Finished][i % 3] };
        h.chats.extend((0..n).map(|i| chat(format!("{ship}, {i}"), does(i), Some(ship.clone()))));
    }
    h
}

fn pictures(dir: &str, view: View) {
    std::fs::create_dir_all(dir).expect("the folder");
    let hot = Some(What::Computer("computer 1".into()));
    let far = [Hand::Hold, Hand::Turn([-150., 60.]), Hand::Zoom { by: 1.5, at: [560., 300.] }, Hand::LetGo];
    let low = [Hand::Hold, Hand::Turn([260., -400.]), Hand::Zoom { by: 3., at: [560., 380.] }, Hand::LetGo];
    let near = [Hand::Hold, Hand::Zoom { by: 2.6, at: [700., 420.] }, Hand::LetGo];
    let behind = [Hand::Hold, Hand::Turn([330., 60.]), Hand::Zoom { by: 2.2, at: [980., 166.] }, Hand::LetGo];
    let narrow = View::full(420., 700., view.scale);
    let shots: Vec<(&str, Harbor, View, &[Hand])> = vec![
        ("empty", fleet(1, 0), view, &[]),
        ("three", fleet(2, 3), view, &[]),
        ("twenty", fleet(4, 20), view, &[]),
        ("hundred", fleet(8, 100), view, &[]),
        ("day", made(4, 20), view, &[]),
        ("dusk", Harbor { hour: 1., ..made(4, 20) }, view, &[]),
        ("winter", Harbor { hour: 1., season: Season::Winter, ..made(3, 12) }, view, &[]),
        ("one", made(1, 5), view, &[]),
        ("many", Harbor { hour: 0.5, ..made(6, 60) }, view, &[]),
        ("none", Harbor::default(), view, &[]),
        ("narrow", Harbor { hour: 1., hot, ..made(4, 20) }, narrow, &[]),
        ("turned", Harbor { hour: 0.6, ..made(4, 20) }, view, &far),
        ("subs", subs(), view, &[]),
        ("subs dusk", Harbor { hour: 1., ..subs() }, view, &[]),
        ("subs side", subs(), view, &near),
        ("subs side dusk", Harbor { hour: 1., ..subs() }, view, &near),
        ("subs one", subs(), view, &[]),
        ("subs one dusk", Harbor { hour: 1., ..subs() }, view, &[]),
        ("subs behind", subs(), view, &behind),
        ("subs behind dusk", Harbor { hour: 1., ..subs() }, view, &behind),
        ("low", Harbor { hour: 1., ..made(4, 20) }, view, &low),
    ];
    // Without lines around what can be clicked: `HARBOR_CLEAN=1`.
    let marks = std::env::var_os("HARBOR_CLEAN").is_none();
    let mut scene = Live::default();
    let mut gpu = Gpu::new(&scene, false).expect("a graphics chip");
    println!("{}", gpu.name);
    for (name, h, view, hands) in shots {
        scene.apply(&h, true);
        scene.awake();
        // A while later, so that some are on their way.
        let mut late = h.clone();
        if !name.starts_with("subs") {
            late.chats.iter_mut().step_by(4).for_each(|c| c.doing = Doing::NeedsYou);
        }
        scene.apply(&late, false);
        for _ in 0..600 {
            scene.step(1. / 60.);
        }
        let mut cam = Camera::default();
        scene.aim(&late, &view, &mut cam, true);
        hands.iter().for_each(|h| cam.grab(*h, Instant::now(), true));
        // The ship with one sub-chat, close by, once it's left of the lighthouse and seen from the side.
        for _ in 0..if name.starts_with("subs one") { 6000 } else { 0 } {
            scene.step(1. / 60.);
            let map = harbor::Map::new(scene.marks(&cam.shot([0.; 2], [0.; 2])));
            let Some(m) = map.find(&What::Chat("ship 1".into())).filter(|m| m.at[0] < 0.62 && m.half[0] > 0.014) else {
                continue;
            };
            let at = [m.at[0] * view.w, m.at[1] * view.h];
            [Hand::Hold, Hand::Zoom { by: 4., at }, Hand::LetGo]
                .into_iter()
                .for_each(|h| cam.grab(h, Instant::now(), true));
            break;
        }
        gpu.draw(&scene, &cam, &view, Pass::Soft { from: 0, many: SOFT, mixed: 1. }).expect("a picture");
        let f = gpu.last().expect("a picture").expect("it was started");
        let sample = matches!(name, "empty" | "three" | "twenty" | "hundred");
        if sample {
            let page = preview(&late, &f.map, name);
            std::fs::write(format!("{dir}/harbor-preview-{}.html", late.chats.len()), page).expect("a preview");
        }
        let mut rgb: Vec<u8> = f.bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        // Where the marks are: red for what can be clicked, yellow where a name goes.
        let mut dot = |x: f32, y: f32, c: [u8; 3]| {
            if (0. ..1.).contains(&x) && (0. ..1.).contains(&y) {
                let i = ((y * f.h as f32) as usize * f.w as usize + (x * f.w as f32) as usize) * 3;
                rgb[i..i + 3].copy_from_slice(&c);
            }
        };
        for m in f.map.marks.iter().filter(|_| marks && !sample) {
            for i in 0..=60 {
                let t = i as f32 / 30. - 1.;
                for s in [-1., 1.] {
                    dot(m.at[0] + t * m.half[0], m.at[1] + s * m.half[1], [255, 40, 40]);
                    dot(m.at[0] + s * m.half[0], m.at[1] + t * m.half[1], [255, 40, 40]);
                }
                dot(m.name[0] + t * 0.004, m.name[1], [255, 230, 0]);
            }
        }
        let img = image::RgbImage::from_raw(f.w, f.h, rgb).expect("the right size");
        img.save(format!("{dir}/{name}.png")).expect("a file");
    }
}

fn at(all: &mut [f64], part: f64) -> f64 {
    all.sort_by(f64::total_cmp);
    all[((all.len() - 1) as f64 * part) as usize]
}

/// Linux only: processor time so far in milliseconds, and memory in MB.
fn used() -> (u64, u64) {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let f: Vec<i64> = stat.rsplit(')').next().unwrap_or("").split(' ').filter_map(|v| v.parse().ok()).collect();
    let n = |i: usize| f.get(i).copied().unwrap_or(0).max(0) as u64;
    ((n(10) + n(11)) * 10, n(20) * 4096 / 1_000_000)
}

fn bench() {
    let view = View::full(1120., 688., 2.);
    println!("memory before: {} MB", used().1);
    for (computers, chats) in [(1, 1), (3, 5), (4, 20), (6, 60)] {
        let mut scene = Live::default();
        let mut gpu = Gpu::new(&scene, false).expect("a graphics chip");
        let (h, mut cam) = (made(computers, chats), Camera::default());
        scene.apply(&h, true);
        scene.aim(&h, &view, &mut cam, true);
        let mut t = vec![];
        for _ in 0..240 {
            std::thread::sleep(Duration::from_millis(10));
            let from = Instant::now();
            scene.step(1. / 60.);
            gpu.draw(&scene, &cam, &view, Pass::Moving).expect("a picture");
            t.push(from.elapsed().as_secs_f64() * 1e3);
        }
        let (mid, slow) = (at(&mut t, 0.5), at(&mut t, 0.99));
        println!("{computers} computers, {chats} chats: a picture takes {mid:.1} ms, the slowest 1% {slow:.1} ms");
    }
    let (tx, rx) = channel();
    let from = Instant::now();
    let stage = harbor::Stage::open(move |n| drop(tx.send(n)));
    stage.view(view);
    stage.set(made(4, 20));
    let mut last: Option<Instant> = None;
    let (mut gaps, mut cpu) = (vec![], 0);
    while from.elapsed() < Duration::from_secs(20) {
        match rx.recv_timeout(Duration::from_secs(20)).expect("a picture") {
            News::Frame => drop(stage.take()),
            News::Still(why) => panic!("{why:?}"),
        }
        match last {
            None => {
                println!("the first picture after {:?}", from.elapsed());
                cpu = used().0;
            }
            Some(l) => gaps.push(l.elapsed().as_secs_f64() * 1e3),
        }
        last = Some(Instant::now());
    }
    let spent = (used().0 - cpu) as f64 / 10. / gaps.iter().sum::<f64>() * 1e3;
    let [mid, slow, most] = [0.5, 0.99, 1.].map(|p| at(&mut gaps, p));
    println!("between pictures: {mid:.1} ms, the slowest 1% {slow:.1}, the slowest {most:.1}; {:?}", stage.count());
    println!("processor: {spent:.0}% of one core; memory open: {} MB", used().1);
    // Keep working ships in the scene. Allow an in-flight frame to finish.
    stage.seen(false);
    std::thread::sleep(Duration::from_secs(1));
    while rx.try_recv().is_ok() {
        stage.take();
    }
    let covered = stage.count().0;
    std::thread::sleep(Duration::from_secs(10));
    println!("covered for 10 s: {} pictures", stage.count().0 - covered);
    stage.seen(true);
    // Nothing works and nobody waits: it comes to rest.
    let mut h = made(4, 20);
    h.chats.iter_mut().for_each(|c| c.doing = Doing::Finished);
    stage.set(h);
    let mut after = Duration::ZERO;
    let from = Instant::now();
    while rx.recv_timeout(Duration::from_secs(3)).is_ok() {
        stage.take();
        after = from.elapsed();
    }
    let was = (used().0, stage.count().0);
    std::thread::sleep(Duration::from_secs(10));
    println!("still after {after:?}; then in 10 s: {} pictures, {} ms", stage.count().0 - was.1, used().0 - was.0);
    println!("closed: {}; memory {} MB", stage.close(), used().1);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: f32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    match args.first().map(String::as_str) {
        Some("bench") => bench(),
        dir => pictures(dir.unwrap_or("harbor"), View::full(num(1, 1120.), num(2, 688.), num(3, 1.))),
    }
}
