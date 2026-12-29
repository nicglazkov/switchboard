use std::cell::RefCell;
use std::rc::Rc;

use gpui::{TestAppContext, WindowHandle};
use sb_core::far::Ask;
use sb_core::term::TermTicket;
use sb_core::term::ws::{Closed, FromHub};
use serde_json::{Value, json};

use super::*;
use crate::term::TEST_WS;

fn machines(all: Value) -> Vec<Machine> {
    let raw = serde_json::from_value(json!({"machines": all})).unwrap();
    sb_core::model::normalize(&raw, 1791782400.).machines
}

fn pc(name: &str, more: Value) -> Value {
    let label = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
    let mut m = json!({"name": name, "label": label, "online": true, "os": "mac", "sessions": [],
                       "features": ["codex", "sign_in_far"]});
    m.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    m
}

fn missing(agent: &str) -> Value {
    json!({"agent_setup": {agent: {"version": null, "action": "install", "command": "the installer"}}})
}

fn there(agent: &str, accounts: Value) -> Value {
    json!({"agent_setup": {agent: {"version": "1.2.3"}}, "accounts": accounts})
}

fn codex(id: &str, name: &str, signed: bool) -> Value {
    json!({"id": id, "name": name, "color": "#112233", "agent": "codex", "auth": "plan", "signed_in": signed})
}

fn far_of(agent: Agent) -> &'static Far {
    far::of(agent).unwrap()
}

#[gpui::test]
fn accounts_and_add_agree_on_install_and_sign_in(cx: &mut TestAppContext) {
    assert_eq!(TITLE, "Install & sign in");
    assert!(ABOUT.contains("Claude Code, Codex and other agents") && ABOUT.contains("sign in"));
    let app = cx.update(crate::state::init_for_test);
    app.update(cx, |a, _| {
        a.snap.machines = machines(json!([
            pc("studio", there("codex", json!([codex("work", "Work", true)]))),
            pc("tower", there("codex", json!([codex("work", "Work", false)]))),
            pc("laptop", missing("codex"))
        ]));
        let accounts = a.accounts();
        let work = accounts.iter().find(|row| row.id == "work").unwrap();
        let c = Agent::Codex;
        for m in &a.snap.machines {
            let add = has(m, far_of(c), None);
            let install = crate::accounts::missing(m, c);
            let on = work.machines.iter().find(|on| on.machine == m.name);
            if m.name == "laptop" {
                assert!(on.is_none());
                assert_eq!(install.unwrap().1.as_deref(), Some("the installer"));
                assert_eq!(add, Has::Install(Op::Install, "the installer".into()));
            } else {
                assert!(install.is_none());
                let signed = m.name == "studio";
                assert_eq!(on.unwrap().state, if signed { State::SignedIn } else { State::SignedOut });
                assert_eq!(add, if signed { Has::Ready } else { Has::SignedOut("Signed out") });
            }
        }
    });
}

#[test]
fn each_computer_says_what_it_needs() {
    let is = |m: Value, agent, told: Option<State>| has(&machines(json!([m]))[0], far_of(agent), told.as_ref());
    let c = Agent::Codex;
    assert_eq!(is(pc("studio", json!({"online": false})), c, None), Has::Away);
    assert_eq!(is(pc("studio", missing("codex")), c, None), Has::Install(Op::Install, "the installer".into()));
    assert_eq!(is(pc("studio", there("codex", json!([]))), c, None), Has::SignedOut("No account yet"));
    let (out, on) = (json!([codex("work", "Work", false)]), json!([codex("work", "Work", true)]));
    assert_eq!(is(pc("studio", there("codex", out)), c, None), Has::SignedOut("Signed out"));
    assert_eq!(is(pc("studio", there("codex", on)), c, None), Has::Ready);
    assert!(!is(pc("studio", json!({})), c, None).can(), "an older server");
    // Codex on Windows installs, and nobody signs in to it from here
    let win = |more: Value| {
        let mut m = pc("tower", more);
        m["os"] = json!("windows");
        machines(json!([m])).remove(0)
    };
    assert!(matches!(has(&win(missing("codex")), far_of(c), None), Has::Install(..)));
    let m = win(there("codex", json!([])));
    assert!(matches!(has(&m, far_of(c), None), Has::Cant(_)));
    let q = turns(&[(&m, None)], far_of(c), |_| true, &None);
    assert!(matches!(&q[..], [Turn { is: TurnIs::Cant(_), .. }]), "said, and no account added: {q:?}");
    // Claude Code's own account isn't in the list where it's the only one
    let (one, a) = (|| pc("studio", there("claude", json!([]))), Agent::Claude);
    assert_eq!(is(one(), a, Some(State::SignedIn)), Has::Ready);
    assert_eq!(is(one(), a, Some(State::SignedOut)), Has::SignedOut("Signed out"));
    assert_eq!(is(one(), a, None), Has::SignedOut("Sign-in not checked"));
    let mut old = one();
    old["features"] = json!([]);
    assert!(matches!(is(old, a, Some(State::SignedOut)), Has::Cant(_)), "an older helper would open a page there");
}

