//! --quiet: the same flows with no window. One line per step on stdout, problems on stderr, and the exit code says
//! how it went: 0 done, 1 failed (nothing changed unless the line says otherwise), 2 bad arguments, 3 refused
//! (a newer version is installed).

use crate::Args;
use crate::brand::NAME;
use crate::flow::{self, Event};
use crate::platform;

pub fn run(args: &Args) -> i32 {
    let p = platform::native();
    let code = flows(p.as_ref(), args);
    p.cleanup();
    code
}

fn flows(p: &dyn platform::Platform, args: &Args) -> i32 {
    let opts = &args.opts;
    let mut print = |e: Event| match e {
        Event::Start(t) => println!("{}: {}", t.tag(), t.label()),
        Event::Done(t, d) if !d.is_empty() => println!("{}: done, {d}", t.tag()),
        Event::Done(..) => {}
        Event::Stuck => {
            if opts.force_quit {
                println!("quit: {NAME} didn't quit. Forcing it to quit because --force-quit was set.");
            } else {
                eprintln!(
                    "quit: {NAME} is still open. Quit it and try again, or use --force-quit to force it to close."
                );
            }
        }
    };
    let force = opts.force_quit;
    let mut ask_force = move || force;

    if args.uninstall {
        let Some((_, app)) = flow::find_installed(p, opts.dest.as_deref()) else {
            eprintln!("uninstall: {NAME} is not installed here");
            return 1;
        };
        let plan = flow::uninstall_plan(p, &app, opts.remove_data);
        println!("uninstall: {NAME} at {}", app.display());
        for i in &plan.keep {
            println!("keep: {}", i.path.display());
        }
        return match flow::uninstall(p, &plan, &|| false, &mut ask_force, &mut print) {
            Ok(out) => {
                out.notes.iter().for_each(|n| println!("note: {n}"));
                println!("done: {NAME} is uninstalled");
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        };
    }

    let setup = match flow::prepare(p, opts) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    println!("{}", setup.title());
    for w in &setup.warnings {
        println!("note: {w}");
    }
    if let Some(no) = setup.refusal() {
        eprintln!("refused: {no}");
        return 3;
    }
    let where_ = match &setup.why_dir {
        Some(why) => format!("{} ({why})", setup.dir.path.display()),
        None => setup.dir.path.display().to_string(),
    };
    println!("into: {where_}");
    if setup.chosen_before() {
        println!("first-run: Keeping your previous installation choices.");
    }
    match flow::install(p, &setup, opts.choices, &|| false, &mut ask_force, &mut print) {
        Ok(out) => {
            out.notes.iter().for_each(|n| println!("note: {n}"));
            if opts.open {
                match p.open_app(&setup.dest) {
                    Ok(()) => println!("open: {NAME} is starting"),
                    Err(e) => println!("note: Couldn't open {NAME}. {e} Open it from the installation folder."),
                }
            }
            if opts.eject {
                match setup.disk_image.as_ref().map(|i| p.eject_after_exit(i)) {
                    Some(Ok(())) => println!(
                        "eject: The installer will try to eject the disk image and move it to the Trash after it exits."
                    ),
                    Some(Err(e)) => println!("note: Couldn't eject the disk image. {e} Eject it manually."),
                    None => println!("note: This installer wasn't opened from a disk image."),
                }
            }
            println!("done: {NAME} {} is in {}", setup.version, setup.dir.path.display());
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}
