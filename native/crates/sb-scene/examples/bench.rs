//! Times every move, the still time after it, and many opens and closes: `cargo run --release --example bench`.
//! Linux only for the numbers from /proc.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use sb_scene::camera::Camera;
use sb_scene::gpu::Gpu;
use sb_scene::islands::Islands;
use sb_scene::stage::{Draw, Pass, SOFT};
use sb_scene::{Account, Device, Flag, Kind, Link, News, Setup, Sign, Stage, Step, View};

fn setup(step: Step, on: usize) -> Setup {
    let flags = Sign::ALL.into_iter().enumerate();
    let flags = flags.map(|(i, sign)| Flag { sign, page: (i / 4) as u8, on: i < on }).collect();
    Setup { step, flags, here: Link::On, ..Default::default() }
}

/// Every picture until it's still: when it came. The last ones only make the picture cleaner; they count too.
fn frames(rx: &Receiver<News>, stage: &Stage) -> Vec<Instant> {
    // The first one ever has to wait for the graphics chip.
    let mut wait = Duration::from_secs(20);
    std::iter::from_fn(|| match rx.recv_timeout(std::mem::replace(&mut wait, Duration::from_millis(500))).ok()? {
        News::Frame => {
            stage.take();
            Some(Instant::now())
        }
        News::Still(why) => panic!("{why:?}"),
    })
    .collect()
}

/// Processor time of this process so far, in milliseconds, and its memory in MB.
fn used() -> (u64, u64) {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let f: Vec<i64> = stat.rsplit(')').next().unwrap_or("").split(' ').filter_map(|v| v.parse().ok()).collect();
    let n = |i: usize| f.get(i).copied().unwrap_or(0).max(0) as u64;
    // The numbers after the name: 10 is utime, 11 stime, 20 the resident pages (the state letter isn't a number).
    ((n(10) + n(11)) * 10, n(20) * 4096 / 1_000_000)
}

/// What one picture costs: one right after the other, and with a rest in between as in a real move. The chip may slow
/// down in a rest.
fn each() {
    let mut scene = Islands::new();
    let mut gpu = Gpu::new(&scene, false).expect("a graphics chip");
    let view = View { free: [0., 0., 1000., 380.], ..View::full(1000., 660., 2.) };
    for (step, rest) in [(Step::Home, false), (Step::Account, false), (Step::Home, true), (Step::Account, true)] {
        let mut cam = Camera::default();
        cam.aim(&setup(step, 4), &view, true);
        for (name, soft) in [("moving", false), ("soft", true)] {
            let mut t = vec![];
            for i in 0..240 {
                if i % 60 == 0 {
                    scene.apply(&setup(step, if i % 120 == 0 { 4 } else { 5 }), false);
                }
                if rest {
                    std::thread::sleep(Duration::from_millis(12));
                }
                let from = Instant::now();
                scene.step(1. / 60.);
                let stepped = from.elapsed();
                let pass = if soft { Pass::Soft { from: i % SOFT, many: 1, mixed: 0.5 } } else { Pass::Moving };
                gpu.draw(&scene, &cam, &view, pass).expect("a picture");
                let all = from.elapsed();
                let [wait, copy] = gpu.spent;
                t.push([all, stepped, all - stepped - wait - copy, wait, copy].map(|d| d.as_secs_f64() * 1000.));
            }
            let q = |part: usize| {
                let mut v: Vec<f64> = t.iter().map(|t| t[part]).collect();
                v.sort_by(f64::total_cmp);
                [0.5, 0.95, 1.].map(|k| format!("{:.1}", v[((v.len() - 1) as f64 * k) as usize])).join("/")
            };
            let how = if rest { "with rests" } else { "in a row" };
            println!(
                "{step:?} {name} {how}: {} ms (middle/95%/most); scene {}, sending {}, waiting {}, copying {}",
                q(0),
                q(1),
                q(2),
                q(3),
                q(4)
            );
        }
    }
}

fn gap_stats(at: &[Instant]) -> Option<[f64; 3]> {
    let mut gaps: Vec<f64> = at.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.).collect();
    let last = gaps.len().checked_sub(1)?;
    gaps.sort_by(f64::total_cmp);
    Some([0.5, 0.99, 1.0].map(|k| gaps[(last as f64 * k) as usize]))
}