#[test]
fn reversing_sign_ins_moves_only_the_repair_for_that_account() {
    for signed in [true, false] {
        let accounts = |ok| there("codex", json!([codex("work", "Work", ok), codex("other", "Other", true)]));
        let mut all = machines(json!([pc("first", accounts(signed)), pc("second", accounts(!signed))]));
        for _ in 0..2 {
            let on: Vec<_> = all.iter().map(|m| (m, None)).collect();
            let queue = turns(&on, far_of(Agent::Codex), |_| false, &None);
            assert_eq!(queue.len(), 1);
            let repair = &queue[0];
            assert_eq!(repair.account.as_deref(), Some("work"));
            assert_eq!(repair.name, "Work");
            assert_eq!(repair.machine, if signed { "second" } else { "first" });
            assert_eq!(repair.label, if signed { "Second" } else { "First" });
            assert_eq!(repair.is, TurnIs::Next);
            all.reverse();
        }
    }
}

#[test]
fn the_queue_has_each_account_that_is_signed_out() {
    let all = machines(json!([
        pc("studio", there("codex", json!([codex("work", "Work", false), codex("home", "Personal", false)]))),
        pc("laptop", there("codex", json!([]))),
        pc("tower", there("codex", json!([codex("work", "Work", true)]))),
    ]));
    let on: Vec<_> = all.iter().map(|m| (m, None)).collect();
    let known = Some(("work".to_string(), "Work".to_string(), "#112233".to_string()));
    let got = turns(&on, far_of(Agent::Codex), |_| false, &known);
    let who: Vec<_> = got.iter().map(|t| (t.machine.as_str(), t.name.as_str(), t.add.is_some())).collect();
    assert_eq!(who, [("studio", "Work", false), ("studio", "Personal", false), ("laptop", "Work", true)]);
    // nobody has Codex anywhere yet
    let new = turns(&on[1..2], far_of(Agent::Codex), |_| true, &None);
    assert!(new.len() == 1 && new[0].account.is_none() && new[0].name == "Codex");
}

fn acp(agent: &str, state: &str, signed: Value) -> Value {
    json!({agent: {"state": state, "version": "2.6.7", "signed_in": signed,
                   "install": {"command": "the installer"}}})
}

#[test]
fn opencode_and_copilot_say_what_they_need() {
    let of = |v: Value| machines(json!([v])).remove(0);
    let is = |v: Value, agent| has(&of(v), far_of(agent), None);
    let (o, c) = (Agent::OpenCode, Agent::Copilot);
    assert_eq!(
        is(pc("studio", acp("opencode", "missing", json!(null))), o),
        Has::Install(Op::Install, "the installer".into())
    );
    let free = pc("studio", acp("opencode", "ok", json!(null)));
    assert_eq!(is(free.clone(), o), Has::SignedOut(FREE));
    assert_eq!(is(pc("studio", acp("copilot", "ok", json!(null))), c), Has::SignedOut("Sign-in not checked"));
    assert_eq!(is(pc("studio", acp("copilot", "signed_out", json!(false))), c), Has::SignedOut("Signed out"));
    for agent in [o, c] {
        let mut win = pc("tower", json!({}));
        win["os"] = json!("windows");
        let Has::Cant(why) = is(win, agent) else { panic!("nothing to press on Windows") };
        assert!(why.ends_with("chats don't run on Windows yet."), "{why}");
    }
    // OpenCode just installed asks nobody to sign in; picked by hand, it does
    let m = of(free);
    assert!(turns(&[(&m, None)], far_of(o), |_| true, &None).is_empty());
    let q = turns(&[(&m, None)], far_of(o), |_| false, &None);
    assert_eq!(q[0].account, Some(state::setup_account(o)));
    // their rows in Accounts
    assert_eq!(stands(&m, o), Some((FREE.into(), Some("Add a provider"))));
    assert_eq!(stands(&m, c), None, "it isn't there");
    let row = |state: &str, online: bool| {
        let mut v = pc("laptop", acp("opencode", state, json!(null)));
        v["online"] = json!(online);
        stands(&of(v), o).map(|r| r.0)
    };
    assert_eq!((row("missing", true), row("missing", false)), (None, None));
    assert_eq!((row("unknown", true), row("unknown", false)), (None, None), "it would be installed");
    assert_eq!(row("ok", false).as_deref(), Some("Offline"));
}

