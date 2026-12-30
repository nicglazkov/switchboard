//! The empty board when there is no server to show.
//!
//! First run (nothing saved): "Searching for local servers" while the Bonjour search runs (sb_core::discover), each
//! server listed as it answers. Exactly one: the app connects to it by itself. Several: the user picks. None: "No
//! Switchboard server on this network", with "Run the server on this computer" (the guided setup, serversetup.rs)
//! and "Type an address". What to show is decided in sb_core::firstrun, which has the tests.
//!
//! A saved address that does not answer: the address field as before, and Search again.
//!
//! With a node on this computer that can join a home with a code (sb_core::keys), the first run asks for the code
//! instead: "Join your home computer", with the address flow under Advanced as "Connect by address". A packaged desktop can install
//! its own helper on Connect, before sending the invitation through the same control API.
//!
//! All but the saved address's card are the strip under setup's picture (setupscene.rs).

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    Window, div, prelude::*, px, relative,
};
use sb_core::firstrun::{Found, SEARCH_FOR, Show};
use sb_core::keys::{self, JoinStep, Keys, Tone};

use crate::setupscene::{Held, Strip, Who, named, side_btn};
use crate::theme::{NUM, Theme};
use crate::ui;
use crate::view::{BoardView, Ctx};

/// The setup guide: the Install section of the project's README.
fn guide() -> String {
    ui::install_guide()
}

/// What the search reports.
pub(crate) enum Heard {
    Found(sb_core::discover::Announced),
    Here(String, Vec<String>),
    Done(Option<String>),
}

/// Looks for servers and reports each one as it answers, then `Done`. It is given the app's name for the servers.
pub(crate) type Finder = fn(String) -> std::io::Result<smol::channel::Receiver<Heard>>;

/// The network search. In tests nobody is asked and nobody answers: a test puts its own in `BoardView::finder`.
pub(crate) fn finder() -> Finder {
    if cfg!(test) { |_| Ok(smol::channel::unbounded().1) } else { search_network }
}

/// Bonjour on the network, and this computer's own port, at once, on threads of their own.
fn search_network(ua: String) -> std::io::Result<smol::channel::Receiver<Heard>> {
    let (tx, rx) = smol::channel::unbounded::<Heard>();
    std::thread::Builder::new().name("sb-find".into()).spawn(move || {
        let here_tx = tx.clone();
        let here = std::thread::spawn(move || {
            let url = format!("http://127.0.0.1:{}", sb_core::ports::here()[0]);
            if let Some(s) = sb_core::net::summary_at(&url, &ua) {
                let addrs = s.addresses.map(|a| a.list.into_iter().map(|x| x.url).collect()).unwrap_or_default();
                let _ = here_tx.send_blocking(Heard::Here(url, addrs));
            }
        });
        let res = sb_core::discover::browse_each(SEARCH_FOR, |a| {
            let _ = tx.send_blocking(Heard::Found(a));
        });
        let _ = here.join();
        let _ = tx.send_blocking(Heard::Done(res.err().map(|e| sb_core::firstrun::search_error(&e))));
    })?;
    Ok(rx)
}

/// The width of the empty board's column.
const COL: f32 = 600.;
/// The Join button's width: the widest of "Join", "Joining" and "Paired" with its mark.
const JOIN_BTN: f32 = 118.;
/// "Paired with studio1. Opening the board." stays this long when the home computer does not answer after all;
/// then the usual "Can't reach Switchboard" takes over, with what the node says is wrong.
const JOINED_SHOWS: Duration = Duration::from_secs(8);

fn bundled_join(first: bool, keys: &Keys) -> bool {
    first && cfg!(any(target_os = "macos", windows_kit)) && keys.node.is_none() && keys.server.is_none()
}

