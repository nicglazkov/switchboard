//! With a real graphics chip. On a computer without one, or with one that's too slow (a virtual one, say), these say
//! "3D: not checked" and pass: there the still pictures are used. Everything else that goes wrong is a failure.
//! `SB_CHIP=real` makes a missing or slow chip a failure too. Use it where a real chip is known to be there.
#![cfg(feature = "gpu")]

use std::io::Write;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sb_scene::harbor::{Agent, Chat, Computer, Doing, Harbor, Kind, Picture, Stage as HarborStage};
use sb_scene::{Flag, Frame, Link, News, Setup, Sign, Stage, Step, View, Why};

fn open() -> (Stage, Receiver<News>) {
    let (tx, rx) = channel();
    let stage = Stage::open(move |n| drop(tx.send(n)));
    stage.view(View::full(480., 300., 1.));
    (stage, rx)
}

fn setup(step: Step) -> Setup {
    let flags = vec![Flag { sign: Sign::Talk, page: 0, on: true }];
    Setup { step, here: Link::On, flags, ..Default::default() }
}

/// Puts a line in the log of a test that passes too, which `eprintln!` doesn't: it tells what was checked there.
fn say(line: String) {
    let _ = writeln!(std::io::stderr(), "\n{line}");
}

/// One test at a time: one of them measures the memory of the whole program.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// No 3D worth using here, which is no fault of the scene's.
fn excused(why: &Why) -> bool {
    let real = std::env::var("SB_CHIP").is_ok_and(|v| v == "real");
    let out = !real && matches!(why, Why::NoChip(_) | Why::Slow);
    if out {
        say(format!("3D: not checked ({why:?})"));
    }
    out
}

#[test]
fn which_chip() {
    let _alone = alone();
    match sb_scene::gpu::Gpu::new(&sb_scene::islands::Islands::new(), false) {
        Ok(gpu) => say(format!("3D: {}", gpu.name)),
        Err(why) => assert!(excused(&why), "{why:?}"),
    }
}

/// The last picture, once it's still. None without a chip that can do it.
fn settled(stage: &Stage, rx: &Receiver<News>) -> Option<Frame> {
    let mut last = None;
    let mut wait = 20;
    while let Ok(n) = rx.recv_timeout(Duration::from_secs(wait)) {
        match n {
            News::Frame => last = stage.take().or(last),
            News::Still(why) if excused(&why) => return None,
            News::Still(why) => panic!("{why:?}"),
        }
        wait = 1;
    }
    assert!(last.is_some(), "no picture came");
    last
}

fn differ(a: &Frame, b: &Frame) -> f64 {
    assert_eq!((a.w, a.h, a.bgra.len()), (b.w, b.h, b.bgra.len()));
    let sum: u64 = a.bgra.iter().zip(&b.bgra).map(|(a, b)| a.abs_diff(*b) as u64).sum();
    sum as f64 / a.bgra.len() as f64
}

#[test]
fn after_a_move_the_picture_is_the_same_as_if_it_had_always_been_there() {
    let _alone = alone();
    let (stage, rx) = open();
    stage.set(setup(Step::Options(0)));
    let Some(before) = settled(&stage, &rx) else { return };
    stage.set(setup(Step::Done));
    let Some(moved) = settled(&stage, &rx) else { return };
    stage.close();
    assert!(differ(&before, &moved) > 4., "the picture changed");

    let (stage, rx) = open();
    stage.set(setup(Step::Done));
    let Some(there) = settled(&stage, &rx) else { return };
    stage.close();
    assert!(differ(&moved, &there) < 0.2, "{}", differ(&moved, &there));
}

/// The memory this program uses, in MB. What the chip has in memory of its own isn't in it.
fn used() -> u64 {
    #[cfg(target_os = "linux")]
    let bytes = {
        let s = std::fs::read_to_string("/proc/self/statm").unwrap();
        s.split(' ').nth(1).unwrap().parse::<u64>().unwrap() * 4096
    };
    #[cfg(target_os = "macos")]
    let bytes = unsafe {
        let mut r: libc::rusage_info_v0 = std::mem::zeroed();
        assert_eq!(libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V0, (&raw mut r).cast()), 0);
        r.ri_phys_footprint
    };
    #[cfg(windows)]
    let bytes = unsafe {
        use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
        let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        assert_ne!(K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), size), 0);
        c.PrivateUsage as u64
    };
    assert!(bytes > 1_000_000, "{bytes} bytes can't be right");
    bytes / 1_000_000
}