#[test]
fn the_button_and_the_line_say_what_happens_on_each_computer() {
    assert_eq!(super::draw::install_action("Install on Work".into(), true, false), "Update on Work");
    assert_eq!(
        super::draw::install_action("Install on 2 computers".into(), true, true),
        "Install or update on 2 computers"
    );
    let (s, l, t) = ("Studio", "Laptop", "Tower");
    let free = |install: &[&str], sign: &[&str]| draw::go_word(install, sign, true);
    let word = |install: &[&str], sign: &[&str]| draw::go_word(install, sign, false);
    // one computer
    assert_eq!(free(&[], &[]), "Install");
    assert_eq!(free(&[l], &[]), "Install on Laptop");
    assert_eq!(free(&[], &[s]), "Add a provider on Studio");
    assert_eq!(word(&[l], &[l]), "Install and sign in on Laptop");
    assert_eq!(word(&[], &[s]), "Sign in on Studio");
    // two
    assert_eq!(free(&[l], &[s]), "Install on Laptop, add a provider on Studio");
    assert_eq!(free(&[l, s], &[]), "Install on 2 computers");
    assert_eq!(word(&[t], &[s]), "Install on Tower, sign in on Studio", "Codex on Windows");
    assert_eq!(word(&[l], &[s, l]), "Install on 1 computer, sign in on 2 computers");
    // many
    assert_eq!(free(&[l, t], &[s]), "Install on 2 computers, add a provider on 1 computer");
    assert_eq!(free(&[], &[s, l, t]), "Add a provider on 3 computers");
    assert_eq!(word(&[s, l, t], &[s, l, t]), "Install and sign in on 3 computers");
    // a long name is cut, and what is done stays readable
    let long = "The old Studio computer in the back room";
    assert_eq!(free(&[long], &[s]), "Install on The old Studio comp\u{2026}, add a provider on Studio");
    assert!(free(&[long], &[long]).chars().count() < 75);
    let line = draw::provider_line(&["Studio"], true);
    assert!(line.starts_with("Studio has it already. After the install, its own sign-in opens here"), "{line}");
    assert!(draw::provider_line(&["Studio"], false).starts_with("To add a provider on Studio"));
}

#[gpui::test]
fn the_button_goes_by_the_computers_that_are_ticked(cx: &mut TestAppContext) {
    let mut tower = pc("tower", missing("codex"));
    tower["os"] = json!("windows");
    let all = json!([pc("studio", there("codex", json!([]))), pc("laptop", missing("codex")), tower]);
    let app = cx.update(state::init_for_test);
    app.update(cx, |s, _| s.snap.machines = machines(all));
    let w = cx.add_window(|window, cx| AgentsView::new(Some(Agent::Codex), None, window, cx));
    let mut word = |on: &[&str]| {
        w.update(cx, |v, _, cx| {
            v.ticks = on.iter().map(|m| m.to_string()).collect();
            v.go_text(&v.chosen(cx), cx)
        })
        .unwrap()
    };
    assert_eq!(word(&["laptop"]), "Install and sign in on Laptop");
    assert_eq!(
        word(&["studio", "tower"]),
        "Install on Tower, sign in on Studio",
        "nobody signs in on Windows from here"
    );
    assert_eq!(word(&["studio", "laptop", "tower"]), "Install on 2 computers, sign in on 2 computers");
}

fn codex_default(name: &str, more: Value) -> Value {
    let mut m = pc(name, more);
    m["features"] = json!(["codex", "sign_in_far", "codex_default"]);
    m
}

#[test]
fn the_first_codex_account_is_the_normal_folder_where_the_helper_knows_it() {
    let all = machines(json!([
        codex_default("studio", there("codex", json!([]))),
        pc("laptop", there("codex", json!([]))),
        codex_default("tower", there("codex", json!([codex("work", "Work", false)]))),
    ]));
    let on: Vec<_> = all.iter().map(|m| (m, None)).collect();
    let known = Some(("work".to_string(), "Work".to_string(), "#112233".to_string()));
    let got = turns(&on, far_of(Agent::Codex), |_| false, &known);
    let who: Vec<_> = got.iter().map(|t| (t.account.as_deref().unwrap(), t.name.as_str(), t.add.is_some())).collect();
    assert_eq!(who, [("codex-default", "Default", true), ("work", "Work", true), ("work", "Work", false)]);
}