// Start the packaged helper only after Connect. No pairing material goes into a command line or installer.
fn prepare_join(node: &dyn keys::NodeControl) -> Result<(), keys::NodeError> {
    use sb_core::{hostsetup::Kit, keys::NodeError, quiet};
    match node.status() {
        Ok(_) => return Ok(()),
        Err(NodeError::Absent) => {}
        Err(e) => return Err(e),
    }
    let missing = || NodeError::Bad("Reinstall the desktop app to get the connection helper.".into());
    let kit = Kit::find().ok_or_else(missing)?;
    let (mut agent, program) = if cfg!(windows) {
        let mut cmd = quiet::command("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(kit.root.join("scripts/install/install-agent.ps1"))
            .arg("-Bundled");
        (cmd, "switchboard-node.exe")
    } else {
        let mut cmd = quiet::command("/bin/bash");
        cmd.arg(kit.root.join("scripts/install/install-agent.sh")).arg("--bundled");
        (cmd, "switchboard-node-mac")
    };
    let program = kit.root.join("native/dist").join(program);
    if !program.is_file() {
        return Err(missing());
    }
    if !agent.output().is_ok_and(|o| o.status.success()) {
        return Err(NodeError::Bad("Couldn't install the chat helper. Reinstall Switchboard and try again.".into()));
    }
    if !quiet::command(program).arg("prepare-join").output().is_ok_and(|o| o.status.success()) {
        return Err(NodeError::Bad("Couldn't start the link at sign-in. Restart this computer and try again.".into()));
    }
    for _ in 0..40 {
        std::thread::sleep(keys::HOME_HERE_PAUSE);
        if node.status().is_ok() {
            return Ok(());
        }
    }
    Err(NodeError::Absent)
}

pub fn show_join(first: bool, keys: &Keys, asked: bool, step: &JoinStep) -> bool {
    if matches!(step, JoinStep::Joining | JoinStep::Joined(_)) {
        return true;
    }
    bundled_join(first, keys) || (keys.offer_join() && (first || asked))
}

/// How many characters of the code are in the field: that many buoys are lit. A pasted link has the whole code, and
/// something that can't be a code has none.
fn code_count(field: &str) -> u8 {
    if keys::read_input(field).is_ok() {
        return keys::CODE_LEN as u8;
    }
    let typed: Vec<char> =
        field.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    let good = typed.len() <= keys::CODE_LEN && typed.iter().all(|c| keys::CODE_ALPHABET.contains(*c));
    if good { typed.len() as u8 } else { 0 }
}

/// Whether the code field takes the keyboard on this frame: when the join screen has just come up (`was`: it
/// showed on the last frame), so the code can be typed without a click first. Not while a join runs or has worked.
pub fn focus_join(showing: bool, was: bool, step: &JoinStep) -> bool {
    showing && !was && !matches!(step, JoinStep::Joining | JoinStep::Joined(_))
}

impl BoardView {
    /// Whether the empty board shows the join screen now (lanes.rs `board_area` chooses it the same way).
    pub fn join_showing(&self, app: &crate::state::AppState) -> bool {
        if !app.snap.machines.is_empty() {
            return false;
        }
        let first = self.find_shot || app.core.needs_server();
        let wanted = self.join_shot || show_join(first, &app.keys, self.join_view, self.join.step());
        wanted && (first || !app.live || app.error.is_some())
    }

    /// The empty board. `first`: nothing is saved, so it searches; otherwise the saved address did not answer and
    /// `error` says so.
    pub fn server_screen(&self, c: &Ctx, first: bool, error: &str) -> AnyElement {
        if self.join_wanted(c, first) {
            return self.join_screen(c, first);
        }
        if first || self.find_view {
            return self.find_screen(c, first);
        }
        let t = c.t;
        // What this computer's node says about its way home, when something is wrong with it (macOS keeping it off
        // the local network, most of all), and the way to join with a code when it never has.
        let home = c.app.keys.node.as_ref().and_then(keys::home_line).filter(|l| l.tone == Tone::Bad);
        let can_join = c.app.keys.offer_join();
        let using = Some(c.app.core.servers().join(", ")).filter(|s| !s.is_empty());
        // An address typed here that has never once answered (a typo, most likely) can be taken out again.
        // Not the one typed a moment ago whose first try is still on its way.
        let never = c.app.settings.saved.never_answered(c.app.trying.as_deref()).cloned();
        let again = ui::line_btn(&t, "server-search", 30.)
            .px(px(12.))
            .child(ui::icon("search", 13., t.dim))
            .aria_label("Search again")
            .child("Search again")
            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                this.find_view = true;
                this.start_search(cx);
            }));
        let action = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when_some(home, |d, l| d.child(trouble(&t, &l.text, l.fix.as_deref())))
            .when_some(using, |d, u| {
                d.child(
                    ui::wrap(format!("Connecting to {u}. You can enter another address."))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.faint),
                )
            })
            .child(self.address_row(c))
            .when_some(self.server_err.clone(), |d, e| {
                d.child(ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad))
            })
            .when_some(never, |d, u| {
                let shown = u.strip_prefix("http://").unwrap_or(&u).to_string();
                d.child(
                    ui::link(&t, "server-forget", format!("Forget {shown}")).text_size(crate::ui::font(12.5)).on_click(
                        c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let u = u.clone();
                            this.app.update(cx, |s, cx| {
                                s.remove_server(&u, cx);
                                s.refresh(cx);
                            });
                        }),
                    ),
                )
            })
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .child(again)
                    .when(can_join, |d| {
                        d.child(
                            ui::link(&t, "server-join", "Connect with a code")
                                .text_size(crate::ui::font(12.5))
                                .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.join_view = true;
                                    this.join_field.update(cx, |f, cx| f.focus(window, cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        ui::link(&t, "server-guide", "Open the home computer setup guide")
                            .text_size(crate::ui::font(12.5))
                            .on_click(|_: &ClickEvent, _, cx| crate::state::open_link(cx, &guide())),
                    ),
            );
        column(
            &t,
            div().w_full().max_w(px(COL + 20.)).child(ui::setup_card(
                &t,
                "remote",
                "Can't reach the home computer",
                // The usual reason starts with the same words as the title: say them once.
                {
                    let detail = error
                        .strip_prefix("Can't reach Switchboard. ")
                        .or_else(|| error.strip_prefix("Can't reach your home computer. "))
                        .or_else(|| error.strip_prefix("Can't reach the home computer. "))
                        .unwrap_or(error);
                    if detail.ends_with("try again.") {
                        detail.to_string()
                    } else if detail.is_empty() {
                        "Check that it's awake and connected. Then try again.".to_string()
                    } else {
                        format!("{detail} Check that it's awake and connected. Then try again.")
                    }
                },
                Some(action.into_any_element()),
            )),
        )
    }

    /// Whether the empty board is the join screen right now.
    pub fn join_wanted(&self, c: &Ctx, first: bool) -> bool {
        self.join_shot || show_join(first, &c.app.keys, self.join_view, self.join.step())
    }

    /// "Join your home computer": the code from Add a device, or its link, then the board. The address flow is
    /// under Advanced.
    pub fn join_screen(&self, c: &Ctx, first: bool) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let step = self.join.step().clone();
        let busy = self.join.busy();
        let done = matches!(step, JoinStep::Joined(_));
        let wrong = matches!(&step, JoinStep::Invalid(_)) || matches!(&step, JoinStep::Failed(p) if p.retype());
        let field = div()
            .flex_1()
            .min_w(px(220.))
            .h(crate::ui::font(44.))
            .px(px(14.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(if wrong { t.bad } else { t.line2 })
            .bg(t.bg)
            .text_size(crate::ui::font(16.))
            .text_color(t.ink)
            .overflow_hidden()
            .when(busy || done, |d| d.opacity(0.7))
            .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.join_field)));
        // One width for all three labels, so the field beside it does not move when the label changes.
        let join = ui::primary_btn(&t, "join-go", 44.)
            .role(Role::Button)
            .aria_label(if self.join.replaces() { "Replace connection" } else { "Connect" })
            .px(px(20.))
            .min_w(px(JOIN_BTN))
            .justify_center()
            .text_size(crate::ui::font(14.))
            .when(busy || done, |d| d.opacity(0.75))
            .when(busy, |d| d.child(crate::setupscene::busy(c.cx, "join-spin", 14., t.on_accent)))
            .when(done, |d| d.child(ui::icon("check", 14., t.on_accent)))
            .child(if busy {
                "Connecting"
            } else if done {
                "Connected"
            } else if self.join.replaces() {
                "Replace connection"
            } else {
                "Connect"
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.join_now(cx)));
        let said = self.join.line().map(|(text, bad)| {
            if bad {
                trouble(&t, &text, None)
            } else {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.dim)
                    .when(done, |d| d.child(div().pt(px(2.)).child(ui::icon("check", 13., t.warm))))
                    .child(ui::wrap(text).line_height(relative(1.45)))
                    .into_any_element()
            }
        });
        let adv = self.adv_open;
        let mut buttons = vec![];
        if first && !busy && !done {
            let adv_btn = ui::ghost(&t, "join-adv", None, None)
                .h(crate::ui::font(36.))
                .px(px(10.))
                .gap(px(5.))
                .text_size(crate::ui::font(13.))
                .role(Role::Button)
                .aria_label("More ways to connect")
                .aria_expanded(adv)
                .child("More ways to connect")
                .child(ui::icon(if adv { "up" } else { "down" }, 11., t.dim))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.adv_open = !this.adv_open;
                    cx.notify();
                }));
            buttons.push(adv_btn.into_any_element());
            let home = side_btn(&t, "join-run-here", "Set up this home computer")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.run_here(cx)));
            buttons.push(home.into_any_element());
        } else if !first && !done {
            let back = side_btn(&t, "join-back", "Back to the saved address").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.join_view = false;
                    this.join.reset();
                    cx.notify();
                },
            ));
            buttons.push(back.into_any_element());
        }
        let body = div()
            .w_full()
            .max_w(px(COL))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().w_full().flex().flex_wrap().items_center().gap(px(8.)).child(field).child(join))
            .children(said)
            .when(self.join.needs_address(), |d| d.child(self.join_address(c, busy || done)))
            .when(first && adv && !busy && !done, |d| d.child(self.by_address(c)));
        self.first_screen(
            c,
            Strip {
                title: if first && c.app.settings.home_removed {
                    "There is no home on this computer now"
                } else if first {
                    "Welcome to Switchboard"
                } else {
                    "Connect to your home computer"
                }.into(),
                sub:
                    "Set up this computer or enter a code from Settings > Devices > Add a device on your home computer. \
                      Connect sets up the chat helper and starts the link at sign-in."
                        .into(),
                body: Some(body.into_any_element()),
                buttons,
                ..Default::default()
            },
        )
    }

    /// One of these screens, under the picture.
    fn first_screen(&self, c: &Ctx, s: Strip) -> AnyElement {
        self.scene_screen(c, s, Held { focus: None, scroll: None, over: vec![] })
    }

    /// What the picture shows now: setup's page, or the first run's screen. None where there's no picture. It follows
    /// lanes.rs `board_area`, which chooses the same screens.
    pub fn scene_now(&self, cx: &gpui::App) -> Option<(sb_scene::Setup, Who)> {
        use sb_scene::{Link, Setup, Step};
        let app = self.app.read(cx);
        if let Some(s) = &self.setup {
            return Some(self.setup_scene(app, s));
        }
        if !app.snap.machines.is_empty() || self.tab != 0 || self.main != crate::view::Main::Board {
            return None;
        }
        let going = Setup { step: Step::Home, here: Link::Working(0.), ..Default::default() };
        let connecting = |f: &Found| {
            let host = if f.here { Link::Off } else { Link::Working(0.) };
            (Setup { host, ..going.clone() }, Who { host: Some(f.name.clone()), ..Default::default() })
        };
        let first = self.find_shot || app.core.needs_server();
        let join = self.join_shot || show_join(first, &app.keys, self.join_view, self.join.step());
        if join && (first || !app.live || app.error.is_some()) {
            let mut now = Setup { code: Some(code_count(&self.join_field.read(cx).value())), ..going };
            let mut who = Who::default();
            match self.join.step() {
                JoinStep::Joining => now.host = Link::Working(0.),
                JoinStep::Joined(j) => {
                    (now.host, now.here) = (Link::On, Link::On);
                    who.host = j.clone();
                }
                _ => {}
            }
            return Some((now, who));
        }
        if first || (app.error.is_some() && self.find_view) {
            return Some(match self.search_result() {
                Show::Connecting(f) => connecting(&f),
                _ => (Setup { step: Step::Open, ..Default::default() }, Who::default()),
            });
        }
        if app.error.is_none() && !app.live {
            return self.joining.as_ref().map(connecting);
        }
        None
    }

    /// Advanced, on the join screen: the address flow as it was, and the servers the search heard.
    fn by_address(&self, c: &Ctx) -> AnyElement {
        let t = c.t;
        let found = self.find.found().to_vec();
        let searching = self.find.searching();
        div()
            .w_full()
            .p(px(14.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(crate::ui::font(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child("Connect by address"),
                    )
                    .child(
                        ui::wrap(
                            "Enter the address of your home computer. Both computers must be on the same network or \
                             connected through Tailscale.",
                        )
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.dim),
                    ),
            )
            .child(self.address_row(c))
            .when_some(self.server_err.clone(), |d, e| {
                d.child(ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad))
            })
            .when(!found.is_empty(), |d| d.child(self.server_list(c, &found, None)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .child(if searching {
                        ui::loading(&t, "join-searching", "Searching this network").into_any_element()
                    } else {
                        ui::line_btn(&t, "join-search", 28.)
                            .px(px(12.))
                            .child(ui::icon("search", 13., t.dim))
                            .aria_label("Search this network")
                            .child("Search this network")
                            .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.start_search(cx)))
                            .into_any_element()
                    })
                    .child(
                        ui::link(&t, "join-guide", "Setup guide")
                            .text_size(crate::ui::font(12.5))
                            .on_click(|_: &ClickEvent, _, cx| crate::state::open_link(cx, &guide())),
                    ),
            )
            .into_any_element()
    }

    /// The home computer's address, under the code: asked for only when a link names no relay.
    fn join_address(&self, c: &Ctx, quiet: bool) -> AnyElement {
        let t = c.t;
        let bad = self.join.address_problem().map(str::to_string);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(crate::ui::font(12.5)).text_color(t.ink2).child("Home computer's address"))
            .child(
                div()
                    .w_full()
                    .h(crate::ui::font(36.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(if bad.is_some() { t.bad } else { t.line2 })
                    .bg(t.bg)
                    .text_size(crate::ui::font(14.))
                    .text_color(t.ink)
                    .overflow_hidden()
                    .when(quiet, |d| d.opacity(0.7))
                    .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.join_addr))),
            )
            .children(bad.map(|e| trouble(&t, &e, None)))
            .into_any_element()
    }

    /// Join: sends what the field holds to this computer's node, which pairs with the home computer. The node is
    /// told this computer's name, for the home computer's list, and the home computer's address when the screen
    /// asked for one.
    pub fn join_now(&mut self, cx: &mut Context<Self>) {
        let typed = self.join_field.read(cx).value().to_string();
        let (started, addrs) = if self.join.needs_address() {
            let addr = self.join_addr.read(cx).value().to_string();
            match self.join.start_with(&typed, &addr) {
                Some((run, input, a)) => (Some((run, input)), vec![a]),
                None => (None, vec![]),
            }
        } else {
            (self.join.start(&typed), vec![])
        };
        cx.notify();
        let Some((run, input)) = started else { return };
        if self.join_shot {
            return;
        }
        // (the last try said this computer has another home, and the button said Replace)
        let replace = self.join.replaces();
        let app = self.app.read(cx);
        let prepare = bundled_join(app.core.needs_server(), &app.keys);
        let node = app.node.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if prepare {
                        prepare_join(&*node)?;
                    }
                    let name = keys::this_computer();
                    // Paired: the node says which port on this computer it carries home on.
                    keys::join_home(
                        &*node,
                        &input,
                        name.as_deref(),
                        &addrs,
                        replace,
                        keys::HOME_HERE_TRIES,
                        keys::HOME_HERE_PAUSE,
                    )
                })
                .await;
            let _ = this.update(cx, |v, cx| v.join_took(run, res, cx));
        })
        .detach();
    }

    fn join_took(&mut self, run: u64, res: Result<(keys::Joined, String), keys::NodeError>, cx: &mut Context<Self>) {
        let (res, here) = match res {
            Ok((joined, here)) => (Ok(joined), here),
            Err(e) => (Err(e), String::new()),
        };
        let home_id = res.as_ref().ok().and_then(|joined| joined.home_id.clone());
        if !self.join.finish(run, res) {
            return;
        }
        cx.notify();
        if !matches!(self.join.step(), JoinStep::Joined(_)) {
            return;
        }
        // Paired: the node carries the home computer's server to a port on this computer from now on.
        let used = self.app.update(cx, |s, cx| {
            s.paired_home(home_id.as_deref());
            s.load_keys(cx);
            s.use_server(&here, cx)
        });
        match used {
            Ok(()) => {
                self.server_err = None;
                self.find_view = false;
                self.joining = None;
            }
            Err(e) => self.server_err = Some(e),
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(JOINED_SHOWS).await;
            let _ = this.update(cx, |v, cx| {
                if matches!(v.join.step(), JoinStep::Joined(_)) {
                    v.join.reset();
                    v.join_view = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "Run the server on this computer": the guided setup, or the guide when this copy has no server in it.
    fn run_here(&mut self, cx: &mut Context<Self>) {
        // A copy of the app without the server in it (such as a bare Linux binary) can't set one up: the
        // guide says how, instead of three steps that end in "this copy doesn't include the server".
        if self.find_shot || cfg!(windows_kit) || sb_core::hostsetup::Kit::find().is_some() {
            self.open_setup(cx)
        } else {
            crate::state::open_link(cx, &guide())
        }
    }

    /// The address field and Connect.
    fn address_row(&self, c: &Ctx) -> gpui::Div {
        let t = c.t;
        let field = div()
            .flex_1()
            .min_w(px(200.))
            .h(crate::ui::font(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(t.line2)
            .bg(t.bg)
            .text_size(crate::ui::font(13.))
            .text_color(t.ink)
            .overflow_hidden()
            .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.server_field)));
        let connect = named(ui::primary_btn(&t, "server-connect", 32.), "Connect")
            .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.connect_server(window, cx)));
        div().w_full().flex().items_center().gap(px(8.)).child(field).child(connect)
    }

    // A search can finish during setup, when automatic connection is suspended.
    // Offer Connect after returning to the board unless a connection actually started.
    fn search_result(&self) -> Show {
        match self.find.show() {
            Show::Connecting(f) if !self.find_shot && self.joining.as_ref() != Some(&f) => Show::Pick(vec![f]),
            show => show,
        }
    }

    /// Searching, found, or nothing found.
    fn find_screen(&self, c: &Ctx, first: bool) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let show = match self.search_result() {
            Show::Idle | Show::Searching(_) | Show::Error(_) if first && self.quiet_search => Show::None,
            Show::Idle => Show::Searching(Vec::new()),
            s => s,
        };
        let mut buttons = vec![];
        if !first {
            let back = side_btn(&t, "find-back", "Back to the saved address").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.find_view = false;
                    cx.notify();
                },
            ));
            buttons.push(back.into_any_element());
        }
        let again = || {
            side_btn(&t, "find-again", "Search again")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_search(cx)))
                .into_any_element()
        };
        let strip = match show {
            Show::Searching(found) => Strip {
                title: "Looking for a home computer on this network".into(),
                sub: String::new(),
                body: Some(if found.is_empty() {
                    ui::loading(&t, "find-spin", "Searching this network").into_any_element()
                } else {
                    self.server_list(c, &found, None)
                }),
                buttons,
                ..Default::default()
            },
            Show::Connecting(f) => Strip {
                title: format!("Connecting to {}", f.name),
                sub: "Switchboard found one home computer on this network.".into(),
                body: Some(self.server_list(c, std::slice::from_ref(&f), Some(&f.url))),
                buttons,
                ..Default::default()
            },
            Show::Pick(found) => {
                buttons.push(again());
                Strip {
                    title: if found.len() == 1 {
                        "Found one home computer".into()
                    } else {
                        format!("Found {} home computers", found.len())
                    },
                    sub: "Choose the one you use for Switchboard.".into(),
                    body: Some(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(self.server_list(c, &found, None))
                            .when(self.type_open, |d| {
                                d.child(self.address_row(c)).when_some(self.server_err.clone(), |d, e| {
                                    d.child(ui::wrap(e).text_size(ui::font(12.5)).text_color(t.bad))
                                })
                            })
                            .into_any_element(),
                    ),
                    buttons,
                    ..Default::default()
                }
            }
            Show::None | Show::Error(_) | Show::Idle => {
                let (title, sub) = match self.find.show() {
                    _ if first && self.quiet_search => (
                        "Welcome to Switchboard".into(),
                        "Set up this computer or connect to an existing home computer.".into(),
                    ),
                    Show::Error(e) => (
                        "Switchboard couldn't search this network".to_string(),
                        format!(
                            "{e} Check your network connection and search again, or enter the home computer's address."
                        ),
                    ),
                    _ => (
                        "Switchboard couldn't find a home computer".to_string(),
                        "Check that it's awake and connected to this network. You can also enter its address or set \
                         up this computer."
                            .to_string(),
                    ),
                };
                let body =
                    div().w_full().flex().flex_col().gap(px(12.)).child(self.choices(c)).when(self.type_open, |d| {
                        d.child(self.address_row(c)).when_some(self.server_err.clone(), |d, e| {
                            d.child(ui::wrap(e).text_size(crate::ui::font(12.5)).text_color(t.bad))
                        })
                    });
                let guide_btn = side_btn(&t, "find-guide", "Setup guide")
                    .on_click(|_: &ClickEvent, _, cx| crate::state::open_link(cx, &guide()));
                buttons.extend([guide_btn.into_any_element(), again()]);
                Strip { title, sub, body: Some(body.into_any_element()), buttons, ..Default::default() }
            }
        };
        self.first_screen(c, strip)
    }

    /// The servers found, each with Connect. `joining`: the one being connected to, with a spinner instead.
    fn server_list(&self, c: &Ctx, found: &[Found], joining: Option<&str>) -> AnyElement {
        let t = c.t;
        let rows = found.iter().enumerate().map(|(i, f)| {
            let url = f.url.clone();
            let busy = joining == Some(f.url.as_str());
            let right: AnyElement = if busy {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.dim)
                    .child(crate::setupscene::busy(c.cx, gpui::ElementId::from(format!("find-spin-{i}")), 14., t.dim))
                    .child("Connecting")
                    .into_any_element()
            } else {
                ui::line_btn(&t, gpui::ElementId::from(format!("find-use-{i}")), 28.)
                    .px(px(12.))
                    .role(Role::Button)
                    .aria_label(format!("Connect to {}", f.name))
                    .child("Connect")
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.use_found(&url, cx)))
                    .into_any_element()
            };
            div()
                .w_full()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .when(i > 0, |d| d.border_t_1().border_color(t.line))
                .child(
                    div()
                        .flex_none()
                        .size(px(30.))
                        .rounded(px(ui::R_CTRL))
                        .bg(t.accent.alpha(if t.dark { 0.16 } else { 0.1 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui::icon(if f.here { "desktop" } else { "remote" }, 15., t.accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    ui::line(f.name.clone())
                                        .text_size(crate::ui::font(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.ink),
                                )
                                .when(f.here && f.name != sb_core::firstrun::HERE, |d| {
                                    d.child(ui::tag(&t, "This computer"))
                                }),
                        )
                        .child(
                            ui::line(f.shown()).font_family(NUM).text_size(crate::ui::font(11.5)).text_color(t.faint),
                        ),
                )
                .child(right)
        });
        div()
            .w_full()
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.panel)
            .overflow_hidden()
            .children(rows)
            .into_any_element()
    }

    /// Run the server here, or type an address.
    fn choices(&self, c: &Ctx) -> AnyElement {
        let t = c.t;
        let os = crate::serversetup::shown_os();
        let tile = |id: &'static str, ic: &str, title: String, body: &str, primary: bool| {
            let (hover, press) = (t.hover, t.press);
            ui::focusable(div().id(id), &t)
                .role(Role::Button)
                .aria_label(title.clone())
                .aria_description(body.to_string())
                .flex_1()
                .min_w(px(220.))
                .p(px(14.))
                .rounded(px(ui::R_CARD))
                .border_1()
                .border_color(if primary { t.accent.alpha(0.55) } else { t.line2 })
                .bg(if primary { t.accent.alpha(if t.dark { 0.1 } else { 0.05 }) } else { t.panel })
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div().flex().items_center().gap(px(8.)).child(ui::icon(ic, 15., t.accent)).child(
                        ui::wrap(title)
                            .text_size(crate::ui::font(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink),
                    ),
                )
                .child(
                    ui::wrap(body.to_string())
                        .text_size(crate::ui::font(12.))
                        .line_height(relative(1.45))
                        .text_color(t.dim),
                )
        };
        let here = tile(
            "find-run-here",
            if os == sb_core::hostsetup::Os::Mac { "mac" } else { "desktop" },
            "Set up this home computer".into(),
            "Use a computer you can leave on and awake. Your other devices will connect to it.",
            true,
        )
        .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.run_here(cx)));
        let typed = tile(
            "find-type",
            "globe",
            "Connect by address".into(),
            "Use the address of a home computer on your network or Tailscale.",
            false,
        )
        .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| {
            this.type_open = !this.type_open;
            if this.type_open {
                this.server_field.update(cx, |f, cx| f.focus(window, cx));
            }
            cx.notify();
        }));
        div().w_full().flex().flex_wrap().gap(px(10.)).child(here).child(typed).into_any_element()
    }

    /// Starts a search (again).
    pub fn start_search(&mut self, cx: &mut Context<Self>) {
        self.quiet_search = false;
        let run = self.find.start();
        self.joining = None;
        self.type_open = false;
        cx.notify();
        if self.find_shot {
            return;
        }
        let ua = self.app.read(cx).core.user_agent();
        let rx = match (self.finder)(ua) {
            Ok(rx) => rx,
            Err(e) => {
                self.find.finish(
                    run,
                    Some(format!("Couldn't search the network. {e} Try again or enter the server address.")),
                );
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            while let Ok(h) = rx.recv().await {
                let done = matches!(h, Heard::Done(_));
                if this.update(cx, |v, cx| v.heard(run, h, cx)).is_err() || done {
                    break;
                }
            }
        })
        .detach();
    }

    // Back or a manual connection can retire the search while answers are still arriving.
    fn auto_connecting(&self, cx: &gpui::App) -> bool {
        let app = self.app.read(cx);
        self.setup.is_none()
            && !app.keys.offer_join()
            && !bundled_join(app.core.needs_server(), &app.keys)
            && (self.find_view || app.core.needs_server())
    }

    fn heard(&mut self, run: u64, h: Heard, cx: &mut Context<Self>) {
        match h {
            Heard::Found(a) => {
                self.find.add(run, &a.name, &a.url);
            }
            Heard::Here(url, addrs) => self.find.local(run, &url, &addrs),
            Heard::Done(err) => {
                self.find.finish(run, err);
                // Exactly one answered: connect to it, unless the setup is open (it reads the result itself), or
                // this computer can join with a code: then the code is asked for, and what answered is listed
                // under Advanced for whoever wants the address after all.
                if self.auto_connecting(cx)
                    && let Some(f) = self.find.take_single()
                {
                    self.joining = Some(f.clone());
                    // A moment on the found server, so the screen does not just flash past.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(700)).await;
                        let _ = this.update(cx, |v, cx| {
                            if v.find.show() == Show::Connecting(f.clone()) && v.joining.as_ref() == Some(&f) {
                                if v.auto_connecting(cx) {
                                    v.use_found(&f.url, cx);
                                } else {
                                    v.joining = None;
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }

    /// Uses a server the search found: saved like a typed address, and tried at once.
    pub fn use_found(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.find_shot {
            return;
        }
        if let Some(f) = self.find.found().iter().find(|f| f.url == url).cloned() {
            self.joining = Some(f);
        }
        match self.app.update(cx, |s, cx| s.use_server(url, cx)) {
            Ok(()) => {
                self.server_err = None;
                self.find_view = false;
            }
            // What the search heard is not an address the app can use: say so where the address is typed,
            // instead of "Connecting" for ever.
            Err(e) => {
                self.joining = None;
                self.server_err = Some(format!("{url}: {e}"));
                self.type_open = true;
            }
        }
        cx.notify();
    }

    /// The first run starts its search by itself (and again after every saved address was removed).
    pub fn search_if_first(&mut self, cx: &mut Context<Self>) {
        if !self.find.started() && self.app.read(cx).core.needs_server() {
            self.start_search(cx);
            self.quiet_search = true;
        }
    }

    /// "Connecting to studio1" while the server the search found is tried.
    pub fn joining_screen(&self, c: &Ctx, f: &Found) -> AnyElement {
        self.first_screen(
            c,
            Strip {
                title: format!("Connecting to {}", f.name),
                sub: "The board will open when the home computer responds.".into(),
                body: Some(self.server_list(c, std::slice::from_ref(f), Some(&f.url))),
                ..Default::default()
            },
        )
    }

    /// Connect: saves what the field holds as the server's address and tries it.
    pub fn connect_server(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.server_field.read(cx).value().to_string();
        match self.app.update(cx, |s, cx| s.use_server(&typed, cx)) {
            // The field keeps what was typed: when the address doesn't answer, one wrong digit is fixed in place,
            // not typed again from the start.
            Ok(()) => {
                self.server_err = None;
                self.find_view = false;
                self.type_open = false;
                // The search's "Connecting to studio1" is over: this is a different address.
                self.joining = None;
            }
            Err(e) => self.server_err = Some(e),
        }
        cx.notify();
    }

    /// `shots` states for the empty board: SB_SHOT=find=<searching|found1|one|several|none|error|typing>, and the
    /// join screen's: find=<join|join-typed|join-busy|join-wrong|join-expired|join-tries|join-unreachable|
    /// join-localnet|join-badcode|join-done|join-adv>.
    pub fn shot_find(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.find_shot = true;
        let run = self.find.start();
        let studio = ("studio1", "http://studio1.local:8130");
        if let Some(state) = what.strip_prefix("join") {
            self.join_shot = true;
            self.find.add(run, studio.0, studio.1);
            self.find.finish(run, None);
            let state = state.trim_start_matches('-');
            let typed = match state {
                "" | "adv" => "",
                "badcode" => "ABCD-EFG0",
                "needaddr" | "badaddr" => "switchboard://pair/1?h=6f1c22d0&s=9a2e41b7",
                _ => "K7PM-2XQ9",
            };
            self.join_field.update(cx, |f, cx| f.set_value(typed, window, cx));
            let said =
                |kind: &str| keys::NodeError::Said { status: 403, kind: Some(kind.into()), message: String::new() };
            let res = match state {
                "wrong" => Some(Err(said("wrong_code"))),
                "expired" => Some(Err(said("expired"))),
                "tries" => Some(Err(said("tries"))),
                "unreachable" => Some(Err(said("unreachable"))),
                "localnet" => Some(Err(said("local_network"))),
                "needaddr" | "badaddr" => Some(Err(said("link_no_relay"))),
                "done" => Some(Ok(keys::Joined { home_id: None, home: Some("studio1".into()), machine: None })),
                _ => None,
            };
            if matches!(state, "busy" | "badcode") || res.is_some() {
                let started = self.join.start(typed);
                if let (Some((n, _)), Some(res)) = (started, res) {
                    self.join.finish(n, res);
                }
            }
            if state == "badaddr" {
                self.join_addr.update(cx, |f, cx| f.set_value("192.0.2.20", window, cx));
                let _ = self.join.start_with(typed, "192.0.2.20");
            }
            self.adv_open = state == "adv";
            cx.notify();
            return;
        }
        match what {
            "found1" => {
                self.find.add(run, studio.0, studio.1);
            }
            "one" => {
                self.find.add(run, studio.0, studio.1);
                self.find.finish(run, None);
            }
            "several" => {
                self.find.add(run, studio.0, studio.1);
                self.find.add(run, "tower", "http://192.0.2.20:8130");
                self.find.local(run, "http://127.0.0.1:8130", &[]);
                self.find.finish(run, None);
            }
            "none" => self.find.finish(run, None),
            "typing" => {
                self.find.finish(run, None);
                self.type_open = true;
            }
            "error" => self.find.finish(
                run,
                Some(sb_core::firstrun::search_error(&std::io::Error::from(std::io::ErrorKind::PermissionDenied))),
            ),
            _ => {}
        }
        cx.notify();
    }
}

/// Something is wrong, in the page's red, and under it what to do about it when there is something to do.
fn trouble(t: &Theme, text: &str, fix: Option<&str>) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(div().flex_none().pt(px(2.)).child(ui::icon("warn", 13., t.bad)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    ui::wrap(text.to_string())
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.bad),
                )
                .children(fix.map(|f| {
                    ui::wrap(f.to_string())
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.ink2)
                })),
        )
        .into_any_element()
}

/// Centers `inner` on the empty board, with the mark above it.
fn column(t: &Theme, inner: impl IntoElement) -> AnyElement {
    let _ = t;
    div()
        .id("empty-board")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .px(px(16.))
        .py(px(32.))
        .child(div().flex_1().min_h(px(12.)))
        .child(inner)
        .child(div().flex_1().min_h(px(12.)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb_core::keys::{Home, JoinProblem, Mode, NodeStatus, Readiness, Role};

    fn node(keys: bool, role: Role, home: bool) -> Keys {
        let home = home.then(|| Home { id: "h1".into(), name: "studio1".into(), ..Default::default() });
        Keys { server: None, node: Some(NodeStatus { keys, role, home, ..Default::default() }) }
    }

    #[gpui::test]
    fn the_first_run_lists_what_its_search_finds(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        // A first run has no address. The test scripts set a dead one (SWITCHBOARD_URL), so this test takes it away.
        app.update(cx, |s, _| {
            let core = sb_core::Core::new(sb_core::CoreConfig { cache_dir: s.core.cache_dir(), ..Default::default() });
            core.set_discovery(false);
            s.core = std::sync::Arc::new(core);
        });
        let w = cx.add_window(|window, cx| {
            let mut v = BoardView::new(None, window, cx);
            v.finder = |_| {
                let (tx, rx) = smol::channel::unbounded();
                for n in ["studio", "tower"] {
                    let a = sb_core::discover::Announced { name: n.into(), url: format!("http://{n}.local:8130") };
                    tx.try_send(Heard::Found(a)).unwrap();
                }
                tx.try_send(Heard::Done(None)).unwrap();
                Ok(rx)
            };
            v
        });
        cx.run_until_parked();
        w.update(cx, |v, _, _| {
            assert!(v.find.started() && !v.find.searching());
            let names: Vec<_> = v.find.found().iter().map(|f| f.name.as_str()).collect();
            assert_eq!(names, ["studio", "tower"]);
            assert!(v.quiet_search);
        })
        .unwrap();
    }

    #[gpui::test]
    fn returning_to_the_saved_address_ignores_a_late_search_result(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            app.read(cx).core.set_servers(vec!["http://127.0.0.1:1".into()]);
            v.find_view = true;
            let run = v.find.start();
            v.find.add(run, "other", "http://other.local:8130");
            assert!(v.auto_connecting(cx));
            v.find_view = false;
            v.heard(run, Heard::Done(None), cx);
            assert!(v.joining.is_none());
            assert!(!v.auto_connecting(cx));
            assert_eq!(v.search_result(), Show::Pick(v.find.found().to_vec()));
            v.joining = v.find.found().first().cloned();
            assert!(matches!(v.search_result(), Show::Connecting(_)));
        })
        .unwrap();
    }

    #[test]
    fn only_fresh_packaged_desktops_offer_to_install_a_missing_node() {
        let idle = JoinStep::Idle;
        // An existing server or saved address keeps the normal search and address flow.
        for server in [None, Some(Mode::Off), Some(Mode::Both), Some(Mode::Only)] {
            let k = Keys { server: server.map(|keys| Readiness { keys, ..Default::default() }), node: None };
            for (first, asked) in [(true, false), (true, true), (false, false), (false, true)] {
                let bundled = first && server.is_none() && cfg!(any(target_os = "macos", windows_kit));
                assert_eq!(show_join(first, &k, asked, &idle), bundled);
            }
        }
        // A node from before keys, or with keys off.
        assert!(!show_join(true, &node(false, Role::Alone, false), true, &idle));
        // The home computer itself never joins one.
        assert!(!show_join(true, &node(true, Role::Home, false), true, &idle));
        // A computer that has joined already is not asked again.
        assert!(!show_join(true, &node(true, Role::Member, true), true, &idle));
    }

    #[test]
    fn a_light_for_each_character_of_the_code() {
        for (typed, n) in [("", 0), ("k7p", 3), ("K7PM-", 4), ("K7PM-2X", 6), ("K7PM-2XQ9", 8), ("K7PM-0", 0)] {
            assert_eq!(code_count(typed), n, "{typed}");
        }
        assert_eq!(code_count("switchboard"), 0, "half a link is no code");
    }

    #[test]
    fn a_node_that_can_join_is_asked_for_the_code() {
        let k = node(true, Role::Alone, false);
        let idle = JoinStep::Idle;
        assert!(show_join(true, &k, false, &idle), "the first run asks at once");
        assert!(!show_join(false, &k, false, &idle), "a saved address is tried as before");
        assert!(show_join(false, &k, true, &idle), "until Join with a code is chosen");
        // Mistakes stay on the screen they were made on.
        assert!(show_join(true, &k, false, &JoinStep::Failed(JoinProblem::WrongCode)));
        assert!(!show_join(false, &k, false, &JoinStep::Failed(JoinProblem::WrongCode)));
    }

    #[test]
    fn a_join_that_worked_keeps_its_screen_until_the_board_opens() {
        // The node says it is a member now, so it would no longer be offered: the screen still says "Paired".
        let joined = node(true, Role::Member, true);
        assert!(show_join(false, &joined, false, &JoinStep::Joined(Some("studio1".into()))));
        assert!(show_join(false, &joined, false, &JoinStep::Joining));
        assert!(!show_join(false, &joined, false, &JoinStep::Idle));
    }

    #[test]
    fn the_code_field_takes_the_keys_when_the_join_screen_arrives() {
        // The frame the screen first shows on, and never again while it stays: a click elsewhere keeps its focus.
        assert!(focus_join(true, false, &JoinStep::Idle));
        assert!(!focus_join(true, true, &JoinStep::Idle));
        assert!(!focus_join(false, false, &JoinStep::Idle));
        assert!(!focus_join(false, true, &JoinStep::Idle));
        // Back on the screen after a try that failed: the field again.
        assert!(focus_join(true, false, &JoinStep::Failed(JoinProblem::WrongCode)));
        // A join that is going or done has no field to type in.
        assert!(!focus_join(true, false, &JoinStep::Joining));
        assert!(!focus_join(true, false, &JoinStep::Joined(None)));
    }
}