#[test]
fn opening_and_closing_many_times_keeps_no_memory() {
    let _alone = alone();
    // It grows by hundreds of MB at first and then in steps, more of them on a busy computer, until the driver has what
    // it keeps. What leaks grows in every round, so two rounds that add next to nothing say that nothing does. Half
    // a MB for each open is too much on Linux. On Windows (NVIDIA) the driver gives memory back seconds later, in
    // swings of 50 MB and more, so only a leak of several MB for each open shows there.
    let mut grown = vec![];
    for round in 0..10 {
        let before = used();
        for i in 0..16 {
            let (stage, rx) = open();
            stage.set(setup(Step::Open));
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(News::Frame) => {}
                // Only the first time: a chip that was there has to stay there.
                Ok(News::Still(why)) if (round, i) == (0, 0) && excused(&why) => return,
                other => panic!("{other:?}"),
            }
            // Closed in the middle of its work, too.
            stage.close();
        }
        grown.push(used().saturating_sub(before));
        if grown.iter().filter(|mb| **mb < 8).count() == 2 {
            say(format!("3D: MB more after each 16 opens: {grown:?}"));
            return;
        }
    }
    panic!("MB more after each 16 opens: {grown:?}");
}

/// Two computers and three chats.
fn harbor(needs: bool) -> Harbor {
    let computer = |id: &str, kind| Computer { id: id.into(), name: id.into(), kind, online: true };
    let chat = |id: &str, on: &str, doing| Chat {
        id: id.into(),
        title: id.into(),
        agent: Agent::Claude,
        computer: on.into(),
        doing,
        under: None,
        named: false,
    };
    Harbor {
        computers: vec![computer("a", Kind::Home), computer("b", Kind::Laptop)],
        chats: vec![
            chat("1", "a", Doing::Working),
            chat("2", "a", if needs { Doing::NeedsYou } else { Doing::Idle }),
            chat("3", "b", Doing::Idle),
        ],
        ..Default::default()
    }
}

/// The harbor's next picture. None without a chip that can do it.
fn next(stage: &HarborStage, rx: &Receiver<News>) -> Option<Picture> {
    loop {
        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(News::Frame) => match stage.take() {
                Some(p) => return Some(p),
                None => continue,
            },
            Ok(News::Still(why)) if excused(&why) => return None,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn the_harbor_is_drawn_says_where_things_are_and_rests_when_nobody_sees_it() {
    let _alone = alone();
    let (tx, rx) = channel();
    let stage = HarborStage::open(move |n| drop(tx.send(n)));
    stage.view(View::full(480., 300., 1.));
    stage.set(harbor(false));
    let Some(p) = next(&stage, &rx) else { return };
    assert_eq!((p.w, p.h, p.bgra.len()), (480, 300, 480 * 300 * 4));
    let mut marks: Vec<String> = p.map.marks.iter().map(|m| format!("{:?}", m.what)).collect();
    marks.sort();
    assert_eq!(marks, [r#"Chat("1")"#, r#"Chat("2")"#, r#"Chat("3")"#, r#"Computer("a")"#, r#"Computer("b")"#]);
    // It moves by itself while someone can see it, and stops when nobody can.
    assert!(next(&stage, &rx).is_some_and(|n| n.bgra != p.bgra));
    stage.seen(false);
    std::thread::sleep(Duration::from_millis(500));
    let n = stage.count().0;
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(stage.count().0, n, "drawn while nobody sees it");
    // Closed in the middle of its work: all of it comes back, so quitting needn't wait longer.
    stage.seen(true);
    stage.set(harbor(true));
    drop(stage);
    assert!(sb_scene::wait_closed(Duration::from_secs(10)), "it didn't end");
}

#[test]
fn closed_while_the_chip_starts_it_ends_soon() {
    let _alone = alone();
    let mut longest = Duration::ZERO;
    for ms in (0..2000).step_by(100) {
        let (stage, rx) = open();
        stage.set(setup(Step::Open));
        std::thread::sleep(Duration::from_millis(ms));
        if let Ok(News::Still(why)) = rx.try_recv() {
            assert!(excused(&why), "{why:?}");
            return;
        }
        let from = Instant::now();
        assert!(stage.close(), "closed after {ms} ms, it didn't end");
        longest = longest.max(from.elapsed());
    }
    say(format!("3D: closed at any moment, it ends within {} ms", longest.as_millis()));
}