#[gpui::test]
fn the_default_codex_is_never_added_to_an_older_helper(cx: &mut TestAppContext) {
    let studio = codex_default("studio", there("codex", json!([codex(CODEX_DEFAULT, "Default", true)])));
    let (app, _w) = start(cx, Agent::Codex, json!([studio, pc("laptop", there("codex", json!([])))]));
    let body = app.read_with(cx, |s, _| s.test_setup.last().unwrap().clone());
    assert_eq!((&body["op"], &body["machine"], &body["name"]), (&json!("add"), &json!("laptop"), &json!("Codex")));
    assert!(body.get("id").is_none(), "{body}");
}

#[gpui::test]
fn the_default_codex_is_added_by_its_id(cx: &mut TestAppContext) {
    let (app, _w) = start(cx, Agent::Codex, json!([codex_default("studio", there("codex", json!([])))]));
    let body = app.read_with(cx, |s, _| s.test_setup.last().unwrap().clone());
    assert_eq!((&body["op"], &body["id"], &body["name"]), (&json!("add"), &json!("codex-default"), &json!("Default")));
}

/// The window on OpenCode, with its chats on, off, or not known to the server.
fn on_opencode(chats: Option<bool>, cx: &mut TestAppContext) -> (Entity<AppState>, WindowHandle<AgentsView>) {
    let app = cx.update(state::init_for_test);
    app.update(cx, |s, _| {
        s.snap.machines = machines(json!([pc("studio", acp("opencode", "ok", json!(null)))]));
        s.prefs = serde_json::from_value(json!({"opencode": chats})).ok();
    });
    let w = cx.add_window(|window, cx| AgentsView::new(Some(Agent::OpenCode), None, window, cx));
    (app, w)
}

#[gpui::test]
fn opencode_is_signed_in_to_in_its_own_terminal(cx: &mut TestAppContext) {
    let (app, w) = on_opencode(Some(true), cx);
    w.update(cx, |v, _, cx| {
        assert_eq!(v.ticks.len(), 1, "the only computer is ticked");
        v.go(cx)
    })
    .unwrap();
    assert_eq!(asked(&app, cx), [("login".to_string(), "studio".to_string())]);
    ticket(&app, "studio", &state::setup_account(Agent::OpenCode), Some(1), cx);
    let tab = live(&w, cx).unwrap();
    says(&tab, "Select provider\r\nhttps://example.org/login\r\n", None, cx);
    w.read_with(cx, |v, _| assert!(v.term && v.own().is_some() && v.live.seen == Some(Seen::Wait))).unwrap();
    says(&tab, "Done\r\n", Some(0), cx);
    w.read_with(cx, |v, _| assert!(v.step == Step::Done && v.queue[0].is == TurnIs::Done)).unwrap();
}

