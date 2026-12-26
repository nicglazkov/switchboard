//! Reads the screens that `native/scripts/text-box-try.py` saved, and prints for each whether the app takes it for the
//! agent's text box, beside what it is. Exits 1 on any difference or missing
//! screen.
//!
//!     cargo run -p sb-core --example text_box -- <folder>

use sb_core::term::textbox::has_box;

const AGENTS: [&str; 2] = ["claude", "codex"];
const SIZES: [&str; 2] = ["wide", "narrow"];
/// The states, and whether text may go in.
const STATES: [(&str, bool); 8] = [
    ("trust", false),
    ("empty", true),
    ("typed", true),
    ("pasted", true),
    ("shell", false),
    ("menu", false),
    ("working", true),
    ("permission", false),
];

fn main() {
    let Some(dir) = std::env::args().nth(1).map(std::path::PathBuf::from) else {
        eprintln!("usage: text_box <folder>");
        std::process::exit(2);
    };
    let mut wrong = 0;
    println!("{:<8}{:<12}{:<8}{:<10}{:<10}result", "agent", "state", "size", "expected", "found");
    for agent in AGENTS {
        for (state, want) in STATES {
            for size in SIZES {
                let word = |b: bool| if b { "text box" } else { "none" };
                let file = dir.join(format!("{agent}-{state}-{size}.txt"));
                let (found, result) = match std::fs::read_to_string(&file) {
                    Ok(s) => {
                        let found = has_box(&s.lines().map(str::to_string).collect::<Vec<_>>(), agent == "codex");
                        wrong += usize::from(found != want);
                        (word(found), if found == want { "ok" } else { "WRONG" })
                    }
                    Err(_) => {
                        // (not every agent asks whether the folder is trusted)
                        wrong += usize::from(state != "trust");
                        ("-", "no screen")
                    }
                };
                println!("{agent:<8}{state:<12}{size:<8}{:<10}{found:<10}{result}", word(want));
            }
        }
    }
    if wrong > 0 {
        std::process::exit(1);
    }
}