#[test]
fn a_gap_needs_two_pictures() {
    let now = Instant::now();
    assert_eq!(gap_stats(&[]), None);
    assert_eq!(gap_stats(&[now]), None);
    assert_eq!(gap_stats(&[now, now + Duration::from_millis(10)]), Some([10.; 3]));
}

fn main() {
    for _ in 0..2 {
        let gpu = Gpu::new(&Islands::new(), false).expect("a graphics chip");
        println!("{}: chip, device and shaders ready after {:?}", gpu.name, gpu.took);
    }
    // How late this computer wakes a program up, with nothing drawn at all.
    let mut late: Vec<f64> = (0..300)
        .map(|_| {
            let from = Instant::now();
            std::thread::sleep(Duration::from_millis(14));
            from.elapsed().as_secs_f64() * 1000. - 14.
        })
        .collect();
    late.sort_by(f64::total_cmp);
    println!("a plain 14 ms sleep is late by {:.1} ms (99% {:.1}, most {:.1})", late[150], late[296], late[299]);
    each();
    let start = || {
        let (tx, rx) = channel();
        (Stage::open(move |n| drop(tx.send(n))), rx)
    };
    let view = View { free: [0., 0., 1000., 380.], ..View::full(1000., 660., 2.) };
    let (stage, rx) = start();
    let t = Instant::now();
    stage.view(view);
    stage.set(Setup { here: Link::Off, ..setup(Step::Open, 0) });
    let first = frames(&rx, &stage);
    if first.is_empty() {
        eprintln!("No picture arrived before the timeout.");
        return;
    }
    println!("first picture after {:?}, settled after {:?}", first[0] - t, first[first.len() - 1] - t);
    let phone = |step| Setup {
        accounts: vec![Account::On; 6],
        devices: vec![Device { id: 1, kind: Kind::Phone }],
        ..setup(step, 8)
    };
    let two = |step| {
        let mut s = phone(step);
        s.devices.push(Device { id: 2, kind: Kind::Desktop });
        Setup { newest: Some(2), ..s }
    };
    let moves = [
        ("the lamp comes on", Setup { here: Link::Working(0.), ..setup(Step::Open, 0) }),
        ("open to home", Setup { here: Link::Working(0.5), ..setup(Step::Home, 0) }),
        ("the server is up", setup(Step::Home, 0)),
        ("home to options", setup(Step::Options(0), 0)),
        ("a flag goes up", setup(Step::Options(0), 1)),
        ("next page", setup(Step::Options(1), 1)),
        ("seven flags at once", setup(Step::Options(1), 8)),
        ("options to accounts", setup(Step::Account, 8)),
        ("to the phone", Setup { accounts: vec![Account::On; 6], ..setup(Step::Phone, 8) }),
        ("the boat comes in", phone(Step::Phone)),
        ("to another computer", phone(Step::Computers)),
        ("another light comes up", two(Step::Computers)),
        ("the ship comes in", Setup { chat: true, ..two(Step::Chat) }),
        ("to all set", Setup { chat: true, ..two(Step::Done) }),
    ];
    for (name, s) in moves {
        let (d0, m0) = stage.count();
        let (c0, _) = used();
        let t = Instant::now();
        stage.set(s);
        let at = frames(&rx, &stage);
        let Some([middle, high, longest]) = gap_stats(&at) else {
            eprintln!("{name}: too few pictures to measure a gap ({})", at.len());
            continue;
        };
        let ((d1, m1), (c1, _)) = (stage.count(), used());
        println!(
            "{name:24} {:4} pictures in {:4.1} s, gap middle {:.1} 99% {:.1} most {:.1} ms, missed {}, processor {} ms",
            d1 - d0,
            (at[at.len() - 1] - t).as_secs_f64(),
            middle,
            high,
            longest,
            m1 - m0,
            c1 - c0
        );
    }
    let ((d0, _), (c0, _)) = (stage.count(), used());
    std::thread::sleep(Duration::from_secs(10));
    let ((d1, _), (c1, mem)) = (stage.count(), used());
    println!("still for 10 s: {} pictures, {} ms of processor time, {mem} MB", d1 - d0, c1 - c0);
    stage.close();
    println!("closed: {} MB", used().1);
    for i in 1..=30 {
        let (stage, rx) = start();
        stage.view(view);
        stage.set(Setup { here: Link::Off, ..setup(Step::Open, 0) });
        frames(&rx, &stage);
        stage.close();
        if i % 10 == 0 {
            println!("after {i} more opens and closes: {} MB", used().1);
        }
    }
}