#[gpui::test]
fn its_terminal_has_the_keyboard_and_can_be_read_after_it_failed(cx: &mut TestAppContext) {
    let (app, w) = on_opencode(Some(true), cx);
    // the person works in another window meanwhile, which stays in front
    let other = cx.add_window(|window, cx| AgentsView::new(None, None, window, cx));
    other.update(cx, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    w.update(cx, |v, _, cx| v.go(cx)).unwrap();
    ticket(&app, "studio", &state::setup_account(Agent::OpenCode), Some(1), cx);
    let tab = live(&w, cx).unwrap();
    w.update(cx, |v, window, cx| {
        assert!(tab.read(cx).focus.is_focused(window));
        assert!(!v.may_hide(), "it's all there is to see");
    })
    .unwrap();
    assert_eq!(cx.update(|cx| cx.active_window().map(|a| a.window_id())), Some(other.window_id()));
    says(&tab, "Error: no such provider\r\n", Some(1), cx);
    w.read_with(cx, |v, _| assert!(v.failed() && !v.term && v.live.tab.is_some() && v.may_hide())).unwrap();
}

#[gpui::test]
fn an_agent_that_is_turned_off_starts_nothing(cx: &mut TestAppContext) {
    let (app, w) = on_opencode(Some(false), cx);
    w.update(cx, |v, _, cx| {
        assert!(v.off(v.app.read(cx)) && v.chosen(cx).is_empty());
        assert!(v.agents(cx).iter().any(|f| f.agent == Agent::OpenCode), "it's still offered");
    })
    .unwrap();
    // turned on in Settings meanwhile
    app.update(cx, |s, _| s.prefs = serde_json::from_value(json!({"opencode": true})).ok());
    w.read_with(cx, |v, cx| assert_eq!(v.chosen(cx).len(), 1)).unwrap();
    // a server from before it
    app.update(cx, |s, _| s.prefs = serde_json::from_value(json!({})).ok());
    w.read_with(cx, |v, cx| assert!(v.agents(cx).iter().all(|f| !f.agent.is_acp()))).unwrap();
}

#[gpui::test]
fn asked_for_again_it_shows_the_other_agent_unless_one_is_under_way(cx: &mut TestAppContext) {
    let (_, w) = on_opencode(Some(true), cx);
    let show = |agent, cx: &mut TestAppContext| {
        w.update(cx, |v, _, cx| {
            v.show(Some(agent), Some("studio".into()), cx);
            (v.step, v.far.agent)
        })
        .unwrap()
    };
    assert_eq!(show(Agent::Codex, cx), (Step::Pick, Agent::Codex));
    assert_eq!(show(Agent::OpenCode, cx), (Step::Pick, Agent::OpenCode));
    w.update(cx, |v, _, cx| v.go(cx)).unwrap();
    assert_eq!(show(Agent::Codex, cx), (Step::Sign, Agent::OpenCode));
}

#[gpui::test]
fn changing_home_drops_the_previous_install_targets(cx: &mut TestAppContext) {
    let app = cx.update(state::init_for_test);
    app.update(cx, |s, _| s.snap.machines = machines(json!([pc("studio", missing("codex"))])));
    let w = cx.add_window(|win, cx| AgentsView::new(Some(Agent::Codex), Some("studio".into()), win, cx));
    w.read_with(cx, |v, cx| assert_eq!(v.chosen(cx).len(), 1)).unwrap();
    app.update(cx, |s, cx| {
        s.prefs_epoch += 1;
        cx.notify();
    });
    cx.run_until_parked();
    w.read_with(cx, |v, cx| assert!(v.step == Step::Pick && v.chosen(cx).is_empty())).unwrap();
}

#[gpui::test]
fn reopening_for_one_computer_drops_the_previous_install_targets(cx: &mut TestAppContext) {
    let app = cx.update(state::init_for_test);
    app.update(cx, |s, _| {
        s.snap.machines = machines(json!([pc("studio", missing("codex")), pc("laptop", missing("codex"))]))
    });
    let w = cx.add_window(|win, cx| AgentsView::new(Some(Agent::Codex), Some("studio".into()), win, cx));
    w.update(cx, |v, _, cx| {
        v.show(Some(Agent::Codex), Some("laptop".into()), cx);
        assert_eq!(v.ticks, BTreeSet::from(["laptop".to_string()]));
        assert_eq!(v.chosen(cx).len(), 1);
    })
    .unwrap();
}

#[gpui::test]
fn setup_only_suggests_picking_computers_when_one_can_be_picked(cx: &mut TestAppContext) {
    let app = cx.update(state::init_for_test);
    let w = cx.add_window(|win, cx| AgentsView::new(Some(Agent::Codex), None, win, cx));
    for (rows, words) in [
        (json!([]), "Connect a computer"),
        (json!([pc("studio", json!({"online":false}))]), "online"),
        (json!([pc("studio", missing("codex"))]), "Choose"),
        (json!([pc("studio", there("codex", json!([codex("work", "Work", true)])))]), "new chat"),
        (json!([pc("studio", json!({}))]), "status"),
    ] {
        app.update(cx, |s, _| s.snap.machines = machines(rows));
        w.read_with(cx, |v, cx| assert!(v.pick_help(v.app.read(cx)).contains(words), "{words}")).unwrap();
    }
}

const CODEX: &str = "Follow these steps:\r\n\r\n1. Open this link in your browser and sign in to your account\r\n   \
                     https://auth.openai.com/codex/device\r\n\r\n2. Enter this one-time code (expires in 15 minutes)\
                     \r\n   ABCD-12345\r\n";

fn start(cx: &mut TestAppContext, agent: Agent, all: Value) -> (Entity<AppState>, WindowHandle<AgentsView>) {
    let app = cx.update(state::init_for_test);
    app.update(cx, |s, _| s.snap.machines = machines(all));
    let w = cx.add_window(|window, cx| AgentsView::new(Some(agent), None, window, cx));
    w.update(cx, |v, _, cx| {
        v.ticks = v.app.read(cx).snap.machines.iter().map(|m| m.name.clone()).collect();
        v.go(cx)
    })
    .unwrap();
    (app, w)
}

/// What was asked of the computers so far.
fn asked(app: &Entity<AppState>, cx: &mut TestAppContext) -> Vec<(String, String)> {
    let word = |b: &Value, k: &str| b[k].as_str().unwrap_or("").to_string();
    app.read_with(cx, |s, _| s.test_setup.iter().map(|b| (word(b, "op"), word(b, "machine"))).collect())
}

fn ticket(app: &Entity<AppState>, machine: &str, account: &str, attempt: Option<u64>, cx: &mut TestAppContext) {
    app.update(cx, |s, cx| {
        let attempt = attempt.unwrap_or_else(|| s.sign_in_of(machine, account).unwrap().attempt);
        let ws = TEST_WS.into();
        let ticket = TermTicket { ws, bg: None, title: None, machine: machine.into(), label: None };
        let (title, account) = (String::new(), account.to_string());
        cx.emit(AppEvent::OpenLogin { ticket, title, account, attempt, far: true });
    })
}

fn says(tab: &Entity<TermTab>, text: &str, exit: Option<i64>, cx: &mut TestAppContext) {
    tab.update(cx, |t, cx| {
        let mut last = vec![FromHub::Status("open".into()), FromHub::Data(text.as_bytes().to_vec())];
        if exit.is_some() {
            last.push(FromHub::Exit { code: exit, note: None });
            last.push(FromHub::Closed(Closed::Normal));
        }
        t.hear(last, cx);
        cx.notify(); // (what a frame would do: output shares one)
    })
}

fn live(w: &WindowHandle<AgentsView>, cx: &mut TestAppContext) -> Option<Entity<TermTab>> {
    w.read_with(cx, |v, _| v.live.tab.as_ref().map(|t| t.0.clone())).unwrap()
}

fn ask(w: &WindowHandle<AgentsView>, cx: &mut TestAppContext) -> Option<Ask> {
    w.read_with(cx, |v, _| if let Some(Seen::Ask(a)) = &v.live.seen { Some(a.clone()) } else { None }).unwrap()
}

#[gpui::test]
fn codex_goes_on_a_mac_and_is_signed_in_from_here(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, json!([pc("laptop", missing("codex"))]));
    assert_eq!(asked(&app, cx), [("install".to_string(), "laptop".to_string())]);
    ticket(&app, "laptop", &state::setup_account(Agent::Codex), Some(2), cx);
    let tab = w.read_with(cx, |v, _| v.runs["laptop"].tab.as_ref().unwrap().0.clone()).unwrap();
    says(&tab, "installed\r\n", Some(0), cx);
    // on to the sign-in by itself: Codex gets its first account there, then its own device sign-in runs
    assert_eq!(asked(&app, cx).last().unwrap(), &("add".to_string(), "laptop".to_string()));
    let row = serde_json::from_value(codex("codex", "Codex", false)).unwrap();
    w.update(cx, |v, _, cx| v.added(0, "laptop", Ok(Some(row)), cx)).unwrap();
    let body = app.read_with(cx, |s, _| s.test_setup.last().unwrap().clone());
    assert_eq!((&body["op"], &body["account"], &body["method"]), (&json!("login"), &json!("codex"), &json!("device")));
    ticket(&app, "laptop", "codex", None, cx);
    let tab = live(&w, cx).unwrap();
    says(&tab, CODEX, None, cx);
    assert!(ask(&w, cx).is_some_and(|a| a.code.as_deref() == Some("ABCD-12345")));
    app.update(cx, |s, cx| {
        s.sign_ins.last_mut().unwrap().state = SignInState::Done;
        cx.notify()
    });
    w.read_with(cx, |v, _| {
        assert!(v.step == Step::Done && v.queue[0].is == TurnIs::Done);
        assert!(v.live.seen.is_none() && v.live.tab.is_none(), "the code is gone");
    })
    .unwrap();
}

fn two(signed: bool) -> Value {
    let a = || there("codex", json!([codex("work", "Work", signed)]));
    json!([pc("studio", a()), pc("laptop", a())])
}

#[gpui::test]
fn skip_ends_one_and_starts_the_next_and_cancel_starts_none(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, two(false));
    ticket(&app, "studio", "work", None, cx);
    let tab = live(&w, cx).unwrap();
    says(&tab, CODEX, None, cx);
    w.update(cx, |v, window, cx| v.skip(window, cx)).unwrap();
    assert!(!app.read_with(cx, |s, _| s.sign_in_waiting("studio", "work")), "it ended over there");
    assert_eq!(asked(&app, cx).last().unwrap().1, "laptop");
    assert!(ask(&w, cx).is_none());
    // Cancel before its terminal is here: the late ticket is never used
    w.update(cx, |v, window, cx| v.cancel(window, cx)).unwrap();
    ticket(&app, "laptop", "work", None, cx);
    assert!(live(&w, cx).is_none());
    let is = w.read_with(cx, |v, _| (v.step, v.queue.iter().map(|t| t.is.clone()).collect::<Vec<_>>())).unwrap();
    assert_eq!(is, (Step::Done, vec![TurnIs::Skipped, TurnIs::Skipped]));
}

#[gpui::test]
fn closing_the_window_ends_what_runs(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, two(false));
    ticket(&app, "studio", "work", None, cx);
    assert!(live(&w, cx).is_some());
    w.update(cx, |_, window, _| window.remove_window()).unwrap();
    cx.update(|_| {});
    assert!(!app.read_with(cx, |s, _| s.sign_in_waiting("studio", "work")));
}

#[gpui::test]
fn a_link_it_does_not_know_shows_the_terminal(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, two(false));
    ticket(&app, "studio", "work", None, cx);
    let tab = live(&w, cx).unwrap();
    says(&tab, &CODEX.replace("auth.openai.com", "auth.openai.com.example.org"), None, cx);
    w.read_with(cx, |v, _| assert!(v.term && v.live.seen == Some(Seen::Strange))).ok().unwrap();
}

#[gpui::test]
fn a_refused_device_code_says_what_to_turn_on(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, two(false));
    ticket(&app, "studio", "work", None, cx);
    let tab = live(&w, cx).unwrap();
    let no = "Error logging in with device code: device code login is not enabled for this Codex server.\r\n";
    says(&tab, no, Some(1), cx);
    let is = w.read_with(cx, |v, _| v.queue[0].is.clone()).unwrap();
    let failed = TurnIs::Failed(
        "ChatGPT refused the device code. Enable device codes in ChatGPT's security settings and try again.".into(),
    );
    assert_eq!(is, failed);
    // Finish later: it didn't work, nobody skipped it
    w.update(cx, |v, window, cx| v.cancel(window, cx)).unwrap();
    let is = w.read_with(cx, |v, _| (v.step, v.queue[0].is.clone())).unwrap();
    assert_eq!(is, (Step::Done, failed));
}

#[gpui::test]
fn one_installer_that_fails_leaves_the_others_alone(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, json!([pc("studio", missing("codex")), pc("laptop", missing("codex"))]));
    assert_eq!(asked(&app, cx).len(), 2, "both at once");
    let setup = state::setup_account(Agent::Codex);
    for m in ["studio", "laptop"] {
        ticket(&app, m, &setup, Some(2), cx);
    }
    let tab =
        |m: &str, cx: &mut TestAppContext| w.read_with(cx, |v, _| v.runs[m].tab.as_ref().unwrap().0.clone()).unwrap();
    let (a, b) = (tab("studio", cx), tab("laptop", cx));
    says(&a, "curl: (28)\r\n", Some(1), cx);
    let is = |m: &str, cx: &mut TestAppContext| w.read_with(cx, |v, _| (v.step, v.runs[m].is.clone())).unwrap();
    assert!(matches!(is("studio", cx), (Step::Install, Going::Failed(_))) && is("laptop", cx).1 == Going::Runs);
    // (more than a tab parses in one go)
    says(&b, &"ok\r\n".repeat(200_000), Some(0), cx);
    assert_eq!(is("laptop", cx), (Step::Install, Going::Done), "it waits for the person");
}

#[gpui::test]
fn a_pasted_code_goes_to_that_computer_once(cx: &mut TestAppContext) {
    let all = json!([pc("studio", there("claude", json!([{"id": "work", "name": "Work", "signed_in": false}])))]);
    let (app, w) = start(cx, Agent::Claude, all);
    ticket(&app, "studio", "default", None, cx);
    let tab = live(&w, cx).unwrap();
    let asks = "Paste code here if prompted > ";
    says(&tab, &format!("visit: https://claude.ai/oauth/authorize?x=1\r\n{asks}"), None, cx);
    assert_eq!(ask(&w, cx).unwrap().asked, 1);
    let paste = |text: &str, cx: &mut TestAppContext| {
        w.update(cx, |v, window, cx| {
            v.code.update(cx, |c, cx| c.set_value(text.to_string(), window, cx));
            v.send_code(window, cx);
            (v.live.sent, v.odd, v.code.read(cx).value().to_string())
        })
        .unwrap()
    };
    assert_eq!(paste("two words", cx), (0, true, "two words".into()));
    assert_eq!(paste(" abc#def ", cx), (1, false, String::new()));
    says(&tab, &format!("\r\nThat doesn't look right.\r\n{asks}"), None, cx);
    assert_eq!(paste("abc#xyz", cx).0, 2, "it asked again");
}

/// The sign-ins that open from now on: which try, and whether for this window.
fn opened(app: &Entity<AppState>, cx: &mut TestAppContext) -> Rc<RefCell<Vec<(u64, bool)>>> {
    let got = Rc::new(RefCell::new(vec![]));
    let to = got.clone();
    let hear = move |_, ev: &AppEvent, _: &mut gpui::App| {
        if let AppEvent::OpenLogin { attempt, far, .. } = ev {
            to.borrow_mut().push((*attempt, *far));
        }
    };
    cx.update(|cx| cx.subscribe(app, hear).detach());
    got
}

fn here(body: &Value) -> TermTicket {
    let machine = body["machine"].as_str().unwrap().to_string();
    TermTicket { ws: TEST_WS.into(), bg: None, title: None, machine, label: None }
}

/// Codex signed out on one computer, its first try skipped while it was still on its way.
fn skipped(cx: &mut TestAppContext) -> (Entity<AppState>, WindowHandle<AgentsView>) {
    let app = cx.update(state::init_for_test);
    app.update(cx, |s, _| {
        s.snap.machines = machines(json!([pc("studio", there("codex", json!([codex("work", "Work", false)])))]));
        s.test_ticket = Some(here);
    });
    let w = cx.add_window(|window, cx| AgentsView::new(Some(Agent::Codex), Some("studio".into()), window, cx));
    w.update(cx, |v, window, cx| {
        v.go(cx);
        v.skip(window, cx)
    })
    .unwrap();
    (app, w)
}

#[gpui::test(iterations = 10)]
fn a_second_try_opens_here_while_the_first_is_on_its_way(cx: &mut TestAppContext) {
    let (app, w) = skipped(cx);
    let got = opened(&app, cx);
    w.update(cx, |v, window, cx| v.sign_again(0, window, cx)).unwrap();
    cx.run_until_parked();
    got.borrow_mut().sort();
    assert_eq!(*got.borrow(), [(1, true), (2, true)]);
    assert!(live(&w, cx).is_some_and(|t| t.read_with(cx, |t, _| t.is_try(2))));
}

#[gpui::test(iterations = 10)]
fn an_ordinary_sign_in_keeps_its_own_tab(cx: &mut TestAppContext) {
    let (app, w) = skipped(cx);
    let got = opened(&app, cx);
    app.update(cx, |s, cx| {
        let a = s.accounts().into_iter().find(|a| a.id == "work").unwrap();
        s.start_sign_in("studio".into(), &a, None, cx)
    });
    cx.run_until_parked();
    got.borrow_mut().sort();
    assert_eq!(*got.borrow(), [(1, true), (2, false)]);
    assert!(live(&w, cx).is_none());
}

#[gpui::test]
fn enter_in_an_ended_terminal_starts_nothing(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, two(false));
    ticket(&app, "studio", "work", None, cx);
    let tab = live(&w, cx).unwrap();
    says(&tab, "no\r\n", Some(1), cx);
    let before = asked(&app, cx).len();
    tab.update(cx, |t, cx| t.press_enter(cx));
    assert_eq!(asked(&app, cx).len(), before);
}

#[gpui::test]
fn a_skipped_first_account_is_added_once(cx: &mut TestAppContext) {
    let (app, w) = start(cx, Agent::Codex, json!([pc("laptop", there("codex", json!([])))]));
    w.update(cx, |v, window, cx| {
        v.skip(window, cx);
        v.sign_again(0, window, cx)
    })
    .unwrap();
    assert_eq!(asked(&app, cx).iter().filter(|a| a.0 == "add").count(), 1);
    let row = serde_json::from_value(codex("codex", "Codex", false)).unwrap();
    w.update(cx, |v, _, cx| v.added(0, "laptop", Ok(Some(row)), cx)).unwrap();
    assert_eq!(asked(&app, cx).last().unwrap().0, "login");
}

#[gpui::test]
fn the_own_codex_is_only_named_where_it_is_known(cx: &mut TestAppContext) {
    let own = there("codex", json!([codex("codex-default", "Default", true)]));
    let new = |mut m: Value| {
        m["features"] = json!(["codex", "sign_in_far", "codex_default"]);
        m
    };
    let add = |all: Value, cx: &mut TestAppContext| {
        let (app, _) = start(cx, Agent::Codex, all);
        let b = app.read_with(cx, |s, _| s.test_setup.last().unwrap().clone());
        assert_eq!((&b["op"], &b["machine"]), (&json!("add"), &json!("laptop")));
        (b["id"].as_str().map(str::to_string), b["name"].as_str().unwrap().to_string())
    };
    let none = || pc("laptop", there("codex", json!([])));
    assert_eq!(add(json!([new(pc("studio", own.clone())), none()]), cx), (None, "Codex".into()), "an older helper");
    let known = (Some("codex-default".to_string()), "Default".to_string());
    assert_eq!(add(json!([new(pc("studio", own)), new(none())]), cx), known);
}
